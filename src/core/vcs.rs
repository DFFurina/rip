// VCS 依赖：git+ URL 解析与浅克隆
use crate::core::error::{Result, RipError};
use std::path::Path;
use std::process::Command;

/// git 依赖描述
#[derive(Debug, Clone)]
pub struct GitRef {
    pub url: String, // 去掉 git+ 前缀后的可克隆 URL（file:// / https:// / ssh://）
    pub rev: Option<String>, // @ref 或 #ref
    pub egg: Option<String>, // #egg=name
    pub subdir: Option<String>, // #subdirectory=path
}

/// 解析 "git+https://host/repo.git@main#egg=name&subdirectory=src" 这类字符串；非 git+ 返回 None
pub fn parse_git(url: &str) -> Option<GitRef> {
    let rest = url.trim().strip_prefix("git+")?;
    let (body, frag) = match rest.split_once('#') {
        Some((b, f)) => (b, f),
        None => (rest, ""),
    };
    let (base, rev) = split_rev(body);
    if base.is_empty() {
        return None;
    }
    let mut egg = None;
    let mut subdir = None;
    for kv in frag.split('&') {
        match kv.split_once('=') {
            Some(("egg", v)) => egg = Some(v.to_string()),
            Some(("subdirectory", v)) => subdir = Some(v.to_string()),
            _ => {}
        }
    }
    Some(GitRef {
        url: base,
        rev,
        egg,
        subdir,
    })
}

/// rev 取路径段里最后一个 `@` 之后的部分：`ssh://git@host/r.git@feature/x` -> feature/x，
/// 而 `ssh://git@host/r.git` 里的 userinfo 不算。路径起点 = `://` 后第一个 `/`；无 `://` 时取第一个 `:`
fn split_rev(body: &str) -> (String, Option<String>) {
    let start = match body.find("://") {
        Some(i) => body[i + 3..]
            .find('/')
            .map(|j| i + 3 + j)
            .unwrap_or(body.len()),
        None => body.find(':').map(|i| i + 1).unwrap_or(0),
    };
    if let Some(k) = body[start..].rfind('@') {
        let i = start + k;
        if i + 1 < body.len() {
            return (body[..i].to_string(), Some(body[i + 1..].to_string()));
        }
    }
    (body.to_string(), None)
}

/// git 可执行文件是否可用
pub fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 浅克隆到 dst（已存在则先清掉），有 rev 时切到该 rev；返回 commit id
pub fn clone(g: &GitRef, dst: &Path, quiet: bool) -> Result<String> {
    if !git_available() {
        return Err(RipError::msg("ERROR: git is not installed or not on PATH"));
    }
    if !quiet {
        eprintln!("  Cloning {}", g.url);
    }
    if dst.exists() {
        std::fs::remove_dir_all(dst)?;
    }
    if let Some(p) = dst.parent() {
        std::fs::create_dir_all(p)?;
    }
    let d = dst.to_string_lossy().to_string();
    run(
        &["clone", "--depth", "1", &g.url, &d],
        None,
        &format!("cannot clone {}", g.url),
    )?;
    if let Some(rev) = &g.rev {
        // --branch 抓不到裸 commit sha，所以先浅取该 rev，失败再整源取一次
        let what = format!("cannot checkout {} at {}", g.url, rev);
        if run(&["fetch", "--depth", "1", "origin", rev], Some(dst), &what).is_ok() {
            run(&["checkout", "--detach", "FETCH_HEAD"], Some(dst), &what)?;
        } else {
            run(&["fetch", "origin"], Some(dst), &what)?;
            run(&["checkout", "--detach", rev], Some(dst), &what)?;
        }
    }
    let sha = run(
        &["rev-parse", "HEAD"],
        Some(dst),
        &format!("cannot read HEAD of {}", g.url),
    )?;
    Ok(sha.trim().to_string())
}

/// PEP 610 direct_url：git 源（vcs_info 形态）。可编辑安装走 file://+dir_info，由 install_wheel 写
pub fn direct_url_json(g: &GitRef, sha: &str) -> String {
    let mut o = serde_json::Map::new();
    o.insert("url".into(), serde_json::json!(g.url));
    let mut vi = serde_json::Map::new();
    vi.insert("vcs".into(), serde_json::json!("git"));
    vi.insert("commit_id".into(), serde_json::json!(sha));
    if let Some(r) = &g.rev {
        vi.insert("requested_revision".into(), serde_json::json!(r));
    }
    o.insert("vcs_info".into(), serde_json::Value::Object(vi));
    serde_json::Value::Object(o).to_string()
}

/// 跑 git，失败时把 stderr 尾部带进错误消息
fn run(args: &[&str], dir: Option<&Path>, what: &str) -> Result<String> {
    let mut c = Command::new("git");
    c.args(args);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let out = c
        .output()
        .map_err(|e| RipError::msg(format!("ERROR: cannot run git: {e}")))?;
    if !out.status.success() {
        let se = String::from_utf8_lossy(&out.stderr);
        let lines: Vec<&str> = se.lines().filter(|l| !l.trim().is_empty()).collect();
        let st = lines.len().saturating_sub(6);
        return Err(RipError::msg(format!(
            "ERROR: {what}\n{}",
            lines[st..].join("\n")
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rev_egg_subdir() {
        let g = parse_git("git+https://host/repo.git@main#egg=name&subdirectory=src").unwrap();
        assert_eq!(g.url, "https://host/repo.git");
        assert_eq!(g.rev.as_deref(), Some("main"));
        assert_eq!(g.egg.as_deref(), Some("name"));
        assert_eq!(g.subdir.as_deref(), Some("src"));
    }

    #[test]
    fn no_rev_no_frag() {
        let g = parse_git("git+https://host/repo.git").unwrap();
        assert_eq!(g.url, "https://host/repo.git");
        assert!(g.rev.is_none() && g.egg.is_none() && g.subdir.is_none());
    }

    #[test]
    fn ssh_userinfo_is_not_rev() {
        let g = parse_git("git+ssh://git@host/psf/requests.git").unwrap();
        assert_eq!(g.url, "ssh://git@host/psf/requests.git");
        assert!(g.rev.is_none());
        let g = parse_git("git+ssh://git@host/r.git@v1").unwrap();
        assert_eq!(g.url, "ssh://git@host/r.git");
        assert_eq!(g.rev.as_deref(), Some("v1"));
    }

    #[test]
    fn file_scheme_rev() {
        let g = parse_git("git+file:///D:/tmp-rip-ed/repo").unwrap();
        assert_eq!(g.url, "file:///D:/tmp-rip-ed/repo");
        assert!(g.rev.is_none());
        let g = parse_git("git+file:///D:/tmp-rip-ed/repo@0517b60").unwrap();
        assert_eq!(g.url, "file:///D:/tmp-rip-ed/repo");
        assert_eq!(g.rev.as_deref(), Some("0517b60"));
    }

    #[test]
    fn rev_takes_last_at_in_path() {
        let g = parse_git("git+https://host/r.git@feature/x").unwrap();
        assert_eq!(g.url, "https://host/r.git");
        assert_eq!(g.rev.as_deref(), Some("feature/x"));
        let g = parse_git("git+https://host/r.git@main#egg=e").unwrap();
        assert_eq!(g.rev.as_deref(), Some("main"));
    }

    #[test]
    fn subdir_only_frag() {
        let g = parse_git("git+https://host/r.git#subdirectory=pkg/sub").unwrap();
        assert!(g.egg.is_none());
        assert_eq!(g.subdir.as_deref(), Some("pkg/sub"));
    }

    #[test]
    fn non_git_is_none() {
        assert!(parse_git("https://pypi.org/x.whl").is_none());
        assert!(parse_git("file:///D:/x").is_none());
        assert!(parse_git("git+").is_none());
    }
}
