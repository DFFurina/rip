// sdist 构建：解包 + PEP 517 隔离构建 wheel
use crate::core::error::{Result, RipError};
use crate::core::pyenv::InterpInfo;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct BuildOpts {
    pub no_isolation: bool,
    pub quiet: bool,
    pub extra_requires: Vec<String>,
}

impl Default for BuildOpts {
    fn default() -> Self {
        BuildOpts {
            no_isolation: false,
            quiet: false,
            extra_requires: Vec::new(),
        }
    }
}

pub fn build_wheel(
    sdist: &Path,
    info: &InterpInfo,
    out_dir: &Path,
    quiet: bool,
    extra_requires: &[String],
) -> Result<PathBuf> {
    build_wheel_ex(
        sdist,
        info,
        out_dir,
        &BuildOpts {
            no_isolation: false,
            quiet,
            extra_requires: extra_requires.to_vec(),
        },
    )
}

/// 把 sdist 构建成 wheel，返回 wheel 路径
pub fn build_wheel_ex(
    sdist: &Path,
    info: &InterpInfo,
    out_dir: &Path,
    opts: &BuildOpts,
) -> Result<PathBuf> {
    let tmp = tempfile::Builder::new()
        .prefix("rip-build-")
        .tempdir()
        .map_err(RipError::Io)?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    unpack_archive(sdist, &src, &info.executable)?;
    let root = find_source_root(&src)?;
    std::fs::create_dir_all(out_dir)?;
    let out_abs = std::fs::canonicalize(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());

    let bs = read_build_system(&root);
    let mut py = if opts.no_isolation {
        info.executable.clone()
    } else {
        make_build_env(&root, &bs, info, opts)?
    };
    if opts.no_isolation {
        py = info.executable.clone();
    }

    let driver = tmp.path().join("_rip_build.py");
    std::fs::write(&driver, DRIVER)?;

    let mut envs: Vec<(String, String)> = vec![
        ("RIP_BACKEND".into(), bs.backend.clone()),
        ("RIP_OUTDIR".into(), out_abs.to_string_lossy().to_string()),
        ("PYTHONIOENCODING".into(), "utf-8".into()),
        ("PYTHONUTF8".into(), "1".into()),
    ];
    if !bs.backend_path.is_empty() {
        envs.push(("RIP_BACKEND_PATH".into(), bs.backend_path.join(";")));
    }
    if !bs.requires.is_empty() {
        envs.push(("RIP_BUILD_REQUIRES".into(), bs.requires.join(" ")));
    }

    // 1) 取构建期依赖
    let mut deps: Vec<String> = bs.requires.clone();
    if let Ok(extra) = run_driver(
        &py,
        &driver,
        &root,
        "get_requires_for_build_wheel",
        &envs,
    ) {
        if let Some(idx) = extra.find("RIPWHEEL:") {
            let line = extra[idx + 9..].lines().next().unwrap_or("");
            if let Ok(v) = serde_json::from_str::<Vec<String>>(line.trim()) {
                for d in v {
                    if !deps.contains(&d) {
                        deps.push(d);
                    }
                }
            }
        }
    }
    deps.extend(opts.extra_requires.iter().cloned());
    if !opts.no_isolation && !deps.is_empty() {
        let mut args = vec!["-m", "pip", "install", "--quiet", "--disable-pip-version-check"];
        for d in &deps {
            args.push(d.as_str());
        }
        let out = Command::new(&py)
            .args(&args)
            .env("PYTHONIOENCODING", "utf-8")
            .output()
            .map_err(|e| RipError::Msg(format!("ERROR: cannot run build env pip: {e}")))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(RipError::Msg(format!(
                "ERROR: failed to install build dependencies ({}): {}",
                deps.join(" "),
                tail(&err, 8)
            )));
        }
    }

    // 2) 构建
    let out = run_driver(&py, &driver, &root, "build_wheel", &envs)?;
    let idx = out.find("RIPWHEEL:").ok_or_else(|| {
        RipError::Msg(format!(
            "ERROR: build backend produced no wheel for {}\n{}",
            sdist.display(),
            tail(&out, 12)
        ))
    })?;
    let name = out[idx + 9..].lines().next().unwrap_or("").trim().to_string();
    let whl = out_abs.join(&name);
    if !whl.exists() {
        return Err(RipError::Msg(format!(
            "ERROR: build backend reported {name} but it was not written to {}",
            out_abs.display()
        )));
    }
    if !opts.quiet {
        eprintln!("  Built wheel: {name}");
    }
    Ok(whl)
}

fn run_driver(
    py: &str,
    driver: &Path,
    cwd: &Path,
    hook: &str,
    envs: &[(String, String)],
) -> Result<String> {
    let mut c = Command::new(py);
    c.arg(driver).arg(hook).current_dir(cwd);
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = c
        .output()
        .map_err(|e| RipError::Msg(format!("ERROR: cannot run build backend: {e}")))?;
    let so = String::from_utf8_lossy(&out.stdout).to_string();
    let se = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(RipError::Msg(format!(
            "ERROR: PEP 517 hook {hook} failed\n{}",
            tail(&se, 15)
        )));
    }
    Ok(format!("{so}\n{se}"))
}

/// 隔离构建环境：venv + 构建依赖
fn make_build_env(
    _root: &Path,
    _bs: &BuildSystem,
    info: &InterpInfo,
    opts: &BuildOpts,
) -> Result<String> {
    let dir = tempfile::Builder::new()
        .prefix("rip-benv-")
        .tempdir()
        .map_err(RipError::Io)?;
    let path = dir.keep();
    let out = Command::new(&info.executable)
        .args(["-m", "venv", "--without-pip"])
        .arg(&path)
        .output()
        .map_err(|e| RipError::Msg(format!("ERROR: cannot create build env: {e}")))?;
    if !out.status.success() {
        return Err(RipError::Msg(format!(
            "ERROR: cannot create build env: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 8)
        )));
    }
    if !opts.quiet {
        eprintln!("  Creating isolated build environment");
    }
    Ok(venv_python(&path))
}

fn venv_python(root: &Path) -> String {
    let win = root.join("Scripts").join("python.exe");
    if win.exists() {
        return win.to_string_lossy().to_string();
    }
    let unix = root.join("bin").join("python");
    unix.to_string_lossy().to_string()
}

#[derive(Debug, Clone)]
pub struct BuildSystem {
    pub requires: Vec<String>,
    pub backend: String,
    pub backend_path: Vec<String>,
}

/// 读 pyproject.toml 的 [build-system]（不引入 toml 依赖，用正则抓）
pub fn read_build_system(root: &Path) -> BuildSystem {
    let mut requires = Vec::new();
    let mut backend = "setuptools.build_meta:__legacy__".to_string();
    let mut backend_path: Vec<String> = Vec::new();
    let mut has_bs = false;
    if let Ok(t) = std::fs::read_to_string(root.join("pyproject.toml")) {
        if let Some(sec) = section(&t, "build-system") {
            has_bs = true;
            if let Some(r) = arr_after(&sec, "requires") {
                requires = r;
            }
            if let Some(b) = str_after(&sec, "build-backend") {
                backend = b;
            }
            if let Some(bp) = arr_after(&sec, "backend-path") {
                backend_path = bp;
            }
        }
    }
    if requires.is_empty() && backend.starts_with("setuptools") {
        requires = vec!["setuptools>=40.8.0".to_string(), "wheel".to_string()];
    }
    if !has_bs && !backend.starts_with("setuptools") {
        backend = "setuptools.build_meta:__legacy__".to_string();
    }
    BuildSystem {
        requires,
        backend,
        backend_path,
    }
}

fn section(text: &str, name: &str) -> Option<String> {
    let head = format!("[{name}]");
    let mut out = String::new();
    let mut on = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') {
            if on {
                break;
            }
            on = t.starts_with(&head);
            continue;
        }
        if on {
            out.push_str(l);
            out.push('\n');
        }
    }
    if on {
        Some(out)
    } else {
        None
    }
}

fn arr_after(text: &str, key: &str) -> Option<Vec<String>> {
    let idx = text.find(&format!("{key}"))?;
    let rest = &text[idx..];
    let st = rest.find('[')?;
    let en = rest[st..].find(']')? + st;
    let inner = &rest[st + 1..en];
    Some(
        inner
            .split(',')
            .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .collect(),
    )
}

fn str_after(text: &str, key: &str) -> Option<String> {
    let idx = text.find(&format!("{key}"))?;
    let rest = &text[idx + key.len()..];
    let eq = rest.find('=')?;
    let v = rest[eq + 1..].lines().next()?.trim();
    let v = v.trim_matches(|c| c == '"' || c == '\'');
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

fn tail(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().collect();
    let start = v.len().saturating_sub(n);
    v[start..].join("\n")
}

/// 解包 tar.gz / tgz / zip（借 python 的标准库，避免引入 tar/flate2 依赖）
pub fn unpack_archive(path: &Path, dest: &Path, python: &str) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let script = r#"
import sys, os, tarfile, zipfile
p, d = sys.argv[1], sys.argv[2]
if zipfile.is_zipfile(p):
    with zipfile.ZipFile(p) as z:
        z.extractall(d)
else:
    with tarfile.open(p) as t:
        try:
            t.extractall(d, filter='data')
        except TypeError:
            t.extractall(d)
"#;
    let out = Command::new(python)
        .args(["-c", script])
        .arg(path)
        .arg(dest)
        .env("PYTHONIOENCODING", "utf-8")
        .output()
        .map_err(|e| RipError::Msg(format!("ERROR: cannot unpack {}: {e}", path.display())))?;
    if !out.status.success() {
        return Err(RipError::Msg(format!(
            "ERROR: cannot unpack {}: {}",
            path.display(),
            tail(&String::from_utf8_lossy(&out.stderr), 8)
        )));
    }
    Ok(())
}

/// sdist 解包后真正的项目根（顶层唯一目录时下钻一层）
pub fn find_source_root(dir: &Path) -> Result<PathBuf> {
    let mut cur = dir.to_path_buf();
    for _ in 0..3 {
        let mut subs: Vec<PathBuf> = Vec::new();
        let mut files = 0usize;
        for e in std::fs::read_dir(&cur)?.flatten() {
            let p = e.path();
            if p.is_dir() {
                subs.push(p);
            } else {
                files += 1;
            }
        }
        let has_proj = cur.join("pyproject.toml").exists() || cur.join("setup.py").exists();
        if files > 0 || has_proj || subs.len() != 1 {
            return Ok(cur);
        }
        cur = subs.remove(0);
    }
    Ok(cur)
}

const DRIVER: &str = r#"import json, os, sys, importlib
hook = sys.argv[1]
backend = os.environ.get('RIP_BACKEND', 'setuptools.build_meta:__legacy__')
outdir = os.environ.get('RIP_OUTDIR')
bp = os.environ.get('RIP_BACKEND_PATH')
if bp:
    for p in reversed(bp.split(';')):
        if p:
            sys.path.insert(0, p)
mod, _, obj = backend.partition(':')
if not obj:
    obj = 'build_wheel'
m = importlib.import_module(mod)
fn = m
for part in obj.split('.'):
    fn = getattr(fn, part)
if hook == 'get_requires_for_build_wheel':
    try:
        reqs = fn()
    except Exception:
        reqs = []
    sys.stdout.write('RIPWHEEL:' + json.dumps(list(reqs or [])) + '\n')
else:
    os.makedirs(outdir, exist_ok=True)
    name = fn(outdir)
    sys.stdout.write('RIPWHEEL:' + str(name) + '\n')
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bs_default() {
        let d = tempfile::tempdir().unwrap();
        let bs = read_build_system(d.path());
        assert_eq!(bs.backend, "setuptools.build_meta:__legacy__");
        assert!(bs.requires.iter().any(|r| r.starts_with("setuptools")));
    }

    #[test]
    fn bs_pep517() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("pyproject.toml"),
            "[build-system]\nrequires = [\"hatchling>=1.0\"]\nbuild-backend = \"hatchling.build\"\n",
        )
        .unwrap();
        let bs = read_build_system(d.path());
        assert_eq!(bs.backend, "hatchling.build");
        assert_eq!(bs.requires, vec!["hatchling>=1.0".to_string()]);
    }

    #[test]
    fn root_detect() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("pkg-1.0");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("setup.py"), "x").unwrap();
        assert_eq!(find_source_root(d.path()).unwrap(), sub);
    }
}
