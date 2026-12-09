// pylock.toml（PEP 751）文档构造与序列化
use crate::core::pep440::Version;

/// 一个可下载文件（wheel 或 sdist）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub url: Option<String>,
    pub hashes: Vec<(String, String)>,
    pub size: Option<u64>,
}

/// 一个被锁定的包
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pkg {
    pub name: String,
    pub version: Option<String>,
    pub marker: Option<String>,
    pub requires_python: Option<String>,
    pub index: Option<String>,
    pub deps: Vec<(String, Option<String>)>,
    pub wheels: Vec<FileEntry>,
    pub sdist: Option<FileEntry>,
}

/// 整份锁文件
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    pub created_by: String,
    pub requires_python: Option<String>,
    pub environments: Vec<String>,
    pub pkgs: Vec<Pkg>,
}

/// 记录 URL 时去掉凭据（密码不进锁文件）
pub fn strip_creds(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut u) => {
            if u.username().is_empty() && u.password().is_none() {
                return url.to_string();
            }
            let _ = u.set_username("");
            let _ = u.set_password(None);
            u.to_string()
        }
        Err(_) => url.to_string(),
    }
}

/// TOML 基本字符串转义
fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04X}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// TOML 键：合法裸键不加引号（`sha256 = "..."` 这种写法）
fn key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        k.to_string()
    } else {
        quote(k)
    }
}

/// 哈希表写成内联表，键排序保证输出稳定
fn hashes_inline(hs: &[(String, String)]) -> String {
    let mut v: Vec<(&str, &str)> = hs.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    v.sort();
    let body: Vec<String> = v
        .iter()
        .map(|(a, b)| format!("{} = {}", key(a), quote(b)))
        .collect();
    format!("{{ {} }}", body.join(", "))
}

/// 所有约束里的 `>=` 下界取最大值，作为 requires-python
pub fn max_lower_bound(specs: &[String]) -> Option<String> {
    let mut best: Option<(Version, String)> = None;
    for s in specs {
        for part in s.split(',') {
            let part = part.trim();
            let Some(rest) = part.strip_prefix(">=") else {
                continue;
            };
            let rest = rest.trim();
            let Ok(v) = Version::parse(rest) else {
                continue;
            };
            let better = match &best {
                Some((b, _)) => v.gt(b),
                None => true,
            };
            if better {
                best = Some((v, rest.to_string()));
            }
        }
    }
    best.map(|(_, s)| format!(">={s}"))
}

impl FileEntry {
    fn write(&self, out: &mut String, header: &str) {
        out.push_str(header);
        out.push('\n');
        out.push_str(&format!("name = {}\n", quote(&self.name)));
        if let Some(u) = &self.url {
            out.push_str(&format!("url = {}\n", quote(u)));
        }
        if let Some(s) = self.size {
            out.push_str(&format!("size = {s}\n"));
        }
        if !self.hashes.is_empty() {
            out.push_str(&format!("hashes = {}\n", hashes_inline(&self.hashes)));
        }
    }
}

impl Doc {
    /// 按 PEP 751 的键序输出，键顺序与数组顺序稳定
    pub fn to_toml(&self) -> String {
        let mut s = String::from("lock-version = \"1.0\"\n");
        if !self.environments.is_empty() {
            let body: Vec<String> = self.environments.iter().map(|e| quote(e)).collect();
            s.push_str(&format!("environments = [{}]\n", body.join(", ")));
        }
        if let Some(rp) = &self.requires_python {
            s.push_str(&format!("requires-python = {}\n", quote(rp)));
        }
        s.push_str(&format!("created-by = {}\n", quote(&self.created_by)));
        for p in &self.pkgs {
            s.push_str("\n[[packages]]\n");
            s.push_str(&format!("name = {}\n", quote(&p.name)));
            if let Some(v) = &p.version {
                s.push_str(&format!("version = {}\n", quote(v)));
            }
            if let Some(m) = &p.marker {
                s.push_str(&format!("marker = {}\n", quote(m)));
            }
            if let Some(rp) = &p.requires_python {
                s.push_str(&format!("requires-python = {}\n", quote(rp)));
            }
            if let Some(i) = &p.index {
                s.push_str(&format!("index = {}\n", quote(i)));
            }
            if !p.deps.is_empty() {
                s.push_str("dependencies = [\n");
                for (n, v) in &p.deps {
                    match v {
                        Some(v) => {
                            s.push_str(&format!(
                                "    {{name = {}, version = {}}},\n",
                                quote(n),
                                quote(v)
                            ));
                        }
                        None => s.push_str(&format!("    {{name = {}}},\n", quote(n))),
                    }
                }
                s.push_str("]\n");
            }
            if let Some(sd) = &p.sdist {
                sd.write(&mut s, "\n[packages.sdist]");
            }
            for w in &p.wheels {
                w.write(&mut s, "\n[[packages.wheels]]");
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wheel(n: &str) -> FileEntry {
        FileEntry {
            name: n.to_string(),
            url: Some(format!("https://files.test/{n}")),
            hashes: vec![("sha256".into(), "aa".into())],
            size: Some(7),
        }
    }

    #[test]
    fn quoting_escapes() {
        assert_eq!(quote("a\"b\\c"), "\"a\\\"b\\\\c\"");
        assert_eq!(quote("x\ny"), "\"x\\ny\"");
        assert_eq!(
            quote("python_version < \"3.11\""),
            "\"python_version < \\\"3.11\\\"\""
        );
    }

    #[test]
    fn lower_bound_pick() {
        let s = vec![">=3.8".to_string(), ">=3.10, <4".to_string()];
        assert_eq!(max_lower_bound(&s).as_deref(), Some(">=3.10"));
        assert_eq!(max_lower_bound(&[">3.10".to_string()]), None);
        assert_eq!(
            max_lower_bound(&[">=3.9".to_string(), "".to_string()]).as_deref(),
            Some(">=3.9")
        );
        assert_eq!(max_lower_bound(&["~=3.9".to_string()]), None);
    }

    #[test]
    fn creds_stripped_from_url() {
        assert_eq!(
            strip_creds("https://demo:pw@h:8000/simple/x.whl"),
            "https://h:8000/simple/x.whl"
        );
        assert_eq!(
            strip_creds("https://files.test/x.whl"),
            "https://files.test/x.whl"
        );
        assert_eq!(strip_creds("not a url"), "not a url");
    }

    #[test]
    fn doc_shape() {
        let d = Doc {
            created_by: "rip 0.3.0".into(),
            requires_python: Some(">=3.8".into()),
            environments: vec!["sys_platform == 'win32'".into()],
            pkgs: vec![Pkg {
                name: "foo".into(),
                version: Some("1.0".into()),
                marker: Some("python_version < \"3.11\"".into()),
                requires_python: Some(">=3.8".into()),
                index: Some("https://pypi.org/simple".into()),
                deps: vec![("bar".into(), Some("2.0".into())), ("baz".into(), None)],
                wheels: vec![wheel("foo-1.0-py3-none-any.whl")],
                sdist: Some(FileEntry {
                    name: "foo-1.0.tar.gz".into(),
                    url: Some("https://files.test/foo-1.0.tar.gz".into()),
                    hashes: vec![("sha256".into(), "bb".into())],
                    size: None,
                }),
            }],
        };
        let t = d.to_toml();
        assert!(t.starts_with("lock-version = \"1.0\"\n"));
        assert!(t.contains("environments = [\"sys_platform == 'win32'\"]\n"));
        assert!(t.contains("requires-python = \">=3.8\"\n"));
        assert!(t.contains("created-by = \"rip 0.3.0\"\n"));
        assert!(t.contains("\n[[packages]]\nname = \"foo\"\nversion = \"1.0\"\n"));
        assert!(t.contains("marker = \"python_version < \\\"3.11\\\"\"\n"));
        assert!(t.contains("    {name = \"bar\", version = \"2.0\"},\n"));
        assert!(t.contains("    {name = \"baz\"},\n"));
        assert!(t.contains("\n[packages.sdist]\nname = \"foo-1.0.tar.gz\"\n"));
        assert!(t.contains("\n[[packages.wheels]]\nname = \"foo-1.0-py3-none-any.whl\"\n"));
        assert!(t.contains("hashes = { sha256 = \"aa\" }\n"));
    }
}
