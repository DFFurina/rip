// sdist 构建：解包 + PEP 517 隔离构建 wheel
use crate::core::error::{Result, RipError};
use crate::core::pyenv::InterpInfo;
use crate::diagln;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct BuildOpts {
    pub no_isolation: bool,
    pub quiet: bool,
    pub extra_requires: Vec<String>,
    /// -C/--config-settings：透传给 PEP 517 后端钩子的 config_settings
    pub config_settings: Vec<(String, String)>,
}

/// -C KEY=VALUE 列表 -> (key, value)；缺 "=" 的项报错
pub fn cs_pairs(v: &[String]) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for s in v {
        let (k, val) = s.split_once('=').ok_or_else(|| {
            RipError::msg(format!(
                "ERROR: Arguments to --config-settings must be of the form KEY=VAL: {s}"
            ))
        })?;
        out.push((k.to_string(), val.to_string()));
    }
    Ok(out)
}

/// config_settings -> JSON；同名键出现多次时值为字符串数组（与 pip 一致）
pub fn cs_json(cs: &[(String, String)]) -> String {
    let mut m: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for (k, v) in cs {
        m.entry(k.clone()).or_default().push(v.clone());
    }
    let mut obj = serde_json::Map::new();
    for (k, vs) in m {
        if vs.len() == 1 {
            obj.insert(k, serde_json::Value::String(vs[0].clone()));
        } else {
            obj.insert(
                k,
                serde_json::Value::Array(vs.into_iter().map(serde_json::Value::String).collect()),
            );
        }
    }
    serde_json::Value::Object(obj).to_string()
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
            config_settings: Vec::new(),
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
    let whl = build_hooks(
        sdist,
        &root,
        info,
        out_dir,
        opts,
        "get_requires_for_build_wheel",
        "build_wheel",
    )?;
    drop(tmp);
    if !opts.quiet {
        let n = whl
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        diagln!("  Built wheel: {n}");
    }
    Ok(whl)
}

/// 把项目目录构建成可编辑 wheel（PEP 660 build_editable），返回 wheel 路径。
/// 后端没有该钩子时返回 Err（用 no_editable 判定），由调用方决定回退
pub fn build_editable_ex(
    dir: &Path,
    info: &InterpInfo,
    out_dir: &Path,
    opts: &BuildOpts,
) -> Result<PathBuf> {
    let r = build_hooks(
        dir,
        dir,
        info,
        out_dir,
        opts,
        "get_requires_for_build_editable",
        "build_editable",
    );
    match r {
        Ok(whl) => {
            if !opts.quiet {
                let n = whl
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                diagln!("  Built editable wheel: {n}");
            }
            Ok(whl)
        }
        Err(e) => {
            if no_hook(&e) {
                return Err(RipError::Msg(format!(
                    "ERROR: build backend {} does not support build_editable",
                    read_build_system(dir).backend
                )));
            }
            Err(e)
        }
    }
}

/// 后端没有 PEP 660 可编辑钩子（调用方据此回退普通 wheel）
pub fn no_editable(err: &RipError) -> bool {
    match err {
        RipError::Msg(m) => m.contains("does not support build_editable"),
        _ => false,
    }
}

fn no_hook(err: &RipError) -> bool {
    match err {
        RipError::Msg(m) => m.contains("RIPNOHOOK:"),
        _ => false,
    }
}

/// 跑 PEP 517 钩子构建 wheel：greq 取追加依赖、gbuild 出 wheel；what 只用于报错
fn build_hooks(
    what: &Path,
    root: &Path,
    info: &InterpInfo,
    out_dir: &Path,
    opts: &BuildOpts,
    greq: &str,
    gbuild: &str,
) -> Result<PathBuf> {
    std::fs::create_dir_all(out_dir)?;
    let out_abs = std::fs::canonicalize(out_dir).unwrap_or_else(|_| out_dir.to_path_buf());

    let bs = read_build_system(root);
    // 隔离构建环境；no_isolation 时直接用当前解释器。TempDir 必须活到构建结束，否则目录被泄漏
    let mut benv: Option<tempfile::TempDir> = None;
    let py = if opts.no_isolation {
        info.executable.clone()
    } else {
        let (p, d) = make_build_env(root, &bs, info, opts)?;
        benv = Some(d);
        p
    };

    let drv = tempfile::Builder::new()
        .prefix("rip-drv-")
        .tempdir()
        .map_err(RipError::Io)?;
    let driver = drv.path().join("_rip_build.py");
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
    if !opts.config_settings.is_empty() {
        envs.push(("RIP_CONFIG_SETTINGS".into(), cs_json(&opts.config_settings)));
    }

    // 1) 先装 pyproject 声明的构建依赖，后端才 import 得进来
    if !opts.no_isolation && !bs.requires.is_empty() {
        install_into(&py, &bs.requires, opts)?;
    }

    // 2) 再问后端还需要什么
    let mut deps: Vec<String> = Vec::new();
    if let Ok(extra) = run_driver(&py, &driver, root, greq, &envs) {
        if let Some(idx) = extra.find("RIPWHEEL:") {
            let line = extra[idx + 9..].lines().next().unwrap_or("");
            if let Ok(v) = serde_json::from_str::<Vec<String>>(line.trim()) {
                for d in v {
                    if !bs.requires.contains(&d) && !deps.contains(&d) {
                        deps.push(d);
                    }
                }
            }
        }
    }
    deps.extend(opts.extra_requires.iter().cloned());
    if !opts.no_isolation && !deps.is_empty() {
        install_into(&py, &deps, opts)?;
    }

    // 3) 构建
    let out = run_driver(&py, &driver, root, gbuild, &envs)?;
    let idx = out.find("RIPWHEEL:").ok_or_else(|| {
        RipError::Msg(format!(
            "ERROR: build backend produced no wheel for {}\n{}",
            what.display(),
            tail(&out, 12)
        ))
    })?;
    let name = out[idx + 9..]
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    let whl = out_abs.join(&name);
    if !whl.exists() {
        return Err(RipError::Msg(format!(
            "ERROR: build backend reported {name} but it was not written to {}",
            out_abs.display()
        )));
    }
    drop(benv);
    drop(drv);
    Ok(whl)
}

/// 往构建环境的解释器里装依赖（用该环境自带的 pip）
fn install_into(py: &str, deps: &[String], opts: &BuildOpts) -> Result<()> {
    if deps.is_empty() {
        return Ok(());
    }
    if !opts.quiet {
        diagln!("  Installing build dependencies: {}", deps.join(", "));
    }
    let mut args = vec![
        "-m",
        "pip",
        "install",
        "--quiet",
        "--disable-pip-version-check",
    ];
    for d in deps {
        args.push(d.as_str());
    }
    let out = Command::new(py)
        .args(&args)
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1")
        .output()
        .map_err(|e| RipError::Msg(format!("ERROR: cannot run build env pip: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let so = String::from_utf8_lossy(&out.stdout);
        return Err(RipError::Msg(format!(
            "ERROR: failed to install build dependencies ({}):\n{}",
            deps.join(" "),
            tail(&format!("{so}\n{err}"), 10)
        )));
    }
    Ok(())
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

/// 建隔离构建环境：venv（自带 pip，用于装构建依赖）；TempDir 由调用方持有到构建结束
fn make_build_env(
    _root: &Path,
    _bs: &BuildSystem,
    info: &InterpInfo,
    opts: &BuildOpts,
) -> Result<(String, tempfile::TempDir)> {
    let dir = tempfile::Builder::new()
        .prefix("rip-benv-")
        .tempdir()
        .map_err(RipError::Io)?;
    let path = dir.path().to_path_buf();
    if !opts.quiet {
        diagln!("  Creating isolated build environment");
    }
    let out = Command::new(&info.executable)
        .args(["-m", "venv"])
        .arg(&path)
        .env("PYTHONIOENCODING", "utf-8")
        .output()
        .map_err(|e| RipError::Msg(format!("ERROR: cannot create build env: {e}")))?;
    if !out.status.success() {
        return Err(RipError::Msg(format!(
            "ERROR: cannot create build env: {}",
            tail(&String::from_utf8_lossy(&out.stderr), 8)
        )));
    }
    let py = venv_python(&path);
    // venv 里没有 pip 时补装一个，否则后面装不了构建依赖
    let has_pip = Command::new(&py)
        .args(["-m", "pip", "--version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_pip {
        let ens = Command::new(&py)
            .args(["-m", "ensurepip", "--default-pip"])
            .output()
            .map_err(|e| RipError::Msg(format!("ERROR: cannot bootstrap pip in build env: {e}")))?;
        if !ens.status.success() {
            return Err(RipError::Msg(format!(
                "ERROR: build env has no pip: {}",
                tail(&String::from_utf8_lossy(&ens.stderr), 6)
            )));
        }
    }
    Ok((py, dir))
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

/// 解析 `key = [...]` 的字符串数组，切分时尊重引号内的逗号
fn arr_after(text: &str, key: &str) -> Option<Vec<String>> {
    let idx = text.find(key)?;
    let rest = &text[idx..];
    let eq = rest.find('=')?;
    let st = rest[eq..].find('[')? + eq;
    let mut q: Option<char> = None;
    let mut en = None;
    for (i, c) in rest[st..].char_indices() {
        match q {
            Some(qc) => {
                if c == qc {
                    q = None;
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    q = Some(c);
                } else if c == ']' {
                    en = Some(st + i);
                    break;
                }
            }
        }
    }
    let en = en?;
    Some(split_list(&rest[st + 1..en]))
}

/// 按逗号切分，引号内的逗号不切
fn split_list(inner: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut q: Option<char> = None;
    for c in inner.chars() {
        match q {
            Some(qc) => {
                if c == qc {
                    q = None;
                } else {
                    cur.push(c);
                }
            }
            None => {
                if c == '"' || c == '\'' {
                    q = Some(c);
                } else if c == ',' {
                    out.push(cur.trim().to_string());
                    cur.clear();
                } else {
                    cur.push(c);
                }
            }
        }
    }
    out.push(cur.trim().to_string());
    out.retain(|s| !s.is_empty() && !s.starts_with('#'));
    out
}

fn str_after(text: &str, key: &str) -> Option<String> {
    let idx = text.find(key)?;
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

const DRIVER: &str = r#"import json, os, sys, importlib, inspect
hook = sys.argv[1]
backend = os.environ.get('RIP_BACKEND', 'setuptools.build_meta:__legacy__')
outdir = os.environ.get('RIP_OUTDIR')
bp = os.environ.get('RIP_BACKEND_PATH')
if bp:
    for p in reversed(bp.split(';')):
        if p:
            sys.path.insert(0, p)
mod, _, obj = backend.partition(':')
m = importlib.import_module(mod)
# PEP 517：冒号后的对象就是 backend 对象，钩子在它身上找属性
target = m
if obj:
    for part in obj.split('.'):
        target = getattr(target, part)
try:
    fn = getattr(target, hook)
except AttributeError:
    sys.stderr.write('RIPNOHOOK:' + hook + '\n')
    sys.exit(3)
# -C/--config-settings：按 PEP 517 的规范名 config_settings 传；后端不接受就退回不传
raw = os.environ.get('RIP_CONFIG_SETTINGS')
def call(*a):
    if not raw:
        return fn(*a)
    try:
        ps = inspect.signature(fn).parameters
    except (TypeError, ValueError):
        ps = {}
    ok = 'config_settings' in ps or any(
        p.kind == inspect.Parameter.VAR_KEYWORD for p in ps.values())
    if ok:
        return fn(*a, config_settings=json.loads(raw))
    return fn(*a)
if hook.startswith('get_requires'):
    try:
        reqs = call()
    except Exception:
        reqs = []
    sys.stdout.write('RIPWHEEL:' + json.dumps(list(reqs or [])) + '\n')
else:
    os.makedirs(outdir, exist_ok=True)
    name = call(outdir)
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
    fn bs_requires_with_comma() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("pyproject.toml"),
            "[build-system]\nrequires = [\"setuptools>=68,<84.3\", 'wheel']\nbuild-backend = \"setuptools.build_meta\"\n",
        )
        .unwrap();
        let bs = read_build_system(d.path());
        assert_eq!(
            bs.requires,
            vec!["setuptools>=68,<84.3".to_string(), "wheel".to_string()]
        );
    }

    #[test]
    fn root_detect() {
        let d = tempfile::tempdir().unwrap();
        let sub = d.path().join("pkg-1.0");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("setup.py"), "x").unwrap();
        assert_eq!(find_source_root(d.path()).unwrap(), sub);
    }

    #[test]
    fn cs_pair_split() {
        let v = vec!["k=v".to_string(), "a=b=c".to_string()];
        assert_eq!(
            cs_pairs(&v).unwrap(),
            vec![
                ("k".to_string(), "v".to_string()),
                ("a".to_string(), "b=c".to_string())
            ]
        );
        assert!(cs_pairs(&["noeq".to_string()]).is_err());
    }

    #[test]
    fn cs_json_dedup() {
        let cs = vec![
            ("k".to_string(), "1".to_string()),
            ("j".to_string(), "x".to_string()),
            ("k".to_string(), "2".to_string()),
        ];
        assert_eq!(cs_json(&cs), r#"{"j":"x","k":["1","2"]}"#);
        assert_eq!(cs_json(&[]), "{}");
    }
}
