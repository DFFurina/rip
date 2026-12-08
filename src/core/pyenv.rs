// 目标解释器探测：跑真实 python 子进程拿 sysconfig/platform 数据
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

use super::error::{fail, Result};

/// 采集脚本：把需要的字段全部 json.dump 到 stdout
const SCRIPT: &str = r#"
import json, os, platform, sys, sysconfig
d = {}
d["executable"] = sys.executable
d["version"] = platform.python_version()
vi = sys.version_info
d["major"], d["minor"], d["micro"] = vi[0], vi[1], vi[2]
d["implementation"] = platform.python_implementation().lower()
d["soabi"] = sysconfig.get_config_var("SOABI")
sfx = [s for s in str(sysconfig.get_config_var("EXT_SUFFIX") or "").split() if s]
if not sfx:
    soabi = sysconfig.get_config_var("SOABI")
    if soabi:
        sfx = ["." + soabi + (".pyd" if os.name == "nt" else ".so")]
d["ext_suffixes"] = sfx
d["ext_suffix"] = sfx[0] if sfx else ""
d["platform"] = sysconfig.get_platform()
d["machine"] = platform.machine()
d["sys_platform"] = sys.platform
d["os_name"] = os.name
p = sysconfig.get_paths()
d["purelib"] = p.get("purelib", "")
d["platlib"] = p.get("platlib", "")
d["scripts"] = p.get("scripts", "")
d["include"] = p.get("include", "")
d["data"] = p.get("data", sys.prefix)
d["prefix"] = sys.prefix
d["base_prefix"] = sys.base_prefix
d["in_venv"] = sys.prefix != sys.base_prefix
d["abiflags"] = getattr(sys, "abiflags", "")
d["debug"] = bool(sysconfig.get_config_var("Py_DEBUG"))
g = sysconfig.get_config_var("Py_GIL_DISABLED")
if g is None:
    g = 1 if hasattr(sys, "_is_gil_enabled") else 0
d["gil_disabled"] = bool(g)
d["sys_path"] = list(sys.path)
d["py_version_nodot"] = "%d%d" % (vi[0], vi[1])
d["glibc"] = None
try:
    import ctypes
    libc = ctypes.CDLL("libc.so.6")
    v = libc.gnu_get_libc_version()
    if isinstance(v, bytes):
        v = v.decode("ascii")
    parts = str(v).split(".")
    d["glibc"] = [int(parts[0]), int(parts[1])]
except Exception:
    d["glibc"] = None
sys.stdout.write(json.dumps(d))
"#;

/// 解释器环境信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterpInfo {
    pub executable: String,
    pub version: String,
    pub major: u8,
    pub minor: u8,
    pub micro: u8,
    pub implementation: String,
    pub soabi: Option<String>,
    pub ext_suffix: String,
    pub ext_suffixes: Vec<String>,
    pub platform: String,
    pub machine: String,
    pub sys_platform: String,
    pub os_name: String,
    pub purelib: String,
    pub platlib: String,
    pub scripts: String,
    pub include: String,
    pub data: String,
    pub prefix: String,
    pub base_prefix: String,
    pub in_venv: bool,
    pub glibc: Option<(u32, u32)>,
    pub gil_disabled: bool,
    pub debug: bool,
    pub abiflags: String,
    pub sys_path: Vec<String>,
    pub py_version_nodot: String,
}

impl InterpInfo {
    /// "312"
    pub fn python_version_nodot(&self) -> String {
        format!("{}{}", self.major, self.minor)
    }
}

/// 子进程 JSON 的原始形态
#[derive(Debug, Deserialize)]
struct Raw {
    #[serde(default)]
    executable: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    major: u8,
    #[serde(default)]
    minor: u8,
    #[serde(default)]
    micro: u8,
    #[serde(default)]
    implementation: String,
    #[serde(default)]
    soabi: Option<String>,
    #[serde(default)]
    ext_suffix: String,
    #[serde(default)]
    ext_suffixes: Vec<String>,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    machine: String,
    #[serde(default)]
    sys_platform: String,
    #[serde(default)]
    os_name: String,
    #[serde(default)]
    purelib: String,
    #[serde(default)]
    platlib: String,
    #[serde(default)]
    scripts: String,
    #[serde(default)]
    include: String,
    #[serde(default)]
    data: String,
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    base_prefix: String,
    #[serde(default)]
    in_venv: bool,
    #[serde(default)]
    glibc: Option<(u32, u32)>,
    #[serde(default)]
    gil_disabled: bool,
    #[serde(default)]
    debug: bool,
    #[serde(default)]
    abiflags: String,
    #[serde(default)]
    sys_path: Vec<String>,
    #[serde(default)]
    py_version_nodot: String,
}

/// 采集脚本落盘（给 shim 转发用，避免 -c 里的 % 被 cmd 展开）
fn write_script() -> std::io::Result<PathBuf> {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let p = std::env::temp_dir().join(format!("rip-probe-{}-{n}.py", std::process::id()));
    std::fs::write(&p, SCRIPT)?;
    Ok(p)
}

/// 起解释器：先直接 spawn，失败再走 cmd（pyenv-win 的 python 是 .bat shim）
fn run_py(exe: &str) -> std::io::Result<std::process::Output> {
    let mk = |c: &mut Command| {
        c.env("PYTHONIOENCODING", "utf-8").env("PYTHONUTF8", "1");
    };
    let mut c = Command::new(exe);
    c.args(["-c", SCRIPT]);
    mk(&mut c);
    match c.output() {
        Ok(o) => Ok(o),
        Err(e) => {
            let script = write_script()?;
            let mut c = Command::new("cmd");
            c.arg("/c").arg(exe).arg(&script);
            mk(&mut c);
            let r = c.output();
            let _ = std::fs::remove_file(&script);
            match r {
                Ok(o) => Ok(o),
                Err(_) => Err(e),
            }
        }
    }
}

/// 运行解释器采集环境信息
pub fn probe(exe: &str) -> Result<InterpInfo> {
    let out = match run_py(exe) {
        Ok(o) => o,
        Err(e) => return Err(fail(format!("failed to query python: {exe} ({e})"))),
    };
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let lines: Vec<&str> = err.trim().lines().rev().take(3).collect();
        let tail: Vec<&str> = lines.into_iter().rev().collect();
        return Err(fail(format!(
            "failed to query python: {exe}\n{}",
            tail.join("\n")
        )));
    }
    let txt = String::from_utf8_lossy(&out.stdout);
    let raw: Raw = match serde_json::from_str(txt.trim()) {
        Ok(r) => r,
        Err(e) => return Err(fail(format!("failed to parse python info: {exe} ({e})"))),
    };

    let mut sfx: Vec<String> = Vec::new();
    for s in raw
        .ext_suffixes
        .iter()
        .chain(std::iter::once(&raw.ext_suffix))
    {
        if !s.is_empty() && !sfx.contains(s) {
            sfx.push(s.clone());
        }
    }
    let ext_suffix = if raw.ext_suffix.is_empty() {
        sfx.first().cloned().unwrap_or_default()
    } else {
        raw.ext_suffix.clone()
    };
    let executable = if raw.executable.is_empty() {
        exe.to_string()
    } else {
        raw.executable.clone()
    };
    let nodot = if raw.py_version_nodot.is_empty() {
        format!("{}{}", raw.major, raw.minor)
    } else {
        raw.py_version_nodot.clone()
    };

    Ok(InterpInfo {
        executable,
        version: raw.version,
        major: raw.major,
        minor: raw.minor,
        micro: raw.micro,
        implementation: raw.implementation,
        soabi: raw.soabi.filter(|s| !s.is_empty()),
        ext_suffix,
        ext_suffixes: sfx,
        platform: raw.platform,
        machine: raw.machine,
        sys_platform: raw.sys_platform,
        os_name: raw.os_name,
        purelib: raw.purelib,
        platlib: raw.platlib,
        scripts: raw.scripts,
        include: raw.include,
        data: raw.data,
        prefix: raw.prefix,
        base_prefix: raw.base_prefix,
        in_venv: raw.in_venv,
        glibc: raw.glibc,
        gil_disabled: raw.gil_disabled,
        debug: raw.debug,
        abiflags: raw.abiflags,
        sys_path: raw.sys_path,
        py_version_nodot: nodot,
    })
}

/// 从 rip 自身所在位置推断目标解释器：<env>/Scripts/rip.exe -> <env>/Scripts/python.exe
/// pip.exe 是靠 shebang 指向自己所在环境的 python，独立二进制只能这样反推
pub fn python_from_self() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    python_in_env_dir(&dir)
}

/// dir 是 Scripts/bin 且里面有 python 可执行文件时返回它
pub fn python_in_env_dir(dir: &std::path::Path) -> Option<String> {
    let dname = dir.file_name()?.to_string_lossy().to_ascii_lowercase();
    if dname != "scripts" && dname != "bin" {
        return None;
    }
    for c in ["python.exe", "python3.exe", "python", "python3"] {
        let p = dir.join(c);
        if p.is_file() {
            return Some(p.to_string_lossy().to_string());
        }
    }
    None
}

/// 挑解释器：给了 preferred 就直接用，否则按环境变量/自身环境/venv/PATH 顺序试
pub fn find_python(preferred: Option<&str>) -> Result<String> {
    if let Some(p) = preferred {
        let p = p.trim();
        if p.is_empty() {
            return Err(fail("failed to query python: empty interpreter path"));
        }
        probe(p)?;
        return Ok(p.to_string());
    }

    let mut cands: Vec<String> = Vec::new();
    if let Ok(v) = std::env::var("RIP_PYTHON") {
        if !v.trim().is_empty() {
            cands.push(v);
        }
    }
    // 自身所在环境优先于 VIRTUAL_ENV：pip 的 console script 也是这么定的
    if let Some(p) = python_from_self() {
        cands.push(p);
    }
    if let Ok(ve) = std::env::var("VIRTUAL_ENV") {
        let b = PathBuf::from(ve);
        for c in [
            b.join("Scripts").join("python.exe"),
            b.join("bin").join("python"),
        ] {
            if c.is_file() {
                cands.push(c.to_string_lossy().to_string());
            }
        }
    }
    if let Ok(v) = std::env::var("PYTHON") {
        if !v.trim().is_empty() {
            cands.push(v);
        }
    }
    cands.push("python3".to_string());
    cands.push("python".to_string());

    for c in &cands {
        if probe(c).is_ok() {
            return Ok(c.clone());
        }
    }
    Err(fail(format!(
        "failed to find a python interpreter (tried: {})",
        cands.join(", ")
    )))
}

/// 默认解释器
pub fn default_python() -> Result<String> {
    find_python(None)
}

/// 解释器版本 (major, minor, micro)
pub fn python_version_of(exe: &str) -> Result<(u8, u8, u8)> {
    let i = probe(exe)?;
    Ok((i.major, i.minor, i.micro))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_default() {
        if probe("python").is_err() && probe("python3").is_err() {
            return; // 本机没有可用 python
        }
        let exe = default_python().expect("python 在 PATH 上时 default_python 应成功");
        let info = probe(&exe).unwrap();
        assert_eq!(info.major, 3);
        assert!(!info.ext_suffix.is_empty());
        assert!(!info.executable.is_empty());
        assert!(!info.sys_path.is_empty());
        assert!(info.py_version_nodot.chars().all(|c| c.is_ascii_digit()));
        assert_eq!(info.py_version_nodot, info.python_version_nodot());
        assert_eq!(
            info.py_version_nodot,
            format!("{}{}", info.major, info.minor)
        );
    }

    #[test]
    fn find_some() {
        if probe("python").is_err() {
            return;
        }
        let p = find_python(Some("python")).unwrap();
        assert!(!p.is_empty());
    }

    #[test]
    fn version_of() {
        if probe("python").is_err() && probe("python3").is_err() {
            return;
        }
        let exe = default_python().unwrap();
        let (a, b, c) = python_version_of(&exe).unwrap();
        let i = probe(&exe).unwrap();
        assert_eq!((a, b, c), (i.major, i.minor, i.micro));
        assert!(a >= 3);
    }

    #[test]
    fn missing_exe() {
        assert!(probe("no-such-python-xyz").is_err());
        assert!(find_python(Some("")).is_err());
    }

    #[test]
    fn env_dir_python_detect() {
        let d = tempfile::tempdir().unwrap();
        let sc = d.path().join("Scripts");
        std::fs::create_dir_all(&sc).unwrap();
        assert!(python_in_env_dir(&sc).is_none());
        std::fs::write(sc.join("python.exe"), b"x").unwrap();
        assert!(python_in_env_dir(&sc).is_some());
        let other = d.path().join("nope");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("python.exe"), b"x").unwrap();
        assert!(python_in_env_dir(&other).is_none());
    }
}
