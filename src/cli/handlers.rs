// CLI 子命令实现
use crate::cli::{
    CacheArgs, CacheCmd, CacheFormat, Cli, Cmd, CommonArgs, CompletionArgs, ConfigArgs, DebugArgs,
    DownloadArgs, FreezeArgs, HashArgs, HelpArgs, IdxArgs, IndexArgs, IndexCmd, InspectArgs,
    InstallArgs, ListArgs, ListFormat, LockArgs, MirrorArgs, MirrorCmd, SearchArgs, ShowArgs,
    TargetArgs, UninstallArgs, WheelArgs, CMDS,
};
use crate::core::config::{self, Config};
use crate::core::error::{fail, Result, RipError};
use crate::core::index::{Cache, FileLink, IndexClient, IndexConfig};
use crate::core::install::{
    check_requirements, ext_managed, ext_managed_err, format_table, freeze_lines, installed_paths,
    is_root, root_action, scheme_for, show_dist, src_dir, FreezeOptions, InstallOptions, Installer,
};
use crate::core::keyring;
use crate::core::lock;
use crate::core::log;
use crate::core::metadata::{self, InstalledDist};
use crate::core::mirrors::{self, Mirror, MirrorSpeed, MirrorStore};
use crate::core::pep425::TagSet;
use crate::core::pep440::Version;
use crate::core::pep508::{self, MarkerEnv, Requirement};
use crate::core::pyenv::{self, InterpInfo};
use crate::core::resolver::{self, ResolveOptions, ResolvedDist, Resolver};
use crate::core::sdist::{self, cs_pairs, BuildOpts};
use crate::core::tls::TlsOptions;
use crate::core::vcs::{self, GitRef};
use crate::{diagln, diagwarn};
use clap::CommandFactory;
use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};

const VER: &str = env!("CARGO_PKG_VERSION");

// ---------------- 公共准备 ----------------

/// 生效的全局设置（命令行 > 环境变量 > 配置文件 > 默认值）
struct Opts {
    cfg: Config,
    index_url: String,
    extras: Vec<String>,
    find_links: Vec<String>,
    trusted: Vec<String>,
    only_binary: Vec<String>,
    no_binary: Vec<String>,
    timeout: u64,
    retries: u32,
    proxy: Option<String>,
    no_cache: bool,
    quiet: bool,
    verbose: u8,
    jobs: usize,
    /// --cert / --client-cert：交给 TLS 后端的 PEM 路径
    cert: Option<PathBuf>,
    client_cert: Option<PathBuf>,
    /// --mirror / RIP_MIRROR：强制使用的命名源
    mirror: Option<String>,
    /// 本次实际当主源的命名源（None = 显式 URL 或无主源，不回写）
    mirror_main: Option<String>,
    /// --cache-dir：覆盖缓存根目录
    cache_dir: Option<PathBuf>,
}

/// 运行环境：解释器 + tag 表 + 索引客户端 + 缓存
struct Env {
    o: Opts,
    info: InterpInfo,
    tags: TagSet,
    menv: MarkerEnv,
    client: IndexClient,
    cache: Cache,
    /// 可编辑/VCS 的克隆根（--src 或 <prefix>/src）
    src: PathBuf,
}

/// C 组目标限制：--platform/--python-version/--implementation/--abi
#[derive(Debug, Clone, Default)]
struct TargetSpec {
    plat: Option<String>,
    py: Option<String>,
    imp: Option<String>,
    abi: Option<String>,
}

impl TargetSpec {
    fn of_install(a: &TargetArgs) -> TargetSpec {
        TargetSpec {
            plat: a.platform.clone(),
            py: a.python_version.clone(),
            imp: a.implementation.clone(),
            abi: a.abi.clone(),
        }
    }

    fn any(&self) -> bool {
        self.plat.is_some() || self.py.is_some() || self.imp.is_some() || self.abi.is_some()
    }

    /// 给定目标限制时按目标构造 tag 表，否则用本机
    fn tags(&self, info: &InterpInfo) -> TagSet {
        if !self.any() {
            return TagSet::for_interp(info);
        }
        let mut f = info.clone();
        if let Some(py) = &self.py {
            let v: Vec<u32> = py
                .split('.')
                .filter_map(|x| x.trim().parse().ok())
                .collect();
            let (maj, min, mic) = (
                v.first().copied().unwrap_or(3) as u8,
                v.get(1).copied().unwrap_or(0) as u8,
                v.get(2).copied().unwrap_or(0) as u8,
            );
            f.major = maj;
            f.minor = min;
            f.micro = mic;
            f.version = format!("{maj}.{min}.{mic}");
            f.py_version_nodot = format!("{maj}{min}");
            if f.version != info.version {
                // 目标版本与本机不同：abi 附加标志不能沿用
                f.abiflags = String::new();
                f.debug = false;
                f.gil_disabled = false;
            }
        }
        if let Some(im) = &self.imp {
            let low = im.to_ascii_lowercase();
            f.implementation = match low.as_str() {
                "cp" | "cpython" => "cpython".to_string(),
                "pp" | "pypy" => "pypy".to_string(),
                _ => low,
            };
        }
        if let Some(ab) = &self.abi {
            let mm = format!("{}{}", f.major, f.minor);
            if let Some(rest) = ab.strip_prefix(&format!("cp{mm}")) {
                f.abiflags = rest.to_string();
            }
        }
        if let Some(p) = &self.plat {
            set_plat(&mut f, p);
        }
        TagSet::for_interp(&f)
    }
}

/// 目标平台名 -> 合成 InterpInfo 的平台字段（复用 pep425 的 tag 生成）
fn set_plat(f: &mut InterpInfo, p: &str) {
    let s = p.trim().to_ascii_lowercase().replace('-', "_");
    f.glibc = None;
    if s.is_empty() || s == "any" {
        f.os_name.clear();
        f.sys_platform.clear();
        f.machine.clear();
        f.platform.clear();
        return;
    }
    if s.starts_with("win") {
        f.os_name = "nt".to_string();
        f.sys_platform = "win32".to_string();
        let (mach, plat) = match s.as_str() {
            "win_arm64" => ("ARM64", "win-arm64"),
            "win32" => ("x86", "win32"),
            _ => ("AMD64", "win-amd64"),
        };
        f.machine = mach.to_string();
        f.platform = plat.to_string();
        return;
    }
    if s.starts_with("macosx") {
        let seg: Vec<&str> = s.split('_').collect();
        let (ver, arch) = match seg.len() {
            4 => (format!("{}.{}", seg[1], seg[2]), seg[3].to_string()),
            3 => (seg[1].to_string(), seg[2].to_string()),
            _ => ("11.0".to_string(), "arm64".to_string()),
        };
        f.os_name = "posix".to_string();
        f.sys_platform = "darwin".to_string();
        f.machine = arch.clone();
        f.platform = format!("macosx-{ver}-{arch}");
        return;
    }
    // linux 系：manylinux/linux_<arch>；musllinux 等未知形态退化成 linux_<arch>
    f.os_name = "posix".to_string();
    f.sys_platform = "linux".to_string();
    let arch = plat_arch(&s);
    f.machine = arch.clone();
    f.platform = format!("linux-{}", arch.replace('_', "-"));
    f.glibc = glibc_of(&s);
}

/// linux 平台名 -> 架构名；x86_64 这类架构名自己带下划线，不能按最后一段切
fn plat_arch(s: &str) -> String {
    for p in ["manylinux", "musllinux", "linux"] {
        if let Some(rest) = s.strip_prefix(p) {
            let a = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
            if !a.is_empty() {
                return a.to_string();
            }
        }
    }
    s.rsplit('_').next().unwrap_or("x86_64").to_string()
}

/// manylinux 标签 -> glibc 版本
fn glibc_of(s: &str) -> Option<(u32, u32)> {
    let b = s.strip_prefix("manylinux")?;
    for (tag, v) in [("1_", (2u32, 5u32)), ("2010_", (2, 12)), ("2014_", (2, 17))] {
        if b.starts_with(tag) {
            return Some(v);
        }
    }
    let mut it = b.trim_start_matches('_').split('_');
    let maj: u32 = it.next()?.parse().ok()?;
    let min: u32 = it.next()?.parse().ok()?;
    Some((maj, min))
}

/// pip 的 check_dist_restriction：目标平台限制必须配 --no-deps 或 --only-binary=:all:
fn check_dist(
    t: &TargetSpec,
    no_deps: bool,
    only_binary: &[String],
    no_binary: &[String],
    target: Option<&Path>,
    dry: bool,
) -> Result<()> {
    if !t.any() {
        return Ok(());
    }
    let bin_all = only_binary.iter().any(|x| x == ":all:");
    let nb: Vec<&String> = no_binary.iter().filter(|x| *x != ":none:").collect();
    if !no_deps && !(bin_all && nb.is_empty()) {
        return Err(RipError::Msg(
            "ERROR: When restricting platform and interpreter constraints using \
             --python-version, --platform, --abi, or --implementation, either --no-deps must be \
             set, or --only-binary=:all: must be set and --no-binary must not be set (or must be \
             set to :none:)."
                .to_string(),
        ));
    }
    if !dry && target.is_none() {
        return Err(RipError::Msg(
            "ERROR: Can not use any platform or abi specific options unless installing via \
             '--target' or using '--dry-run'"
                .to_string(),
        ));
    }
    Ok(())
}

/// PIP_CONFIG_FILE / RIP_CONFIG_FILE 指定的额外配置文件
fn config_file() -> Option<PathBuf> {
    for k in ["RIP_CONFIG_FILE", "PIP_CONFIG_FILE"] {
        if let Ok(v) = std::env::var(k) {
            let v = v.trim().to_string();
            if !v.is_empty() && v != "os.devnull" {
                return Some(PathBuf::from(v));
            }
        }
    }
    None
}

/// 去掉行内注释与首尾空白
fn strip_line(s: &str) -> String {
    let s = s.trim();
    let s = match s.find(" #") {
        Some(i) => &s[..i],
        None => s,
    };
    s.trim().to_string()
}

/// 逗号分隔的 --only-binary/--no-binary 取值
fn split_ctrl(v: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for s in v {
        for p in s.split(',') {
            let p = p.trim();
            if !p.is_empty() {
                out.push(p.to_string());
            }
        }
    }
    out
}

fn opts_of(c: &Cli, ix: &IdxArgs) -> Result<Opts> {
    let cfg = Config::load(config_file().as_deref(), c.isolated);
    let g = |k: &str| cfg.get(k);
    let pick = |cli: &[String], key: &str| -> Vec<String> {
        if cli.is_empty() {
            cfg.get_all(key)
        } else {
            cli.to_vec()
        }
    };
    // 命名镜像源：--mirror > RIP_MIRROR；--no-mirror-auto 等价 auto=false
    let forced = c
        .mirror
        .clone()
        .or_else(|| {
            if c.isolated {
                None
            } else {
                std::env::var("RIP_MIRROR").ok()
            }
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut store = MirrorStore::load();
    if c.no_mirror_auto || cfg.bool_of("global.no-mirror-auto").unwrap_or(false) {
        store.auto = false;
    }
    let explicit = ix.index_url.clone().or_else(|| g("global.index-url"));
    let user_extras = pick(&ix.extra_index_urls, "global.extra-index-url");
    let sel = pick_index(
        &store,
        forced.as_deref(),
        explicit.as_deref(),
        ix.no_index,
        &user_extras,
    )?;
    let timeout = c
        .timeout
        .map(|t| t.round().max(1.0) as u64)
        .or_else(|| {
            g("global.timeout")
                .and_then(|v| v.trim().parse::<f64>().ok())
                .map(|t| t.round().max(1.0) as u64)
        })
        .unwrap_or(15);
    let retries = c
        .retries
        .or_else(|| g("global.retries").and_then(|v| v.trim().parse().ok()))
        .unwrap_or(5);
    let find_links = pick(&ix.find_links, "global.find-links");
    let mut trusted = pick(&c.trusted_hosts, "global.trusted-host");
    // --trusted-host 的值可省，空串只是 mirror add 的"标可信"信号
    trusted.retain(|h| !h.trim().is_empty());
    // trusted_host 的镜像源自动进 trusted-host
    for h in &sel.trusted {
        if !trusted.iter().any(|x| x.eq_ignore_ascii_case(h)) {
            trusted.push(h.clone());
        }
    }
    let only_binary = split_ctrl(&ix.only_binary);
    let no_binary = split_ctrl(&ix.no_binary);
    // --proxy > RIP_PROXY/PIP_PROXY > HTTPS_PROXY > HTTP_PROXY > ALL_PROXY > 配置文件
    let proxy = c
        .proxy
        .clone()
        .or_else(|| {
            if c.isolated {
                None
            } else {
                crate::core::index::env_proxy()
            }
        })
        .or_else(|| g("global.proxy"));
    let no_cache = c.no_cache_dir || cfg.bool_of("global.no-cache-dir").unwrap_or(false);
    // -j/--jobs > RIP_JOBS > 默认；--single-thread 等价 --jobs 1
    let env_jobs = if c.isolated {
        None
    } else {
        std::env::var("RIP_JOBS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
    };
    let jobs = if c.single_thread {
        1
    } else {
        c.jobs.or(env_jobs).unwrap_or(IndexConfig::default().jobs)
    };
    Ok(Opts {
        index_url: sel.url,
        extras: sel.extras,
        find_links,
        trusted,
        only_binary,
        no_binary,
        timeout,
        retries,
        proxy,
        no_cache,
        quiet: c.quiet > 0,
        // --debug 与 -v 同级：至少打一级引导行
        verbose: if c.debug { c.verbose.max(1) } else { c.verbose },
        jobs,
        cert: c.cert.clone(),
        client_cert: c.client_cert.clone(),
        mirror: forced,
        mirror_main: sel.main,
        cache_dir: c.cache_dir.clone(),
        cfg,
    })
}

/// 主源选择结果
struct IndexPick {
    url: String,
    extras: Vec<String>,
    /// 实际当主源的命名源（显式 URL 主源为 None）
    main: Option<String>,
    /// 用到的镜像源里 trusted_host 的 host
    trusted: Vec<String>,
}

/// 主源与额外源：--mirror > 显式 -i > ordered() 首个；auto=false 时只留主源
fn pick_index(
    st: &MirrorStore,
    forced: Option<&str>,
    explicit: Option<&str>,
    no_index: bool,
    user_extras: &[String],
) -> Result<IndexPick> {
    if no_index {
        // --no-index：一个镜像源都不许塞
        return Ok(IndexPick {
            url: String::new(),
            extras: user_extras.to_vec(),
            main: None,
            trusted: Vec::new(),
        });
    }
    let forced_m = match forced {
        Some(n) => {
            Some(mirrors::resolve(st, n).ok_or_else(|| fail(format!("no such mirror: {n}")))?)
        }
        None => None,
    };
    let ord = st.ordered(forced);
    let named = |m: &Mirror| -> Option<String> {
        if st.get(&m.name).is_some() {
            Some(m.name.clone())
        } else {
            None
        }
    };
    let (url, main) = match (&forced_m, explicit) {
        (Some(m), _) => (m.url.clone(), named(m)),
        (None, Some(u)) => (u.trim_end_matches('/').to_string(), None),
        (None, None) => match ord.first() {
            Some(m) => (m.url.clone(), named(m)),
            None => ("https://pypi.org/simple".to_string(), None),
        },
    };
    // 镜像主源时其余源作额外源；显式主源时全部镜像源都是额外源
    let from_ord = forced_m.is_none() && explicit.is_none();
    let skip = if from_ord { 1 } else { 0 };
    let mut extras: Vec<String> = Vec::new();
    let mut trusted: Vec<String> = Vec::new();
    if st.auto {
        for m in ord.iter().skip(skip) {
            if m.url != url && !extras.contains(&m.url) {
                extras.push(m.url.clone());
            }
            collect_trusted(m, &mut trusted);
        }
    }
    if let Some(m) = &forced_m {
        collect_trusted(m, &mut trusted);
    }
    // 被 --mirror 顶掉的显式 -i 也不丢
    if let (Some(_), Some(u)) = (&forced_m, explicit) {
        let u = u.trim_end_matches('/').to_string();
        if u != url && !extras.contains(&u) {
            extras.push(u);
        }
    }
    for u in user_extras {
        let u = u.trim().to_string();
        if !u.is_empty() && !extras.contains(&u) {
            extras.push(u);
        }
    }
    Ok(IndexPick {
        url,
        extras,
        main,
        trusted,
    })
}

/// trusted_host 的源贡献 host
fn collect_trusted(m: &Mirror, out: &mut Vec<String>) {
    if !m.trusted_host {
        return;
    }
    let h = url::Url::parse(&m.url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_string()));
    if let Some(h) = h {
        if !out.iter().any(|x| x.eq_ignore_ascii_case(&h)) {
            out.push(h);
        }
    }
}

fn ix_config(o: &Opts) -> IndexConfig {
    IndexConfig {
        index_url: o.index_url.clone(),
        extra_index_urls: o.extras.clone(),
        find_links: o.find_links.clone(),
        trusted_hosts: o.trusted.clone(),
        timeout: o.timeout,
        retries: o.retries,
        no_cache: o.no_cache,
        quiet: o.quiet,
        user_agent: format!("rip/{VER}"),
        proxy: o.proxy.clone(),
        no_proxy: if o.proxy.is_some() {
            crate::core::index::env_no_proxy()
        } else {
            Vec::new()
        },
        jobs: o.jobs,
        // --cert/--client-cert 交给 TLS 后端；trusted_hosts 由 index 层合并
        tls: TlsOptions {
            ca_cert: o.cert.clone(),
            client_cert: o.client_cert.clone(),
            trusted_hosts: Vec::new(),
        },
    }
}

/// -v 时报告下载并发度
fn note_jobs(o: &Opts) {
    if o.verbose == 0 {
        return;
    }
    if o.jobs <= 1 {
        diagln!("  Using single-threaded downloads");
    } else {
        diagln!("  Using {} parallel downloads", o.jobs);
    }
}

/// 取并行下载结果里的第 i 项；缺失或失败都转成错误
fn got_at(r: &[Result<PathBuf>], i: usize) -> Result<PathBuf> {
    match r.get(i) {
        Some(Ok(p)) => Ok(p.clone()),
        Some(Err(e)) => Err(RipError::msg(e.to_string())),
        None => Err(RipError::msg("ERROR: missing download result")),
    }
}

/// 读配置、探测解释器、建索引客户端
fn boot(c: &Cli, ix: &IdxArgs, src: Option<&Path>, t: &TargetSpec) -> Result<Env> {
    let o = opts_of(c, ix)?;
    note_global(o.verbose, c);
    let exe = pyenv::find_python(c.python.as_deref())?;
    let info = pyenv::probe(&exe)?;
    let need = c.require_virtualenv || o.cfg.bool_of("global.require-virtualenv").unwrap_or(false);
    if need && !info.in_venv {
        return Err(fail("Could not find an activated virtualenv (required)."));
    }
    let tags = t.tags(&info);
    let menv = MarkerEnv::for_interp(&info);
    let cache = Cache::open_root(o.no_cache, o.cache_dir.as_deref());
    let mut cfg = ix_config(&o);
    if let Some(p) = keyring_provider(c) {
        keyring::apply(&mut cfg, p, c.no_input, cache.clone())?;
    }
    let client = IndexClient::with_cache(cfg, cache.clone());
    Ok(Env {
        o,
        info: info.clone(),
        tags,
        menv,
        client,
        cache,
        src: src_dir(&info, src),
    })
}

/// --keyring-provider 取值；未知值警告后按未给出处理
fn keyring_provider(c: &Cli) -> Option<keyring::Provider> {
    let raw = c.keyring_provider.as_deref()?;
    match keyring::Provider::parse(raw) {
        Some(p) => Some(p),
        None => {
            warn(&format!(
                "--keyring-provider {raw} is not one of auto/disabled/import/subprocess; ignored"
            ));
            None
        }
    }
}

/// 全局选项里的 A 组项目：只在给定时才有输出
fn note_global(verbose: u8, c: &Cli) {
    if verbose > 0 {
        for (f, on) in [
            ("--no-input", c.no_input),
            ("--no-python-version-warning", c.no_python_version_warning),
        ] {
            if on {
                diagln!("  {f} accepted (no-op)");
            }
        }
        if c.exists_action.is_some() {
            diagln!("  --exists-action accepted (no-op)");
        }
    }
    for v in &c.use_feature {
        warn(&format!(
            "--use-feature {v} is ignored; rip has no feature gates"
        ));
    }
    for v in &c.use_deprecated {
        warn(&format!(
            "--use-deprecated {v} is ignored; rip implements no deprecated mode"
        ));
    }
}

/// A 组：install/download/wheel 共用的接受项（给定时才有额外输出）
fn note_common(o: &Opts, a: &CommonArgs) {
    if o.verbose > 0 {
        for (f, on) in [
            ("--no-clean", a.no_clean),
            ("--check-build-dependencies", a.check_build_dependencies),
            ("--use-pep517", a.use_pep517),
        ] {
            if on {
                diagln!("  {f} accepted (no-op)");
            }
        }
    }
    if a.no_use_pep517 {
        warn("--no-use-pep517 is ignored; rip always builds through PEP 517");
    }
    if !a.global_option.is_empty() {
        warn("--global-option is ignored; pip has deprecated it in favour of --config-settings");
    }
}

/// 进度输出（stderr，-q 抑制）
fn note(o: &Opts, s: &str) {
    if !o.quiet {
        diagln!("{s}");
    }
}

fn warn(s: &str) {
    diagwarn!("WARNING: {s}");
}

/// 把本次主源的实际结果写回 mirrors.json（只记成败，不动测速值；显式 URL 主源不记）
fn mark_main(o: &Opts, ok: bool) {
    let Some(name) = o.mirror_main.as_deref() else {
        return;
    };
    let mut st = MirrorStore::load();
    st.mark(name, ok, None);
    if let Err(e) = st.save() {
        warn(&e.to_string());
    }
}

/// 1021 -> "1.0 kB"（十进制单位，与 pip 一致）
fn human(n: u64) -> String {
    let f = n as f64;
    if n < 1000 {
        return format!("{n} bytes");
    }
    if n < 10_000 {
        return format!("{:.1} kB", f / 1000.0);
    }
    if f < 1_000_000.0 {
        return format!("{} kB", (f / 1000.0) as u64);
    }
    if f < 1_000_000_000.0 {
        return format!("{:.1} MB", f / 1_000_000.0);
    }
    if f < 1_000_000_000_000.0 {
        return format!("{:.1} GB", f / 1_000_000_000.0);
    }
    format!("{:.1} TB", f / 1_000_000_000_000.0)
}

/// 名字列表折行（超过 70 列换行，续行缩进 4 空格）
fn wrap_names(prefix: &str, names: &[String]) -> String {
    let mut s = String::from(prefix);
    let mut col = prefix.chars().count();
    for (i, n) in names.iter().enumerate() {
        if i == 0 {
            s.push_str(n);
            col += n.chars().count();
            continue;
        }
        let piece = format!(", {n}");
        if col + piece.chars().count() > 70 {
            s.push_str(",\n    ");
            s.push_str(n);
            col = 4 + n.chars().count();
        } else {
            s.push_str(&piece);
            col += piece.chars().count();
        }
    }
    s
}

/// 依赖声明里的展示名：name[extras]specifier
fn req_head(rq: &Requirement) -> String {
    let mut s = if rq.name.is_empty() {
        rq.canonical_name.clone()
    } else {
        rq.name.clone()
    };
    if !rq.extras.is_empty() {
        s.push('[');
        s.push_str(&rq.extras.join(","));
        s.push(']');
    }
    if !rq.specifier.is_empty() {
        s.push_str(&rq.specifier.to_string());
    }
    s
}

fn satisfied(rq: &Requirement, ver: &str) -> bool {
    if rq.specifier.is_empty() {
        return true;
    }
    match Version::parse(ver) {
        Ok(v) => rq.specifier.contains(&v),
        Err(_) => false,
    }
}

fn dist_dir(d: &InstalledDist) -> String {
    d.dist_info
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

/// wheel 文件名 -> (canonical name, display name, version)
fn whl_nv(fname: &str) -> (String, String, String) {
    let stem = fname.strip_suffix(".whl").unwrap_or(fname);
    let mut it = stem.splitn(3, '-');
    let n = it.next().unwrap_or("").replace('_', "-");
    let v = it.next().unwrap_or("").to_string();
    (metadata::canonicalize_name(&n), n, v)
}

/// wheel 文件名里的 tag 段
fn tag_of_wheel(fname: &str) -> Option<String> {
    let stem = fname.strip_suffix(".whl")?;
    let parts: Vec<&str> = stem.rsplitn(4, '-').collect();
    if parts.len() < 4 {
        return None;
    }
    Some(format!("{}-{}-{}", parts[2], parts[1], parts[0]))
}

/// tag 是否被当前解释器接受
fn wheel_ok(tags: &TagSet, fname: &str) -> bool {
    match tag_of_wheel(fname) {
        Some(t) => TagSet::expand_tag_str(&t).iter().any(|x| tags.supports(x)),
        None => true,
    }
}

fn size_of(lnk: &FileLink) -> String {
    match lnk.size {
        Some(n) => format!("{} ({})", lnk.filename, human(n)),
        None => lnk.filename.clone(),
    }
}

fn read_text(p: &Path) -> Result<String> {
    std::fs::read_to_string(p).map_err(|e| fail(format!("Could not open {}: {e}", p.display())))
}

fn path_url(p: &Path) -> Option<String> {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    url::Url::from_file_path(&abs).ok().map(|u| u.to_string())
}

fn sha256_of(p: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let data = std::fs::read(p).ok()?;
    Some(hex::encode(Sha256::digest(&data)))
}

/// 本地输入：wheel / sdist / 项目目录 / URL wheel / -e 目录 / git 依赖
enum Local {
    Wheel(PathBuf),
    WheelUrl(FileLink),
    Sdist(PathBuf),
    Dir(PathBuf),
    /// -e 本地目录：走 PEP 660 build_editable
    Edit(PathBuf),
    /// git 依赖；bool = -e
    Git(GitRef, bool),
}

fn classify(p: &str) -> Option<Local> {
    let low = p.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        let path_part = p.split(['?', '#']).next().unwrap_or(p);
        if path_part.to_ascii_lowercase().ends_with(".whl") {
            let fname = path_part
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string();
            return Some(Local::WheelUrl(FileLink {
                filename: fname,
                url: p.to_string(),
                hashes: Vec::new(),
                requires_python: None,
                yanked: None,
                size: None,
            }));
        }
        return None;
    }
    let path = Path::new(p);
    if !path.exists() {
        return None;
    }
    if low.ends_with(".whl") {
        Some(Local::Wheel(path.to_path_buf()))
    } else if low.ends_with(".tar.gz")
        || low.ends_with(".tgz")
        || low.ends_with(".zip")
        || low.ends_with(".tar.bz2")
    {
        Some(Local::Sdist(path.to_path_buf()))
    } else if path.is_dir() {
        // pip 只在字符串带路径分隔符或以 . 开头时才把裸目录名当项目目录，
        // 否则 "rip install packaging" 会被 cwd 里的同名目录抢走
        if p.starts_with('.') || p.contains('/') || p.contains('\\') {
            Some(Local::Dir(path.to_path_buf()))
        } else {
            None
        }
    } else {
        None
    }
}

/// `git+...` 或 `name @ git+...` 形式的依赖；name 仅用于 #egg 缺失时兜底
fn vcs_spec(p: &str) -> Option<(GitRef, Option<String>)> {
    let t = p.trim();
    if let Some(g) = vcs::parse_git(t) {
        return Some((g, None));
    }
    let (n, u) = t.split_once('@')?;
    let g = vcs::parse_git(u.trim())?;
    let n = n.trim().split('[').next().unwrap_or("").trim().to_string();
    Some((g, Some(n)))
}

/// 补上 #egg 缺失时的名字
fn egg_or(mut g: GitRef, nm: Option<String>) -> GitRef {
    if g.egg.is_none() {
        g.egg = nm.filter(|s| !s.is_empty());
    }
    g
}

/// `-e` 目标：VCS URL 或本地项目目录
fn add_edit(p: &str, locs: &mut Vec<Local>) -> Result<()> {
    let t = p.trim();
    if let Some((g, nm)) = vcs_spec(t) {
        locs.push(Local::Git(egg_or(g, nm), true));
        return Ok(());
    }
    if let Some(Local::Dir(d)) = classify(t) {
        locs.push(Local::Edit(d));
        return Ok(());
    }
    Err(RipError::msg(format!(
        "ERROR: {t} is not a valid editable requirement. It should either be a path to a local project or a VCS URL (beginning with git+http, git+https, git+ssh, git+git, git+file)."
    )))
}

/// git 源的可编辑克隆目录名：egg 优先，否则 URL 末段
fn vcs_slug(g: &GitRef) -> String {
    if let Some(e) = &g.egg {
        let n = metadata::canonicalize_name(e);
        if !n.is_empty() {
            return n;
        }
    }
    let seg = g.url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let n = metadata::canonicalize_name(seg.trim_end_matches(".git"));
    if n.is_empty() {
        "src".to_string()
    } else {
        n
    }
}

/// 可编辑的 git 源克隆落点：--src，默认 <prefix>/src（pip 同款；放缓存里会被 cache purge 删掉）
fn vcs_src_dir(e: &Env, g: &GitRef) -> PathBuf {
    e.src.join(vcs_slug(g))
}

fn parse_name(p: &str) -> Result<Requirement> {
    Requirement::parse(p).map_err(|_| fail(format!("Invalid requirement: '{p}'")))
}

/// 把目录打包成 zip，交给 build_wheel_ex（它只吃归档）
fn zip_dir(src: &Path) -> Result<(tempfile::TempDir, PathBuf)> {
    let tmp = tempfile::Builder::new()
        .prefix("rip-src-")
        .tempdir()
        .map_err(RipError::Io)?;
    let dst = tmp.path().join("src.zip");
    let f = std::fs::File::create(&dst)?;
    let mut w = zip::ZipWriter::new(f);
    let mut stack = vec![src.to_path_buf()];
    while let Some(d) = stack.pop() {
        for ent in std::fs::read_dir(&d)?.flatten() {
            let p = ent.path();
            let nm = ent.file_name().to_string_lossy().to_string();
            if nm == ".git" || nm == "target" || nm == "__pycache__" || nm == ".venv" {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let rel = p.strip_prefix(src).unwrap_or(&p);
            let rel = rel.to_string_lossy().replace('\\', "/");
            w.start_file(rel, zip::write::SimpleFileOptions::default())?;
            w.write_all(&std::fs::read(&p)?)?;
        }
    }
    w.finish()?;
    Ok((tmp, dst))
}

/// 取需求行指向的本地文件（hash -r 用）
fn req_file_of(line: &str) -> Option<PathBuf> {
    if let Ok(Some(rq)) = pep508::parse_req_line(line) {
        if let Some(u) = &rq.url {
            let p = if let Some(rest) = u.strip_prefix("file://") {
                let rest = rest.trim_start_matches('/');
                PathBuf::from(rest)
            } else {
                PathBuf::from(u)
            };
            if p.is_file() {
                return Some(p);
            }
        }
        let stem = metadata::canonicalize_name(&rq.name);
        if let Ok(rd) = std::fs::read_dir(".") {
            for e in rd.flatten() {
                let nm = e.file_name().to_string_lossy().to_lowercase();
                if nm.starts_with(&format!("{stem}-"))
                    && (nm.ends_with(".whl") || nm.ends_with(".tar.gz") || nm.ends_with(".zip"))
                {
                    return Some(e.path());
                }
            }
        }
        return None;
    }
    let p = PathBuf::from(line);
    if p.is_file() {
        Some(p)
    } else {
        None
    }
}

// ---------------- 分发 ----------------

pub fn dispatch(c: Cli) -> Result<i32> {
    match &c.cmd {
        Cmd::Install(a) => cmd_install(&c, a),
        Cmd::Lock(a) => cmd_lock(&c, a),
        Cmd::Download(a) => cmd_download(&c, a),
        Cmd::Uninstall(a) => cmd_uninstall(&c, a),
        Cmd::Freeze(a) => cmd_freeze(&c, a),
        Cmd::Inspect(a) => cmd_inspect(&c, a),
        Cmd::List(a) => cmd_list(&c, a),
        Cmd::Show(a) => cmd_show(&c, a),
        Cmd::Check(_) => cmd_check(&c),
        Cmd::Config(a) => cmd_config(&c, a),
        Cmd::Search(a) => cmd_search(&c, a),
        Cmd::Cache(a) => cmd_cache(&c, a),
        Cmd::Index(a) => cmd_index(&c, a),
        Cmd::Wheel(a) => cmd_wheel(&c, a),
        Cmd::Hash(a) => cmd_hash(a),
        Cmd::Mirror(a) => cmd_mirror(&c, a),
        Cmd::Completion(a) => cmd_completion(a),
        Cmd::Debug(a) => cmd_debug(&c, a),
        Cmd::Help(a) => cmd_help(a),
    }
}

// ---------------- install ----------------

/// git 源：非可编辑安装后按 PEP 610 写 direct_url.json
struct Vcs {
    g: GitRef,
    sha: String,
}

/// 一条待安装/待产出的记录
struct Plan {
    name: String,
    display: String,
    version: String,
    whl: Option<PathBuf>,
    url: Option<String>,
    hash: Option<String>,
    requested: bool,
    direct: bool,
    vcs: Option<Vcs>,
    /// 装的是可编辑 wheel：同名旧装必须先卸掉，否则残留文件会盖住源码
    editable: bool,
}

fn make_resolver<'a>(e: &'a Env, inst: &[InstalledDist], opts: ResolveOptions) -> Resolver<'a> {
    let mut m: HashMap<String, String> = HashMap::new();
    let mut r: HashMap<String, Vec<String>> = HashMap::new();
    for d in inst {
        m.insert(d.name.clone(), d.version.clone());
        r.insert(d.name.clone(), d.metadata.requires_dist.clone());
    }
    Resolver {
        client: &e.client,
        tags: &e.tags,
        info: &e.info,
        installed: m,
        installed_reqs: r,
        opts,
        env: MarkerEnv::for_interp(&e.info),
    }
}

/// 解析用的出错上下文：待解析的包名列表
fn set_req_ctx(rs: &[Requirement]) {
    let names: Vec<&str> = rs
        .iter()
        .map(|r| {
            if r.name.is_empty() {
                r.canonical_name.as_str()
            } else {
                r.name.as_str()
            }
        })
        .collect();
    log::set_ctx(format!("requirements [{}]", names.join(" ")));
}

/// 解析失败时，把「完全没有候选」的包按 pip 的两行错误报出来
fn resolve_fail(resv: &Resolver<'_>, pending: &[Requirement], err: RipError) -> RipError {
    // 网络/索引类错误直接透传，别再包装成"找不到版本"
    if matches!(err, RipError::Http(_)) {
        return err;
    }
    let mut miss: Vec<String> = Vec::new();
    for rq in pending {
        let nm = if rq.name.is_empty() {
            rq.canonical_name.clone()
        } else {
            rq.name.clone()
        };
        if resv
            .versions(&rq.canonical_name)
            .map(|v| v.is_empty())
            .unwrap_or(true)
        {
            miss.push(nm);
        }
    }
    if miss.is_empty() {
        return err;
    }
    let mut m = String::new();
    for nm in miss {
        m.push_str(&format!(
            "ERROR: Could not find a version that satisfies the requirement {nm} (from versions: none)\n"
        ));
        m.push_str(&format!("ERROR: No matching distribution found for {nm}\n"));
    }
    RipError::Msg(m.trim_end().to_string())
}

/// 读取 -r 文件：路径进 locs，-e 也进 locs，其余作为需求
fn read_req_file(f: &Path, roots: &mut Vec<Requirement>, locs: &mut Vec<Local>) -> Result<()> {
    let text = read_text(f)?;
    for raw in text.lines() {
        let l = strip_line(raw);
        if l.is_empty() {
            continue;
        }
        if let Some(rest) = l
            .strip_prefix("-e ")
            .or_else(|| l.strip_prefix("--editable "))
        {
            add_edit(rest, locs)?;
            continue;
        }
        if l.starts_with('-') {
            continue;
        }
        if let Some((g, nm)) = vcs_spec(&l) {
            locs.push(Local::Git(egg_or(g, nm), false));
            continue;
        }
        if let Some(lo) = classify(&l) {
            locs.push(lo);
            continue;
        }
        if let Some(rq) = pep508::parse_req_line(&l)? {
            roots.push(rq);
        }
    }
    Ok(())
}

/// 约束文件：只对同名需求追加版本条件，不安装
fn apply_constraints(files: &[PathBuf], roots: &mut [Requirement]) -> Result<()> {
    let mut cons: Vec<Requirement> = Vec::new();
    for f in files {
        let text = read_text(f)?;
        for raw in text.lines() {
            let l = strip_line(raw);
            if l.is_empty() || l.starts_with('-') {
                continue;
            }
            if let Some(rq) = pep508::parse_req_line(&l)? {
                cons.push(rq);
            }
        }
    }
    for rq in roots.iter_mut() {
        for cn in &cons {
            if cn.canonical_name == rq.canonical_name {
                for sp in &cn.specifier.specs {
                    rq.specifier.specs.push(sp.clone());
                }
            }
        }
    }
    Ok(())
}

/// 收集命令行 + requirements 文件 + -e 里的输入
fn collect_inputs(
    packages: &[String],
    req_files: &[PathBuf],
    cons_files: &[PathBuf],
    edits: &[String],
) -> Result<(Vec<Requirement>, Vec<Local>)> {
    let mut roots: Vec<Requirement> = Vec::new();
    let mut locs: Vec<Local> = Vec::new();
    for p in packages {
        if let Some((g, nm)) = vcs_spec(p) {
            locs.push(Local::Git(egg_or(g, nm), false));
            continue;
        }
        match classify(p) {
            Some(lo) => locs.push(lo),
            None => roots.push(parse_name(p)?),
        }
    }
    for f in req_files {
        read_req_file(f, &mut roots, &mut locs)?;
    }
    for x in edits {
        add_edit(x, &mut locs)?;
    }
    if !cons_files.is_empty() {
        apply_constraints(cons_files, &mut roots)?;
    }
    Ok((roots, locs))
}

/// --upgrade-strategy：返回是否 eager（默认 only-if-needed）
fn upgrade_strategy(s: Option<&str>) -> Result<bool> {
    match s.map(|x| x.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") | Some("only-if-needed") => Ok(false),
        Some("eager") => Ok(true),
        Some(other) => Err(RipError::Msg(format!(
            "ERROR: Invalid value for '--upgrade-strategy': '{other}' (choose from 'only-if-needed', 'eager')"
        ))),
    }
}

/// --require-hashes 判定：所有需求都要用 == 钉版本，返回不合格的展示名
fn hash_pin_offenders(roots: &[Requirement]) -> Vec<String> {
    roots
        .iter()
        .filter(|rq| !rq.specifier.to_string().contains("=="))
        .map(req_head)
        .collect()
}

/// --require-hashes：不合格时报 pip 同款错误
fn check_hash_pins(roots: &[Requirement]) -> Result<()> {
    let bad = hash_pin_offenders(roots);
    if bad.is_empty() {
        return Ok(());
    }
    let mut m = String::from(
        "ERROR: In --require-hashes mode, all requirements must have their versions pinned with ==. These do not:",
    );
    for b in bad {
        m.push_str(&format!("\n    {b}"));
    }
    Err(RipError::Msg(m))
}

/// 本地项目（目录或 sdist）-> wheel，name 只用于打印
fn build_local(
    e: &Env,
    p: &Path,
    no_iso: bool,
    name: &str,
    cs: &[(String, String)],
) -> Result<PathBuf> {
    diagln!("  Building wheel for {name} (pyproject.toml)");
    let opts = BuildOpts {
        no_isolation: no_iso,
        quiet: e.o.quiet,
        extra_requires: Vec::new(),
        config_settings: cs.to_vec(),
    };
    if p.is_dir() {
        let (_g, zip) = zip_dir(p)?;
        sdist::build_wheel_ex(&zip, &e.info, &e.cache.wheel_dir(), &opts)
    } else {
        sdist::build_wheel_ex(p, &e.info, &e.cache.wheel_dir(), &opts)
    }
}

/// -e 构建：优先 PEP 660；后端不支持时回退普通 wheel。返回 (wheel, 是否真可编辑)
fn build_editable(
    e: &Env,
    root: &Path,
    no_iso: bool,
    name: &str,
    cs: &[(String, String)],
) -> Result<(PathBuf, bool)> {
    diagln!("  Building editable for {name} (pyproject.toml)");
    let opts = BuildOpts {
        no_isolation: no_iso,
        quiet: e.o.quiet,
        extra_requires: Vec::new(),
        config_settings: cs.to_vec(),
    };
    match sdist::build_editable_ex(root, &e.info, &e.cache.wheel_dir(), &opts) {
        Ok(w) => Ok((w, true)),
        Err(err) if sdist::no_editable(&err) => {
            warn("editable installs are built as regular wheels");
            Ok((build_local(e, root, no_iso, name, cs)?, false))
        }
        Err(err) => Err(err),
    }
}

/// 下载/构建出 wheel；dry=true 时只打印不落盘
fn materialize(
    e: &Env,
    lnk: &FileLink,
    dry: bool,
    no_iso: bool,
    cs: &[(String, String)],
) -> Result<Option<PathBuf>> {
    if dry {
        diagln!("  Downloading {}", size_of(lnk));
        return Ok(None);
    }
    if lnk.is_sdist() {
        let arc = e.client.download(lnk, &e.cache.http_dir())?;
        let nm = resolver::sdist_parts(&lnk.filename)
            .map(|x| x.0)
            .unwrap_or_else(|| lnk.filename.clone());
        return Ok(Some(build_local(e, &arc, no_iso, &nm, cs)?));
    }
    if e.cache.has_wheel(&lnk.filename) {
        diagln!("  Using cached {}", lnk.filename);
    }
    Ok(Some(e.client.download(lnk, &e.cache.wheel_dir())?))
}

/// 解析结果 + 本地输入 -> 待处理清单
fn build_plans(
    e: &Env,
    dists: &[ResolvedDist],
    locs: &[Local],
    no_iso: bool,
    dry: bool,
    cs: &[(String, String)],
) -> Result<Vec<Plan>> {
    let mut plans: Vec<Plan> = Vec::new();
    // 先按解析顺序打印，再并行取回远端 wheel；sdist 仍需本地构建，走 materialize
    let mut wl: Vec<FileLink> = Vec::new();
    for rd in dists {
        if let Some(ver) = &rd.already_satisfied {
            if rd.requested {
                note(
                    &e.o,
                    &format!(
                        "Requirement already satisfied: {} ({})",
                        rd.display_name, ver
                    ),
                );
            }
            continue;
        }
        log::set_ctx(format!("package {}", rd.display_name));
        diagln!("Collecting {}", rd.display_name);
        if rd.local_path.is_none() && !dry {
            if let Some(lnk) = &rd.link {
                if !lnk.is_sdist() {
                    if e.cache.has_wheel(&lnk.filename) {
                        diagln!("  Using cached {}", lnk.filename);
                    }
                    wl.push(lnk.clone());
                }
            }
        }
    }
    let got = e.client.download_many(&wl, &e.cache.wheel_dir());
    let mut gi = 0usize;
    for rd in dists {
        if rd.already_satisfied.is_some() {
            continue;
        }
        let mut whl = rd.local_path.clone();
        let mut hash: Option<String> = None;
        if whl.is_none() {
            if let Some(lnk) = &rd.link {
                hash = lnk
                    .hashes
                    .iter()
                    .find(|(a, _)| a.eq_ignore_ascii_case("sha256"))
                    .map(|(_, v)| format!("sha256={v}"));
                if lnk.is_sdist() || dry {
                    whl = materialize(e, lnk, dry, no_iso, cs)?;
                } else {
                    whl = Some(got_at(&got, gi)?);
                    gi += 1;
                }
            }
        }
        if let Some(w) = &whl {
            let fname = w
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if !wheel_ok(&e.tags, &fname) {
                return Err(RipError::msg(format!(
                    "ERROR: {fname} is not a supported wheel on this platform."
                )));
            }
        }
        plans.push(Plan {
            name: rd.name.clone(),
            display: rd.display_name.clone(),
            version: rd.version.clone(),
            whl,
            url: rd.link.as_ref().map(|l| l.url.clone()),
            hash,
            requested: rd.requested,
            direct: rd.direct_url.is_some(),
            vcs: None,
            editable: false,
        });
    }
    for lo in locs {
        match lo {
            Local::Wheel(p) => {
                let fname = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let (nm, disp, ver) = whl_nv(&fname);
                diagln!("Processing {}", p.display());
                if !wheel_ok(&e.tags, &fname) {
                    return Err(RipError::msg(format!(
                        "ERROR: {fname} is not a supported wheel on this platform."
                    )));
                }
                plans.push(Plan {
                    name: nm,
                    display: disp,
                    version: ver,
                    whl: Some(p.clone()),
                    url: path_url(p),
                    hash: sha256_of(p).map(|h| format!("sha256={h}")),
                    requested: true,
                    direct: true,
                    vcs: None,
                    editable: false,
                });
            }
            Local::WheelUrl(lnk) => {
                let (nm, disp, ver) = whl_nv(&lnk.filename);
                log::set_ctx(format!("wheel {}", lnk.filename));
                diagln!("Collecting {}", lnk.filename);
                let whl = materialize(e, lnk, dry, no_iso, cs)?;
                plans.push(Plan {
                    name: nm,
                    display: disp,
                    version: ver,
                    whl,
                    url: Some(lnk.url.clone()),
                    hash: None,
                    requested: true,
                    direct: true,
                    vcs: None,
                    editable: false,
                });
            }
            Local::Sdist(p) => {
                let fname = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let (nm, ver) =
                    resolver::sdist_parts(&fname).unwrap_or_else(|| (fname.clone(), String::new()));
                diagln!("Processing {}", p.display());
                let whl = if dry {
                    diagln!("  Building wheel for {nm} (pyproject.toml)");
                    None
                } else {
                    Some(build_local(e, p, no_iso, &nm, cs)?)
                };
                plans.push(Plan {
                    name: metadata::canonicalize_name(&nm),
                    display: nm,
                    version: ver,
                    whl,
                    url: path_url(p),
                    hash: sha256_of(p).map(|h| format!("sha256={h}")),
                    requested: true,
                    direct: true,
                    vcs: None,
                    editable: false,
                });
            }
            Local::Dir(p) => {
                let disp = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                diagln!("Processing {}", p.display());
                let whl = if dry {
                    diagln!("  Building wheel for {disp} (pyproject.toml)");
                    None
                } else {
                    Some(build_local(e, p, no_iso, &disp, cs)?)
                };
                let (nm, disp, ver) = match &whl {
                    Some(w) => {
                        let f = w
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default();
                        whl_nv(&f)
                    }
                    None => (metadata::canonicalize_name(&disp), disp, String::new()),
                };
                plans.push(Plan {
                    name: nm,
                    display: disp,
                    version: ver,
                    whl,
                    url: path_url(p),
                    hash: None,
                    requested: true,
                    direct: true,
                    vcs: None,
                    editable: false,
                });
            }
            Local::Edit(p) => {
                let disp = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                diagln!("Processing {}", p.display());
                let whl = if dry {
                    diagln!("  Building editable for {disp} (pyproject.toml)");
                    None
                } else {
                    Some(build_editable(e, p, no_iso, &disp, cs)?)
                };
                let (ok, whl) = match whl {
                    Some((w, ok)) => (ok, Some(w)),
                    None => (true, None),
                };
                let (nm, disp, ver) = match &whl {
                    Some(w) => {
                        let f = w
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default();
                        whl_nv(&f)
                    }
                    None => (metadata::canonicalize_name(&disp), disp, String::new()),
                };
                // 后端不支持 PEP 660 而回退成普通 wheel 时，不能把目录当 editable 记进 direct_url
                let url = match (&whl, ok) {
                    (Some(w), false) => path_url(w),
                    _ => path_url(p),
                };
                plans.push(Plan {
                    name: nm,
                    display: disp,
                    version: ver,
                    whl,
                    url,
                    hash: None,
                    requested: true,
                    direct: true,
                    vcs: None,
                    editable: ok,
                });
            }
            Local::Git(g, ed) => {
                let disp = g.egg.clone().unwrap_or_else(|| vcs_slug(g));
                log::set_ctx(format!("vcs {disp}"));
                diagln!("Collecting {disp}");
                // 可编辑的克隆要留下给解释器指路，普通安装用完即弃
                let tmp = if *ed {
                    None
                } else {
                    Some(
                        tempfile::Builder::new()
                            .prefix("rip-git-")
                            .tempdir()
                            .map_err(RipError::Io)?,
                    )
                };
                let dst = match &tmp {
                    Some(d) => d.path().join("src"),
                    None => vcs_src_dir(e, g),
                };
                let sha = vcs::clone(g, &dst, e.o.quiet)?;
                let root = match &g.subdir {
                    Some(s) => dst.join(s),
                    None => dst.clone(),
                };
                if !root.is_dir() {
                    return Err(RipError::msg(format!(
                        "ERROR: subdirectory {} not found in {}",
                        root.strip_prefix(&dst).unwrap_or(&root).display(),
                        g.url
                    )));
                }
                let (whl, ed_ok) = if dry {
                    let kind = if *ed { "editable" } else { "wheel" };
                    diagln!("  Building {kind} for {disp} (pyproject.toml)");
                    (None, false)
                } else if *ed {
                    let (w, ok) = build_editable(e, &root, no_iso, &disp, cs)?;
                    (Some(w), ok)
                } else {
                    (Some(build_local(e, &root, no_iso, &disp, cs)?), false)
                };
                let (nm, disp, ver) = match &whl {
                    Some(w) => {
                        let f = w
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default();
                        whl_nv(&f)
                    }
                    None => (metadata::canonicalize_name(&disp), disp, String::new()),
                };
                // 真可编辑：direct_url 交给 install_wheel 写 file://+dir_info（pip 同款）；
                // 其余按 PEP 610 只写 vcs_info
                let (url, vcs) = if ed_ok {
                    (path_url(&dst), None)
                } else {
                    (None, Some(Vcs { g: g.clone(), sha }))
                };
                plans.push(Plan {
                    name: nm,
                    display: disp,
                    version: ver,
                    whl,
                    url,
                    hash: None,
                    requested: true,
                    direct: true,
                    vcs,
                    editable: ed_ok,
                });
            }
        }
    }
    Ok(plans)
}

fn cmd_install(c: &Cli, a: &InstallArgs) -> Result<i32> {
    let t = TargetSpec::of_install(&a.tgt);
    let e = boot(c, &a.idx, a.common.src.as_deref(), &t)?;
    note_common(&e.o, &a.common);
    let r = install_run(&e, a, &t);
    if !a.dry_run {
        mark_main(&e.o, r.is_ok());
    }
    r
}

/// install 主体（boot 之后）
fn install_run(e: &Env, a: &InstallArgs, t: &TargetSpec) -> Result<i32> {
    // venv 里 user site 不可见，pip 无条件在这里报错（早于"已满足"判定）
    if a.user && e.info.in_venv {
        return Err(fail(
            "Can not perform a '--user' install. User site-packages are not visible in this virtualenv.",
        ));
    }
    root_action(a.root_user_action.as_deref().unwrap_or("warn"), is_root())?;
    note_jobs(&e.o);
    let tgt = a.target.clone();
    let prefix = a
        .prefix
        .clone()
        .or_else(|| a.root.as_ref().map(|r| root_prefix(r, &e.info.prefix)));
    let sch = scheme_for(&e.info, tgt.as_deref(), a.user, prefix.as_deref())?;
    // PEP 668：目标环境不是 venv 且存在 EXTERNALLY-MANAGED 时拒绝系统级安装
    if !e.info.in_venv
        && !a.break_system_packages
        && ext_managed(&e.info, prefix.as_deref(), Some(sch.purelib.as_path())).is_some()
    {
        return Err(ext_managed_err());
    }
    check_dist(
        t,
        a.no_deps,
        &e.o.only_binary,
        &e.o.no_binary,
        tgt.as_deref(),
        a.dry_run,
    )?;
    let ipaths = installed_paths(&e.info, tgt.as_deref(), a.user)?;
    let inst = metadata::list_installed(&ipaths)?;
    let (roots, locs) = collect_inputs(&a.packages, &a.requirements, &a.constraints, &a.editables)?;

    if a.require_hashes {
        check_hash_pins(&roots)?;
    }

    // 已满足的 root 先报掉，不进解析
    let mut pending: Vec<Requirement> = Vec::new();
    for rq in roots {
        if rq
            .marker
            .as_ref()
            .map(|m| !m.evaluate(&e.menv))
            .unwrap_or(false)
        {
            continue;
        }
        if !a.ignore_installed && !a.force_reinstall && !a.upgrade {
            if let Some(d) = inst.iter().find(|d| d.name == rq.canonical_name) {
                if satisfied(&rq, &d.version) {
                    note(
                        &e.o,
                        &format!(
                            "Requirement already satisfied: {} in {} ({})",
                            req_head(&rq),
                            dist_dir(d),
                            d.version
                        ),
                    );
                    continue;
                }
            }
        }
        pending.push(rq);
    }

    let strat = upgrade_strategy(a.upgrade_strategy.as_deref())?;
    let cs = cs_pairs(&a.config_settings)?;
    let opts = ResolveOptions {
        upgrade: a.upgrade,
        pre: a.pre,
        no_deps: a.no_deps,
        ignore_installed: a.ignore_installed,
        only_binary: e.o.only_binary.clone(),
        no_binary: e.o.no_binary.clone(),
        prefer_binary: a.common.prefer_binary,
        eager: strat,
        ignore_requires_python: a.common.ignore_requires_python,
        quiet: e.o.quiet,
    };
    let resv = make_resolver(e, &inst, opts);
    set_req_ctx(&pending);
    let dists = match resv.resolve(&pending) {
        Ok(d) => d,
        Err(err) => return Err(resolve_fail(&resv, &pending, err)),
    };
    let plans = build_plans(e, &dists, &locs, a.no_build_isolation, a.dry_run, &cs)?;

    if a.dry_run {
        if !plans.is_empty() {
            let names: Vec<String> = plans
                .iter()
                .map(|p| format!("{}-{}", p.display, p.version))
                .collect();
            diagln!("Would install {}", names.join(" "));
        }
        if let Some(rp) = &a.report {
            write_report(rp, &plans, e)?;
        }
        return Ok(0);
    }
    if plans.is_empty() {
        return Ok(0);
    }

    let names: Vec<String> = plans.iter().map(|p| p.display.clone()).collect();
    note(&e.o, &wrap_names("Installing collected packages: ", &names));

    let io = InstallOptions {
        upgrade: a.upgrade,
        force_reinstall: a.force_reinstall,
        ignore_installed: a.ignore_installed,
        // --compile 是默认行为，只有 --no-compile 才关
        compile: !a.no_compile,
        quiet: e.o.quiet,
        verbose: e.o.verbose,
        no_warn_script_location: a.no_warn_script_location,
        no_warn_script_location_alt: a.no_warn_script_location,
        ..Default::default()
    };
    let ins = Installer::new(&e.info, &e.tags, sch, io);

    let mut done: Vec<String> = Vec::new();
    for p in &plans {
        let w = match &p.whl {
            Some(w) => w.clone(),
            None => continue,
        };
        // 升级/覆盖安装：先卸旧版本，再装；可编辑装必须清干净，否则残留文件盖住源码
        if !a.ignore_installed {
            if let Some(old) = metadata::find_installed(&p.name, &ipaths)? {
                let same = old.version == p.version;
                if a.force_reinstall || !same || p.editable || old.editable {
                    note(&e.o, &format!("  Attempting uninstall: {}", old.name));
                    note(
                        &e.o,
                        &format!(
                            "Found existing installation: {} {}",
                            old.display_name, old.version
                        ),
                    );
                    note(
                        &e.o,
                        &format!("    Uninstalling {}-{}:", old.display_name, old.version),
                    );
                    ins.uninstall(&old, false)?;
                    note(
                        &e.o,
                        &format!(
                            "      Successfully uninstalled {}-{}",
                            old.display_name, old.version
                        ),
                    );
                }
            }
        }
        let durl = if p.vcs.is_none() && p.direct {
            p.url.clone()
        } else {
            None
        };
        ins.install_wheel(&w, p.requested, durl.as_deref(), p.editable)?;
        // VCS 源的 direct_url 在这里补写：install_wheel 只认 file:// 形态，表达不了 vcs_info
        if let Some(v) = &p.vcs {
            if let Some(d) = metadata::find_installed(&p.name, &ipaths)? {
                std::fs::write(
                    d.dist_info.join("direct_url.json"),
                    vcs::direct_url_json(&v.g, &v.sha),
                )?;
            }
        }
        done.push(format!("{}-{}", p.display, p.version));
    }
    if !done.is_empty() {
        note(&e.o, &format!("Successfully installed {}", done.join(" ")));
    }
    if let Some(rp) = &a.report {
        write_report(rp, &plans, e)?;
    }
    Ok(0)
}

/// --root DIR：把解释器 prefix 相对挂到 root 下
fn root_prefix(root: &Path, prefix: &str) -> PathBuf {
    let mut rel = PathBuf::new();
    for c in Path::new(prefix).components() {
        if let Component::Normal(x) = c {
            rel.push(x);
        }
    }
    root.join(rel)
}

/// 元数据对象：键名与 pip 的 metadata_dict 一致（metadata.rs 负责映射）
fn meta_obj(m: &metadata::CoreMetadata) -> serde_json::Value {
    metadata::metadata_json(m)
}

/// pip 的 default_environment()：11 个标记键，取目标解释器的真实值
fn marker_env(info: &InterpInfo, menv: &MarkerEnv) -> serde_json::Value {
    let mut o = serde_json::Map::new();
    for k in MARKER_KEYS {
        if let Some(v) = menv.get(k) {
            o.insert(k.to_string(), serde_json::json!(v));
        }
    }
    for (k, v) in probe_marker_env(info) {
        o.insert(k, serde_json::json!(v));
    }
    serde_json::Value::Object(o)
}

const MARKER_KEYS: [&str; 11] = [
    "implementation_name",
    "implementation_version",
    "os_name",
    "platform_machine",
    "platform_release",
    "platform_system",
    "platform_version",
    "python_full_version",
    "platform_python_implementation",
    "python_version",
    "sys_platform",
];

/// packaging.markers.default_environment() 的等价脚本
const MARKER_SCRIPT: &str = r#"
import json, os, platform, sys
v = sys.implementation.version
n = "%d.%d.%d" % (v[0], v[1], v[2])
rel = getattr(v, "releaselevel", "final")
if rel != "final":
    n += rel[0] + str(getattr(v, "serial", 0))
d = {
    "implementation_name": sys.implementation.name,
    "implementation_version": n,
    "os_name": os.name,
    "platform_machine": platform.machine(),
    "platform_release": platform.release(),
    "platform_system": platform.system(),
    "platform_version": platform.version(),
    "python_full_version": platform.python_version(),
    "platform_python_implementation": platform.python_implementation(),
    "python_version": ".".join(platform.python_version_tuple()[:2]),
    "sys_platform": sys.platform,
}
print(json.dumps(d))
"#;

/// 跑目标解释器取平台字段；失败就用 MarkerEnv 已填的值
fn probe_marker_env(info: &InterpInfo) -> Vec<(String, String)> {
    if info.executable.is_empty() {
        return Vec::new();
    }
    let out = match std::process::Command::new(&info.executable)
        .arg("-c")
        .arg(MARKER_SCRIPT)
        .output()
    {
        Ok(o) if o.status.success() => o,
        _ => return Vec::new(),
    };
    let txt = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value = match serde_json::from_str(txt.trim()) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let Some(o) = v.as_object() else {
        return Vec::new();
    };
    let mut r: Vec<(String, String)> = Vec::new();
    for k in MARKER_KEYS {
        if let Some(s) = o.get(k).and_then(|x| x.as_str()) {
            r.push((k.to_string(), s.to_string()));
        }
    }
    r
}

fn empty_obj() -> serde_json::Value {
    serde_json::Value::Object(serde_json::Map::new())
}

fn write_report(path: &Path, plans: &[Plan], e: &Env) -> Result<()> {
    let mut install: Vec<serde_json::Value> = Vec::new();
    for p in plans {
        let mut di = serde_json::Map::new();
        if let Some(u) = &p.url {
            di.insert("url".into(), serde_json::json!(u));
        }
        if let Some(h) = &p.hash {
            let mut ai = serde_json::Map::new();
            ai.insert("hash".into(), serde_json::json!(h));
            // pip 的 archive_info 同时给 hash 与 hashes
            if let Some((a, v)) = h.split_once('=') {
                let mut hs = serde_json::Map::new();
                hs.insert(a.to_string(), serde_json::json!(v));
                ai.insert("hashes".into(), serde_json::Value::Object(hs));
            }
            di.insert("archive_info".into(), serde_json::Value::Object(ai));
        }
        let md = match &p.whl {
            Some(w) => match metadata::read_metadata_from_wheel(w) {
                Ok((m, _)) => meta_obj(&m),
                Err(_) => empty_obj(),
            },
            None => empty_obj(),
        };
        install.push(serde_json::json!({
            "download_info": serde_json::Value::Object(di),
            "is_direct": p.direct,
            "is_yanked": false,
            "requested": p.requested,
            "metadata": md,
        }));
    }
    let doc = serde_json::json!({
        "version": "1",
        "pip_version": format!("rip {VER}"),
        "install": install,
        "environment": marker_env(&e.info, &e.menv),
    });
    let txt = serde_json::to_string_pretty(&doc)?;
    if path == Path::new("-") {
        println!("{txt}");
    } else {
        std::fs::write(path, txt)
            .map_err(|e| fail(format!("Could not write {}: {e}", path.display())))?;
    }
    Ok(())
}

// ---------------- download / wheel ----------------

fn cmd_download(c: &Cli, a: &DownloadArgs) -> Result<i32> {
    let t = TargetSpec::of_install(&a.tgt);
    let e = boot(c, &a.idx, a.common.src.as_deref(), &t)?;
    note_common(&e.o, &a.common);
    let r = download_run(&e, a, &t);
    mark_main(&e.o, r.is_ok());
    r
}

/// download 主体（boot 之后）
fn download_run(e: &Env, a: &DownloadArgs, t: &TargetSpec) -> Result<i32> {
    note_jobs(&e.o);
    check_dist(t, a.no_deps, &e.o.only_binary, &e.o.no_binary, None, false)?;
    if !e.info.in_venv && ext_managed(&e.info, None, None).is_some() {
        warn("this environment is externally managed (PEP 668); downloading anyway");
    }
    let ipaths = installed_paths(&e.info, None, false)?;
    let inst = metadata::list_installed(&ipaths)?;
    let (roots, locs) = collect_inputs(&a.packages, &a.requirements, &a.constraints, &[])?;
    if a.require_hashes {
        check_hash_pins(&roots)?;
    }
    let opts = ResolveOptions {
        upgrade: a.upgrade,
        pre: a.pre,
        no_deps: a.no_deps,
        // download 不关心本机已装版本
        ignore_installed: true,
        only_binary: e.o.only_binary.clone(),
        no_binary: e.o.no_binary.clone(),
        prefer_binary: a.common.prefer_binary,
        eager: false,
        ignore_requires_python: a.common.ignore_requires_python,
        quiet: e.o.quiet,
    };
    let resv = make_resolver(e, &inst, opts);
    set_req_ctx(&roots);
    let dists = match resv.resolve(&roots) {
        Ok(d) => d,
        Err(err) => return Err(resolve_fail(&resv, &roots, err)),
    };
    std::fs::create_dir_all(&a.dest)?;
    // 先按解析顺序打印，再并行取回
    let mut ls: Vec<FileLink> = Vec::new();
    for rd in &dists {
        log::set_ctx(format!("package {}", rd.display_name));
        diagln!("Collecting {}", rd.display_name);
        if let Some(lnk) = &rd.link {
            if e.cache.has_wheel(&lnk.filename) {
                diagln!("  Using cached {}", lnk.filename);
            }
            ls.push(lnk.clone());
        }
    }
    let got = e.client.download_many(&ls, &a.dest);
    let mut i = 0usize;
    for rd in &dists {
        if rd.link.is_none() {
            continue;
        }
        let p = got_at(&got, i)?;
        i += 1;
        println!("Saved {}", p.display());
    }
    for lo in &locs {
        match lo {
            Local::Wheel(p) | Local::Sdist(p) => {
                let nm = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let dst = a.dest.join(&nm);
                std::fs::copy(p, &dst)?;
                println!("Saved {}", dst.display());
            }
            Local::WheelUrl(lnk) => {
                let p = e.client.download(lnk, &a.dest)?;
                println!("Saved {}", p.display());
            }
            Local::Dir(_) | Local::Edit(_) | Local::Git(_, _) => {}
        }
    }
    Ok(0)
}

fn cmd_wheel(c: &Cli, a: &WheelArgs) -> Result<i32> {
    let e = boot(c, &a.idx, a.common.src.as_deref(), &TargetSpec::default())?;
    note_common(&e.o, &a.common);
    let r = wheel_run(&e, a);
    mark_main(&e.o, r.is_ok());
    r
}

/// wheel 主体（boot 之后）
fn wheel_run(e: &Env, a: &WheelArgs) -> Result<i32> {
    note_jobs(&e.o);
    if a.no_verify {
        warn("--no-verify is deprecated; rip does not run the legacy wheel verification");
    }
    if !a.build_option.is_empty() {
        warn("--build-option is deprecated; use -C/--config-settings instead");
    }
    let cs = cs_pairs(&a.config_settings)?;
    if !e.info.in_venv && ext_managed(&e.info, None, None).is_some() {
        warn("this environment is externally managed (PEP 668); building wheels anyway");
    }
    std::fs::create_dir_all(&a.wheel_dir)?;
    let ipaths = installed_paths(&e.info, None, false)?;
    let inst = metadata::list_installed(&ipaths)?;
    let (roots, locs) = collect_inputs(&a.packages, &a.requirements, &a.constraints, &a.editables)?;
    if a.require_hashes {
        check_hash_pins(&roots)?;
    }
    let opts = ResolveOptions {
        pre: a.pre,
        no_deps: a.no_deps,
        ignore_installed: true,
        only_binary: e.o.only_binary.clone(),
        no_binary: e.o.no_binary.clone(),
        prefer_binary: a.common.prefer_binary,
        ignore_requires_python: a.common.ignore_requires_python,
        quiet: e.o.quiet,
        ..Default::default()
    };
    let resv = make_resolver(e, &inst, opts);
    set_req_ctx(&roots);
    let dists = match resv.resolve(&roots) {
        Ok(d) => d,
        Err(err) => return Err(resolve_fail(&resv, &roots, err)),
    };
    let mut whls: Vec<PathBuf> = Vec::new();
    // 先按解析顺序打印并收集链接：wheel 直下，sdist 先进缓存再本地构建
    let mut wl: Vec<FileLink> = Vec::new();
    let mut sl: Vec<FileLink> = Vec::new();
    for rd in &dists {
        log::set_ctx(format!("package {}", rd.display_name));
        diagln!("Collecting {}", rd.display_name);
        if rd.local_path.is_none() {
            if let Some(lnk) = &rd.link {
                if lnk.is_sdist() {
                    sl.push(lnk.clone());
                } else {
                    if e.cache.has_wheel(&lnk.filename) {
                        diagln!("  Using cached {}", lnk.filename);
                    }
                    wl.push(lnk.clone());
                }
            }
        }
    }
    let got_w = e.client.download_many(&wl, &e.cache.wheel_dir());
    let got_s = e.client.download_many(&sl, &e.cache.http_dir());
    let (mut wi, mut si) = (0usize, 0usize);
    for rd in &dists {
        if let Some(w) = &rd.local_path {
            whls.push(w.clone());
            continue;
        }
        let lnk = match &rd.link {
            Some(l) => l,
            None => continue,
        };
        if lnk.is_sdist() {
            let nm = resolver::sdist_parts(&lnk.filename)
                .map(|x| x.0)
                .unwrap_or_default();
            let arc = got_at(&got_s, si)?;
            si += 1;
            whls.push(build_local(e, &arc, a.no_build_isolation, &nm, &cs)?);
        } else {
            whls.push(got_at(&got_w, wi)?);
            wi += 1;
        }
    }
    for lo in &locs {
        match lo {
            Local::Wheel(p) => whls.push(p.clone()),
            Local::Sdist(p) => {
                let f = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let nm = resolver::sdist_parts(&f).map(|x| x.0).unwrap_or(f);
                whls.push(build_local(e, p, a.no_build_isolation, &nm, &cs)?);
            }
            Local::Dir(p) => {
                let nm = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                whls.push(build_local(e, p, a.no_build_isolation, &nm, &cs)?);
            }
            Local::Edit(p) => {
                let nm = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let (w, _) = build_editable(e, p, a.no_build_isolation, &nm, &cs)?;
                whls.push(w);
            }
            Local::Git(g, ed) => {
                let nm = g.egg.clone().unwrap_or_else(|| g.url.clone());
                let d = tempfile::Builder::new()
                    .prefix("rip-git-")
                    .tempdir()
                    .map_err(RipError::Io)?;
                let dst = d.path().join("src");
                vcs::clone(g, &dst, e.o.quiet)?;
                let root = match &g.subdir {
                    Some(s) => dst.join(s),
                    None => dst.clone(),
                };
                whls.push(if *ed {
                    build_editable(e, &root, a.no_build_isolation, &nm, &cs)?.0
                } else {
                    build_local(e, &root, a.no_build_isolation, &nm, &cs)?
                });
            }
            Local::WheelUrl(lnk) => {
                if let Some(p) = materialize(e, lnk, false, a.no_build_isolation, &cs)? {
                    whls.push(p);
                }
            }
        }
    }
    for w in whls {
        let nm = w
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let dst = a.wheel_dir.join(&nm);
        if w != dst {
            std::fs::copy(&w, &dst)?;
        }
        println!("Saved {}", dst.display());
    }
    Ok(0)
}

// ---------------- uninstall ----------------

fn cmd_uninstall(c: &Cli, a: &UninstallArgs) -> Result<i32> {
    let e = boot(c, &IdxArgs::default(), None, &TargetSpec::default())?;
    root_action(a.root_user_action.as_deref().unwrap_or("warn"), is_root())?;
    let _ = a.break_system_packages;
    let ipaths = installed_paths(&e.info, None, false)?;
    let mut names: Vec<String> = a.packages.clone();
    for f in &a.requirements {
        let text = read_text(f)?;
        for raw in text.lines() {
            let l = strip_line(raw);
            if l.is_empty() || l.starts_with('-') {
                continue;
            }
            if let Some(rq) = pep508::parse_req_line(&l)? {
                names.push(if rq.name.is_empty() {
                    rq.canonical_name
                } else {
                    rq.name
                });
            }
        }
    }
    if names.is_empty() {
        return Err(fail(
            "You must give at least one requirement to uninstall (see \"rip help uninstall\")",
        ));
    }
    let io = InstallOptions {
        dry_run: a.dry_run,
        quiet: e.o.quiet,
        verbose: e.o.verbose,
        no_warn_script_location: a.no_warn_script_location,
        no_warn_script_location_alt: a.no_warn_script_location,
        ..Default::default()
    };
    let sch = scheme_for(&e.info, None, false, None)?;
    let ins = Installer::new(&e.info, &e.tags, sch, io);

    for nm in &names {
        match metadata::find_installed(nm, &ipaths)? {
            None => warn(&format!("Skipping {nm} as it is not installed.")),
            Some(d) => {
                diagln!(
                    "Found existing installation: {} {}",
                    d.display_name,
                    d.version
                );
                diagln!("    Uninstalling {}-{}:", d.display_name, d.version);
                if a.dry_run {
                    let files = metadata::installed_files(&d)?;
                    diagln!("      Would remove:");
                    for f in files.iter().take(10) {
                        diagln!("        {f}");
                    }
                    if files.len() > 10 {
                        diagln!("        ... and {} more", files.len() - 10);
                    }
                } else {
                    ins.uninstall(&d, false)?;
                    diagln!(
                        "      Successfully uninstalled {}-{}",
                        d.display_name,
                        d.version
                    );
                }
            }
        }
    }
    Ok(0)
}

// ---------------- freeze / list / show / check / inspect ----------------

fn search_paths(a_path: &[PathBuf], info: &InterpInfo, user: bool) -> Result<Vec<PathBuf>> {
    if a_path.is_empty() {
        installed_paths(info, None, user)
    } else {
        Ok(a_path.to_vec())
    }
}

/// --exclude 命中判定：按 canonical name 比较
fn excluded(set: &[String], name: &str) -> bool {
    set.contains(&metadata::canonicalize_name(name))
}

/// --exclude：按 canonical name 排除（大小写与 -/_ 差异不算不同包）
fn drop_excluded(ds: &mut Vec<InstalledDist>, ex: &[String]) {
    if ex.is_empty() {
        return;
    }
    let set: Vec<String> = ex
        .iter()
        .map(|s| metadata::canonicalize_name(s.trim()))
        .collect();
    ds.retain(|d| !excluded(&set, &d.name));
}

fn cmd_freeze(c: &Cli, a: &FreezeArgs) -> Result<i32> {
    let e = boot(c, &IdxArgs::default(), None, &TargetSpec::default())?;
    let paths = search_paths(&a.path, &e.info, a.user)?;
    let mut ds = metadata::list_installed(&paths)?;
    if !a.requirements.is_empty() {
        let mut keep: Vec<String> = Vec::new();
        for f in &a.requirements {
            let text = read_text(f)?;
            for raw in text.lines() {
                let l = strip_line(raw);
                if l.is_empty() || l.starts_with('-') {
                    continue;
                }
                if let Some(rq) = pep508::parse_req_line(&l)? {
                    keep.push(rq.canonical_name);
                }
            }
        }
        ds.retain(|d| keep.contains(&d.name));
    }
    // --exclude 与 --skip 同义，同时给出取并集
    let mut skip = a.skip.clone();
    skip.extend(a.exclude.iter().cloned());
    let fo = FreezeOptions {
        all: a.all,
        exclude_editable: a.exclude_editable,
        local_only: false,
        skip,
    };
    for l in freeze_lines(&ds, &fo) {
        println!("{l}");
    }
    Ok(0)
}

fn required_names(ds: &[InstalledDist]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for d in ds {
        for r in &d.metadata.requires_dist {
            if let Ok(rq) = Requirement::parse(r) {
                if rq.marker.is_some() {
                    continue;
                }
                let nm = metadata::canonicalize_name(&rq.name);
                if !out.contains(&nm) {
                    out.push(nm);
                }
            }
        }
    }
    out
}

/// 索引里的最高版本（跳过 yank；--pre 未给时跳过预发布）
fn latest_from(resv: &Resolver<'_>, name: &str, pre: bool) -> Option<Version> {
    let vs = resv.versions(name).ok()?;
    let mut best: Option<Version> = None;
    for (s, yanked) in vs {
        if yanked {
            continue;
        }
        let v = match Version::parse(&s) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !pre && v.is_prerelease() {
            continue;
        }
        if best.as_ref().map(|b| v > *b).unwrap_or(true) {
            best = Some(v);
        }
    }
    best
}

fn cmd_list(c: &Cli, a: &ListArgs) -> Result<i32> {
    let fmt = a.format.unwrap_or(ListFormat::Columns);
    if fmt == ListFormat::Freeze && (a.outdated || a.uptodate) {
        return Err(fail("--format=freeze is not supported with --outdated"));
    }
    let e = boot(c, &a.idx, None, &TargetSpec::default())?;
    let paths = search_paths(&a.path, &e.info, a.user)?;
    let mut ds = metadata::list_installed(&paths)?;
    ds.sort_by(|x, y| x.name.cmp(&y.name));
    drop_excluded(&mut ds, &a.exclude);
    if a.editable {
        ds.retain(|d| d.editable);
    }
    if a.exclude_editable {
        ds.retain(|d| !d.editable);
    }
    if a.not_required {
        let req = required_names(&ds);
        ds.retain(|d| !req.contains(&d.name));
    }
    let mut latest: HashMap<String, String> = HashMap::new();
    if a.outdated || a.uptodate {
        let resv = make_resolver(
            &e,
            &ds,
            ResolveOptions {
                pre: a.pre,
                ignore_installed: true,
                quiet: e.o.quiet,
                ..Default::default()
            },
        );
        for d in &ds {
            if let Some(b) = latest_from(&resv, &d.name, a.pre) {
                latest.insert(d.name.clone(), b.to_string());
            }
        }
        ds.retain(|d| {
            let cur = Version::parse(&d.version).ok();
            let lt = latest.get(&d.name).and_then(|s| Version::parse(s).ok());
            match (cur, lt) {
                (Some(c0), Some(l)) => {
                    if a.outdated {
                        l > c0
                    } else {
                        l <= c0
                    }
                }
                _ => !a.outdated,
            }
        });
    }

    match fmt {
        ListFormat::Freeze => {
            for d in &ds {
                println!("{}=={}", d.name, d.version);
            }
        }
        ListFormat::Json => {
            let mut arr: Vec<serde_json::Value> = Vec::new();
            for d in &ds {
                let mut o = serde_json::Map::new();
                o.insert("name".into(), serde_json::json!(d.name));
                o.insert("version".into(), serde_json::json!(d.version));
                o.insert("location".into(), serde_json::json!(dist_dir(d)));
                if d.editable {
                    if let Some(u) = &d.direct_url {
                        o.insert("editable_project_location".into(), serde_json::json!(u.url));
                    }
                }
                arr.push(serde_json::Value::Object(o));
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::Value::Array(arr))?
            );
        }
        ListFormat::Columns => {
            let editable = ds.iter().any(|d| d.editable) && !a.exclude_editable;
            let mut headers: Vec<String> = vec!["Package".into(), "Version".into()];
            if editable {
                headers.push("Editable project location".into());
            }
            let extra = a.outdated || a.uptodate;
            if extra {
                headers.push("Latest".into());
                headers.push("Type".into());
            }
            let mut rows: Vec<Vec<String>> = Vec::new();
            for d in &ds {
                let mut r: Vec<String> = vec![d.display_name.clone(), d.version.clone()];
                if editable {
                    r.push(if d.editable {
                        d.direct_url
                            .as_ref()
                            .map(|u| u.url.clone())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    });
                }
                if extra {
                    r.push(latest.get(&d.name).cloned().unwrap_or_default());
                    r.push(
                        if d.dist_info.join("WHEEL").exists() {
                            "wheel"
                        } else {
                            "sdist"
                        }
                        .to_string(),
                    );
                }
                rows.push(r);
            }
            print!("{}", format_table(&headers, &rows));
        }
    }
    Ok(0)
}

fn cmd_show(c: &Cli, a: &ShowArgs) -> Result<i32> {
    let e = boot(c, &IdxArgs::default(), None, &TargetSpec::default())?;
    let paths = installed_paths(&e.info, None, false)?;
    let mut miss: Vec<String> = Vec::new();
    let mut found = 0usize;
    let mut first = true;
    for nm in &a.packages {
        match metadata::find_installed(nm, &paths)? {
            Some(d) => {
                if !first {
                    println!();
                }
                print!("{}", show_dist(&d, a.files, e.o.verbose > 0));
                first = false;
                found += 1;
            }
            None => miss.push(nm.clone()),
        }
    }
    if !miss.is_empty() {
        warn(&format!("Package(s) not found: {}", miss.join(", ")));
    }
    if found == 0 && !a.packages.is_empty() {
        return Ok(1);
    }
    Ok(0)
}

fn cmd_check(c: &Cli) -> Result<i32> {
    let e = boot(c, &IdxArgs::default(), None, &TargetSpec::default())?;
    let paths = installed_paths(&e.info, None, false)?;
    let ds = metadata::list_installed(&paths)?;
    let issues = check_requirements(&ds, &e.menv);
    if issues.is_empty() {
        println!("No broken requirements found.");
        return Ok(0);
    }
    for l in issues {
        println!("{l}");
    }
    Ok(1)
}

/// pip 的 -l/--local：只保留装在当前 prefix 下的发行版
fn is_local(dist_info: &Path, prefix: &str) -> bool {
    let p = std::fs::canonicalize(dist_info).unwrap_or_else(|_| dist_info.to_path_buf());
    let pre = std::fs::canonicalize(prefix).unwrap_or_else(|_| PathBuf::from(prefix));
    !pre.as_os_str().is_empty() && p.starts_with(&pre)
}

/// 单个已安装发行版的 inspect 条目；键序与 pip 一致
fn dist_json(d: &InstalledDist) -> serde_json::Value {
    let mut o = serde_json::Map::new();
    o.insert("metadata".into(), meta_obj(&d.metadata));
    o.insert(
        "metadata_location".into(),
        serde_json::json!(d.dist_info.to_string_lossy()),
    );
    if let Some(v) = metadata::raw_direct_url(&d.dist_info) {
        o.insert("direct_url".into(), v);
    }
    if let Some(i) = &d.installer {
        o.insert("installer".into(), serde_json::json!(i));
    }
    // pip 只在 .dist-info 目录（非 egg-info）上给 requested
    if d.dist_info
        .file_name()
        .map(|n| n.to_string_lossy().ends_with(".dist-info"))
        .unwrap_or(false)
    {
        o.insert("requested".into(), serde_json::json!(d.requested));
    }
    serde_json::Value::Object(o)
}

fn cmd_inspect(c: &Cli, a: &InspectArgs) -> Result<i32> {
    let e = boot(c, &IdxArgs::default(), None, &TargetSpec::default())?;
    let paths = search_paths(&a.path, &e.info, a.user)?;
    let mut ds = metadata::list_installed(&paths)?;
    if a.local {
        ds.retain(|d| is_local(&d.dist_info, &e.info.prefix));
    }
    let installed: Vec<serde_json::Value> = ds.iter().map(dist_json).collect();
    let doc = serde_json::json!({
        "version": "1",
        "pip_version": format!("rip {VER}"),
        "installed": installed,
        "environment": marker_env(&e.info, &e.menv),
    });
    println!("{}", serde_json::to_string_pretty(&doc)?);
    Ok(0)
}

// ---------------- config ----------------

fn global_file() -> PathBuf {
    if cfg!(windows) {
        std::env::var("PROGRAMDATA")
            .map(|p| PathBuf::from(p).join("pip").join("pip.ini"))
            .unwrap_or_else(|_| PathBuf::from("pip.ini"))
    } else {
        PathBuf::from("/etc/pip.conf")
    }
}

fn site_file() -> Result<PathBuf> {
    let exe = pyenv::find_python(None)?;
    let info = pyenv::probe(&exe)?;
    let p = PathBuf::from(info.prefix);
    Ok(if cfg!(windows) {
        p.join("pip.ini")
    } else {
        p.join("pip.conf")
    })
}

/// 读 $VISUAL / $EDITOR 一类的编辑器环境变量
fn env_editor(k: &str) -> Option<String> {
    std::env::var(k)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 前台启动编辑器：命令串按空白拆成程序与参数，文件名追加在最后
fn run_editor(ed: &str, file: &Path) -> Result<()> {
    let mut it = ed.split_whitespace();
    let prog = match it.next() {
        Some(p) => p,
        None => {
            return Err(fail(
                "no editor found; set $VISUAL, $EDITOR or pass --editor",
            ))
        }
    };
    let st = std::process::Command::new(prog)
        .args(it)
        .arg(file)
        .status()
        .map_err(|e| fail(format!("could not run editor {prog}: {e}")))?;
    if !st.success() {
        return Err(fail(format!(
            "editor {prog} exited with status {}",
            st.code().unwrap_or(1)
        )));
    }
    Ok(())
}

fn cmd_config(c: &Cli, a: &ConfigArgs) -> Result<i32> {
    let cfg = Config::load(config_file().as_deref(), c.isolated);
    let site = site_file().ok();
    let explicit = config_file();
    let target = if let Some(f) = &a.file {
        f.clone()
    } else if a.global_scope {
        global_file()
    } else if a.user {
        config::user_config_file()
    } else if a.site {
        site.clone()
            .ok_or_else(|| fail("Could not determine the site configuration file"))?
    } else if let Some(f) = explicit {
        f
    } else {
        match &site {
            Some(p) if p.exists() => p.clone(),
            _ => config::user_config_file(),
        }
    };

    if a.edit {
        let ed = a
            .editor
            .clone()
            .or_else(|| env_editor("VISUAL"))
            .or_else(|| env_editor("EDITOR"));
        let Some(ed) = ed else {
            return Err(fail(
                "no editor found; set $VISUAL, $EDITOR or pass --editor",
            ));
        };
        if !target.exists() {
            config::write_file(&target, &[])?;
        }
        run_editor(&ed, &target)?;
        println!("Writing to {}", target.display());
        return Ok(0);
    }
    if let Some(v) = &a.set {
        if v.len() < 2 {
            return Err(fail("--set needs a KEY and a VALUE"));
        }
        let key = v[0].clone();
        let val = v[1].clone();
        let mut es = config::read_file(&target);
        match es.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(&key)) {
            Some(e) => e.1 = val,
            None => es.push((key, val)),
        }
        config::write_file(&target, &es)?;
        println!("Writing to {}", target.display());
        return Ok(0);
    }
    if let Some(k) = &a.unset {
        let mut es = config::read_file(&target);
        let before = es.len();
        es.retain(|(k2, _)| !k2.eq_ignore_ascii_case(k));
        if es.len() == before {
            return Err(fail(format!("No such key - {k}")));
        }
        config::write_file(&target, &es)?;
        return Ok(0);
    }
    if let Some(k) = &a.get {
        return match cfg.get(k) {
            Some(v) => {
                println!("{v}");
                Ok(0)
            }
            None => Err(fail(format!("No such key - {k}"))),
        };
    }
    for (k, v, _scope) in cfg.list() {
        println!("{k}='{v}'");
    }
    Ok(0)
}

// ---------------- cache ----------------

/// 规范化绝对路径；Windows 的 \\?\ 前缀去掉
fn abspath(p: &Path) -> String {
    let abs = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = abs.display().to_string();
    match s.strip_prefix(r"\\?\") {
        Some(rest) => rest.to_string(),
        None => s,
    }
}

/// cache 的路径行：human 用原样路径，abspath 给规范化绝对路径
fn cache_path_line(fmt: CacheFormat, p: &Path) -> String {
    match fmt {
        CacheFormat::Human => p.display().to_string(),
        CacheFormat::Abspath => abspath(p),
    }
}

fn cmd_cache(c: &Cli, a: &CacheArgs) -> Result<i32> {
    let o = opts_of(c, &IdxArgs::default())?;
    let cache = Cache::open_root(o.no_cache, o.cache_dir.as_deref());
    let ab = a.format == CacheFormat::Abspath;
    match &a.cmd {
        CacheCmd::Dir => {
            println!("{}", cache_path_line(a.format, &cache.dir()));
        }
        CacheCmd::Info => {
            let i = cache.info()?;
            // abspath：只给路径本身，一行一个
            if ab {
                for p in [cache.http_dir(), cache.wheel_dir(), cache.dir()] {
                    println!("{}", cache_path_line(a.format, &p));
                }
                return Ok(0);
            }
            println!(
                "Package index page cache location: {}",
                cache_path_line(a.format, &cache.http_dir())
            );
            println!("Package index page cache size: {}", human(i.http_size));
            println!("Number of HTTP files: {}", i.http_count);
            println!(
                "Locally built wheels location: {}",
                cache_path_line(a.format, &cache.wheel_dir())
            );
            println!("Locally built wheels size: {}", human(i.wheels_size));
            println!("Number of locally built wheels: {}", i.wheels_count);
        }
        CacheCmd::List { pattern } => {
            for ent in cache.list()? {
                // pip cache list 只列 wheel，http 缓存条目由 cache info 统计
                if ent.kind != "wheel" {
                    continue;
                }
                let hit = match pattern {
                    None => true,
                    Some(p) => pat_match(p, &ent.name),
                };
                if hit {
                    println!(" - {} ({})", ent.name, human(ent.size));
                }
            }
        }
        CacheCmd::Remove { pattern } => {
            let (n, _) = cache.remove(pattern)?;
            println!("Files removed: {n}");
        }
        CacheCmd::Purge => {
            let (n, _) = cache.purge()?;
            println!("Files removed: {n}");
        }
    }
    Ok(0)
}

/// 含 * 的简单通配匹配，否则按子串匹配
fn pat_match(pat: &str, s: &str) -> bool {
    if !pat.contains('*') {
        return s.to_ascii_lowercase().contains(&pat.to_ascii_lowercase());
    }
    let p = pat.to_ascii_lowercase();
    let t = s.to_ascii_lowercase();
    let segs: Vec<&str> = p.split('*').collect();
    let mut pos = 0usize;
    for (i, seg) in segs.iter().enumerate() {
        if seg.is_empty() {
            continue;
        }
        if i == 0 {
            if !t.starts_with(seg) {
                return false;
            }
            pos = seg.len();
        } else if i == segs.len() - 1 {
            return t[pos..].ends_with(seg);
        } else if let Some(at) = t[pos..].find(seg) {
            pos += at + seg.len();
        } else {
            return false;
        }
    }
    true
}

// ---------------- index / search ----------------

fn cmd_index(c: &Cli, a: &IndexArgs) -> Result<i32> {
    match &a.cmd {
        IndexCmd::Versions(v) => {
            // 与 download/install/wheel 同一套目标 tag：给 --platform 等时列的是该平台的可用版本
            let t = TargetSpec::of_install(&v.tgt);
            log::set_ctx(format!("package {}", v.package));
            let e = boot(c, &v.idx, None, &t)?;
            let resv = make_resolver(
                &e,
                &[],
                ResolveOptions {
                    pre: v.pre,
                    ignore_installed: true,
                    only_binary: e.o.only_binary.clone(),
                    no_binary: e.o.no_binary.clone(),
                    quiet: e.o.quiet,
                    ..Default::default()
                },
            );
            let mut vs = resv.versions(&v.package).unwrap_or_default();
            if vs.is_empty() {
                return Err(fail(format!(
                    "No matching distribution found for {}",
                    v.package
                )));
            }
            vs.sort_by(|x, y| match (Version::parse(&x.0), Version::parse(&y.0)) {
                (Ok(a0), Ok(b0)) => b0.cmp(&a0),
                _ => y.0.cmp(&x.0),
            });
            let nm = metadata::canonicalize_name(&v.package);
            let latest = vs
                .iter()
                .find(|(s, y)| {
                    !*y && (v.pre
                        || Version::parse(s)
                            .map(|x| !x.is_prerelease())
                            .unwrap_or(true))
                })
                .map(|x| x.0.clone())
                .unwrap_or_else(|| vs[0].0.clone());
            let list: Vec<String> = vs.iter().map(|x| x.0.clone()).collect();
            if v.json {
                let doc = serde_json::json!({
                    "name": nm,
                    "versions": list,
                    "latest": latest,
                });
                println!("{}", serde_json::to_string_pretty(&doc)?);
            } else {
                println!("{nm} ({latest})");
                println!("Available versions: {}", list.join(", "));
            }
            Ok(0)
        }
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// XML-RPC search 调用体
fn xmlrpc_body(q: &str) -> String {
    let q = xml_escape(q);
    format!(
        "<?xml version='1.0'?>\n<methodCall><methodName>search</methodName><params><param><value><struct>\
<member><name>name</name><value><string>{q}</string></value></member>\
<member><name>summary</name><value><string>{q}</string></value></member>\
</struct></value></param></params></methodCall>"
    )
}

/// 从错误响应里抠出服务器消息
fn xmlrpc_message(body: &str) -> String {
    if let Ok(re) = regex::Regex::new(r"(?s)<name>message</name>\s*<value><string>(.*?)</string>") {
        if let Some(c) = re.captures(body) {
            if let Some(m) = c.get(1) {
                return m.as_str().to_string();
            }
        }
    }
    if let Some((_, m)) = xmlrpc_fault(body) {
        return m;
    }
    if let Ok(re) = regex::Regex::new(r"(?s)<value><string>(.*?)</string>") {
        if let Some(c) = re.captures(body) {
            if let Some(m) = c.get(1) {
                return m.as_str().to_string();
            }
        }
    }
    body.trim().to_string()
}

/// 解析 XML-RPC fault：返回 (code, message)
fn xmlrpc_fault(body: &str) -> Option<(String, String)> {
    if !body.contains("<fault>") {
        return None;
    }
    let code = regex::Regex::new(r"<name>faultCode</name>\s*<value><(?:int|i4|string)>(-?\d+)</")
        .ok()
        .and_then(|re| re.captures(body))
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
        .unwrap_or_else(|| "1".to_string());
    let msg = regex::Regex::new(r"(?s)<name>faultString</name>\s*<value><string>(.*?)</string>")
        .ok()
        .and_then(|re| re.captures(body))
        .and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
        .unwrap_or_else(|| xmlrpc_message(body));
    Some((code, msg))
}

/// 打印 search 结果（每个 <struct> 一条）
fn print_search(body: &str) {
    let re = match regex::Regex::new(r"(?s)<name>([^<]+)</name>\s*<value><string>(.*?)</string>") {
        Ok(r) => r,
        Err(_) => return,
    };
    for chunk in body.split("</struct>") {
        let mut nm = String::new();
        let mut ver = String::new();
        let mut sum = String::new();
        for c in re.captures_iter(chunk) {
            let k = c.get(1).map(|m| m.as_str().to_string()).unwrap_or_default();
            let v = c.get(2).map(|m| m.as_str().to_string()).unwrap_or_default();
            match k.as_str() {
                "name" => nm = v,
                "version" => ver = v,
                "summary" => sum = v,
                _ => {}
            }
        }
        if !nm.is_empty() {
            println!("{nm} ({ver})  - {sum}");
        }
    }
}

fn cmd_search(c: &Cli, a: &SearchArgs) -> Result<i32> {
    let o = opts_of(c, &IdxArgs::default())?;
    if a.query.is_empty() {
        return Err(fail("Missing argument 'QUERY'"));
    }
    let base = a
        .index
        .clone()
        .or_else(|| o.cfg.get("global.index-url"))
        .unwrap_or_else(|| "https://pypi.org/simple".to_string());
    let root = base.trim_end_matches('/').to_string();
    let root = match root.strip_suffix("/simple") {
        Some(r) => r.trim_end_matches('/').to_string(),
        None => root,
    };
    let ep = format!("{root}/pypi");
    let q = a.query.join(" ");
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(o.timeout))
        .build();
    let resp = agent
        .post(&ep)
        .set("Content-Type", "text/xml")
        .set("User-Agent", &format!("rip/{VER}"))
        .send_string(&xmlrpc_body(&q));
    match resp {
        Ok(r) => {
            let txt = r.into_string().unwrap_or_default();
            if let Some((code, msg)) = xmlrpc_fault(&txt) {
                return Err(RipError::Msg(format!(
                    "ERROR: XMLRPC request failed [code: {code}]\n{msg}"
                )));
            }
            print_search(&txt);
            Ok(0)
        }
        Err(ureq::Error::Status(code, r)) => {
            let txt = r.into_string().unwrap_or_default();
            let msg = xmlrpc_message(&txt);
            Err(RipError::Msg(format!(
                "ERROR: XMLRPC request failed [code: {code}]\n{msg}"
            )))
        }
        Err(e) => Err(RipError::Http(format!("ERROR: XMLRPC request failed: {e}"))),
    }
}

// ---------------- lock ----------------

fn cmd_lock(c: &Cli, a: &LockArgs) -> Result<i32> {
    let e = boot(c, &a.idx, None, &TargetSpec::default())?;
    let ipaths = installed_paths(&e.info, None, false)?;
    let inst = metadata::list_installed(&ipaths)?;
    let (roots, _locs) = collect_inputs(&a.packages, &a.requirements, &[], &[])?;
    let opts = ResolveOptions {
        pre: a.pre,
        ignore_installed: true,
        only_binary: e.o.only_binary.clone(),
        no_binary: e.o.no_binary.clone(),
        quiet: e.o.quiet,
        ..Default::default()
    };
    let resv = make_resolver(&e, &inst, opts);
    set_req_ctx(&roots);
    let dists = match resv.resolve(&roots) {
        Ok(d) => d,
        Err(err) => return Err(resolve_fail(&resv, &roots, err)),
    };
    let ver: HashMap<String, String> = dists
        .iter()
        .map(|d| (d.name.clone(), d.version.clone()))
        .collect();
    let mk: HashMap<String, String> = roots
        .iter()
        .filter_map(|r| {
            r.marker
                .as_ref()
                .map(|m| (r.canonical_name.clone(), m.to_string()))
        })
        .collect();
    // 记录各包来自哪个索引：按 URL 前缀匹配，匹配不上退回主源；索引 URL 去掉凭据
    let bases: Vec<String> = std::iter::once(e.client.cfg().index_url.clone())
        .chain(e.client.cfg().extra_index_urls.iter().cloned())
        .filter(|u| u.starts_with("http"))
        .map(|u| lock::strip_creds(&u))
        .collect();
    let wdir = e.cache.wheel_dir();
    let mut rps: Vec<String> = Vec::new();
    let mut pkgs: Vec<lock::Pkg> = Vec::new();
    for rd in &dists {
        let mut deps: Vec<(String, Option<String>)> = Vec::new();
        let mut requires_python: Option<String> = None;
        let mut wheels: Vec<lock::FileEntry> = Vec::new();
        let mut sdist: Option<lock::FileEntry> = None;
        let mut index: Option<String> = None;
        if let Some(lnk) = &rd.link {
            let fe = file_entry(lnk);
            index = bases
                .iter()
                .find(|b| lnk.url.starts_with(b.as_str()))
                .or_else(|| bases.first())
                .cloned();
            if lnk.is_wheel() {
                wheels.push(fe);
                if let Ok(p) = e.client.download(lnk, &wdir) {
                    if let Ok((m, _)) = metadata::read_metadata_from_wheel(&p) {
                        requires_python = m.requires_python.clone();
                        for d in &m.requires_dist {
                            // 只记这个环境下真正生效的依赖（extra 未请求的不进锁）
                            let Ok(rq) = pep508::Requirement::parse(d) else {
                                continue;
                            };
                            if let Some(rm) = &rq.marker {
                                if !rm.evaluate(&e.menv) {
                                    continue;
                                }
                            }
                            deps.push((
                                rq.canonical_name.clone(),
                                ver.get(&rq.canonical_name).cloned(),
                            ));
                        }
                    }
                }
            } else if lnk.is_sdist() {
                sdist = Some(fe);
            }
        }
        deps.sort();
        deps.dedup();
        if let Some(rp) = &requires_python {
            rps.push(rp.clone());
        }
        pkgs.push(lock::Pkg {
            name: rd.name.clone(),
            version: Some(rd.version.clone()),
            marker: mk.get(&rd.name).cloned(),
            requires_python,
            index: index.clone(),
            deps,
            wheels,
            sdist,
        });
    }
    let doc = lock::Doc {
        created_by: format!("rip {VER}"),
        requires_python: lock::max_lower_bound(&rps),
        environments: vec![format!("sys_platform == '{}'", e.info.sys_platform)],
        pkgs,
    };
    std::fs::write(&a.output, doc.to_toml())
        .map_err(|e| fail(format!("Could not write {}: {e}", a.output.display())))?;
    println!("Wrote {}", a.output.display());
    Ok(0)
}

/// 候选文件转 pylock 的文件条目（URL 去凭据）
fn file_entry(l: &FileLink) -> lock::FileEntry {
    lock::FileEntry {
        name: l.filename.clone(),
        url: if l.url.is_empty() {
            None
        } else {
            Some(lock::strip_creds(&l.url))
        },
        hashes: l.hashes.clone(),
        size: l.size,
    }
}

// ---------------- hash ----------------

fn hash_file(p: &Path, algs: &[String]) -> Result<Vec<(String, String)>> {
    use sha2::{Digest, Sha256, Sha384, Sha512};
    let data =
        std::fs::read(p).map_err(|e| fail(format!("Could not read {}: {e}", p.display())))?;
    let mut out = Vec::new();
    for a in algs {
        let hx = match a.as_str() {
            "sha256" => hex::encode(Sha256::digest(&data)),
            "sha384" => hex::encode(Sha384::digest(&data)),
            "sha512" => hex::encode(Sha512::digest(&data)),
            _ => return Err(fail(format!("unsupported hash algorithm: {a}"))),
        };
        out.push((a.clone(), hx));
    }
    Ok(out)
}

fn hash_pair(hs: &[(String, String)]) -> String {
    hs.iter()
        .map(|(a, h)| format!("--hash={a}:{h}"))
        .collect::<Vec<_>>()
        .join("  ")
}

fn cmd_hash(a: &HashArgs) -> Result<i32> {
    let algs: Vec<String> = if a.algorithm.is_empty() {
        vec!["sha256".to_string()]
    } else {
        a.algorithm.iter().map(|s| s.to_ascii_lowercase()).collect()
    };
    for al in &algs {
        if !matches!(al.as_str(), "sha256" | "sha384" | "sha512") {
            return Err(fail(format!("unsupported hash algorithm: {al}")));
        }
    }
    for f in &a.files {
        let hs = hash_file(f, &algs)?;
        println!("{}:", f.display());
        println!("{}", hash_pair(&hs));
    }
    for rf in &a.requirements {
        let text = read_text(rf)?;
        for raw in text.lines() {
            let l = strip_line(raw);
            if l.is_empty() || l.starts_with('-') {
                continue;
            }
            match req_file_of(&l) {
                Some(p) => {
                    let hs = hash_file(&p, &algs)?;
                    println!("{l}  {}", hash_pair(&hs));
                }
                None => warn(&format!("no local file for '{l}'")),
            }
        }
    }
    Ok(0)
}

// ---------------- completion / debug / help ----------------

fn ps_script() -> String {
    let items: Vec<String> = CMDS.iter().map(|c| format!("'{c}'")).collect();
    format!(
        "Register-ArgumentCompleter -Native -CommandName rip -ScriptBlock {{\n    param($wordToComplete, $commandAst, $cursorPosition)\n    {}\n        | Where-Object {{ $_ -like \"$wordToComplete*\" }}\n        | ForEach-Object {{ [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_) }}\n}}\n",
        items.join(",")
    )
}

fn completion_text(a: &CompletionArgs) -> String {
    let names = CMDS.join(" ");
    if a.zsh {
        format!("#compdef rip\n_arguments '1: :({names})'\n")
    } else if a.fish {
        format!("complete -c rip -f -a \"{names}\"\n")
    } else if a.powershell {
        ps_script()
    } else {
        format!("complete -W \"{names}\" rip\n")
    }
}

fn cmd_completion(a: &CompletionArgs) -> Result<i32> {
    print!("{}", completion_text(a));
    Ok(0)
}

fn cmd_debug(c: &Cli, a: &DebugArgs) -> Result<i32> {
    let t = TargetSpec {
        plat: a.platform.clone(),
        py: a.python_version.clone(),
        imp: a.implementation.clone(),
        abi: a.abi.clone(),
    };
    let e = boot(c, &IdxArgs::default(), None, &t)?;
    println!("rip version: {VER}");
    println!(
        "Python version: {} ({})",
        e.info.version, e.info.sys_platform
    );
    println!("sys.executable: {}", e.info.executable);
    println!("sys.platform: {}", e.info.sys_platform);
    println!("sys.implementation:");
    println!("  name: {}", e.info.implementation);
    println!("platform.machine: {}", e.info.machine);
    println!("site-packages: {}", e.info.purelib);
    println!("platform: {}", e.info.platform);
    println!("soabi: {}", e.info.soabi.clone().unwrap_or_default());
    println!("ext_suffix: {}", e.info.ext_suffix);
    println!("in_venv: {}", e.info.in_venv);
    // -v 时列全部兼容 tag，格式对齐 pip debug --verbose
    if c.verbose > 0 {
        let all = e.tags.ranked();
        println!("Compatible tags: {}", all.len());
        for t in all {
            println!("  {}", t.as_str());
        }
    } else {
        let top: Vec<String> = e
            .tags
            .ranked()
            .iter()
            .take(10)
            .map(|t| t.as_str())
            .collect();
        println!("supported tags (top 10): {}", top.join(", "));
    }
    if a.list_installed {
        println!("--- installed ---");
        let paths = installed_paths(&e.info, None, false)?;
        let mut ds = metadata::list_installed(&paths)?;
        ds.sort_by(|x, y| x.name.cmp(&y.name));
        for d in ds {
            println!("{} {}", d.name, d.version);
        }
    }
    Ok(0)
}

fn cmd_help(a: &HelpArgs) -> Result<i32> {
    let mut cmd = Cli::command();
    match &a.command {
        None => {
            cmd.print_help().map_err(RipError::Io)?;
            println!();
        }
        Some(n) => match cmd.find_subcommand_mut(n) {
            Some(sc) => {
                sc.print_help().map_err(RipError::Io)?;
                println!();
            }
            None => return Err(fail(format!("unknown command \"{n}\""))),
        },
    }
    Ok(0)
}

// ---------------- mirror ----------------

/// 落盘并报告写入位置
fn save_store(st: &MirrorStore) -> Result<()> {
    st.save()?;
    println!("Writing to {}", MirrorStore::path()?.display());
    Ok(())
}

/// Note 列：只知成功/失败，没测过就是 -
fn note_of(m: &Mirror) -> String {
    match m.last_ok {
        Some(true) => "ok".to_string(),
        Some(false) => "fail".to_string(),
        None => "-".to_string(),
    }
}

fn is_default(st: &MirrorStore, m: &Mirror) -> bool {
    st.default
        .as_deref()
        .map(|d| d.eq_ignore_ascii_case(&m.name))
        .unwrap_or(false)
}

/// list 表格的表头与行
fn mirror_rows(st: &MirrorStore) -> (Vec<String>, Vec<Vec<String>>) {
    let headers: Vec<String> = [
        "Name", "URL", "Priority", "Enabled", "Last ms", "Note", "Default",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let rows: Vec<Vec<String>> = st
        .mirrors
        .iter()
        .map(|m| {
            vec![
                m.name.clone(),
                m.url.clone(),
                m.priority.to_string(),
                if m.enabled { "yes" } else { "no" }.to_string(),
                m.last_ms
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                note_of(m),
                if is_default(st, m) { "*" } else { "" }.to_string(),
            ]
        })
        .collect();
    (headers, rows)
}

/// mirror add 的 --trusted-host：裸给出或列出的 host 与镜像 host 一致时才标可信
fn mark_trusted(hosts: &[String], url: &str) -> bool {
    if hosts.is_empty() {
        return false;
    }
    let h = url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.to_string()));
    hosts.iter().any(|t| {
        let t = t.trim();
        t.is_empty()
            || h.as_deref()
                .map(|x| x.eq_ignore_ascii_case(t))
                .unwrap_or(false)
    })
}

/// 最快的源（全失败时 None）
fn fastest_of(r: &[MirrorSpeed]) -> Option<&MirrorSpeed> {
    r.iter()
        .filter(|s| s.ms.is_some())
        .min_by_key(|s| s.ms.unwrap_or(u64::MAX))
}

fn cmd_mirror(c: &Cli, a: &MirrorArgs) -> Result<i32> {
    let mut st = MirrorStore::load();
    match &a.cmd {
        None | Some(MirrorCmd::List(_)) => {
            if matches!(&a.cmd, Some(MirrorCmd::List(l)) if l.json) {
                println!("{}", serde_json::to_string_pretty(&st)?);
                return Ok(0);
            }
            let (h, r) = mirror_rows(&st);
            print!("{}", format_table(&h, &r));
        }
        Some(MirrorCmd::Add(x)) => {
            if st.get(&x.name).is_some() {
                return Err(fail(format!("mirror '{}' already exists", x.name)));
            }
            let m = Mirror {
                name: x.name.clone(),
                url: x.url.clone(),
                priority: x.priority,
                trusted_host: mark_trusted(&c.trusted_hosts, &x.url),
                ..Default::default()
            };
            st.add(m).map_err(|e| fail(e.to_string()))?;
            save_store(&st)?;
        }
        Some(MirrorCmd::Remove(x)) => {
            missing(&st, &x.name)?;
            st.remove(&x.name)?;
            save_store(&st)?;
        }
        Some(MirrorCmd::Enable(x)) => {
            missing(&st, &x.name)?;
            st.set_enabled(&x.name, true)?;
            save_store(&st)?;
        }
        Some(MirrorCmd::Disable(x)) => {
            missing(&st, &x.name)?;
            st.set_enabled(&x.name, false)?;
            save_store(&st)?;
        }
        Some(MirrorCmd::Use(x)) => {
            let real = match st.get(&x.name) {
                Some(m) => m.name.clone(),
                None => return Err(fail(format!("no such mirror: {}", x.name))),
            };
            st.default = Some(real);
            st.auto = true;
            st.set_enabled(&x.name, true)?;
            save_store(&st)?;
        }
        Some(MirrorCmd::Test(x)) => {
            let rounds = x.rounds.max(1);
            // --timeout 取全局那个；没给就当测速默认 6 秒
            let timeout = c.timeout.map(|t| t.round().max(1.0) as u64).unwrap_or(6);
            if let Some(n) = x.name.as_deref() {
                missing(&st, n)?;
            }
            let n = match x.name.as_deref() {
                Some(_) => 1,
                None => st.mirrors.iter().filter(|m| m.enabled).count(),
            };
            println!("Testing {n} mirrors (timeout {timeout}s, rounds {rounds})");
            let sp = st.speed_test(x.name.as_deref(), timeout, rounds)?;
            let headers: Vec<String> = ["Name", "URL", "ms", "Note"]
                .iter()
                .map(|s| s.to_string())
                .collect();
            let rows: Vec<Vec<String>> = sp
                .iter()
                .map(|s| {
                    vec![
                        s.name.clone(),
                        s.url.clone(),
                        s.ms.map(|v| v.to_string())
                            .unwrap_or_else(|| "-".to_string()),
                        s.note.clone(),
                    ]
                })
                .collect();
            print!("{}", format_table(&headers, &rows));
            match fastest_of(&sp) {
                Some(s) => println!("Fastest: {} ({} ms)", s.name, s.ms.unwrap_or(0)),
                None => println!("Fastest: none"),
            }
            save_store(&st)?;
        }
        Some(MirrorCmd::Current) => {
            println!("Default: {}", st.default.as_deref().unwrap_or("none"));
            println!("Auto:    {}", if st.auto { "on" } else { "off" });
            println!("Order:");
            for (i, m) in st.ordered(None).iter().enumerate() {
                println!("  {}. {:<9} {}", i + 1, m.name, m.url);
            }
        }
    }
    Ok(0)
}

/// 源不存在就报 pip 风格错误
fn missing(st: &MirrorStore, name: &str) -> Result<()> {
    if st.get(name).is_none() {
        return Err(fail(format!("no such mirror: {name}")));
    }
    Ok(())
}

// ---------------- 测试 ----------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::pep425::Tag;

    #[test]
    fn human_units() {
        assert_eq!(human(0), "0 bytes");
        assert_eq!(human(999), "999 bytes");
        assert_eq!(human(1000), "1.0 kB");
        assert_eq!(human(6000), "6.0 kB");
        assert_eq!(human(11_000), "11 kB");
        assert_eq!(human(1_500_000), "1.5 MB");
    }

    #[test]
    fn wrap_long_list() {
        let names: Vec<String> = (0..8).map(|i| format!("package-number-{i}")).collect();
        let s = wrap_names("Installing collected packages: ", &names);
        let lines: Vec<&str> = s.split('\n').collect();
        assert!(lines.len() > 1);
        assert!(lines[0].chars().count() <= 71);
        assert!(lines[1].starts_with("    "));
    }

    #[test]
    fn wheel_name_and_tag() {
        let (nm, disp, ver) = whl_nv("six-1.16.0-py2.py3-none-any.whl");
        assert_eq!(nm, "six");
        assert_eq!(disp, "six");
        assert_eq!(ver, "1.16.0");
        assert_eq!(
            tag_of_wheel("six-1.16.0-py2.py3-none-any.whl").unwrap(),
            "py2.py3-none-any"
        );
        assert_eq!(tag_of_wheel("six-1.16.0.tar.gz"), None);
    }

    #[test]
    fn ctrl_split() {
        let v = vec!["a,b".to_string(), ":all:".to_string(), "".to_string()];
        assert_eq!(split_ctrl(&v), vec!["a", "b", ":all:"]);
    }

    #[test]
    fn glob_pattern() {
        assert!(pat_match("six-*", "six-1.16.0-py3-none-any.whl"));
        assert!(pat_match("six", "six-1.16.0-py3-none-any.whl"));
        assert!(!pat_match("pytest*", "six-1.16.0-py3-none-any.whl"));
        assert!(pat_match("*none-any.whl", "six-1.16.0-py3-none-any.whl"));
    }

    #[test]
    fn sha256_of_bytes() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("abc.bin");
        std::fs::write(&p, b"abc").unwrap();
        let hs = hash_file(&p, &["sha256".to_string()]).unwrap();
        assert_eq!(
            hs[0].1,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(hash_file(&p, &["md5".to_string()]).is_err());
    }

    #[test]
    fn xmlrpc_request_shape() {
        let b = xmlrpc_body("six & co");
        assert!(b.contains("<methodName>search</methodName>"));
        assert!(b.contains("six &amp; co"));
        assert_eq!(
            xmlrpc_message("<value><string>bad thing</string></value>"),
            "bad thing"
        );
    }

    #[test]
    fn xmlrpc_fault_parsed() {
        let body = "<?xml version='1.0'?><methodResponse><fault><value><struct>\
<member><name>faultCode</name><value><int>-32500</int></value></member>\
<member><name>faultString</name><value><string>disabled</string></value></member>\
</struct></value></fault></methodResponse>";
        let (c, m) = xmlrpc_fault(body).unwrap();
        assert_eq!(c, "-32500");
        assert_eq!(m, "disabled");
        assert!(xmlrpc_fault("<methodResponse></methodResponse>").is_none());
    }

    #[test]
    fn mirror_pick_rules() {
        let st = MirrorStore::builtin();
        // 没给 -i：ordered() 首个当主源，其余进 extra
        let p = pick_index(&st, None, None, false, &[]).unwrap();
        assert_eq!(p.url, "https://pypi.org/simple");
        assert_eq!(p.main.as_deref(), Some("pypi"));
        assert_eq!(p.extras.len(), 5);
        // --mirror 强制该源当主源，它自己不重复进 extra
        let p2 = pick_index(&st, Some("tsinghua"), None, false, &[]).unwrap();
        assert_eq!(p2.url, "https://pypi.tuna.tsinghua.edu.cn/simple");
        assert_eq!(p2.main.as_deref(), Some("tsinghua"));
        assert!(!p2.extras.contains(&p2.url));
        assert!(pick_index(&st, Some("nope"), None, false, &[]).is_err());
        // 显式 -i：主源是裸 URL 不记名，镜像源全进 extra，用户 extra 排最后
        let p3 = pick_index(
            &st,
            None,
            Some("https://example.com/simple/"),
            false,
            &["https://u.example/simple".to_string()],
        )
        .unwrap();
        assert_eq!(p3.url, "https://example.com/simple");
        assert_eq!(p3.main, None);
        assert_eq!(p3.extras.len(), 7);
        assert_eq!(p3.extras.last().unwrap(), "https://u.example/simple");
        // --no-index：一个镜像源都不塞
        let p4 = pick_index(&st, None, None, true, &[]).unwrap();
        assert!(p4.url.is_empty() && p4.extras.is_empty() && p4.main.is_none());
        // auto=false：只用主源
        let mut off = MirrorStore::builtin();
        off.auto = false;
        let p5 = pick_index(&off, None, None, false, &[]).unwrap();
        assert!(p5.extras.is_empty());
        assert_eq!(p5.main.as_deref(), Some("pypi"));
        // trusted_host 的源把 host 带进 trusted
        let mut tr = MirrorStore::builtin();
        tr.mirrors[1].trusted_host = true;
        let p6 = pick_index(&tr, Some("tsinghua"), None, false, &[]).unwrap();
        assert_eq!(p6.trusted, vec!["pypi.tuna.tsinghua.edu.cn".to_string()]);
    }

    #[test]
    fn mirror_table_shape() {
        let mut st = MirrorStore::builtin();
        st.mirrors[0].last_ms = Some(3);
        st.mirrors[0].last_ok = Some(true);
        st.mirrors[1].last_ok = Some(false);
        let (h, r) = mirror_rows(&st);
        assert_eq!(h[0], "Name");
        assert_eq!(h[6], "Default");
        assert_eq!(r.len(), st.mirrors.len());
        assert_eq!(r[0][4], "3");
        assert_eq!(r[0][5], "ok");
        assert_eq!(r[0][6], "*");
        assert_eq!(r[1][4], "-");
        assert_eq!(r[1][5], "fail");
        assert_eq!(r[1][6], "");
        assert_eq!(format_table(&h, &r).lines().count(), r.len() + 2);
        let j = serde_json::to_string_pretty(&st).unwrap();
        assert!(j.contains("\"auto\": true"));
    }

    #[test]
    fn fastest_pick() {
        let r = vec![
            MirrorSpeed {
                name: "a".into(),
                url: "u".into(),
                ms: Some(50),
                ok: true,
                note: "ok".into(),
            },
            MirrorSpeed {
                name: "b".into(),
                url: "u".into(),
                ms: None,
                ok: false,
                note: "timeout".into(),
            },
            MirrorSpeed {
                name: "c".into(),
                url: "u".into(),
                ms: Some(10),
                ok: true,
                note: "ok".into(),
            },
        ];
        assert_eq!(fastest_of(&r).unwrap().name, "c");
        let bad = MirrorSpeed {
            name: "d".into(),
            url: "u".into(),
            ms: None,
            ok: false,
            note: "dns".into(),
        };
        assert!(fastest_of(&[bad]).is_none());
    }

    #[test]
    fn completion_lists_all_commands() {
        let t = completion_text(&CompletionArgs {
            bash: false,
            zsh: false,
            fish: false,
            powershell: false,
        });
        for c in CMDS {
            assert!(t.contains(c), "missing {c}");
        }
        let z = completion_text(&CompletionArgs {
            bash: false,
            zsh: true,
            fish: false,
            powershell: false,
        });
        assert!(z.starts_with("#compdef rip"));
        let p = completion_text(&CompletionArgs {
            bash: false,
            zsh: false,
            fish: false,
            powershell: true,
        });
        assert!(p.contains("Register-ArgumentCompleter"));
    }

    #[test]
    fn exclude_by_canonical_name() {
        let set: Vec<String> = ["Foo_Bar", "baz"]
            .iter()
            .map(|s| metadata::canonicalize_name(s))
            .collect();
        assert!(excluded(&set, "foo-bar"));
        assert!(excluded(&set, "FOO_BAR"));
        assert!(excluded(&set, "Baz"));
        assert!(!excluded(&set, "pip"));
        assert!(!excluded(&[], "pip"));
    }

    #[test]
    fn cache_abspath_rendering() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("wheels");
        std::fs::create_dir(&p).unwrap();
        let s = cache_path_line(CacheFormat::Abspath, &p);
        assert!(s.ends_with("wheels"));
        assert!(!s.starts_with(r"\\?\"));
        assert!(Path::new(&s).is_absolute());
        assert_eq!(
            cache_path_line(CacheFormat::Human, &p),
            p.display().to_string()
        );
        // 不存在的路径不做规范化，原样返回
        let miss = d.path().join("nope");
        assert_eq!(
            cache_path_line(CacheFormat::Abspath, &miss),
            miss.display().to_string()
        );
    }

    #[test]
    fn cache_format_selection() {
        use clap::Parser as _;
        let c = Cli::try_parse_from(["rip", "cache", "--format", "abspath", "dir"]).unwrap();
        assert!(matches!(&c.cmd, Cmd::Cache(a) if a.format == CacheFormat::Abspath));
        let c2 = Cli::try_parse_from(["rip", "cache", "info"]).unwrap();
        assert!(matches!(&c2.cmd, Cmd::Cache(a) if a.format == CacheFormat::Human));
        assert!(Cli::try_parse_from(["rip", "cache", "--format", "nope", "dir"]).is_err());
    }

    #[test]
    fn require_hashes_pins() {
        let ok = vec![Requirement::parse("six==1.16.0").unwrap()];
        assert!(check_hash_pins(&ok).is_ok());
        let bad = vec![
            Requirement::parse("six").unwrap(),
            Requirement::parse("requests>=2").unwrap(),
        ];
        assert_eq!(hash_pin_offenders(&bad).len(), 2);
        let e = check_hash_pins(&bad).unwrap_err().to_string();
        assert!(e.starts_with("ERROR: In --require-hashes mode"));
        assert!(e.contains("\n    six"));
        assert!(e.contains("\n    requests>=2"));
    }

    #[test]
    fn mirror_trusted_host_flag() {
        let url = "https://example.com/simple";
        assert!(mark_trusted(&[String::new()], url));
        assert!(mark_trusted(&["example.com".to_string()], url));
        assert!(!mark_trusted(&["other.com".to_string()], url));
        assert!(!mark_trusted(&[], url));
    }

    #[test]
    fn new_options_parse() {
        use clap::Parser as _;
        let cases: Vec<Vec<&str>> = vec![
            vec!["rip", "show", "--trusted-host", "example.com", "pip"],
            vec!["rip", "--trusted-host", "example.com", "check"],
            vec![
                "rip",
                "list",
                "--exclude",
                "pip",
                "--index-url",
                "https://pypi.org/simple",
                "--extra-index-url",
                "https://mirror/simple",
                "--find-links",
                "D:\\links",
                "--no-index",
            ],
            vec!["rip", "freeze", "--exclude", "pip", "--skip", "wheel"],
            vec!["rip", "config", "--editor", "cmd /c true", "--edit"],
            vec![
                "rip",
                "download",
                "--require-hashes",
                "--progress-bar",
                "raw",
                "-d",
                "D:\\dl",
                "six",
            ],
            vec![
                "rip",
                "wheel",
                "-c",
                "cons.txt",
                "-e",
                "D:\\proj",
                "--no-verify",
                "--build-option",
                "x",
                "--progress-bar",
                "off",
                "--require-hashes",
                "-C",
                "k=v",
                "-w",
                "D:\\wh",
                "six",
            ],
        ];
        for c in cases {
            Cli::try_parse_from(&c).unwrap_or_else(|e| panic!("{c:?}: {e}"));
        }
    }

    /// 本机解释器 fixture（cp312 / win_amd64）
    fn test_info() -> InterpInfo {
        InterpInfo {
            executable: "python".to_string(),
            version: "3.12.7".to_string(),
            major: 3,
            minor: 12,
            micro: 7,
            implementation: "cpython".to_string(),
            soabi: Some("cp312-win_amd64".to_string()),
            ext_suffix: ".cp312-win_amd64.pyd".to_string(),
            ext_suffixes: vec![".cp312-win_amd64.pyd".to_string()],
            platform: "win-amd64".to_string(),
            machine: "AMD64".to_string(),
            sys_platform: "win32".to_string(),
            os_name: "nt".to_string(),
            purelib: String::new(),
            platlib: String::new(),
            scripts: String::new(),
            include: String::new(),
            data: String::new(),
            prefix: String::new(),
            base_prefix: String::new(),
            in_venv: false,
            glibc: None,
            gil_disabled: false,
            debug: false,
            abiflags: String::new(),
            sys_path: Vec::new(),
            py_version_nodot: "312".to_string(),
        }
    }

    /// 不给目标限制时用本机 tag
    #[test]
    fn target_tags_default_is_local() {
        let ts = TargetSpec::default().tags(&test_info());
        assert!(ts.supports(&Tag::new("cp312", "cp312", "win_amd64")));
        assert!(!ts.supports(&Tag::new("cp38", "abi3", "manylinux2014_x86_64")));
    }

    /// --platform/--python-version 走与 install 同一套目标 tag：本机装不上的平台也能列
    #[test]
    fn target_tags_filter_by_platform() {
        let info = test_info();
        let tgt = TargetSpec {
            plat: Some("manylinux2014_x86_64".to_string()),
            py: Some("3.8".to_string()),
            ..Default::default()
        };
        let ts = tgt.tags(&info);
        assert!(ts.supports(&Tag::new("cp38", "abi3", "manylinux2014_x86_64")));
        assert!(ts.supports(&Tag::new("cp38", "cp38", "manylinux_2_17_x86_64")));
        assert!(ts.supports(&Tag::new("py3", "none", "any")));
        // 本机档位不再出现
        assert!(!ts.supports(&Tag::new("cp312", "cp312", "win_amd64")));
        assert!(!ts.supports(&Tag::new("cp39", "abi3", "manylinux2014_x86_64")));
    }

    #[test]
    fn glibc_parsing() {
        assert_eq!(glibc_of("manylinux1_x86_64"), Some((2, 5)));
        assert_eq!(glibc_of("manylinux2010_i686"), Some((2, 12)));
        assert_eq!(glibc_of("manylinux2014_aarch64"), Some((2, 17)));
        assert_eq!(glibc_of("manylinux_2_28_x86_64"), Some((2, 28)));
        assert_eq!(glibc_of("linux_x86_64"), None);
    }
}
