// --keyring-provider：索引要求认证时用 keyring CLI 取凭据
// 不引依赖，全部走 subprocess；凭据经 URL userinfo 交给 ureq 转成 Basic 头
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::core::error::{Result, RipError};
use crate::core::index::{Cache, IndexClient, IndexConfig};

/// --keyring-provider 的取值
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Auto,
    Disabled,
    Subprocess,
    Import,
}

impl Provider {
    /// 解析取值；未知值返回 None（调用方决定怎么警告）
    pub fn parse(s: &str) -> Option<Provider> {
        match s {
            "auto" => Some(Provider::Auto),
            "disabled" => Some(Provider::Disabled),
            "subprocess" => Some(Provider::Subprocess),
            "import" => Some(Provider::Import),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Auto => "auto",
            Provider::Disabled => "disabled",
            Provider::Subprocess => "subprocess",
            Provider::Import => "import",
        }
    }

    /// 是否允许查 keyring；pip 在 --no-input 下只在显式指定提供者时才查
    pub fn active(self, no_input: bool) -> bool {
        match self {
            Provider::Disabled => false,
            Provider::Auto => !no_input,
            Provider::Subprocess | Provider::Import => true,
        }
    }
}

/// 是否必须走 keyring（取不到就报错，不静默降级）
pub fn strict(p: Provider) -> bool {
    matches!(p, Provider::Subprocess | Provider::Import)
}

/// 按 PATHEXT 在 PATH 里找可执行文件
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let mut exts: Vec<String> = vec![String::new()];
    if cfg!(windows) {
        let pe = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
        for e in pe.split(';') {
            if !e.trim().is_empty() {
                exts.push(e.trim().to_ascii_lowercase());
            }
        }
    }
    for dir in std::env::split_paths(&path) {
        for e in &exts {
            let c = if e.is_empty() {
                dir.join(name)
            } else {
                dir.join(format!("{name}{e}"))
            };
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

/// keyring CLI 路径；没装返回 None
pub fn cli() -> Option<PathBuf> {
    which("keyring")
}

/// 组命令行；Windows 的 .cmd/.bat 必须经 cmd /c 启动
pub fn command_for(exe: &Path, args: &[&str]) -> (String, Vec<String>) {
    let ext = exe
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if cfg!(windows) && (ext == "cmd" || ext == "bat") {
        let sh = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string());
        let mut v: Vec<String> = vec![
            "/d".to_string(),
            "/c".to_string(),
            exe.to_string_lossy().into_owned(),
        ];
        v.extend(args.iter().map(|a| a.to_string()));
        (sh, v)
    } else {
        (
            exe.to_string_lossy().into_owned(),
            args.iter().map(|a| a.to_string()).collect(),
        )
    }
}

/// 执行 `keyring get <service> <username>`；非 0 退出或无输出都算取不到
pub fn get_password(exe: &Path, service: &str, user: &str) -> Option<String> {
    let (prog, args) = command_for(exe, &["get", service, user]);
    let out = Command::new(prog)
        .args(args)
        .env("PYTHONIOENCODING", "utf-8")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let t = String::from_utf8_lossy(&out.stdout);
    let t = t.trim_end_matches(['\n', '\r']).to_string();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// 用户名：URL userinfo > RIP_KEYRING_USERNAME > PIP_KEYRING_USERNAME > __token__
pub fn username_for(url: &str) -> String {
    username_for_env(url, &|k| std::env::var(k).ok())
}

/// 同上，但取值来源可替换：单测用本地映射，不依赖进程环境
pub fn username_for_env(url: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    if let Ok(u) = url::Url::parse(url) {
        if !u.username().is_empty() {
            return u.username().to_string();
        }
    }
    for k in ["RIP_KEYRING_USERNAME", "PIP_KEYRING_USERNAME"] {
        if let Some(v) = get(k) {
            if !v.is_empty() {
                return v;
            }
        }
    }
    "__token__".to_string()
}

/// keyring 服务名：先去凭据补尾斜杠的索引 URL，再退到 netloc（与 pip 的两次尝试一致）
pub fn service_names(url: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let Ok(u) = url::Url::parse(url) else {
        return vec![url.to_string()];
    };
    let mut bare = u.clone();
    let _ = bare.set_username("");
    let _ = bare.set_password(None);
    let s = bare.to_string();
    v.push(format!("{}/", s.trim_end_matches('/')));
    if let Some(h) = u.host_str() {
        // IPv6 在 netloc 里带方括号
        let h = if h.contains(':') {
            format!("[{h}]")
        } else {
            h.to_string()
        };
        let netloc = match u.port() {
            Some(p) => format!("{h}:{p}"),
            None => h,
        };
        if !v.contains(&netloc) {
            v.push(netloc);
        }
    }
    v
}

/// 把凭据写进 URL；ureq 会把 userinfo 转成 Authorization: Basic
pub fn with_creds(url: &str, user: &str, pass: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            if u.set_username(user).is_err() {
                return url.to_string();
            }
            if u.set_password(Some(pass)).is_err() {
                return url.to_string();
            }
            u.to_string()
        }
        Err(_) => url.to_string(),
    }
}

/// URL 里是否已有密码（只有用户名时仍要走 keyring 取密码，与 pip 一致）
fn has_password(url: &str) -> bool {
    match url::Url::parse(url) {
        Ok(u) => u.password().is_some(),
        Err(_) => false,
    }
}

/// 从 `ERROR: ... returned status 401` 里取回状态码
fn auth_status(msg: &str) -> Option<u16> {
    let t = msg.split("returned status ").nth(1)?;
    t.split_whitespace().next()?.parse::<u16>().ok()
}

/// 探测索引是否要求认证（401/403）；其它错误一律当作不需要
fn needs_auth(c: &IndexClient, base: &str) -> bool {
    let url = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    match c.fetch_bytes(&url) {
        Ok(_) => false,
        Err(e) => matches!(auth_status(&e.to_string()), Some(401) | Some(403)),
    }
}

/// 需要认证时取凭据并写回索引 URL；strict 提供者取不到直接报错
pub fn apply(cfg: &mut IndexConfig, p: Provider, no_input: bool, cache: Cache) -> Result<()> {
    if !p.active(no_input) {
        return Ok(());
    }
    let mut targets: Vec<String> = Vec::new();
    if !cfg.index_url.trim().is_empty() {
        targets.push(cfg.index_url.clone());
    }
    targets.extend(cfg.extra_index_urls.iter().cloned());
    if targets.is_empty() {
        return Ok(());
    }
    let probe = IndexClient::with_cache(cfg.clone(), cache);
    let mut cli_path: Option<PathBuf> = None;
    for base in targets {
        let base = base.trim().to_string();
        if !(base.starts_with("http://") || base.starts_with("https://")) || has_password(&base) {
            continue;
        }
        if !needs_auth(&probe, &base) {
            continue;
        }
        if cli_path.is_none() {
            cli_path = cli();
        }
        let Some(exe) = cli_path.as_ref() else {
            if strict(p) {
                return Err(RipError::msg(format!(
                    "ERROR: --keyring-provider {} requires a `keyring` executable on PATH",
                    p.as_str()
                )));
            }
            warn("keyring executable not found on PATH; credentials cannot be looked up");
            continue;
        };
        let user = username_for(&base);
        let pw = service_names(&base)
            .iter()
            .find_map(|s| get_password(exe, s, &user));
        match pw {
            Some(pw) => {
                let u = with_creds(&base, &user, &pw);
                if cfg.index_url.trim() == base {
                    cfg.index_url = u;
                } else if let Some(slot) =
                    cfg.extra_index_urls.iter_mut().find(|x| x.trim() == base)
                {
                    *slot = u;
                }
            }
            None => {
                if strict(p) {
                    return Err(RipError::msg(format!(
                        "ERROR: no credentials for {base} in keyring (user {user})"
                    )));
                }
                warn(&format!("no credentials for {base} in keyring"));
            }
        }
    }
    Ok(())
}

fn warn(s: &str) {
    eprintln!("WARNING: {s}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_parse_and_active() {
        assert_eq!(Provider::parse("auto"), Some(Provider::Auto));
        assert_eq!(Provider::parse("disabled"), Some(Provider::Disabled));
        assert_eq!(Provider::parse("subprocess"), Some(Provider::Subprocess));
        assert_eq!(Provider::parse("import"), Some(Provider::Import));
        assert_eq!(Provider::parse("keyring"), None);
        // --no-input 下只有显式提供者才查 keyring
        assert!(Provider::Auto.active(false));
        assert!(!Provider::Auto.active(true));
        assert!(Provider::Subprocess.active(true));
        assert!(!Provider::Disabled.active(false));
        assert!(strict(Provider::Import));
        assert!(!strict(Provider::Auto));
    }

    #[test]
    fn username_selection() {
        let f = |env: &[(&str, &str)], url: &str| {
            let m: std::collections::HashMap<String, String> = env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            username_for_env(url, &|k: &str| m.get(k).cloned())
        };
        assert_eq!(f(&[], "https://pypi.org/simple"), "__token__");
        assert_eq!(f(&[], "https://token@x.test/simple"), "token");
        assert_eq!(
            f(
                &[("PIP_KEYRING_USERNAME", "pipuser")],
                "https://x.test/simple"
            ),
            "pipuser"
        );
        assert_eq!(
            f(
                &[
                    ("PIP_KEYRING_USERNAME", "pipuser"),
                    ("RIP_KEYRING_USERNAME", "ripuser")
                ],
                "https://x.test/simple"
            ),
            "ripuser"
        );
        // URL userinfo 优先于环境变量
        assert_eq!(
            f(
                &[("RIP_KEYRING_USERNAME", "ripuser")],
                "https://urluser@x.test/simple"
            ),
            "urluser"
        );
    }

    #[test]
    fn service_names_and_creds() {
        // 服务名去掉凭据并补尾斜杠（与 pip 一致）
        assert_eq!(
            service_names("http://127.0.0.1:8000/simple"),
            vec![
                "http://127.0.0.1:8000/simple/".to_string(),
                "127.0.0.1:8000".to_string()
            ]
        );
        assert_eq!(
            service_names("http://demo@127.0.0.1:8000/simple"),
            vec![
                "http://127.0.0.1:8000/simple/".to_string(),
                "127.0.0.1:8000".to_string()
            ]
        );
        assert_eq!(
            service_names("https://pypi.org/simple/"),
            vec![
                "https://pypi.org/simple/".to_string(),
                "pypi.org".to_string()
            ]
        );
        assert_eq!(
            with_creds("http://h:8000/simple", "u", "pw"),
            "http://u:pw@h:8000/simple"
        );
        assert!(!has_password("http://h/simple"));
        assert!(!has_password("http://u@h/simple"));
        assert!(has_password("http://u:pw@h/simple"));
        assert_eq!(
            auth_status("ERROR: http://h/ returned status 401"),
            Some(401)
        );
        assert_eq!(
            auth_status("ERROR: http://h/ returned status 403"),
            Some(403)
        );
        assert_eq!(auth_status("ERROR: connection reset"), None);
    }

    #[test]
    fn command_assembly() {
        let (p, a) = command_for(Path::new("/usr/bin/keyring"), &["get", "svc", "usr"]);
        if cfg!(windows) {
            assert!(p.ends_with("keyring"));
        } else {
            assert_eq!(p, "/usr/bin/keyring");
        }
        assert_eq!(a, vec!["get", "svc", "usr"]);
        let (p2, a2) = command_for(Path::new("C:\\bin\\keyring.cmd"), &["get", "svc"]);
        if cfg!(windows) {
            assert!(p2.to_ascii_lowercase().ends_with("cmd.exe"));
            assert_eq!(a2[0], "/d");
            assert_eq!(a2[1], "/c");
            assert_eq!(a2[2], "C:\\bin\\keyring.cmd");
        } else {
            assert_eq!(p2, "C:\\bin\\keyring.cmd");
            assert_eq!(a2, vec!["get", "svc"]);
        }
    }
}
