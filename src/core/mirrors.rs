// 多镜像源管理：命名源、优先级、测速、按优先级/延迟排序、故障转移
use crate::core::error::{Result, RipError};
use crate::diagwarn;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 测速请求头：PEP 691 JSON 优先，服务端不支持时回落 HTML
const ACCEPT: &str = "application/vnd.pypi.simple.v1+json, text/html;q=0.1";

/// 内置清单：名称 / simple 索引 URL / 优先级
const BUILTIN: [(&str, &str, i32); 6] = [
    ("pypi", "https://pypi.org/simple", 0),
    ("tsinghua", "https://pypi.tuna.tsinghua.edu.cn/simple", 10),
    ("aliyun", "https://mirrors.aliyun.com/pypi/simple", 10),
    ("ustc", "https://pypi.mirrors.ustc.edu.cn/simple", 20),
    (
        "tencent",
        "https://mirrors.cloud.tencent.com/pypi/simple",
        20,
    ),
    (
        "huawei",
        "https://repo.huaweicloud.com/repository/pypi/simple",
        30,
    ),
];

/// 请求用的 UA
pub fn user_agent() -> String {
    format!("rip/{}", env!("CARGO_PKG_VERSION"))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Mirror {
    pub name: String,
    pub url: String, // PEP 503 simple 索引，例如 https://pypi.org/simple
    #[serde(default)]
    pub priority: i32, // 越小越优先
    #[serde(default = "def_true")]
    pub enabled: bool,
    #[serde(default)]
    pub trusted_host: bool, // 允许 http / 自签证书
    #[serde(default)]
    pub last_ms: Option<u64>, // 最近一次测速（毫秒）
    #[serde(default)]
    pub last_ok: Option<bool>,
    #[serde(default)]
    pub last_check: Option<u64>, // 测得时间的 Unix 秒
}

impl Default for Mirror {
    /// 与 serde 默认一致：enabled=true
    fn default() -> Mirror {
        Mirror {
            name: String::new(),
            url: String::new(),
            priority: 0,
            enabled: true,
            trusted_host: false,
            last_ms: None,
            last_ok: None,
            last_check: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MirrorStore {
    #[serde(default)]
    pub default: Option<String>, // 默认源名
    #[serde(default = "def_true")]
    pub auto: bool, // 自动按优先级/延迟排序并故障转移
    #[serde(default)]
    pub mirrors: Vec<Mirror>,
}

impl Default for MirrorStore {
    fn default() -> MirrorStore {
        MirrorStore {
            default: None,
            auto: true,
            mirrors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct MirrorSpeed {
    pub name: String,
    pub url: String,
    pub ms: Option<u64>, // 成功时是耗时，失败为 None
    pub ok: bool,
    pub note: String, // ok / timeout / dns / connect / http 404 之类短词
}

fn def_true() -> bool {
    true
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 去掉首尾空白与尾部斜杠
fn norm_url(u: &str) -> String {
    u.trim().trim_end_matches('/').to_string()
}

/// 源名比较：忽略大小写与首尾空白
fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// 指定根目录下的 rip/mirrors.json
fn at(root: &Path) -> PathBuf {
    root.join("rip").join("mirrors.json")
}

/// 延迟排序：None 排最后
fn cmp_ms(a: Option<u64>, b: Option<u64>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// host 段，解析失败时退回整串
fn host_of(u: &str) -> String {
    url::Url::parse(u)
        .ok()
        .and_then(|x| x.host_str().map(|h| h.to_string()))
        .unwrap_or_else(|| u.to_string())
}

/// 配置路径解析（与 path() 分离，便于不碰进程环境做单测）
fn resolve_path(mir_file: Option<&str>, cfg_dir: Option<&str>) -> Result<PathBuf> {
    if let Some(f) = mir_file {
        if !f.trim().is_empty() {
            return Ok(PathBuf::from(f));
        }
    }
    if let Some(d) = cfg_dir {
        if !d.trim().is_empty() {
            return Ok(PathBuf::from(d).join("rip").join("mirrors.json"));
        }
    }
    let d = dirs::config_dir().ok_or_else(|| RipError::msg("cannot locate config dir"))?;
    Ok(d.join("rip").join("mirrors.json"))
}

impl MirrorStore {
    /// 读 <config_dir>/rip/mirrors.json；不存在时用内置默认值，不写盘
    pub fn load() -> MirrorStore {
        match Self::path() {
            Ok(p) => Self::read(&p),
            Err(_) => Self::builtin(),
        }
    }

    /// 测试用：从指定根目录读
    pub fn load_at(root: &Path) -> MirrorStore {
        Self::read(&at(root))
    }

    /// 配置文件路径：RIP_MIRRORS_FILE > RIP_CONFIG_DIR/rip/mirrors.json > <config_dir>/rip/mirrors.json
    /// （dirs::config_dir() 在 Windows 走 Known Folder API，不认 APPDATA，所以留了环境变量口子）
    pub fn path() -> Result<PathBuf> {
        let f = std::env::var("RIP_MIRRORS_FILE").ok();
        let d = std::env::var("RIP_CONFIG_DIR").ok();
        resolve_path(f.as_deref(), d.as_deref())
    }

    pub fn save(&self) -> Result<()> {
        self.write(&Self::path()?)
    }

    pub fn save_at(&self, root: &Path) -> Result<()> {
        self.write(&at(root))
    }

    /// 按名字找源（忽略大小写）
    pub fn get(&self, name: &str) -> Option<&Mirror> {
        self.mirrors.iter().find(|m| same_name(&m.name, name))
    }

    /// 加源；重名或名字/URL 为空报错
    pub fn add(&mut self, mut m: Mirror) -> Result<()> {
        m.name = m.name.trim().to_string();
        m.url = norm_url(&m.url);
        if m.name.is_empty() {
            return Err(RipError::msg("empty mirror name"));
        }
        if m.url.is_empty() {
            return Err(RipError::msg("empty mirror url"));
        }
        if self.get(&m.name).is_some() {
            return Err(RipError::msg(format!("mirror already exists: {}", m.name)));
        }
        self.mirrors.push(m);
        Ok(())
    }

    /// 删源；不存在报错，删掉的若是默认源则清空 default
    pub fn remove(&mut self, name: &str) -> Result<()> {
        let i = self
            .mirrors
            .iter()
            .position(|m| same_name(&m.name, name))
            .ok_or_else(|| RipError::msg(format!("no such mirror: {name}")))?;
        let m = self.mirrors.remove(i);
        if self
            .default
            .as_deref()
            .is_some_and(|d| same_name(d, &m.name))
        {
            self.default = None;
        }
        Ok(())
    }

    /// 开/关一个源；不存在报错
    pub fn set_enabled(&mut self, name: &str, on: bool) -> Result<()> {
        let m = self
            .mirrors
            .iter_mut()
            .find(|m| same_name(&m.name, name))
            .ok_or_else(|| RipError::msg(format!("no such mirror: {name}")))?;
        m.enabled = on;
        Ok(())
    }

    /// 记一次实际请求结果，供自动排序做故障转移
    pub fn mark(&mut self, name: &str, ok: bool, ms: Option<u64>) {
        if let Some(m) = self.mirrors.iter_mut().find(|m| same_name(&m.name, name)) {
            m.last_ok = Some(ok);
            m.last_check = Some(now_secs());
            if ok {
                if let Some(v) = ms {
                    m.last_ms = Some(v);
                }
            }
        }
    }

    /// 实际请求顺序：forced > default > 其它 enabled（priority 升序，再 last_ms 升序，None 最后，再 name）
    pub fn ordered(&self, forced: Option<&str>) -> Vec<Mirror> {
        let mut v: Vec<Mirror> = Vec::new();
        if let Some(f) = forced {
            if let Some(m) = self.get(f) {
                v.push(m.clone());
            }
        }
        if let Some(d) = self.default.as_deref() {
            if let Some(m) = self.get(d) {
                if m.enabled && !v.iter().any(|x| same_name(&x.name, &m.name)) {
                    v.push(m.clone());
                }
            }
        }
        let mut rest: Vec<&Mirror> = self
            .mirrors
            .iter()
            .filter(|m| m.enabled)
            .filter(|m| !v.iter().any(|x| same_name(&x.name, &m.name)))
            .collect();
        rest.sort_by(|a, b| {
            a.priority
                .cmp(&b.priority)
                .then_with(|| cmp_ms(a.last_ms, b.last_ms))
                .then_with(|| a.name.cmp(&b.name))
        });
        v.extend(rest.into_iter().cloned());
        v
    }

    /// 测速：name=None 时测全部 enabled；rounds 次取最小值
    pub fn speed_test(
        &mut self,
        name: Option<&str>,
        timeout: u64,
        rounds: usize,
    ) -> Result<Vec<MirrorSpeed>> {
        let rounds = rounds.max(1);
        let idx: Vec<usize> = match name {
            Some(n) => {
                let i = self
                    .mirrors
                    .iter()
                    .position(|m| same_name(&m.name, n))
                    .ok_or_else(|| RipError::msg(format!("no such mirror: {n}")))?;
                vec![i]
            }
            None => self
                .mirrors
                .iter()
                .enumerate()
                .filter(|(_, m)| m.enabled)
                .map(|(i, _)| i)
                .collect(),
        };
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(timeout.max(1)))
            .user_agent(&user_agent())
            .build();
        let t = now_secs();
        let mut out = Vec::new();
        for i in idx {
            let url = self.mirrors[i].url.clone();
            let mut best: Option<u64> = None;
            let mut fail = String::new();
            for _ in 0..rounds {
                let (ok, ms, n) = probe(&agent, &url);
                match (ok, ms) {
                    (true, Some(v)) => best = Some(best.map_or(v, |b| b.min(v))),
                    _ => {
                        if fail.is_empty() {
                            fail = n;
                        }
                    }
                }
            }
            let ok = best.is_some();
            let ms = best;
            let note = if ok {
                "ok".to_string()
            } else if fail.is_empty() {
                "fail".to_string()
            } else {
                fail
            };
            self.mirrors[i].last_ms = ms;
            self.mirrors[i].last_ok = Some(ok);
            self.mirrors[i].last_check = Some(t);
            out.push(MirrorSpeed {
                name: self.mirrors[i].name.clone(),
                url,
                ms,
                ok,
                note,
            });
        }
        Ok(out)
    }

    /// 内置清单 + default=pypi + auto=true
    pub fn builtin() -> MirrorStore {
        MirrorStore {
            default: Some("pypi".to_string()),
            auto: true,
            mirrors: BUILTIN
                .iter()
                .map(|(n, u, p)| Mirror {
                    name: n.to_string(),
                    url: u.to_string(),
                    priority: *p,
                    ..Default::default()
                })
                .collect(),
        }
    }

    /// 读盘；缺失或解析失败退回内置清单
    fn read(p: &Path) -> MirrorStore {
        let t = match std::fs::read_to_string(p) {
            Ok(t) => t,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    diagwarn!("WARNING: read {}: {e}", p.display());
                }
                return Self::builtin();
            }
        };
        match serde_json::from_str::<MirrorStore>(&t) {
            Ok(mut st) => {
                st.fix();
                st
            }
            Err(e) => {
                diagwarn!("WARNING: parse {}: {e}", p.display());
                Self::builtin()
            }
        }
    }

    /// URL 归一（去尾部斜杠）
    fn fix(&mut self) {
        for m in &mut self.mirrors {
            m.url = norm_url(&m.url);
        }
    }

    /// 建目录 + 缩进 2 + 结尾换行，先写 .tmp 再 rename
    fn write(&self, p: &Path) -> Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        let mut s = serde_json::to_string_pretty(self)?;
        s.push('\n');
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, s)?;
        std::fs::rename(&tmp, p)?;
        Ok(())
    }
}

/// 按名字找源；也接受直接给 URL（此时构造一个临时 Mirror 返回）
pub fn resolve(source: &MirrorStore, name_or_url: &str) -> Option<Mirror> {
    let s = name_or_url.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(m) = source.get(s) {
        return Some(m.clone());
    }
    if !(s.starts_with("http://") || s.starts_with("https://")) {
        return None;
    }
    let u = norm_url(s);
    Some(Mirror {
        name: host_of(&u),
        url: u,
        ..Default::default()
    })
}

/// 发一次 GET <url>/six/ 测速，返回 (是否成功, 耗时毫秒, 短标记)
fn probe(agent: &ureq::Agent, url: &str) -> (bool, Option<u64>, String) {
    let full = format!("{url}/six/");
    let t0 = Instant::now();
    let r = match agent.get(&full).set("Accept", ACCEPT).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(code, _)) => return (false, None, format!("http {code}")),
        Err(ureq::Error::Transport(t)) => return (false, None, why(&t)),
    };
    let mut buf = Vec::new();
    if r.into_reader().read_to_end(&mut buf).is_err() {
        return (false, None, "parse".to_string());
    }
    if buf.is_empty() {
        return (false, None, "empty".to_string());
    }
    (
        true,
        Some(t0.elapsed().as_millis() as u64),
        "ok".to_string(),
    )
}

/// 传输层错误归成短标记
fn why(t: &ureq::Transport) -> String {
    let m = t.to_string().to_ascii_lowercase();
    if m.contains("timed out") || m.contains("timeout") {
        return "timeout".to_string();
    }
    if m.contains("tls") || m.contains("certificate") || m.contains("handshake") {
        return "tls".to_string();
    }
    match t.kind() {
        ureq::ErrorKind::Dns => "dns",
        ureq::ErrorKind::InvalidUrl | ureq::ErrorKind::UnknownScheme => "url",
        ureq::ErrorKind::TooManyRedirects => "redirect",
        _ => "connect",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(n: &str, prio: i32, ms: Option<u64>, en: bool) -> Mirror {
        Mirror {
            name: n.into(),
            url: format!("https://{n}.example/simple"),
            priority: prio,
            enabled: en,
            last_ms: ms,
            ..Default::default()
        }
    }

    fn names(v: Vec<Mirror>) -> Vec<String> {
        v.into_iter().map(|m| m.name).collect()
    }

    #[test]
    fn json_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let mut st = MirrorStore::builtin();
        st.default = None;
        st.mirrors[0].last_ms = Some(123);
        st.mirrors[0].last_ok = Some(true);
        st.mirrors[1].last_check = Some(1_700_000_000);
        st.save_at(d.path()).unwrap();
        let p = d.path().join("rip").join("mirrors.json");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.ends_with("}\n"));
        assert!(t.contains("\n  \"default\""));
        assert!(!p.with_extension("json.tmp").exists());
        let st2 = MirrorStore::load_at(d.path());
        assert_eq!(st2.default, None);
        assert!(st2.auto);
        assert_eq!(st2.mirrors.len(), st.mirrors.len());
        assert_eq!(st2.mirrors[0].name, "pypi");
        assert_eq!(st2.mirrors[0].last_ms, Some(123));
        assert_eq!(st2.mirrors[0].last_ok, Some(true));
        assert_eq!(st2.mirrors[1].last_ms, None);
        assert_eq!(st2.mirrors[1].last_check, Some(1_700_000_000));
        assert!(st2.mirrors[0].enabled);
    }

    #[test]
    fn add_remove_enable() {
        let mut st = MirrorStore {
            default: Some("a".into()),
            ..Default::default()
        };
        st.add(Mirror {
            name: " a ".into(),
            url: "https://a.example/simple/".into(),
            priority: 7,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(st.get("a").unwrap().url, "https://a.example/simple");
        assert_eq!(st.get("A").unwrap().priority, 7);
        assert!(st
            .add(Mirror {
                name: "A".into(),
                url: "https://b.example/simple".into(),
                ..Default::default()
            })
            .is_err());
        st.add(Mirror {
            name: "b".into(),
            url: "https://b.example/simple".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(st.add(mk("", 0, None, true)).is_err());
        assert!(st
            .add(Mirror {
                name: "c".into(),
                url: "   ".into(),
                ..Default::default()
            })
            .is_err());
        st.set_enabled("b", false).unwrap();
        assert!(!st.get("b").unwrap().enabled);
        assert!(st.set_enabled("nope", false).is_err());
        assert!(st.remove("nope").is_err());
        st.remove("a").unwrap();
        assert!(st.get("a").is_none());
        assert_eq!(st.default, None);
        st.remove("b").unwrap();
        assert!(st.mirrors.is_empty());
    }

    #[test]
    fn ordered_rules() {
        let mut st = MirrorStore {
            default: Some("d".into()),
            mirrors: vec![
                mk("a", 1, None, true),
                mk("b", 1, Some(30), true),
                mk("c", 1, Some(10), true),
                mk("d", 5, Some(50), true),
                mk("e", 0, Some(5), false),
                mk("f", 2, None, true),
            ],
            ..Default::default()
        };
        assert_eq!(names(st.ordered(None)), ["d", "c", "b", "a", "f"]);
        assert_eq!(names(st.ordered(Some("f"))), ["f", "d", "c", "b", "a"]);
        assert_eq!(names(st.ordered(Some("zzz"))), ["d", "c", "b", "a", "f"]);
        assert_eq!(names(st.ordered(Some("e"))), ["e", "d", "c", "b", "a", "f"]);
        st.set_enabled("e", true).unwrap();
        assert_eq!(names(st.ordered(None)), ["d", "e", "c", "b", "a", "f"]);
        // 无默认源时全部按 priority/last_ms 排
        let mut no_def = MirrorStore {
            mirrors: st.mirrors.clone(),
            ..Default::default()
        };
        assert_eq!(names(no_def.ordered(None)), ["e", "c", "b", "a", "f", "d"]);
        no_def.mark("a", true, Some(1));
        assert_eq!(names(no_def.ordered(None)), ["e", "a", "c", "b", "f", "d"]);
    }

    #[test]
    fn resolve_name_or_url() {
        let st = MirrorStore::builtin();
        assert_eq!(resolve(&st, "pypi").unwrap().name, "pypi");
        assert_eq!(resolve(&st, "PyPI").unwrap().url, "https://pypi.org/simple");
        let t = resolve(&st, "https://example.com/simple/").unwrap();
        assert_eq!(t.name, "example.com");
        assert_eq!(t.url, "https://example.com/simple");
        assert!(t.enabled);
        assert_eq!(
            resolve(&st, "http://127.0.0.1:8080/simple").unwrap().name,
            "127.0.0.1"
        );
        assert!(resolve(&st, "nope").is_none());
        assert!(resolve(&st, "").is_none());
    }

    #[test]
    fn builtin_and_serde_default() {
        let b = MirrorStore::builtin();
        assert!(b.mirrors.len() >= 6);
        assert_eq!(b.default.as_deref(), Some("pypi"));
        assert!(b.auto);
        for m in &b.mirrors {
            assert!(m.enabled);
            assert!(!m.trusted_host);
            assert!(m.last_ms.is_none());
            assert!(!m.url.ends_with('/'));
        }
        assert_eq!(b.get("pypi").unwrap().priority, 0);
        assert_eq!(b.get("huawei").unwrap().priority, 30);
        let mut n: Vec<String> = b.mirrors.iter().map(|m| m.name.to_lowercase()).collect();
        n.sort();
        n.dedup();
        assert_eq!(n.len(), b.mirrors.len());
        let st: MirrorStore = serde_json::from_str("{}").unwrap();
        assert!(st.auto);
        assert!(st.default.is_none());
        assert!(st.mirrors.is_empty());
        let m: Mirror =
            serde_json::from_str(r#"{"name":"x","url":"https://x.example/simple"}"#).unwrap();
        assert!(m.enabled);
        assert_eq!(m.priority, 0);
        assert!(m.last_ok.is_none());
        assert!(MirrorStore::default().auto);
        assert!(Mirror::default().enabled);
    }

    #[test]
    fn load_fallback() {
        let d = tempfile::tempdir().unwrap();
        let st = MirrorStore::load_at(d.path());
        assert_eq!(st.mirrors.len(), MirrorStore::builtin().mirrors.len());
        assert_eq!(st.default.as_deref(), Some("pypi"));
        assert!(!d.path().join("rip").join("mirrors.json").exists());
        std::fs::create_dir_all(d.path().join("rip")).unwrap();
        std::fs::write(d.path().join("rip").join("mirrors.json"), "{ not json").unwrap();
        let st2 = MirrorStore::load_at(d.path());
        assert_eq!(st2.mirrors.len(), MirrorStore::builtin().mirrors.len());
        assert!(st2.auto);
    }

    #[test]
    #[ignore]
    fn net_speed() {
        let mut st = MirrorStore::builtin();
        let r = st.speed_test(None, 6, 2).unwrap();
        for s in &r {
            println!("{:<9} ok={:<5} ms={:?} {}", s.name, s.ok, s.ms, s.note);
        }
        assert_eq!(r.len(), 6);
        assert!(st.mirrors.iter().all(|m| m.last_check.is_some()));
    }

    #[test]
    fn path_env_override() {
        // RIP_MIRRORS_FILE 直接给整条路径
        assert_eq!(
            resolve_path(Some("/tmp/m.json"), None).unwrap(),
            PathBuf::from("/tmp/m.json")
        );
        // RIP_CONFIG_DIR 给目录
        assert_eq!(
            resolve_path(None, Some("/tmp/cfg")).unwrap(),
            PathBuf::from("/tmp/cfg").join("rip").join("mirrors.json")
        );
        // 空串/空白视为未设置
        assert!(resolve_path(Some("  "), Some("/tmp/cfg2"))
            .unwrap()
            .ends_with("mirrors.json"));
        // 都不给落到系统 config_dir，且文件名正确
        let p = resolve_path(None, None).unwrap();
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "mirrors.json");
        assert_eq!(
            p.parent().unwrap().file_name().unwrap().to_string_lossy(),
            "rip"
        );
    }
}
