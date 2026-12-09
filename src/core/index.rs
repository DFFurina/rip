// PyPI 索引访问、下载与本地缓存
//
// 索引请求带 PEP 691 的 Accept 头：服务端给 JSON 就按 JSON 解析，否则按 PEP 503 HTML 解析。
// trusted_hosts 只用于「https 页面里的 http 链接是否升级成 https」，命中则不升级：
// ureq 没法按 host 跳过证书校验，这里退化成 scheme 处理，不会因此 panic。

use crate::core::error::{Result, RipError};
use crate::core::log;
use crate::core::tls::{self, TlsOptions};
use crate::{diagln, diagwarn};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// 判断两个路径是否指向同一个文件（含规范化回退）
fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

const SIMPLE_ACCEPT: &str = "application/vnd.pypi.simple.v1+json, text/html;q=0.1";

/// 单文件分块下载的启用门槛（4 MiB）与分段粒度（1 MiB）
const PART_MIN: u64 = 4 * 1024 * 1024;
const PART_CHUNK: u64 = 1024 * 1024;

#[derive(Debug, Clone, Default)]
pub struct FileLink {
    pub filename: String,
    pub url: String,
    pub hashes: Vec<(String, String)>,
    pub requires_python: Option<String>,
    pub yanked: Option<String>,
    pub size: Option<u64>,
}

impl FileLink {
    pub fn is_wheel(&self) -> bool {
        self.filename.to_ascii_lowercase().ends_with(".whl")
    }

    pub fn is_sdist(&self) -> bool {
        let f = self.filename.to_ascii_lowercase();
        f.ends_with(".tar.gz")
            || f.ends_with(".tgz")
            || f.ends_with(".zip")
            || f.ends_with(".tar.bz2")
    }

    /// wheel 文件名里的 tag 段（第 3 个 dash 之后去掉 .whl），非 wheel 返回 None
    pub fn wheel_tag_str(&self) -> Option<String> {
        let (_, _, t) = self.wheel_parts()?;
        Some(t)
    }

    /// (name, version, tag_str)
    pub fn wheel_parts(&self) -> Option<(String, String, String)> {
        if !self.is_wheel() {
            return None;
        }
        let stem = &self.filename[..self.filename.len() - 4];
        let mut it = stem.splitn(3, '-');
        let n = it.next()?.to_string();
        let v = it.next()?.to_string();
        let t = it.next()?.to_string();
        if n.is_empty() || v.is_empty() || t.is_empty() {
            return None;
        }
        Some((n, v, t))
    }
}

#[derive(Debug, Clone)]
pub struct IndexConfig {
    pub index_url: String,
    pub extra_index_urls: Vec<String>,
    pub find_links: Vec<String>,
    pub trusted_hosts: Vec<String>,
    pub timeout: u64,
    pub retries: u32,
    pub no_cache: bool,
    pub quiet: bool,
    pub user_agent: String,
    pub proxy: Option<String>,
    /// no_proxy/NO_PROXY：命中这些域名后缀就不走代理
    pub no_proxy: Vec<String>,
    /// 下载并发度；<=1 为经典单线程
    pub jobs: usize,
    /// TLS 信任选项：系统信任库 + --cert/--client-cert/--trusted-host
    pub tls: TlsOptions,
}

impl Default for IndexConfig {
    fn default() -> Self {
        IndexConfig {
            index_url: "https://pypi.org/simple".to_string(),
            extra_index_urls: Vec::new(),
            find_links: Vec::new(),
            trusted_hosts: Vec::new(),
            timeout: 15,
            retries: 5,
            no_cache: false,
            quiet: false,
            user_agent: format!("rip/{}", env!("CARGO_PKG_VERSION")),
            proxy: None,
            no_proxy: Vec::new(),
            jobs: 8,
            tls: TlsOptions::default(),
        }
    }
}

pub struct IndexClient {
    cfg: IndexConfig,
    agent: ureq::Agent,
    /// 配了代理且给了 no_proxy 时才建的无代理 agent，命中豁免的请求用它
    direct: Option<ureq::Agent>,
    cache: Cache,
}

impl IndexClient {
    pub fn new(cfg: IndexConfig) -> IndexClient {
        let agent = build_agent(&cfg);
        let direct = build_direct(&cfg);
        let cache = Cache::open_root(cfg.no_cache, None);
        IndexClient {
            cfg,
            agent,
            direct,
            cache,
        }
    }

    /// 复用调用方已解析好的缓存（--cache-dir 生效路径）
    pub fn with_cache(cfg: IndexConfig, cache: Cache) -> IndexClient {
        let agent = build_agent(&cfg);
        let direct = build_direct(&cfg);
        IndexClient {
            cfg,
            agent,
            direct,
            cache,
        }
    }

    /// 按目标 URL 选 agent：命中 no_proxy 时不走代理
    fn agent_for(&self, url: &str) -> &ureq::Agent {
        match &self.direct {
            Some(a) if proxy_bypass(&self.cfg.no_proxy, url) => a,
            _ => &self.agent,
        }
    }

    pub fn cfg(&self) -> &IndexConfig {
        &self.cfg
    }

    pub fn cache(&self) -> &Cache {
        &self.cache
    }

    /// 聚合所有 index，返回该项目的全部候选文件（按 url 去重）
    ///
    /// 逐源请求：单源失败只记一条 WARNING，任意一源成功就返回 Ok；全部源失败才 Err。
    pub fn project_files(&self, name: &str) -> Result<Vec<FileLink>> {
        let c = canon(name);
        let mut out: Vec<FileLink> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        let mut idxs: Vec<String> = Vec::new();
        idxs.push(self.cfg.index_url.clone());
        idxs.extend(self.cfg.extra_index_urls.iter().cloned());
        let mut bad: Vec<(String, String)> = Vec::new();
        let mut ok = 0usize;
        for base in idxs {
            // 空源（--no-index 会清空 index_url）不算一个源
            let base = base.trim().to_string();
            if base.is_empty() {
                continue;
            }
            let page = join_url(&base, &format!("{c}/"));
            match self.page_files(&page) {
                Ok(Some(ls)) => {
                    ok += 1;
                    push_uniq(&mut out, &mut seen, ls);
                }
                // 该源上没有这个项目：算成功源
                Ok(None) => {
                    ok += 1;
                    if !self.cfg.quiet {
                        diagln!("  no project {c} on {base}");
                    }
                }
                Err(e) => bad.push((base, brief(&e.to_string()))),
            }
        }
        if !self.cfg.quiet {
            for (u, w) in &bad {
                diagwarn!("WARNING: {u}: {w}");
            }
        }
        if ok == 0 && !bad.is_empty() {
            let mut m = String::from("ERROR: all indexes failed");
            for (u, w) in &bad {
                m.push_str(&format!("\n  {u}: {w}"));
            }
            return Err(RipError::Http(m));
        }
        Ok(out)
    }

    /// 从 find-links 目录/页面收集候选
    pub fn find_links_files(&self, name: &str) -> Result<Vec<FileLink>> {
        let c = canon(name);
        let mut out: Vec<FileLink> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for fl in &self.cfg.find_links {
            let ls = if let Some(d) = local_dir(fl) {
                dir_files(&d)?
            } else {
                let r = self.request(fl, Some(SIMPLE_ACCEPT))?;
                if !(200..300).contains(&r.status) {
                    return Err(RipError::Http(format!(
                        "ERROR: {fl} returned status {}",
                        r.status
                    )));
                }
                let body = String::from_utf8_lossy(&r.body).to_string();
                let mut ls = if r.ctype.to_ascii_lowercase().contains("json") {
                    parse_simple_json(fl, &body)?
                } else {
                    parse_simple_html(fl, &body)
                };
                for l in ls.iter_mut() {
                    l.url = self.fix_scheme(&l.url, fl);
                }
                ls
            };
            let hit: Vec<FileLink> = ls
                .into_iter()
                .filter(|l| file_matches(&l.filename, &c))
                .collect();
            push_uniq(&mut out, &mut seen, hit);
        }
        Ok(out)
    }

    /// 下载到 dir，返回落盘路径；命中缓存时直接复制缓存文件
    pub fn download(&self, lnk: &FileLink, dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let fname = base_name(&lnk.filename);
        let dst = dir.join(&fname);
        let want = link_sha256(lnk);
        if let Some(r) = lnk.yanked.as_deref() {
            if !self.cfg.quiet {
                if r.is_empty() {
                    diagwarn!("WARNING: {fname} is yanked");
                } else {
                    diagwarn!("WARNING: {fname} is yanked: {r}");
                }
            }
        }
        if let Some(cp) = self.cache.wheel_path(&fname) {
            if cp.is_file() && self.verify(&cp, want.as_deref()) {
                // 目标目录就是缓存目录时不能自己拷自己（Windows 会报 os error 32）
                if !same_path(&cp, &dst) {
                    fs::copy(&cp, &dst)?;
                }
                return Ok(dst);
            }
            let _ = fs::remove_file(&cp);
        }
        // 分块并行：成功则 .part 已就绪，命中校验后落盘；否则回退单流
        let mut said = false;
        if self.cfg.jobs >= 2 && self.dl_parts(lnk, &dst, &fname, &mut said) {
            let tmp = dst.with_file_name(format!(".{fname}.part"));
            let hit = match want.as_deref() {
                Some(w) => sha256_file(&tmp).map(|g| g == w).unwrap_or(false),
                None => true,
            };
            if hit {
                fs::rename(&tmp, &dst)?;
                self.cache.store_wheel(&dst)?;
                return Ok(dst);
            }
            let _ = fs::remove_file(&tmp);
        }
        let mut last: Option<RipError> = None;
        // 哈希不符时降级重试一次
        for att in 0..2 {
            match self.dl_once(lnk, &fname, said) {
                Ok(body) => {
                    if let Some(w) = want.as_deref() {
                        if sha256_hex(&body) != w {
                            last = Some(RipError::Msg(format!("ERROR: hash mismatch for {fname}")));
                            if att == 0 {
                                continue;
                            }
                            break;
                        }
                    }
                    let tmp = dst.with_file_name(format!(".{fname}.part"));
                    fs::write(&tmp, &body)?;
                    fs::rename(&tmp, &dst)?;
                    self.cache.store_wheel(&dst)?;
                    return Ok(dst);
                }
                Err(e) => {
                    last = Some(e);
                    if att == 0 {
                        continue;
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| RipError::Msg(format!("ERROR: failed to download {fname}"))))
    }

    /// 并行下载多个文件到 dir；jobs<=1 时按顺序串行下载。返回与 links 等长的结果（顺序与入参一致）
    pub fn download_many(&self, links: &[FileLink], dir: &std::path::Path) -> Vec<Result<PathBuf>> {
        let n = links.len();
        let jobs = self.cfg.jobs.max(1).min(n.max(1));
        if jobs <= 1 {
            return links.iter().map(|l| self.download(l, dir)).collect();
        }
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<(usize, Result<PathBuf>)>> = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..jobs {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    // 单个任务 panic 只能变成一条 Err，不能带崩进程
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.download(&links[i], dir)
                    }))
                    .unwrap_or_else(|_| {
                        Err(RipError::Msg(format!(
                            "ERROR: download panicked: {}",
                            links[i].filename
                        )))
                    });
                    let mut g = done.lock().unwrap_or_else(|p| p.into_inner());
                    g.push((i, r));
                });
            }
        });
        let mut out: Vec<Option<Result<PathBuf>>> = Vec::new();
        out.resize_with(n, || None);
        for (i, r) in done.into_inner().unwrap_or_else(|p| p.into_inner()) {
            if let Some(slot) = out.get_mut(i) {
                *slot = Some(r);
            }
        }
        out.into_iter()
            .enumerate()
            .map(|(i, r)| {
                r.unwrap_or_else(|| {
                    Err(RipError::Msg(format!(
                        "ERROR: download lost: {}",
                        links[i].filename
                    )))
                })
            })
            .collect()
    }

    /// 单文件分块并行写入 <dst>.part；条件不满足或任一步失败返回 false，且不留临时文件
    /// said：已打印过 Downloading 时置位，回退单流不再重复打印
    fn dl_parts(&self, lnk: &FileLink, dst: &Path, fname: &str, said: &mut bool) -> bool {
        if local_path(&lnk.url).is_some() {
            return false;
        }
        let sz = match self.remote_size(lnk) {
            Some(s) => s,
            None => return false,
        };
        if sz < PART_MIN {
            return false;
        }
        let nw = (sz.div_ceil(PART_CHUNK) as usize).min(self.cfg.jobs);
        if nw < 2 {
            return false;
        }
        if !self.cfg.quiet {
            diagln!("  Downloading {fname} ({})", human(sz));
        }
        *said = true;
        let step = sz.div_ceil(nw as u64);
        let tmp = dst.with_file_name(format!(".{fname}.part"));
        let pt = |i: usize| dst.with_file_name(format!(".{fname}.part{i}"));
        if self.get_parts(lnk, nw, step, sz, &pt).is_err() {
            for i in 0..nw {
                let _ = fs::remove_file(pt(i));
            }
            return false;
        }
        // 按序流式拼接，不进内存
        let cat = || -> std::io::Result<()> {
            let mut out = fs::File::create(&tmp)?;
            for i in 0..nw {
                let p = pt(i);
                let mut f = fs::File::open(&p)?;
                std::io::copy(&mut f, &mut out)?;
                drop(f);
                let _ = fs::remove_file(&p);
            }
            Ok(())
        };
        if cat().is_err() {
            let _ = fs::remove_file(&tmp);
            for i in 0..nw {
                let _ = fs::remove_file(pt(i));
            }
            return false;
        }
        true
    }

    /// 并发抢下标取各段；任一段失败返回 Err
    fn get_parts<F>(
        &self,
        lnk: &FileLink,
        nw: usize,
        step: u64,
        sz: u64,
        pt: &F,
    ) -> std::result::Result<(), String>
    where
        F: Fn(usize) -> PathBuf + Sync,
    {
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<String>> = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..nw {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= nw {
                        break;
                    }
                    let a = i as u64 * step;
                    let b = (a + step - 1).min(sz - 1);
                    if let Err(e) = self.get_part(lnk, a, b, &pt(i)) {
                        let mut g = done.lock().unwrap_or_else(|p| p.into_inner());
                        g.push(e);
                    }
                });
            }
        });
        let bad = done.into_inner().unwrap_or_else(|p| p.into_inner());
        match bad.into_iter().next() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// 取一段写到 p：要求 206 且字节数吻合
    fn get_part(
        &self,
        lnk: &FileLink,
        a: u64,
        b: u64,
        p: &Path,
    ) -> std::result::Result<(), String> {
        let req = self
            .agent_for(&lnk.url)
            .get(&lnk.url)
            .set("Range", &format!("bytes={a}-{b}"));
        let r = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(c, _)) => return Err(format!("status {c}")),
            Err(ureq::Error::Transport(t)) => return Err(t.to_string()),
        };
        if r.status() != 206 {
            return Err(format!("status {}", r.status()));
        }
        let mut f = fs::File::create(p).map_err(|e| e.to_string())?;
        let n = std::io::copy(&mut r.into_reader(), &mut f).map_err(|e| e.to_string())?;
        if n != b - a + 1 {
            return Err(format!("short read {n}"));
        }
        Ok(())
    }

    /// 探远端大小与 Range 支持：206 读 Content-Range，200 需 Accept-Ranges: bytes
    fn remote_size(&self, lnk: &FileLink) -> Option<u64> {
        if let Some(s) = lnk.size {
            if s < PART_MIN {
                return None;
            }
        }
        let r = match self
            .agent_for(&lnk.url)
            .get(&lnk.url)
            .set("Range", "bytes=0-0")
            .call()
        {
            Ok(r) => r,
            Err(_) => return None,
        };
        let status = r.status();
        let ar = r.header("Accept-Ranges").unwrap_or("").to_ascii_lowercase();
        let cl = r
            .header("Content-Length")
            .and_then(|s| s.parse::<u64>().ok());
        let cr = r.header("Content-Range").unwrap_or("").to_string();
        drop(r);
        if status == 206 {
            return cr
                .rsplit('/')
                .next()
                .and_then(|s| s.trim().parse::<u64>().ok());
        }
        if status == 200 && ar.contains("bytes") {
            return cl;
        }
        None
    }

    /// 下载到字节（用于元数据探测），带缓存
    pub fn fetch_bytes(&self, url: &str) -> Result<Vec<u8>> {
        if let Some(p) = local_path(url) {
            return Ok(fs::read(p)?);
        }
        if let Some(p) = self.cache.http_path(url) {
            if let Ok(b) = fs::read(&p) {
                return Ok(b);
            }
        }
        let r = self.request(url, None)?;
        if !(200..300).contains(&r.status) {
            return Err(RipError::Http(format!(
                "ERROR: {url} returned status {}",
                r.status
            )));
        }
        if cacheable(url, &r.ctype, &r.cc) {
            let _ = self.cache.put_http(url, &r.body);
        }
        Ok(r.body)
    }

    pub fn fetch_text(&self, url: &str) -> Result<String> {
        let b = self.fetch_bytes(url)?;
        Ok(String::from_utf8_lossy(&b).to_string())
    }

    #[cfg(test)]
    fn with_root(cfg: IndexConfig, root: PathBuf) -> IndexClient {
        let agent = build_agent(&cfg);
        let direct = build_direct(&cfg);
        let cache = Cache::open_at(root, cfg.no_cache);
        IndexClient {
            cfg,
            agent,
            direct,
            cache,
        }
    }

    /// 拉一个索引页并解析；本地不存在或 404 返回 None
    fn page_files(&self, page: &str) -> Result<Option<Vec<FileLink>>> {
        if let Some(d) = local_dir(page) {
            if d.is_dir() {
                return Ok(Some(dir_files(&d)?));
            }
            return Ok(None);
        }
        let r = self.request(page, Some(SIMPLE_ACCEPT))?;
        if r.status == 404 || r.status == 410 {
            return Ok(None);
        }
        if !(200..300).contains(&r.status) {
            return Err(RipError::Http(format!(
                "ERROR: {page} returned status {}",
                r.status
            )));
        }
        let body = String::from_utf8_lossy(&r.body).to_string();
        let mut ls = if r.ctype.to_ascii_lowercase().contains("json") {
            parse_simple_json(page, &body)?
        } else {
            parse_simple_html(page, &body)
        };
        for l in ls.iter_mut() {
            l.url = self.fix_scheme(&l.url, page);
        }
        Ok(Some(ls))
    }

    /// 单次请求，带重试；4xx/5xx 由调用方判断
    fn request(&self, url: &str, accept: Option<&str>) -> Result<Resp> {
        let n = self.cfg.retries.max(1);
        let mut last: Option<RipError> = None;
        for att in 0..n {
            match self.try_once(url, accept, |_, _, _| {}) {
                Ok(r) => {
                    if r.status >= 500 && att + 1 < n {
                        last = Some(RipError::Http(format!(
                            "ERROR: {url} returned status {}",
                            r.status
                        )));
                        std::thread::sleep(Duration::from_millis(500 * (att as u64 + 1)));
                        continue;
                    }
                    return Ok(r);
                }
                Err(s) => {
                    last = Some(RipError::Http(format!(
                        "ERROR: request for {url} failed: {s}"
                    )));
                    if att + 1 < n {
                        std::thread::sleep(Duration::from_millis(500 * (att as u64 + 1)));
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| RipError::Http(format!("ERROR: request for {url} failed"))))
    }

    /// 读出响应头后回调 head，再读 body
    fn try_once<F>(
        &self,
        url: &str,
        accept: Option<&str>,
        mut head: F,
    ) -> std::result::Result<Resp, String>
    where
        F: FnMut(u16, &str, Option<u64>),
    {
        log::set_ctx(format!("url {url}"));
        let mut req = self.agent_for(url).get(url);
        if let Some(a) = accept {
            req = req.set("Accept", a);
        }
        let r = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) => {
                let ctype = r.header("Content-Type").unwrap_or("").to_string();
                let cl = r
                    .header("Content-Length")
                    .and_then(|s| s.parse::<u64>().ok());
                head(code, &ctype, cl);
                let mut body = Vec::new();
                let _ = r.into_reader().read_to_end(&mut body);
                return Ok(Resp {
                    status: code,
                    ctype,
                    cc: String::new(),
                    body,
                });
            }
            Err(ureq::Error::Transport(t)) => return Err(t.to_string()),
        };
        let status = r.status();
        let ctype = r.header("Content-Type").unwrap_or("").to_string();
        let cc = r.header("Cache-Control").unwrap_or("").to_string();
        let cl = r
            .header("Content-Length")
            .and_then(|s| s.parse::<u64>().ok());
        head(status, &ctype, cl);
        let mut body = Vec::new();
        if let Err(e) = r.into_reader().read_to_end(&mut body) {
            return Err(e.to_string());
        }
        Ok(Resp {
            status,
            ctype,
            cc,
            body,
        })
    }

    /// 下载一个文件（本地 file:// 直接读盘）
    fn dl_once(&self, lnk: &FileLink, fname: &str, said: bool) -> Result<Vec<u8>> {
        if let Some(p) = local_path(&lnk.url) {
            return Ok(fs::read(p)?);
        }
        let n = self.cfg.retries.max(1);
        let quiet = self.cfg.quiet;
        let hint = lnk.size;
        let mut last: Option<RipError> = None;
        for att in 0..n {
            match self.try_once(&lnk.url, None, |st, _, cl| {
                if !quiet && !said && (200..300).contains(&st) {
                    match cl.or(hint) {
                        Some(sz) => diagln!("  Downloading {fname} ({})", human(sz)),
                        None => diagln!("  Downloading {fname}"),
                    }
                }
            }) {
                Ok(r) => {
                    if r.status >= 500 && att + 1 < n {
                        last = Some(RipError::Http(format!(
                            "ERROR: {} returned status {}",
                            lnk.url, r.status
                        )));
                        std::thread::sleep(Duration::from_millis(500 * (att as u64 + 1)));
                        continue;
                    }
                    if !(200..300).contains(&r.status) {
                        return Err(RipError::Http(format!(
                            "ERROR: {} returned status {}",
                            lnk.url, r.status
                        )));
                    }
                    return Ok(r.body);
                }
                Err(s) => {
                    last = Some(RipError::Http(format!(
                        "ERROR: request for {} failed: {s}",
                        lnk.url
                    )));
                    if att + 1 < n {
                        std::thread::sleep(Duration::from_millis(500 * (att as u64 + 1)));
                    }
                }
            }
        }
        Err(last.unwrap_or_else(|| RipError::Http(format!("ERROR: download failed: {}", lnk.url))))
    }

    fn verify(&self, p: &Path, want: Option<&str>) -> bool {
        match want {
            None => true,
            Some(w) => sha256_file(p).map(|g| g == w).unwrap_or(false),
        }
    }

    fn host_trusted(&self, host: &str) -> bool {
        self.cfg.trusted_hosts.iter().any(|t| {
            let t = t.trim().to_ascii_lowercase();
            !t.is_empty() && (host == t || host.ends_with(&format!(".{t}")))
        })
    }

    /// https 页面里的 http 链接升级成 https；trusted_hosts 内的 host 不升级
    fn fix_scheme(&self, u: &str, base: &str) -> String {
        if u.starts_with("http://")
            && base.starts_with("https://")
            && !self.host_trusted(&host_of(u))
        {
            return format!("https://{}", &u[7..]);
        }
        u.to_string()
    }
}

struct Resp {
    status: u16,
    ctype: String,
    cc: String,
    body: Vec<u8>,
}

fn build_agent(cfg: &IndexConfig) -> ureq::Agent {
    build_agent_opt(cfg, true)
}

/// 无代理的同配置 agent（no_proxy 命中的请求走它）
fn build_direct(cfg: &IndexConfig) -> Option<ureq::Agent> {
    if cfg.proxy.is_some() && !cfg.no_proxy.is_empty() {
        Some(build_agent_opt(cfg, false))
    } else {
        None
    }
}

fn build_agent_opt(cfg: &IndexConfig, use_proxy: bool) -> ureq::Agent {
    let mut b = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(cfg.timeout.max(1)))
        .user_agent(&cfg.user_agent);
    if let Some(cc) = tls_conf(cfg) {
        b = b.tls_config(cc);
    }
    if let Some(p) = cfg
        .proxy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|_| use_proxy)
    {
        match ureq::Proxy::new(p) {
            Ok(px) => b = b.proxy(px),
            Err(e) => {
                if !cfg.quiet {
                    diagwarn!("WARNING: bad proxy {p}: {e}");
                }
            }
        }
    }
    b.build()
}

/// 代理优先级：--proxy > RIP_PROXY/PIP_PROXY > HTTPS_PROXY > HTTP_PROXY > ALL_PROXY（大小写都认）
pub fn env_proxy() -> Option<String> {
    env_proxy_from(&|k| std::env::var(k).ok())
}

/// 同上，但取值来源可替换：单测用本地映射，不依赖进程环境（Linux 环境变量区分大小写）
pub fn env_proxy_from(get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    for k in [
        "RIP_PROXY",
        "rip_proxy",
        "PIP_PROXY",
        "pip_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        if let Some(v) = get(k) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

/// no_proxy/NO_PROXY 的逗号分隔条目（Windows 上环境变量名不区分大小写，查一次即可）
pub fn env_no_proxy() -> Vec<String> {
    env_no_proxy_from(&|k| std::env::var(k).ok())
}

/// 同上，但取值来源可替换
pub fn env_no_proxy_from(get: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for k in ["no_proxy", "NO_PROXY"] {
        if let Some(s) = get(k) {
            for e in s.split(',') {
                let e = e.trim().to_string();
                if !e.is_empty() && !v.contains(&e) {
                    v.push(e);
                }
            }
        }
    }
    v
}

/// URL 是否命中 no_proxy：`*` 全豁免；条目可带端口；域名按标签边界做后缀匹配（curl 规则）
pub fn proxy_bypass(no_proxy: &[String], url: &str) -> bool {
    if no_proxy.is_empty() {
        return false;
    }
    let Ok(u) = url::Url::parse(url) else {
        return false;
    };
    let Some(h) = u.host_str() else {
        return false;
    };
    let host = h
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    let port = u.port_or_known_default();
    for raw in no_proxy {
        let e = raw.trim().to_ascii_lowercase();
        if e.is_empty() {
            continue;
        }
        if e == "*" {
            return true;
        }
        let (name, want) = match e.rsplit_once(':') {
            Some((n, ps)) if !ps.is_empty() && ps.chars().all(|c| c.is_ascii_digit()) => {
                (n.to_string(), ps.parse::<u16>().ok())
            }
            _ => (e.clone(), None),
        };
        let name = name.trim_start_matches('.').to_string();
        if name.is_empty() {
            continue;
        }
        if let Some(w) = want {
            if port != Some(w) {
                continue;
            }
        }
        if host == name || host.ends_with(&format!(".{name}")) {
            return true;
        }
    }
    false
}

/// 信任配置优先级：显式 TLS 选项 > 系统信任库 > ureq 内置根
fn tls_conf(cfg: &IndexConfig) -> Option<Arc<rustls::ClientConfig>> {
    let mut o = cfg.tls.clone();
    // --trusted-host / 配置里的 trusted_hosts 一并作为跳过证书校验的主机
    for h in &cfg.trusted_hosts {
        if !o.trusted_hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
            o.trusted_hosts.push(h.clone());
        }
    }
    match tls::client_config(&o) {
        Ok(Some(cc)) => Some(cc),
        Ok(None) => tls::default_config(),
        Err(e) => {
            if !cfg.quiet {
                diagwarn!("WARNING: ignoring TLS options: {}", brief(&e.to_string()));
            }
            tls::default_config()
        }
    }
}

/// PEP 503 规范化：小写 + 连续 -_. 折叠成 -
fn canon(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dash = false;
    for c in s.chars() {
        if c == '-' || c == '_' || c == '.' {
            if !dash {
                out.push('-');
                dash = true;
            }
        } else {
            dash = false;
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// 相对 URL 补全并去掉 fragment
fn abs_url(base: &str, raw: &str) -> String {
    let u = match url::Url::parse(raw) {
        Ok(u) => Some(u),
        Err(_) => url::Url::parse(base).ok().and_then(|b| b.join(raw).ok()),
    };
    match u {
        Some(mut u) => {
            u.set_fragment(None);
            u.to_string()
        }
        None => raw.split('#').next().unwrap_or(raw).to_string(),
    }
}

/// href fragment 里的 hash，如 #sha256=abc
fn frag_hashes(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some((_, f)) = raw.split_once('#') {
        for kv in f.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                let k = k.to_ascii_lowercase();
                if matches!(k.as_str(), "sha256" | "sha1" | "md5" | "sha512" | "blake2b")
                    && !v.is_empty()
                {
                    out.push((k, v.to_string()));
                }
            }
        }
    }
    out
}

/// PEP 503 HTML 索引解析
fn parse_simple_html(base: &str, body: &str) -> Vec<FileLink> {
    let re_a = Regex::new(r#"(?is)<a\s((?:[^>"']|"[^"]*"|'[^']*')*)>(.*?)</a>"#).unwrap();
    let re_href = Regex::new(r#"(?is)\bhref\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#).unwrap();
    let re_rp =
        Regex::new(r#"(?is)\bdata-requires-python\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+))"#)
            .unwrap();
    let re_yk =
        Regex::new(r#"(?is)\bdata-yanked(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>"']+)))?"#).unwrap();
    let re_tag = Regex::new(r#"(?s)<[^>]*>"#).unwrap();
    let mut out = Vec::new();
    for cap in re_a.captures_iter(body) {
        let attrs = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let raw_href = match re_href
            .captures(attrs)
            .and_then(|c| c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)))
        {
            Some(m) => m.as_str().to_string(),
            None => continue,
        };
        let text =
            unescape_html(&re_tag.replace_all(cap.get(2).map(|m| m.as_str()).unwrap_or(""), ""));
        let text = text.trim();
        let filename = if text.is_empty() {
            file_of(&raw_href)
        } else {
            text.to_string()
        };
        if filename.is_empty() {
            continue;
        }
        let requires_python = re_rp
            .captures(attrs)
            .and_then(|c| c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3)))
            .map(|m| unescape_html(m.as_str()));
        let yanked = re_yk.captures(attrs).map(|c| {
            c.get(1)
                .or_else(|| c.get(2))
                .or_else(|| c.get(3))
                .map(|m| unescape_html(m.as_str()))
                .unwrap_or_default()
        });
        out.push(FileLink {
            filename,
            url: abs_url(base, &raw_href),
            hashes: frag_hashes(&raw_href),
            requires_python,
            yanked,
            size: None,
        });
    }
    out
}

/// PEP 691 JSON 索引解析
fn parse_simple_json(base: &str, body: &str) -> Result<Vec<FileLink>> {
    let v: serde_json::Value = serde_json::from_str(body)
        .map_err(|e| RipError::Parse(format!("invalid index json: {e}")))?;
    let files = v
        .get("files")
        .and_then(|f| f.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for f in files {
        let filename = f
            .get("filename")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let raw = f
            .get("url")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if filename.is_empty() || raw.is_empty() {
            continue;
        }
        let mut hashes = Vec::new();
        if let Some(h) = f.get("hashes").and_then(|x| x.as_object()) {
            for (k, val) in h {
                if let Some(s) = val.as_str() {
                    hashes.push((k.clone(), s.to_string()));
                }
            }
        }
        let requires_python = f
            .get("requires-python")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        let yanked = match f.get("yanked") {
            Some(serde_json::Value::Bool(true)) => Some(String::new()),
            Some(serde_json::Value::String(s)) => Some(s.clone()),
            Some(serde_json::Value::Bool(false)) | None => None,
            Some(other) => other
                .as_str()
                .map(|s| s.to_string())
                .or(Some(String::new())),
        };
        let size = f.get("size").and_then(|x| x.as_u64());
        out.push(FileLink {
            filename,
            url: abs_url(base, &raw),
            hashes,
            requires_python,
            yanked,
            size,
        });
    }
    Ok(out)
}

fn unescape_html(s: &str) -> String {
    let mut r = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if b[i] == b'&' {
            if let Some(e) = s[i..].find(';').filter(|e| *e <= 8) {
                let ent = &s[i + 1..i + e];
                let mut rep = match ent {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ => None,
                };
                if rep.is_none() {
                    rep = ent
                        .strip_prefix('#')
                        .and_then(
                            |n| match n.strip_prefix('x').or_else(|| n.strip_prefix('X')) {
                                Some(h) => u32::from_str_radix(h, 16).ok(),
                                None => n.parse::<u32>().ok(),
                            },
                        )
                        .and_then(char::from_u32);
                }
                if let Some(c) = rep {
                    r.push(c);
                    i += e + 1;
                    continue;
                }
            }
        }
        let c = s[i..].chars().next().unwrap();
        r.push(c);
        i += c.len_utf8();
    }
    r
}

fn push_uniq(out: &mut Vec<FileLink>, seen: &mut Vec<String>, ls: Vec<FileLink>) {
    for l in ls {
        if seen.contains(&l.url) {
            continue;
        }
        seen.push(l.url.clone());
        out.push(l);
    }
}

/// 错误信息压成一行短原因
fn brief(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix("ERROR: ").unwrap_or(s);
    s.split('\n').next().unwrap_or(s).trim().to_string()
}

/// 去掉 fragment 后的文件名
fn file_of(u: &str) -> String {
    let p = u.split('#').next().unwrap_or(u);
    let p = p.split('?').next().unwrap_or(p);
    p.rsplit('/').next().unwrap_or(p).to_string()
}

/// 文件名是否属于某个规范化后的项目名
fn file_matches(filename: &str, c: &str) -> bool {
    let stem = strip_ext(&filename.to_ascii_lowercase());
    let parts: Vec<&str> = stem.split('-').collect();
    for i in 1..=parts.len() {
        if canon(&parts[..i].join("-")) == c {
            return true;
        }
    }
    false
}

fn strip_ext(l: &str) -> String {
    for e in [".tar.gz", ".tar.bz2", ".whl", ".zip", ".tgz"] {
        if let Some(s) = l.strip_suffix(e) {
            return s.to_string();
        }
    }
    l.to_string()
}

/// wheel/sdist 文件名里的 name-version
fn nv_of(filename: &str) -> Option<String> {
    let l = filename.to_ascii_lowercase();
    let stem = strip_ext(&l);
    if l.ends_with(".whl") {
        let mut it = stem.splitn(3, '-');
        let n = it.next()?;
        let v = it.next()?;
        return Some(format!("{n}-{v}"));
    }
    let (n, v) = stem.split_once('-')?;
    Some(format!("{n}-{v}"))
}

/// 只支持 * 与 ?，大小写不敏感
fn glob_match(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.to_lowercase().chars().collect();
    let t: Vec<char> = s.to_lowercase().chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    let mut star = usize::MAX;
    let mut mark = 0usize;
    while j < t.len() {
        if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = i;
            mark = j;
            i += 1;
        } else if star != usize::MAX {
            i = star + 1;
            mark += 1;
            j = mark;
        } else {
            return false;
        }
    }
    while i < p.len() && p[i] == '*' {
        i += 1;
    }
    i == p.len()
}

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < 3 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn base_name(s: &str) -> String {
    let p = s.rsplit(['/', '\\']).next().unwrap_or(s);
    if p.is_empty() {
        "download".to_string()
    } else {
        p.to_string()
    }
}

fn join_url(base: &str, tail: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), tail)
}

fn host_of(u: &str) -> String {
    let s = u.split("://").nth(1).unwrap_or(u);
    let s = s.split('/').next().unwrap_or(s);
    let s = s.rsplit('@').next().unwrap_or(s);
    let s = s.split(':').next().unwrap_or(s);
    s.to_ascii_lowercase()
}

/// 本地目录（file:// 或存在的路径）
fn local_dir(u: &str) -> Option<PathBuf> {
    if u.starts_with("file://") {
        let p = url::Url::parse(u).ok()?.to_file_path().ok()?;
        return Some(p);
    }
    if u.contains("://") {
        return None;
    }
    let p = PathBuf::from(u);
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

/// 本地文件（file:// 或存在的路径）
fn local_path(u: &str) -> Option<PathBuf> {
    if u.starts_with("file://") {
        let p = url::Url::parse(u).ok()?.to_file_path().ok()?;
        if p.is_file() {
            return Some(p);
        }
        return None;
    }
    if u.contains("://") {
        return None;
    }
    let p = PathBuf::from(u);
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

/// 列目录里的 wheel/sdist
fn dir_files(d: &Path) -> Result<Vec<FileLink>> {
    let mut out = Vec::new();
    if !d.is_dir() {
        return Ok(out);
    }
    for e in fs::read_dir(d)? {
        let e = e?;
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let l = name.to_ascii_lowercase();
        if !(l.ends_with(".whl") || l.ends_with(".tar.gz") || l.ends_with(".zip")) {
            continue;
        }
        let size = p.metadata().ok().map(|m| m.len());
        let url = fs::canonicalize(&p)
            .ok()
            .and_then(|a| url::Url::from_file_path(a).ok())
            .map(|u| u.to_string())
            .unwrap_or_else(|| p.to_string_lossy().to_string());
        out.push(FileLink {
            filename: name,
            url,
            hashes: Vec::new(),
            requires_python: None,
            yanked: None,
            size,
        });
    }
    out.sort_by(|a, b| a.filename.cmp(&b.filename));
    Ok(out)
}

fn cacheable(url: &str, ctype: &str, cc: &str) -> bool {
    let ct = ctype.to_ascii_lowercase();
    let c = cc.to_ascii_lowercase();
    if ct.contains("json") || c.contains("no-cache") || c.contains("no-store") {
        return false;
    }
    // 索引页必须实时
    if url.contains(".json") || url.split('?').next().unwrap_or(url).ends_with('/') {
        return false;
    }
    !url.starts_with("file://")
}

fn link_sha256(l: &FileLink) -> Option<String> {
    l.hashes
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("sha256"))
        .map(|(_, v)| v.to_ascii_lowercase())
}

fn sha256_hex(b: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b);
    hex::encode(h.finalize())
}

fn sha256_file(p: &Path) -> Option<String> {
    let mut f = fs::File::open(p).ok()?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(hex::encode(h.finalize()))
}

#[derive(Debug, Clone)]
pub struct Cache {
    root: PathBuf,
    off: bool,
}

/// 缓存根目录的环境变量来源：RIP_ 优先于 PIP_
fn env_cache_dir() -> Option<PathBuf> {
    for k in ["RIP_CACHE_DIR", "PIP_CACHE_DIR"] {
        if let Some(v) = std::env::var_os(k) {
            let p = PathBuf::from(v);
            if !p.as_os_str().is_empty() {
                return Some(p);
            }
        }
    }
    None
}

impl Cache {
    pub fn open(no_cache: bool) -> Cache {
        Cache::open_root(no_cache, None)
    }

    /// 缓存根目录：命令行 --cache-dir > RIP_CACHE_DIR > PIP_CACHE_DIR > 默认
    pub fn open_root(no_cache: bool, dir: Option<&Path>) -> Cache {
        let root = dir
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .or_else(env_cache_dir)
            .unwrap_or_else(|| {
                dirs::cache_dir()
                    .unwrap_or_else(std::env::temp_dir)
                    .join("rip")
            });
        Cache::open_at(root, no_cache)
    }

    fn open_at(root: PathBuf, no_cache: bool) -> Cache {
        Cache {
            off: no_cache || root.as_os_str().is_empty(),
            root,
        }
    }

    pub fn disabled(&self) -> bool {
        self.off
    }

    pub fn dir(&self) -> PathBuf {
        self.root.clone()
    }

    pub fn wheel_dir(&self) -> PathBuf {
        self.root.join("wheels")
    }

    pub fn http_dir(&self) -> PathBuf {
        self.root.join("http-v1")
    }

    pub fn info(&self) -> Result<CacheInfo> {
        let (wc, ws) = stat(&self.wheel_dir());
        let (hc, hs) = stat(&self.http_dir());
        Ok(CacheInfo {
            location: self.root.to_string_lossy().to_string(),
            wheels_count: wc,
            wheels_size: ws,
            http_count: hc,
            http_size: hs,
        })
    }

    pub fn list(&self) -> Result<Vec<CacheEntry>> {
        let mut out = Vec::new();
        for (p, sz) in walk(&self.wheel_dir()) {
            out.push(CacheEntry {
                kind: "wheel".to_string(),
                name: p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                size: sz,
                path: p,
            });
        }
        for (p, sz) in walk(&self.http_dir()) {
            out.push(CacheEntry {
                kind: "http".to_string(),
                name: p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                size: sz,
                path: p,
            });
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// 清空缓存，返回 (删除条目数, 释放字节)
    pub fn purge(&self) -> Result<(usize, u64)> {
        let mut n = 0usize;
        let mut b = 0u64;
        for d in [self.wheel_dir(), self.http_dir()] {
            for (p, sz) in walk(&d) {
                if fs::remove_file(&p).is_ok() {
                    n += 1;
                    b += sz;
                }
            }
            let _ = fs::remove_dir_all(&d);
        }
        Ok((n, b))
    }

    /// wheel 名 glob 匹配（支持 * ?）
    pub fn remove(&self, pattern: &str) -> Result<(usize, u64)> {
        let mut n = 0usize;
        let mut b = 0u64;
        for (p, sz) in walk(&self.wheel_dir()) {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let hit = glob_match(pattern, &name)
                || nv_of(&name)
                    .map(|nv| glob_match(pattern, &nv))
                    .unwrap_or(false);
            if !hit {
                continue;
            }
            if fs::remove_file(&p).is_ok() {
                n += 1;
                b += sz;
            }
        }
        Ok((n, b))
    }

    /// 按文件名存入 wheel_dir
    pub fn store_wheel(&self, path: &Path) -> Result<()> {
        if self.off {
            return Ok(());
        }
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            return Ok(());
        }
        let d = self.wheel_dir();
        fs::create_dir_all(&d)?;
        let dst = d.join(&name);
        if dst != path {
            fs::copy(path, &dst)?;
        }
        Ok(())
    }

    pub fn wheel_path(&self, filename: &str) -> Option<PathBuf> {
        if self.off {
            return None;
        }
        let n = base_name(filename);
        if n.is_empty() || n != filename || n.starts_with('.') {
            return None;
        }
        Some(self.wheel_dir().join(n))
    }

    pub fn has_wheel(&self, filename: &str) -> bool {
        self.wheel_path(filename)
            .map(|p| p.is_file())
            .unwrap_or(false)
    }

    fn http_path(&self, url: &str) -> Option<PathBuf> {
        if self.off {
            return None;
        }
        let h = sha256_hex(url.as_bytes());
        Some(self.http_dir().join(&h[..2]).join(&h))
    }

    fn put_http(&self, url: &str, body: &[u8]) -> Result<()> {
        let p = match self.http_path(url) {
            Some(p) => p,
            None => return Ok(()),
        };
        if let Some(d) = p.parent() {
            fs::create_dir_all(d)?;
        }
        let tmp = p.with_extension("tmp");
        fs::write(&tmp, body)?;
        let _ = fs::rename(&tmp, &p);
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct CacheInfo {
    pub location: String,
    pub wheels_count: usize,
    pub wheels_size: u64,
    pub http_count: usize,
    pub http_size: u64,
}

#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub kind: String,
    pub name: String,
    pub size: u64,
    pub path: PathBuf,
}

fn walk(d: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let rd = match fs::read_dir(d) {
        Ok(r) => r,
        Err(_) => return out,
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if let Ok(m) = p.metadata() {
            if m.is_file() {
                out.push((p, m.len()));
            }
        }
    }
    out
}

fn stat(d: &Path) -> (usize, u64) {
    let v = walk(d);
    (v.len(), v.iter().map(|(_, s)| *s).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canon_name() {
        assert_eq!(canon("Foo.Bar_baz"), "foo-bar-baz");
        assert_eq!(canon("Six"), "six");
        assert_eq!(canon("zope.interface"), "zope-interface");
        assert_eq!(canon("a__b..c"), "a-b-c");
    }

    #[test]
    fn wheel_parts_of_six() {
        let l = FileLink {
            filename: "six-1.16.0-py2.py3-none-any.whl".to_string(),
            ..Default::default()
        };
        assert!(l.is_wheel());
        assert!(!l.is_sdist());
        assert_eq!(l.wheel_tag_str().unwrap(), "py2.py3-none-any");
        assert_eq!(
            l.wheel_parts().unwrap(),
            (
                "six".to_string(),
                "1.16.0".to_string(),
                "py2.py3-none-any".to_string()
            )
        );
        let s = FileLink {
            filename: "six-1.16.0.tar.gz".to_string(),
            ..Default::default()
        };
        assert!(s.is_sdist());
        assert!(!s.is_wheel());
        assert!(s.wheel_parts().is_none());
    }

    #[test]
    fn html_index_parse() {
        let body = r#"<!DOCTYPE html><html><body>
<a href="../../packages/six-1.16.0-py2.py3-none-any.whl#sha256=abc123">six-1.16.0-py2.py3-none-any.whl</a><br/>
<a href="six-1.16.0.tar.gz#sha256=def456" data-requires-python="&gt;=2.7, !=3.0.*">six-1.16.0.tar.gz</a><br/>
<a href="six-1.17.0-py2.py3-none-any.whl#sha256=999" data-yanked="broken build">six-1.17.0-py2.py3-none-any.whl</a>
<a href="six-1.18.0-py2.py3-none-any.whl" data-yanked>six-1.18.0-py2.py3-none-any.whl</a>
</body></html>"#;
        let ls = parse_simple_html("https://pypi.org/simple/six/", body);
        assert_eq!(ls.len(), 4);
        assert_eq!(ls[0].filename, "six-1.16.0-py2.py3-none-any.whl");
        assert_eq!(
            ls[0].url,
            "https://pypi.org/packages/six-1.16.0-py2.py3-none-any.whl"
        );
        assert_eq!(
            ls[0].hashes,
            vec![("sha256".to_string(), "abc123".to_string())]
        );
        assert_eq!(ls[0].yanked, None);
        assert_eq!(ls[1].url, "https://pypi.org/simple/six/six-1.16.0.tar.gz");
        assert_eq!(ls[1].requires_python.as_deref(), Some(">=2.7, !=3.0.*"));
        assert_eq!(ls[1].hashes[0].1, "def456");
        assert_eq!(ls[2].yanked.as_deref(), Some("broken build"));
        assert_eq!(ls[3].yanked.as_deref(), Some(""));
        assert!(ls[3].hashes.is_empty());
    }

    #[test]
    fn json_index_parse() {
        let body = r#"{
          "meta": {"api-version": "1.0"},
          "name": "six",
          "files": [
            {"filename": "six-1.16.0-py2.py3-none-any.whl",
             "url": "../../packages/six-1.16.0-py2.py3-none-any.whl",
             "hashes": {"sha256": "aa11", "md5": "bb22"},
             "requires-python": ">=2.7",
             "size": 11050,
             "yanked": false},
            {"filename": "six-1.17.0-py2.py3-none-any.whl",
             "url": "https://files.example/six-1.17.0-py2.py3-none-any.whl#sha256=cc",
             "hashes": {"sha256": "cc"},
             "yanked": "bad",
             "size": 12000}
          ]
        }"#;
        let ls = parse_simple_json("https://pypi.org/simple/six/", body).unwrap();
        assert_eq!(ls.len(), 2);
        assert_eq!(
            ls[0].url,
            "https://pypi.org/packages/six-1.16.0-py2.py3-none-any.whl"
        );
        assert_eq!(ls[0].size, Some(11050));
        assert_eq!(ls[0].requires_python.as_deref(), Some(">=2.7"));
        assert_eq!(ls[0].yanked, None);
        assert!(ls[0]
            .hashes
            .contains(&("sha256".to_string(), "aa11".to_string())));
        assert_eq!(ls[1].yanked.as_deref(), Some("bad"));
        assert_eq!(
            ls[1].url,
            "https://files.example/six-1.17.0-py2.py3-none-any.whl"
        );
        assert!(parse_simple_json("https://x/", "not json").is_err());
        assert!(parse_simple_json("https://x/", "{}").unwrap().is_empty());
    }

    #[test]
    fn glob_and_nv() {
        assert!(glob_match("six-*", "six-1.16.0-py3-none-any.whl"));
        assert!(glob_match("*.whl", "a.whl"));
        assert!(glob_match("a?c", "AbC"));
        assert!(!glob_match("a?c", "abbc"));
        assert!(glob_match("SIX-1.16.0", "six-1.16.0"));
        assert!(!glob_match("six", "sixpack"));
        assert!(glob_match("*", "whatever"));
        assert_eq!(
            nv_of("six-1.16.0-py2.py3-none-any.whl").unwrap(),
            "six-1.16.0"
        );
        assert_eq!(nv_of("six-1.16.0.tar.gz").unwrap(), "six-1.16.0");
        assert!(glob_match(
            "six-1.16.*",
            &nv_of("six-1.16.0-py2.py3-none-any.whl").unwrap()
        ));
    }

    #[test]
    fn file_name_match() {
        let c = canon("six");
        assert!(file_matches("six-1.16.0-py2.py3-none-any.whl", &c));
        assert!(file_matches("six-1.16.0.tar.gz", &c));
        assert!(!file_matches("sixteeen-1.0-py3-none-any.whl", &c));
        let d = canon("python-dateutil");
        assert!(file_matches(
            "python_dateutil-2.8.2-py2.py3-none-any.whl",
            &d
        ));
        let z = canon("zope.interface");
        assert!(file_matches("zope.interface-5.4.0.tar.gz", &z));
    }

    #[test]
    fn human_size() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(999), "999 B");
        assert_eq!(human(1500), "1.5 KB");
        assert_eq!(human(2 * 1024 * 1024), "2.0 MB");
    }

    #[test]
    fn cache_roundtrip() {
        let t = tempfile::tempdir().unwrap();
        let c = Cache::open_at(t.path().to_path_buf(), false);
        assert!(!c.disabled());
        assert_eq!(c.dir(), t.path());
        assert_eq!(c.wheel_dir(), t.path().join("wheels"));
        assert_eq!(c.http_dir(), t.path().join("http-v1"));
        let src = t.path().join("six-1.16.0-py2.py3-none-any.whl");
        fs::write(&src, b"abc").unwrap();
        c.store_wheel(&src).unwrap();
        assert!(c.has_wheel("six-1.16.0-py2.py3-none-any.whl"));
        assert!(!c.has_wheel("nope.whl"));
        assert!(c.wheel_path("../evil.whl").is_none());
        let inf = c.info().unwrap();
        assert_eq!(inf.wheels_count, 1);
        assert_eq!(inf.wheels_size, 3);
        assert_eq!(inf.http_count, 0);
        assert_eq!(inf.location, t.path().to_string_lossy().to_string());
        c.put_http("https://example.invalid/x.whl", b"zz").unwrap();
        let ls = c.list().unwrap();
        assert_eq!(ls.len(), 2);
        assert_eq!(ls.iter().filter(|e| e.kind == "wheel").count(), 1);
        let inf = c.info().unwrap();
        assert_eq!((inf.http_count, inf.http_size), (1, 2));
        let (n, b) = c.purge().unwrap();
        assert_eq!((n, b), (2, 5));
        assert!(c.list().unwrap().is_empty());
        let off = Cache::open_at(t.path().to_path_buf(), true);
        assert!(off.disabled());
        assert!(off.wheel_path("x.whl").is_none());
        off.store_wheel(&src).unwrap();
        assert!(!off.has_wheel("x.whl"));
    }

    #[test]
    fn cache_remove_pattern() {
        let t = tempfile::tempdir().unwrap();
        let c = Cache::open_at(t.path().to_path_buf(), false);
        for n in [
            "six-1.16.0-py2.py3-none-any.whl",
            "six-1.17.0-py2.py3-none-any.whl",
            "requests-2.31.0-py3-none-any.whl",
        ] {
            let p = t.path().join(n);
            fs::write(&p, b"x").unwrap();
            c.store_wheel(&p).unwrap();
            fs::remove_file(&p).unwrap();
        }
        assert_eq!(c.list().unwrap().len(), 3);
        assert_eq!(c.remove("six-1.16.0").unwrap(), (1, 1));
        assert!(!c.has_wheel("six-1.16.0-py2.py3-none-any.whl"));
        assert!(c.has_wheel("six-1.17.0-py2.py3-none-any.whl"));
        assert_eq!(c.remove("REQUESTS*").unwrap().0, 1);
        let rest = c.list().unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].name, "six-1.17.0-py2.py3-none-any.whl");
        assert_eq!(c.remove("*").unwrap().0, 1);
        assert!(c.list().unwrap().is_empty());
    }

    #[test]
    fn local_index_and_find_links() {
        let t = tempfile::tempdir().unwrap();
        let idx = t.path().join("simple");
        let six = idx.join("six");
        fs::create_dir_all(&six).unwrap();
        fs::write(six.join("six-1.16.0-py2.py3-none-any.whl"), b"wheeldata").unwrap();
        fs::write(six.join("six-1.16.0.tar.gz"), b"sdistdata").unwrap();
        fs::write(six.join("readme.txt"), b"x").unwrap();
        let base = url::Url::from_file_path(&idx).unwrap().to_string();
        let cfg = IndexConfig {
            index_url: base,
            no_cache: true,
            quiet: true,
            ..Default::default()
        };
        let c = IndexClient::new(cfg);
        let ls = c.project_files("Six").unwrap();
        assert_eq!(ls.len(), 2);
        assert!(ls
            .iter()
            .any(|l| l.filename == "six-1.16.0-py2.py3-none-any.whl"));
        assert!(ls.iter().all(|l| l.url.starts_with("file://")));

        let cfg2 = IndexConfig {
            find_links: vec![six.to_string_lossy().to_string()],
            quiet: true,
            ..Default::default()
        };
        let c2 = IndexClient::new(cfg2);
        let fl = c2.find_links_files("six").unwrap();
        assert_eq!(fl.len(), 2);
        assert!(c2.find_links_files("requests").unwrap().is_empty());
    }

    #[test]
    fn local_download_hash_check() {
        let t = tempfile::tempdir().unwrap();
        let idx = t.path().join("simple");
        let six = idx.join("six");
        fs::create_dir_all(&six).unwrap();
        let whl = six.join("six-1.16.0-py2.py3-none-any.whl");
        fs::write(&whl, b"wheeldata").unwrap();
        let cfg = IndexConfig {
            index_url: url::Url::from_file_path(&idx).unwrap().to_string(),
            no_cache: true,
            quiet: true,
            ..Default::default()
        };
        let c = IndexClient::new(cfg);
        let ls = c.project_files("six").unwrap();
        let out = t.path().join("out");
        let p = c.download(&ls[0], &out).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"wheeldata");
        let mut bad = ls[0].clone();
        bad.hashes = vec![("sha256".to_string(), "00".repeat(32))];
        let e = c.download(&bad, &out).unwrap_err();
        assert!(e.to_string().contains("hash mismatch"), "{e}");
    }

    #[test]
    fn download_uses_cache() {
        let t = tempfile::tempdir().unwrap();
        let idx = t.path().join("simple");
        let six = idx.join("six");
        fs::create_dir_all(&six).unwrap();
        let whl = six.join("six-1.16.0-py2.py3-none-any.whl");
        fs::write(&whl, b"wheeldata").unwrap();
        let cfg = IndexConfig {
            index_url: url::Url::from_file_path(&idx).unwrap().to_string(),
            quiet: true,
            ..Default::default()
        };
        let c = IndexClient::with_root(cfg, t.path().join("cache"));
        let ls = c.project_files("six").unwrap();
        let p = c.download(&ls[0], &t.path().join("out1")).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"wheeldata");
        assert!(c.cache.has_wheel("six-1.16.0-py2.py3-none-any.whl"));
        // 源文件删掉后仍能从缓存拿到
        fs::remove_file(&whl).unwrap();
        let p2 = c.download(&ls[0], &t.path().join("out2")).unwrap();
        assert_eq!(fs::read(&p2).unwrap(), b"wheeldata");
    }

    #[test]
    fn jobs_default_is_eight() {
        assert_eq!(IndexConfig::default().jobs, 8);
    }

    #[test]
    fn project_files_without_index() {
        // --no-index 清空 index_url：没有源时不报错，也不打 WARNING
        let cfg = IndexConfig {
            index_url: String::new(),
            no_cache: true,
            quiet: true,
            ..Default::default()
        };
        let c = IndexClient::new(cfg);
        assert!(c.project_files("six").unwrap().is_empty());
    }

    #[test]
    fn project_files_tolerates_broken_index() {
        let t = tempfile::tempdir().unwrap();
        let six = t.path().join("good").join("six");
        fs::create_dir_all(&six).unwrap();
        fs::write(six.join("six-1.16.0-py2.py3-none-any.whl"), b"wheeldata").unwrap();
        let gurl = url::Url::from_file_path(t.path().join("good"))
            .unwrap()
            .to_string();
        // 坏源：本地回环未监听端口，连接立刻失败
        let burl = "http://127.0.0.1:1/simple".to_string();
        let c = IndexClient::new(IndexConfig {
            index_url: burl.clone(),
            extra_index_urls: vec![gurl],
            timeout: 2,
            retries: 1,
            no_cache: true,
            quiet: true,
            ..Default::default()
        });
        let ls = c.project_files("six").unwrap();
        assert_eq!(ls.len(), 1);
        // 故障转移后仍能从存活源下载同一个 wheel
        let p = c.download(&ls[0], &t.path().join("out")).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"wheeldata");
        // 全部源都坏才返回 Err
        let c2 = IndexClient::new(IndexConfig {
            index_url: burl.clone(),
            extra_index_urls: vec![burl],
            timeout: 2,
            retries: 1,
            no_cache: true,
            quiet: true,
            ..Default::default()
        });
        let e = c2.project_files("six").unwrap_err();
        assert!(e.to_string().contains("all indexes failed"), "{e}");
        assert!(e.to_string().contains("127.0.0.1:1"), "{e}");
    }

    #[test]
    fn download_many_parallel_and_serial() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        fs::create_dir_all(&src).unwrap();
        let mut ls: Vec<FileLink> = Vec::new();
        for i in 0..3 {
            let n = format!("pkg{i}-1.0-py3-none-any.whl");
            let p = src.join(&n);
            fs::write(&p, format!("data{i}")).unwrap();
            ls.push(FileLink {
                filename: n,
                url: url::Url::from_file_path(&p).unwrap().to_string(),
                ..Default::default()
            });
        }
        let dst = t.path().join("out");
        let c = IndexClient::new(IndexConfig {
            no_cache: true,
            quiet: true,
            jobs: 8,
            ..Default::default()
        });
        let r = c.download_many(&ls, &dst);
        assert_eq!(r.len(), 3);
        for (i, x) in r.iter().enumerate() {
            let p = x.as_ref().unwrap();
            assert_eq!(fs::read(p).unwrap(), format!("data{i}").into_bytes());
        }
        let c1 = IndexClient::new(IndexConfig {
            no_cache: true,
            quiet: true,
            jobs: 1,
            ..Default::default()
        });
        let r1 = c1.download_many(&ls, &dst);
        assert_eq!(r1.len(), 3);
        assert!(r1.iter().all(|x| x.is_ok()));
    }

    #[test]
    #[ignore]
    fn net_project_files_six() {
        let c = IndexClient::new(IndexConfig::default());
        let ls = c.project_files("six").unwrap();
        println!("six files: {}", ls.len());
        for l in ls.iter().take(5) {
            println!(
                "  {} | {} | sha256={:?} | py={:?} | size={:?}",
                l.filename,
                l.url,
                link_sha256(l).is_some(),
                l.requires_python,
                l.size
            );
        }
        assert!(!ls.is_empty());
        assert!(ls
            .iter()
            .any(|l| l.filename == "six-1.16.0-py2.py3-none-any.whl"));
    }

    #[test]
    #[ignore]
    fn net_download_six() {
        let t = tempfile::tempdir().unwrap();
        let c = IndexClient::with_root(IndexConfig::default(), t.path().join("cache"));
        let ls = c.project_files("six").unwrap();
        let l = ls
            .iter()
            .find(|l| l.filename == "six-1.16.0-py2.py3-none-any.whl")
            .unwrap();
        assert!(link_sha256(l).is_some());
        let p = c.download(l, &t.path().join("out")).unwrap();
        let n = fs::metadata(&p).unwrap().len();
        println!("downloaded {} bytes -> {} ({})", n, p.display(), human(n));
        assert_eq!(sha256_file(&p).unwrap(), link_sha256(l).unwrap());
        assert!(c.cache.has_wheel(&l.filename));
    }

    fn np(s: &str) -> Vec<String> {
        s.split(',').map(|x| x.trim().to_string()).collect()
    }

    /// no_proxy 命中规则：全豁免、后缀、端口、前导点
    #[test]
    fn no_proxy_rules() {
        assert!(proxy_bypass(
            &np("example.com"),
            "https://example.com/simple/"
        ));
        assert!(proxy_bypass(
            &np("example.com"),
            "https://pypi.example.com/simple/"
        ));
        assert!(proxy_bypass(
            &np(".example.com"),
            "https://a.b.example.com/x"
        ));
        assert!(proxy_bypass(&np("*"), "https://anything.invalid/x"));
        // 不能把 notexample.com / example.com.evil.org 当成命中
        assert!(!proxy_bypass(
            &np("example.com"),
            "https://notexample.com/x"
        ));
        assert!(!proxy_bypass(
            &np("example.com"),
            "https://example.com.evil.org/x"
        ));
        assert!(!proxy_bypass(&np("example.com"), "https://other.org/x"));
        // 条目带端口时要比端口；URL 没写端口按 scheme 默认端口算
        assert!(proxy_bypass(
            &np("127.0.0.1"),
            "http://127.0.0.1:8080/simple/"
        ));
        assert!(proxy_bypass(
            &np("127.0.0.1:8080"),
            "http://127.0.0.1:8080/simple/"
        ));
        assert!(!proxy_bypass(
            &np("127.0.0.1:9999"),
            "http://127.0.0.1:8080/simple/"
        ));
        assert!(proxy_bypass(
            &np("pypi.org:443"),
            "https://pypi.org/simple/"
        ));
        assert!(!proxy_bypass(&[], "https://example.com/x"));
        assert!(!proxy_bypass(&np("example.com"), "not a url"));
    }

    /// 代理环境变量优先级与大小写：用本地映射，不读写进程环境
    /// （进程环境是全局的，并行测试会互相干扰；Linux 的变量名还区分大小写）
    #[test]
    fn proxy_env_priority() {
        let f = |pairs: &[(&str, &str)]| {
            let m: std::collections::HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            env_proxy_from(&|k: &str| m.get(k).cloned())
        };
        let np = |pairs: &[(&str, &str)]| {
            let m: std::collections::HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            env_no_proxy_from(&|k: &str| m.get(k).cloned())
        };
        assert_eq!(f(&[]), None);
        assert_eq!(f(&[("ALL_PROXY", "  ")]), None);
        assert_eq!(
            f(&[("ALL_PROXY", "http://all:1")]).as_deref(),
            Some("http://all:1")
        );
        // 高优先级覆盖低优先级
        assert_eq!(
            f(&[("ALL_PROXY", "a"), ("HTTP_PROXY", "http://http:2")]).as_deref(),
            Some("http://http:2")
        );
        assert_eq!(
            f(&[("HTTP_PROXY", "a"), ("HTTPS_PROXY", "http://https:3")]).as_deref(),
            Some("http://https:3")
        );
        assert_eq!(
            f(&[("HTTPS_PROXY", "a"), ("PIP_PROXY", "http://pip:4")]).as_deref(),
            Some("http://pip:4")
        );
        assert_eq!(
            f(&[("PIP_PROXY", "a"), ("RIP_PROXY", "http://rip:5")]).as_deref(),
            Some("http://rip:5")
        );
        // 小写形式同样认
        assert_eq!(
            f(&[("rip_proxy", "http://lower:6")]).as_deref(),
            Some("http://lower:6")
        );
        assert_eq!(
            np(&[("no_proxy", "a.com, b.com")]),
            vec!["a.com".to_string(), "b.com".to_string()]
        );
        assert_eq!(
            np(&[("no_proxy", "a.com"), ("NO_PROXY", "a.com,b.com")]),
            vec!["a.com".to_string(), "b.com".to_string()]
        );
    }
}
