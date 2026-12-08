// pip 配置读取：global/user/site 三级 INI + 环境变量 + 命令行覆盖
use crate::core::error::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    User,
    Site,
}

impl Scope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Scope::Global => "global",
            Scope::User => "user",
            Scope::Site => "site",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    /// 低优先级在前：global < user < site < env < cli
    entries: Vec<(String, String, Option<Scope>)>,
}

fn cfg_files() -> Vec<(Scope, PathBuf)> {
    let mut v = Vec::new();
    if cfg!(windows) {
        if let Ok(pd) = std::env::var("PROGRAMDATA") {
            v.push((Scope::Global, PathBuf::from(pd).join("pip").join("pip.ini")));
        }
        if let Ok(ad) = std::env::var("APPDATA") {
            v.push((Scope::User, PathBuf::from(ad).join("pip").join("pip.ini")));
        }
    } else {
        v.push((Scope::Global, PathBuf::from("/etc/pip.conf")));
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            v.push((Scope::User, PathBuf::from(xdg).join("pip").join("pip.conf")));
        } else if let Some(h) = dirs::home_dir() {
            v.push((
                Scope::User,
                h.join(".config").join("pip").join("pip.conf"),
            ));
        }
    }
    v
}

/// 用户级配置文件路径（config --user 用）
pub fn user_config_file() -> PathBuf {
    cfg_files()
        .into_iter()
        .rev()
        .find(|(s, _)| *s == Scope::User)
        .map(|(_, p)| p)
        .unwrap_or_else(|| PathBuf::from("pip.conf"))
}

pub fn parse_ini(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut section = String::from("global");
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if let Some(eq) = line.find('=') {
            let k = line[..eq].trim().to_ascii_lowercase();
            let v = line[eq + 1..].trim().to_string();
            if !k.is_empty() {
                out.push((format!("{section}.{k}"), v));
            }
        } else if let Some(colon) = line.find(':') {
            let k = line[..colon].trim().to_ascii_lowercase();
            let v = line[colon + 1..].trim().to_string();
            if !k.is_empty() {
                out.push((format!("{section}.{k}"), v));
            }
        }
    }
    out
}

impl Config {
    pub fn load(extra_file: Option<&Path>, isolated: bool) -> Config {
        let mut c = Config::default();
        if isolated {
            return c;
        }
        for (scope, p) in cfg_files() {
            if let Ok(t) = std::fs::read_to_string(&p) {
                for (k, v) in parse_ini(&t) {
                    c.entries.push((k, v, Some(scope)));
                }
            }
        }
        if let Some(f) = extra_file {
            if let Ok(t) = std::fs::read_to_string(f) {
                for (k, v) in parse_ini(&t) {
                    c.entries.push((k, v, Some(Scope::Site)));
                }
            }
        }
        // 环境变量 PIP_<CMD>_<OPT> / RIP_<CMD>_<OPT>
        let mut envs: Vec<(String, String)> = Vec::new();
        for (k, v) in std::env::vars() {
            let low = k.to_ascii_lowercase();
            let rest = if let Some(r) = low.strip_prefix("pip_") {
                r.to_string()
            } else if let Some(r) = low.strip_prefix("rip_") {
                r.to_string()
            } else {
                continue;
            };
            if rest == "cache_dir" {
                continue;
            }
            envs.push((rest, v));
        }
        envs.sort();
        for (rest, v) in envs {
            // PIP_INDEX_URL -> global.index-url；PIP_INSTALL_UPGRADE -> install.upgrade
            let (cmd, opt) = match rest.split_once('_') {
                Some((a, b))
                    if matches!(
                        a,
                        "install"
                            | "uninstall"
                            | "list"
                            | "show"
                            | "freeze"
                            | "download"
                            | "wheel"
                            | "cache"
                            | "config"
                            | "check"
                            | "search"
                            | "index"
                            | "debug"
                            | "hash"
                    ) =>
                {
                    (a.to_string(), b.to_string())
                }
                _ => ("global".to_string(), rest.clone()),
            };
            let opt = opt.replace('_', "-");
            // 布尔类环境变量的空值表示 false
            if v.is_empty() && is_flag(&opt) {
                continue;
            }
            c.entries.push((format!("{cmd}.{opt}"), v, None));
        }
        c
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v, _)| v.clone())
    }

    /// 多值键（extra-index-url）按出现顺序返回全部
    pub fn get_all(&self, key: &str) -> Vec<String> {
        let mut v: Vec<String> = self
            .entries
            .iter()
            .filter(|(k, _, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v, _)| v.clone())
            .collect();
        v.retain(|s| !s.is_empty());
        v
    }

    pub fn bool_of(&self, key: &str) -> Option<bool> {
        self.get(key).map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !matches!(v.as_str(), "" | "0" | "false" | "no" | "off" | "none")
        })
    }

    pub fn list(&self) -> Vec<(String, String, String)> {
        let mut m: HashMap<String, (String, String)> = HashMap::new();
        for (k, v, s) in &self.entries {
            let scope = s.map(|x| x.as_str().to_string()).unwrap_or_else(|| {
                if k.starts_with("global.") {
                    "env".into()
                } else {
                    "env".into()
                }
            });
            m.insert(k.clone(), (v.clone(), scope));
        }
        let mut v: Vec<(String, String, String)> = m
            .into_iter()
            .map(|(k, (val, s))| (k, val, s))
            .collect();
        v.sort();
        v
    }

    pub fn push(&mut self, key: &str, value: &str) {
        self.entries.push((key.to_string(), value.to_string(), None));
    }
}

fn is_flag(opt: &str) -> bool {
    matches!(
        opt,
        "no-cache-dir"
            | "user"
            | "upgrade"
            | "pre"
            | "no-deps"
            | "force-reinstall"
            | "ignore-installed"
            | "require-virtualenv"
            | "no-index"
            | "isolated"
            | "disable-pip-version-check"
    )
}

pub fn read_file(path: &Path) -> Vec<(String, String)> {
    std::fs::read_to_string(path)
        .map(|t| parse_ini(&t))
        .unwrap_or_default()
}

pub fn write_file(path: &Path, entries: &[(String, String)]) -> Result<()> {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut secs: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (k, v) in entries {
        let (sec, key) = match k.split_once('.') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => ("global".to_string(), k.clone()),
        };
        match secs.iter_mut().find(|(s, _)| *s == sec) {
            Some((_, list)) => list.push((key, v.clone())),
            None => secs.push((sec, vec![(key, v.clone())])),
        }
    }
    let mut out = String::new();
    for (sec, list) in secs {
        out.push_str(&format!("[{sec}]\n"));
        for (k, v) in list {
            out.push_str(&format!("{k} = {v}\n"));
        }
        out.push('\n');
    }
    std::fs::write(path, out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_roundtrip() {
        let t = "[global]\nindex-url = https://x/simple\n; c\n[install]\nno-deps = true\n";
        let e = parse_ini(t);
        assert!(e.contains(&("global.index-url".into(), "https://x/simple".into())));
        assert!(e.contains(&("install.no-deps".into(), "true".into())));
    }

    #[test]
    fn bool_parse() {
        let mut c = Config::default();
        c.push("install.no-deps", "false");
        assert_eq!(c.bool_of("install.no-deps"), Some(false));
        c.push("install.no-deps", "yes");
        assert_eq!(c.bool_of("install.no-deps"), Some(true));
    }

    #[test]
    fn write_then_read() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pip.conf");
        write_file(
            &p,
            &[
                ("global.index-url".into(), "https://a".into()),
                ("install.no-deps".into(), "1".into()),
            ],
        )
        .unwrap();
        let e = read_file(&p);
        assert!(e.contains(&("global.index-url".into(), "https://a".into())));
    }
}
