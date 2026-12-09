// wheel 安装 / 卸载 / freeze / check / show 与表格输出
use crate::core::error::{Result, RipError};
use crate::core::log;
use crate::core::metadata::{self, InstalledDist};
use crate::core::pep425::TagSet;
use crate::core::pep440::Version;
use crate::core::pep508::{MarkerEnv, Requirement};
use crate::core::pyenv::InterpInfo;
use crate::{diagln, diagwarn};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// `--src` / 默认可编辑克隆根：<prefix>/src（Windows 为 <prefix>\src）
pub fn src_dir(info: &InterpInfo, src: Option<&Path>) -> PathBuf {
    match src {
        Some(p) => p.to_path_buf(),
        None => {
            let p = if info.prefix.is_empty() {
                PathBuf::from(".")
            } else {
                PathBuf::from(&info.prefix)
            };
            p.join("src")
        }
    }
}

/// PEP 668 的三个探测位置（Unix/Windows/Debian dist-packages）
fn ext_candidates(
    info: &InterpInfo,
    prefix: Option<&Path>,
    purelib: Option<&Path>,
) -> Vec<PathBuf> {
    let mm = format!("{}.{}", info.major, info.minor);
    let mut out: Vec<PathBuf> = Vec::new();
    for p in [Some(PathBuf::from(&info.prefix)), prefix.map(PathBuf::from)]
        .into_iter()
        .flatten()
    {
        if p.as_os_str().is_empty() {
            continue;
        }
        out.push(
            p.join("lib")
                .join(format!("python{mm}"))
                .join("EXTERNALLY-MANAGED"),
        );
        out.push(p.join("Lib").join("EXTERNALLY-MANAGED"));
    }
    for p in [
        Some(PathBuf::from(&info.purelib)),
        purelib.map(PathBuf::from),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(par) = p.parent() {
            out.push(par.join("EXTERNALLY-MANAGED"));
        }
    }
    out
}

/// 找到 EXTERNALLY-MANAGED 文件（PEP 668）
pub fn ext_managed(
    info: &InterpInfo,
    prefix: Option<&Path>,
    purelib: Option<&Path>,
) -> Option<PathBuf> {
    ext_candidates(info, prefix, purelib)
        .into_iter()
        .find(|p| p.is_file())
}

/// PEP 668 报错文案（externally-managed-environment）
pub fn ext_managed_err() -> RipError {
    RipError::Msg(
        "error: externally-managed-environment\n\n\
         This environment is externally managed\n\
         (to install Python packages system-wide, try your system package manager)\n\n\
         note: If you believe this is a mistake, pass --break-system-packages to override it.\n\
         hint: See PEP 668 for the detailed specification."
            .to_string(),
    )
}

/// 是否以 root/管理员身份运行。
///
/// Unix 用 std::env 里最可靠的几个变量判断（USER/LOGNAME/HOME）；
/// Windows 上 pip 本身不做 root 警告（win32 直接返回），这里同样始终视为非 root
pub fn is_root() -> bool {
    if cfg!(windows) {
        return false;
    }
    std::env::var("USER").map(|v| v == "root").unwrap_or(false)
        || std::env::var("LOGNAME")
            .map(|v| v == "root")
            .unwrap_or(false)
        || std::env::var("HOME").map(|v| v == "/root").unwrap_or(false)
}

const ROOT_MSG: &str = "Running rip as the 'root' user can result in broken permissions and \
conflicting behaviour with the system package manager, possibly rendering your system unusable. \
It is recommended to use a virtual environment instead: https://pip.pypa.io/warnings/venv. \
Use the --root-user-action option if you know what you are doing and want to suppress this warning.";

/// `--root-user-action`：warn 提示 / ignore 静默 / fail 报错退出
pub fn root_action(action: &str, root: bool) -> Result<()> {
    match action {
        "warn" => {
            if root {
                diagwarn!("WARNING: {ROOT_MSG}");
            }
        }
        "ignore" => {}
        "fail" => {
            if root {
                return Err(RipError::Msg(format!("ERROR: {ROOT_MSG}")));
            }
        }
        other => {
            return Err(RipError::Msg(format!(
                "ERROR: Invalid value for '--root-user-action': '{other}' (choose from 'warn', 'ignore', 'fail')"
            )));
        }
    }
    Ok(())
}

/// 安装位置布局
#[derive(Debug, Clone)]
pub struct Scheme {
    pub purelib: PathBuf,
    pub platlib: PathBuf,
    pub scripts: PathBuf,
    pub data: PathBuf,
    pub headers: PathBuf,
    pub include: PathBuf,
    pub prefix: PathBuf,
}

/// 平台 include 子目录名
fn inc_dir() -> &'static str {
    if cfg!(windows) {
        "Include"
    } else {
        "include"
    }
}

/// --target：所有目录落在同一棵树
fn flat_scheme(info: &InterpInfo, t: &Path) -> Scheme {
    let t = t.to_path_buf();
    let inc = if info.include.is_empty() {
        t.join(inc_dir())
    } else {
        PathBuf::from(&info.include)
    };
    Scheme {
        purelib: t.clone(),
        platlib: t.clone(),
        scripts: t.join(if cfg!(windows) { "Scripts" } else { "bin" }),
        data: t.clone(),
        headers: inc.clone(),
        include: inc,
        prefix: if info.prefix.is_empty() {
            t
        } else {
            PathBuf::from(&info.prefix)
        },
    }
}

/// --user：Windows 走 %APPDATA%\Python\Python<mm>，Unix 走 ~/.local
fn user_scheme(info: &InterpInfo) -> Result<Scheme> {
    let mm = format!("{}{}", info.major, info.minor);
    if cfg!(windows) {
        let app =
            dirs::config_dir().ok_or_else(|| RipError::msg("ERROR: cannot locate %APPDATA%"))?;
        let base = app.join("Python").join(format!("Python{mm}"));
        let sp = base.join("site-packages");
        return Ok(Scheme {
            purelib: sp.clone(),
            platlib: sp,
            scripts: base.join("Scripts"),
            data: base.clone(),
            headers: base.join("Include"),
            include: base.join("Include"),
            prefix: base,
        });
    }
    let home =
        dirs::home_dir().ok_or_else(|| RipError::msg("ERROR: cannot locate home directory"))?;
    let base = home.join(".local");
    let py = format!("python{}.{}", info.major, info.minor);
    let sp = base.join("lib").join(&py).join("site-packages");
    let inc = base.join("include").join(&py);
    Ok(Scheme {
        purelib: sp.clone(),
        platlib: sp,
        scripts: base.join("bin"),
        data: base.clone(),
        headers: inc.clone(),
        include: inc,
        prefix: base,
    })
}

/// --prefix：Unix 展开 lib/python<X.Y>/site-packages，Windows 直接用该目录
fn prefix_scheme(info: &InterpInfo, p: &Path) -> Scheme {
    let p = p.to_path_buf();
    if cfg!(windows) {
        return Scheme {
            purelib: p.clone(),
            platlib: p.clone(),
            scripts: p.join("Scripts"),
            data: p.clone(),
            headers: p.join("Include"),
            include: p.join("Include"),
            prefix: p,
        };
    }
    let sp = p
        .join("lib")
        .join(format!("python{}.{}", info.major, info.minor))
        .join("site-packages");
    Scheme {
        purelib: sp.clone(),
        platlib: sp,
        scripts: p.join("bin"),
        data: p.clone(),
        headers: p.join("include"),
        include: p.join("include"),
        prefix: p,
    }
}

/// 解析目标位置；target=--target 目录，user=--user，prefix=--prefix
pub fn scheme_for(
    info: &InterpInfo,
    target: Option<&Path>,
    user: bool,
    prefix: Option<&Path>,
) -> Result<Scheme> {
    if let Some(t) = target {
        return Ok(flat_scheme(info, t));
    }
    if user {
        return user_scheme(info);
    }
    if let Some(p) = prefix {
        return Ok(prefix_scheme(info, p));
    }
    let prefix = PathBuf::from(&info.prefix);
    let inc = if info.include.is_empty() {
        prefix.join(inc_dir())
    } else {
        PathBuf::from(&info.include)
    };
    Ok(Scheme {
        purelib: PathBuf::from(&info.purelib),
        platlib: PathBuf::from(&info.platlib),
        scripts: PathBuf::from(&info.scripts),
        data: PathBuf::from(&info.data),
        headers: inc.clone(),
        include: inc,
        prefix,
    })
}

/// 列出 site-packages 搜索路径（用于 list/show/freeze）
pub fn installed_paths(
    info: &InterpInfo,
    target: Option<&Path>,
    user: bool,
) -> Result<Vec<PathBuf>> {
    if let Some(t) = target {
        return Ok(vec![t.to_path_buf()]);
    }
    let sc = scheme_for(info, None, user, None)?;
    let mut v = vec![sc.purelib.clone()];
    if sc.platlib != sc.purelib {
        v.push(sc.platlib);
    }
    // venv 里 user site 不可见（与 pip 一致）；其它情况要能查到 --user 装的包
    if !user && !info.in_venv {
        if let Ok(us) = user_scheme(info) {
            if us.purelib != v[0] {
                v.push(us.purelib);
            }
        }
    }
    Ok(v)
}

/// 安装开关
#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub upgrade: bool,
    pub force_reinstall: bool,
    pub ignore_installed: bool,
    pub compile: bool,
    pub quiet: bool,
    pub verbose: u8,
    pub dry_run: bool,
    pub no_warn_script_location: bool,
    pub no_warn_script_location_alt: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        InstallOptions {
            upgrade: false,
            force_reinstall: false,
            ignore_installed: false,
            compile: true,
            quiet: false,
            verbose: 0,
            dry_run: false,
            no_warn_script_location: false,
            no_warn_script_location_alt: false,
        }
    }
}

/// 单个 wheel 的安装结果
#[derive(Debug, Clone, Default)]
pub struct InstallOutcome {
    pub name: String,
    pub version: String,
    pub files: Vec<PathBuf>,
    pub scripts: Vec<PathBuf>,
    pub reinstalled: bool,
}

pub struct Installer<'a> {
    pub info: &'a InterpInfo,
    pub tags: &'a TagSet,
    pub scheme: Scheme,
    pub opts: InstallOptions,
}

// ---- 小工具 ----

/// urlsafe base64 无 padding
fn b64u(d: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::with_capacity(d.len().div_ceil(3) * 4);
    for c in d.chunks(3) {
        let b1 = *c.get(1).unwrap_or(&0) as u32;
        let b2 = *c.get(2).unwrap_or(&0) as u32;
        let n = ((c[0] as u32) << 16) | (b1 << 8) | b2;
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            s.push(T[(n >> 6) as usize & 63] as char);
        }
        if c.len() > 2 {
            s.push(T[n as usize & 63] as char);
        }
    }
    s
}

/// RECORD 用的 sha256 摘要
fn sha256_b64(d: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(d);
    b64u(&h.finalize())
}

/// 路径统一成 / 分隔
fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// 拒绝绝对路径与 .. 段
fn unsafe_rel(n: &str) -> bool {
    let n = n.replace('\\', "/");
    if n.is_empty() || n.starts_with('/') {
        return true;
    }
    for c in n.split('/') {
        if c == ".." {
            return true;
        }
        if c.len() >= 2 && c.as_bytes()[1] == b':' {
            return true;
        }
    }
    false
}

/// 建父目录后落盘
fn put(dst: &Path, data: &[u8]) -> Result<()> {
    if let Some(d) = dst.parent() {
        fs::create_dir_all(d)?;
    }
    fs::write(dst, data)?;
    Ok(())
}

/// 取 zip 里的文本条目
fn read_entry(zip: &mut zip::ZipArchive<File>, name: &str) -> Option<String> {
    let mut f = zip.by_name(name).ok()?;
    let mut s = String::new();
    f.read_to_string(&mut s).ok()?;
    Some(s)
}

/// `<name>-<ver>` 拆成包名与版本
fn split_stem(s: &str) -> (String, String) {
    match s.rfind('-') {
        Some(i) if i + 1 < s.len() => (s[..i].to_string(), s[i + 1..].to_string()),
        _ => (s.to_string(), String::new()),
    }
}

/// 解析 `mod.sub:func [extra]`
fn split_ep(v: &str) -> Option<(String, String, Vec<String>)> {
    let (md, rest) = v.trim().split_once(':')?;
    let md = md.trim();
    let rest = rest.trim();
    let cut = rest
        .find(|c: char| c == '[' || c.is_whitespace())
        .unwrap_or(rest.len());
    let attr = rest[..cut].trim();
    if md.is_empty() || attr.is_empty() {
        return None;
    }
    let tail = rest[cut..].replace(['[', ']'], " ");
    let extra: Vec<String> = tail
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    Some((md.to_string(), attr.to_string(), extra))
}

/// gui_scripts 优先 pythonw.exe
fn gui_py(py: &str) -> String {
    let w = py.replace("python.exe", "pythonw.exe");
    if w != py && Path::new(&w).exists() {
        w
    } else {
        py.to_string()
    }
}

/// 是否是 extras 守卫的依赖（pip 的 show 会把这些从 Requires 里剔掉）
fn is_extra_req(r: &str) -> bool {
    if let Ok(req) = Requirement::parse(r) {
        if let Some(m) = &req.marker {
            return m.to_string().contains("extra");
        }
        return false;
    }
    match r.split_once(';') {
        Some((_, mk)) => mk.contains("extra"),
        None => false,
    }
}

/// 依赖名，解析失败时手工截断
fn req_name(r: &str) -> Option<String> {
    if let Ok(req) = Requirement::parse(r) {
        return Some(req.name);
    }
    let t = r.trim();
    let cut = t
        .find(|c: char| {
            c.is_whitespace() || matches!(c, '[' | '<' | '>' | '=' | '!' | '~' | ';' | '(')
        })
        .unwrap_or(t.len());
    let n = t[..cut].trim();
    if n.is_empty() {
        None
    } else {
        Some(n.to_string())
    }
}

/// 读 METADATA 的 Metadata-Version 行
fn meta_version(dir: &Path) -> String {
    let t = fs::read_to_string(dir.join("METADATA")).unwrap_or_default();
    for l in t.lines() {
        if let Some(v) = l.strip_prefix("Metadata-Version:") {
            return v.trim().to_string();
        }
    }
    String::new()
}

/// 去掉 shebang 行，返回脚本正文
fn strip_shebang(t: &str) -> &str {
    if t.starts_with("#!") {
        match t.find('\n') {
            Some(i) => &t[i + 1..],
            None => "",
        }
    } else {
        t
    }
}

#[cfg(windows)]
const LAUNCHER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rip-launcher.exe"));
/// 载荷标记
#[cfg(windows)]
const MARKER: &[u8] = b"\n##!RIP-LAUNCH-V1!##\n";

/// 写 Windows 启动器：exe 本体 + 标记 + 每行一个参数
#[cfg(windows)]
fn write_launcher(dst: &Path, py: &str, args: &[String]) -> Result<()> {
    let mut buf = Vec::with_capacity(LAUNCHER.len() + MARKER.len() + 64);
    buf.extend_from_slice(LAUNCHER);
    buf.extend_from_slice(MARKER);
    buf.extend_from_slice(py.as_bytes());
    buf.push(b'\n');
    for a in args {
        buf.extend_from_slice(a.as_bytes());
        buf.push(b'\n');
    }
    put(dst, &buf)
}

/// 追加 .exe 后缀
#[cfg(windows)]
fn exe_path(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(".exe");
    PathBuf::from(s)
}

/// 加可执行位
#[cfg(unix)]
fn make_exec(p: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut m = fs::metadata(p)?.permissions();
    m.set_mode(0o755);
    fs::set_permissions(p, m)?;
    Ok(())
}

impl<'a> Installer<'a> {
    pub fn new(
        info: &'a InterpInfo,
        tags: &'a TagSet,
        scheme: Scheme,
        opts: InstallOptions,
    ) -> Self {
        Installer {
            info,
            tags,
            scheme,
            opts,
        }
    }

    /// 写 .data/scripts 下的脚本，返回实际落地文件
    fn put_script(&self, dst: &Path, raw: &[u8]) -> Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        if dst
            .extension()
            .map(|e| e.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
        {
            put(dst, raw)?;
            out.push(dst.to_path_buf());
            return Ok(out);
        }
        #[cfg(windows)]
        {
            put(dst, raw)?;
            out.push(dst.to_path_buf());
            let exe = exe_path(dst);
            write_launcher(&exe, &self.info.executable, &[slash(dst)])?;
            out.push(exe);
        }
        #[cfg(not(windows))]
        {
            let text = String::from_utf8_lossy(raw);
            let body = format!("#!{}\n{}", self.info.executable, strip_shebang(&text));
            put(dst, body.as_bytes())?;
            make_exec(dst)?;
            out.push(dst.to_path_buf());
        }
        Ok(out)
    }

    /// 生成 entry point 启动器，返回落地文件
    fn entry_launcher(
        &self,
        dst: &Path,
        py: &str,
        code: &str,
        extra: &[String],
    ) -> Result<PathBuf> {
        #[cfg(windows)]
        {
            let mut args = vec!["-c".to_string(), code.to_string()];
            args.extend_from_slice(extra);
            let exe = exe_path(dst);
            write_launcher(&exe, py, &args)?;
            Ok(exe)
        }
        #[cfg(not(windows))]
        {
            let _ = extra;
            let body = format!("#!{py}\n{code}\n");
            put(dst, body.as_bytes())?;
            make_exec(dst)?;
            Ok(dst.to_path_buf())
        }
    }

    /// 最佳努力编译 .pyc，失败忽略
    fn compile(&self, lib: &Path) {
        let _ = std::process::Command::new(&self.info.executable)
            .arg("-m")
            .arg("compileall")
            .arg("-q")
            .arg(lib)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }

    /// scripts 目录不在 PATH 时的警告
    fn warn_scripts(&self, names: &[String]) {
        if names.is_empty()
            || self.opts.quiet
            || self.opts.no_warn_script_location
            || self.opts.no_warn_script_location_alt
            || self.info.in_venv
        {
            return;
        }
        let d = &self.scheme.scripts;
        let path = std::env::var("PATH").unwrap_or_default();
        let target = slash(d).to_lowercase();
        if std::env::split_paths(&path).any(|p| slash(&p).to_lowercase() == target) {
            return;
        }
        for n in names {
            diagwarn!(
                "WARNING: The script {n} is installed in '{}' which is not on PATH.",
                d.display()
            );
        }
        diagln!(
            "  Consider adding this directory to PATH or, if you prefer to suppress this warning, use --no-warn-script-location."
        );
    }

    /// 安装一个 .whl 文件；editable 由调用方给定（可编辑目录安装为 true），决定 direct_url 形态
    pub fn install_wheel(
        &self,
        wheel: &Path,
        requested: bool,
        direct_url: Option<&str>,
        editable: bool,
    ) -> Result<InstallOutcome> {
        let fname = wheel
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        log::set_ctx(format!("wheel {fname}"));
        let mut zip = zip::ZipArchive::new(File::open(wheel)?)?;
        // 定位 dist-info
        let mut di = String::new();
        for i in 0..zip.len() {
            let n = {
                let f = zip.by_index(i)?;
                f.name().to_string()
            };
            let top = n.split('/').next().unwrap_or("");
            if top.ends_with(".dist-info") {
                di = top.to_string();
                break;
            }
        }
        if di.is_empty() {
            return Err(RipError::msg(format!(
                "ERROR: {fname} is not a valid wheel: no .dist-info directory found"
            )));
        }
        let wtext = read_entry(&mut zip, &format!("{di}/WHEEL")).unwrap_or_default();
        let wm = metadata::parse_wheel_meta(&wtext);
        // 纯 py wheel 直接接受
        if !fname.contains("-none-any.whl")
            && !wm.tags.iter().any(|t| self.tags.best_for(t).is_some())
        {
            return Err(RipError::msg(format!(
                "ERROR: {fname} is not a supported wheel on this platform."
            )));
        }
        let (nm, ver) = split_stem(di.trim_end_matches(".dist-info"));
        let lib = if wm.root_is_purelib {
            self.scheme.purelib.clone()
        } else {
            self.scheme.platlib.clone()
        };
        let reinstalled = lib.join(&di).exists();
        // 先规划落地位置并校验路径
        let mut plan: Vec<(usize, PathBuf, bool, bool)> = Vec::new();
        for i in 0..zip.len() {
            let name = {
                let f = zip.by_index(i)?;
                if f.is_dir() {
                    continue;
                }
                f.name().to_string()
            };
            if unsafe_rel(&name) {
                return Err(RipError::msg(format!(
                    "ERROR: unsafe path in wheel: {name}"
                )));
            }
            let cs: Vec<&str> = name
                .split('/')
                .filter(|c| !c.is_empty() && *c != ".")
                .collect();
            if cs.is_empty() {
                continue;
            }
            let top = cs[0];
            if top.ends_with(".data") {
                if cs.len() < 3 {
                    continue;
                }
                let key = cs[1];
                let mut p = match key {
                    "purelib" => self.scheme.purelib.clone(),
                    "platlib" => self.scheme.platlib.clone(),
                    "scripts" => self.scheme.scripts.clone(),
                    "data" => self.scheme.data.clone(),
                    "headers" => self.scheme.headers.clone(),
                    _ => continue,
                };
                for c in &cs[2..] {
                    p.push(c);
                }
                plan.push((
                    i,
                    p,
                    key == "scripts",
                    !matches!(key, "purelib" | "platlib"),
                ));
            } else {
                let mut p = lib.clone();
                for c in &cs {
                    p.push(c);
                }
                plan.push((i, p, false, false));
            }
        }
        // 落地清单：路径 + 是否按绝对路径写进 RECORD
        let mut inst: Vec<(PathBuf, bool)> = Vec::new();
        let mut scripts: Vec<PathBuf> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        if !self.opts.dry_run {
            if self.opts.verbose > 0 && !self.opts.quiet {
                diagln!("  Unpacking {fname}");
            }
            for (i, dst, is_script, abs) in plan {
                let mut buf = Vec::new();
                {
                    let mut f = zip.by_index(i)?;
                    f.read_to_end(&mut buf)?;
                }
                log::set_ctx(format!("path {}", dst.display()));
                if is_script {
                    let made = self.put_script(&dst, &buf)?;
                    scripts.extend(made.iter().cloned());
                    inst.extend(made.into_iter().map(|p| (p, abs)));
                } else {
                    put(&dst, &buf)?;
                    inst.push((dst, abs));
                }
            }
            // entry points 启动器
            let ep = read_entry(&mut zip, &format!("{di}/entry_points.txt")).unwrap_or_default();
            for (grp, enm, val) in metadata::parse_entry_points(&ep) {
                let gui = match grp.as_str() {
                    "console_scripts" => false,
                    "gui_scripts" => true,
                    _ => continue,
                };
                let (md, attr, extra) = match split_ep(&val) {
                    Some(x) => x,
                    None => continue,
                };
                let code = format!("import sys; from {md} import {attr}; sys.exit({attr}())");
                let py = if gui {
                    gui_py(&self.info.executable)
                } else {
                    self.info.executable.clone()
                };
                let dst = self.scheme.scripts.join(&enm);
                let made = self.entry_launcher(&dst, &py, &code, &extra)?;
                names.push(
                    made.file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| enm.clone()),
                );
                scripts.push(made.clone());
                inst.push((made, true));
            }
            // 元数据文件
            let didir = lib.join(&di);
            let p = didir.join("INSTALLER");
            put(&p, b"rip\n")?;
            inst.push((p, false));
            if requested {
                let p = didir.join("REQUESTED");
                put(&p, b"")?;
                inst.push((p, false));
            }
            if let Some(u) = direct_url {
                // PEP 610 三选一：可编辑目录写 dir_info{editable}，普通本地目录写 dir_info{}，
                // 归档（wheel/sdist）写 archive_info{} —— 与 pip 的形态一致
                let js = if editable && u.starts_with("file://") {
                    format!("{{\"url\":\"{u}\",\"dir_info\":{{\"editable\":true}}}}")
                } else if u.starts_with("file://") && !is_archive_url(u) {
                    format!("{{\"url\":\"{u}\",\"dir_info\":{{}}}}")
                } else {
                    format!("{{\"url\":\"{u}\",\"archive_info\":{{}}}}")
                };
                let p = didir.join("direct_url.json");
                put(&p, js.as_bytes())?;
                inst.push((p, false));
            }
            // 先编译，编译出的 .pyc 也要记进 RECORD（与 pip 一致）
            if self.opts.compile {
                self.compile(&lib);
                let mut pycs: Vec<PathBuf> = Vec::new();
                for (f, _) in &inst {
                    if f.extension().map(|e| e == "py").unwrap_or(false) {
                        if let (Some(dir), Some(stem)) = (f.parent(), f.file_stem()) {
                            let st = stem.to_string_lossy().to_string();
                            let pcd = dir.join("__pycache__");
                            if let Ok(rd) = fs::read_dir(&pcd) {
                                for e in rd.flatten() {
                                    let n = e.file_name().to_string_lossy().to_string();
                                    if n.starts_with(&format!("{st}.")) && n.ends_with(".pyc") {
                                        pycs.push(e.path());
                                    }
                                }
                            }
                        }
                    }
                }
                for p in pycs {
                    if !inst.iter().any(|(x, _)| *x == p) {
                        inst.push((p, false));
                    }
                }
            }
            // RECORD：site-packages 内记相对路径，scripts/data 记绝对路径；
            // 自身只列一次且 hash/size 留空（pip 就是这么写的）
            let self_rec = didir.join("RECORD");
            let mut rows: Vec<String> = Vec::with_capacity(inst.len() + 1);
            for (f, abs) in &inst {
                if *f == self_rec {
                    continue;
                }
                let data = fs::read(f).unwrap_or_default();
                let s = match f.strip_prefix(&lib) {
                    Ok(r) if !*abs => slash(r),
                    _ => slash(f),
                };
                rows.push(format!("{s},sha256={},{}", sha256_b64(&data), data.len()));
            }
            rows.push(format!("{di}/RECORD,,"));
            let rec = didir.join("RECORD");
            put(&rec, format!("{}\n", rows.join("\n")).as_bytes())?;
            inst.push((rec, false));
            self.warn_scripts(&names);
        }
        let files: Vec<PathBuf> = inst.into_iter().map(|(p, _)| p).collect();
        Ok(InstallOutcome {
            name: nm,
            version: ver,
            files,
            scripts,
            reinstalled,
        })
    }

    /// 卸载已安装的发行版，返回被删除的文件
    pub fn uninstall(&self, dist: &InstalledDist, dry_run: bool) -> Result<Vec<PathBuf>> {
        let root = dist
            .dist_info
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        let text = fs::read_to_string(dist.dist_info.join("RECORD")).unwrap_or_default();
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut rd = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(text.as_bytes());
        for rec in rd.records().flatten() {
            let f = match rec.get(0) {
                Some(f) => f.trim(),
                None => continue,
            };
            if f.is_empty() || f.contains("..") {
                continue;
            }
            let p = Path::new(f);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                root.join(p)
            };
            if abs == root {
                continue;
            }
            paths.push(abs);
        }
        let mut del: Vec<PathBuf> = Vec::new();
        for p in &paths {
            if !p.exists() {
                continue;
            }
            del.push(p.clone());
            if !dry_run {
                let _ = fs::remove_file(p);
            }
        }
        if !dry_run {
            // 自底向上清空目录，不越过 scheme 根
            let roots = [
                &self.scheme.purelib,
                &self.scheme.platlib,
                &self.scheme.scripts,
                &self.scheme.data,
            ];
            let mut dirs: Vec<PathBuf> = del
                .iter()
                .filter_map(|p| p.parent().map(|d| d.to_path_buf()))
                .collect();
            dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
            dirs.dedup();
            for d in dirs {
                if roots.contains(&&d) {
                    continue;
                }
                let _ = fs::remove_dir(&d);
            }
            let _ = fs::remove_dir_all(&dist.dist_info);
        }
        Ok(del)
    }
}

/// freeze 选项
#[derive(Debug, Clone, Default)]
pub struct FreezeOptions {
    pub all: bool,
    pub exclude_editable: bool,
    pub local_only: bool,
    pub skip: Vec<String>,
}

/// freeze 默认跳过的包（pip 的 --all 语义）
const FREEZE_SKIP: [&str; 4] = ["pip", "setuptools", "distribute", "wheel"];

/// file:// URL -> 本地路径（顺带去掉尾部斜杠），百分号转义由 url crate 解码
fn url_path(u: &str) -> Option<PathBuf> {
    let p = url::Url::parse(u).ok()?.to_file_path().ok()?;
    Some(p.components().collect())
}

/// 可编辑目录是带远端的 git 工作树时取 pip 的 `git+<远端>@<提交>` 形态，否则 None
fn git_src(p: &Path) -> Option<String> {
    let run = |a: &[&str]| -> Option<String> {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(p)
            .args(a)
            .output()
            .ok()?;
        if !o.status.success() {
            return None;
        }
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    };
    let u = run(&["config", "--get", "remote.origin.url"])?;
    let sha = run(&["rev-parse", "HEAD"])?;
    Some(format!("git+{u}@{sha}"))
}

/// freeze 行：按 canonical name 排序，editable 写 -e
pub fn freeze_lines(dists: &[InstalledDist], opts: &FreezeOptions) -> Vec<String> {
    let skip: HashSet<String> = opts
        .skip
        .iter()
        .map(|s| metadata::canonicalize_name(s))
        .collect();
    let mut v: Vec<&InstalledDist> = dists
        .iter()
        .filter(|d| {
            let cn = metadata::canonicalize_name(&d.display_name);
            if !opts.all && FREEZE_SKIP.contains(&cn.as_str()) {
                return false;
            }
            !skip.contains(&cn) && !skip.contains(&metadata::canonicalize_name(&d.name))
        })
        .collect();
    v.sort_by_key(|d| metadata::canonicalize_name(&d.display_name));
    let mut out = Vec::with_capacity(v.len());
    for d in v {
        if opts.exclude_editable && d.editable {
            continue;
        }
        if opts.local_only && !d.editable {
            continue;
        }
        let du = d.direct_url.as_ref();
        // VCS 源：`<vcs>+<url>@<commit_id>`，可编辑再套 -e 与 #egg
        if let Some(vi) = du.and_then(|x| x.vcs_info.as_ref()) {
            let mut s = format!(
                "{}+{}",
                vi.get("vcs").and_then(|x| x.as_str()).unwrap_or("git"),
                du.map(|x| x.url.clone()).unwrap_or_default()
            );
            if let Some(c) = vi
                .get("commit_id")
                .and_then(|x| x.as_str())
                .filter(|c| !c.is_empty())
            {
                s.push('@');
                s.push_str(c);
            }
            out.push(if d.editable {
                format!("-e {s}#egg={}", d.display_name)
            } else {
                format!("{} @ {s}", d.display_name)
            });
            continue;
        }
        let loc = du.and_then(|x| url_path(&x.url));
        if d.editable {
            match loc.as_deref().and_then(git_src) {
                // 可编辑的 git 工作树：pip 的 git+ 形态
                Some(g) => out.push(format!("-e {g}#egg={}", d.display_name)),
                None => {
                    // pip 会给本地可编辑安装补一行来源注释
                    if let Some(p) = loc.as_deref() {
                        out.push(edit_note(d, p));
                    }
                    let s = loc
                        .map(|p| normcase(&p))
                        .or_else(|| du.map(|x| x.url.clone()).filter(|u| !u.is_empty()))
                        .unwrap_or_else(|| ".".to_string());
                    out.push(format!("-e {s}"));
                }
            }
            continue;
        }
        // 普通本地目录安装：pip 打 `name @ file:///…`
        if let Some(x) = du {
            if x.dir_info.is_some() && !x.url.is_empty() {
                out.push(format!("{} @ {}", d.display_name, x.url));
                continue;
            }
        }
        out.push(format!("{}=={}", d.display_name, d.version));
    }
    out
}

/// pip 对本地可编辑安装补的来源注释行
fn edit_note(d: &InstalledDist, loc: &std::path::Path) -> String {
    if loc.join(".git").exists() {
        format!(
            "# Editable Git install with no remote ({}=={})",
            d.display_name, d.version
        )
    } else {
        format!(
            "# Editable install with no version control ({}=={})",
            d.display_name, d.version
        )
    }
}

/// 本地 URL 是否指向归档
fn is_archive_url(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    [".whl", ".tar.gz", ".tgz", ".zip", ".tar.bz2"]
        .iter()
        .any(|e| l.ends_with(e))
}

/// pip 的 os.path.normcase：Windows 下盘符小写
fn normcase(p: &std::path::Path) -> String {
    let s = p.display().to_string();
    if cfg!(windows) {
        let b = s.as_bytes();
        if b.len() > 1 && b[1] == b':' && b[0].is_ascii_uppercase() {
            return format!("{}{}", (b[0] as char).to_ascii_lowercase(), &s[1..]);
        }
    }
    s
}

/// 返回 broken 依赖描述行（空 = 没问题）
pub fn check_requirements(dists: &[InstalledDist], env: &MarkerEnv) -> Vec<String> {
    let mut idx: HashMap<String, &InstalledDist> = HashMap::with_capacity(dists.len());
    for d in dists {
        idx.insert(metadata::canonicalize_name(&d.display_name), d);
    }
    // pip 的 cmd_check：先把所有「没装」的报完，再报版本冲突
    let mut miss = Vec::new();
    let mut conflict = Vec::new();
    for d in dists {
        let me = metadata::canonicalize_name(&d.display_name);
        for r in &d.metadata.requires_dist {
            let req = match Requirement::parse(r) {
                Ok(x) => x,
                Err(_) => continue,
            };
            // marker 按当前环境求值，extra 守卫的条目自然为假
            if let Some(m) = &req.marker {
                if !m.evaluate(env) {
                    continue;
                }
            }
            let dep = metadata::canonicalize_name(&req.name);
            if dep == me {
                continue;
            }
            match idx.get(&dep) {
                None => miss.push(format!(
                    "{} {} requires {}, which is not installed.",
                    d.display_name, d.version, req.name
                )),
                Some(have) => {
                    if req.specifier.is_empty() {
                        continue;
                    }
                    let v = match Version::parse(&have.version) {
                        Ok(v) => v,
                        Err(_) => continue,
                    };
                    if !req.specifier.contains(&v) {
                        conflict.push(format!(
                            "{} {} has requirement {}{}, but you have {} {}.",
                            d.display_name,
                            d.version,
                            req.name,
                            req.specifier,
                            have.display_name,
                            have.version
                        ));
                    }
                }
            }
        }
    }
    miss.extend(conflict);
    miss
}

/// `rip show` 的正文
pub fn show_dist(d: &InstalledDist, files: bool, verbose: bool) -> String {
    let m = &d.metadata;
    let loc = d
        .dist_info
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let mut s = String::new();
    s.push_str(&format!("Name: {}\n", d.display_name));
    s.push_str(&format!("Version: {}\n", d.version));
    s.push_str(&format!(
        "Summary: {}\n",
        m.summary.clone().unwrap_or_default()
    ));
    s.push_str(&format!(
        "Home-page: {}\n",
        m.home_page.clone().unwrap_or_default()
    ));
    s.push_str(&format!(
        "Author: {}\n",
        m.author.clone().unwrap_or_default()
    ));
    s.push_str(&format!(
        "Author-email: {}\n",
        m.author_email.clone().unwrap_or_default()
    ));
    s.push_str(&format!(
        "License: {}\n",
        m.license.clone().unwrap_or_default()
    ));
    s.push_str(&format!("Location: {}\n", loc.display()));
    let mut reqs: Vec<String> = m
        .requires_dist
        .iter()
        .filter(|r| !is_extra_req(r))
        .filter_map(|r| req_name(r))
        .collect();
    reqs.sort();
    reqs.dedup();
    s.push_str(&format!("Requires: {}\n", reqs.join(", ")));
    // Required-by：现场查一次该目录下的已装包
    let all = metadata::list_installed(std::slice::from_ref(&loc)).unwrap_or_default();
    let me = metadata::canonicalize_name(&d.display_name);
    let mut rb: Vec<String> = Vec::new();
    for o in &all {
        if metadata::canonicalize_name(&o.display_name) == me {
            continue;
        }
        if o.metadata
            .requires_dist
            .iter()
            .filter(|r| !is_extra_req(r))
            .any(|r| {
                req_name(r)
                    .map(|n| metadata::canonicalize_name(&n) == me)
                    .unwrap_or(false)
            })
        {
            rb.push(o.display_name.clone());
        }
    }
    rb.sort();
    rb.dedup();
    s.push_str(&format!("Required-by: {}\n", rb.join(", ")));
    if verbose {
        s.push_str(&format!(
            "Metadata-Version: {}\n",
            meta_version(&d.dist_info)
        ));
        for c in &m.classifiers {
            s.push_str(&format!("Classifier: {c}\n"));
        }
        for (k, v) in &m.project_urls {
            s.push_str(&format!("Project-URL: {k}, {v}\n"));
        }
    }
    if files {
        s.push('\n');
        s.push_str("Files:\n");
        for f in metadata::installed_files(d).unwrap_or_default() {
            s.push_str(&format!("    {f}\n"));
        }
    }
    s
}

/// 等宽表格（自动列宽，单空格分隔 + 下划线行，对齐 pip list 的输出）
pub fn format_table(headers: &[String], rows: &[Vec<String>]) -> String {
    let n = headers.len();
    let mut w: Vec<usize> = headers.iter().map(|h| h.chars().count()).collect();
    for r in rows {
        for (i, c) in r.iter().enumerate() {
            if i < n {
                let l = c.chars().count();
                if l > w[i] {
                    w[i] = l;
                }
            }
        }
    }
    let mut out = String::new();
    let blank = String::new();
    let line = |cells: Vec<&String>| -> String {
        let mut s = String::new();
        for (i, wi) in w.iter().enumerate() {
            if i > 0 {
                s.push(' ');
            }
            let c = cells.get(i).copied().unwrap_or(&blank);
            s.push_str(c);
            if i + 1 < n {
                for _ in c.chars().count()..*wi {
                    s.push(' ');
                }
            }
        }
        s
    };
    out.push_str(&line(headers.iter().collect()));
    out.push('\n');
    // 分隔线：每列按列宽补 '-'
    let mut d = String::new();
    for (i, wi) in w.iter().enumerate() {
        if i > 0 {
            d.push(' ');
        }
        for _ in 0..*wi {
            d.push('-');
        }
    }
    out.push_str(&d);
    out.push('\n');
    for r in rows {
        out.push_str(&line(r.iter().collect()));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;
    use zip::write::SimpleFileOptions;

    /// 本机 python 的解释器信息；取不到就跳过依赖它的用例
    fn info() -> Option<InterpInfo> {
        crate::core::pyenv::probe("python").ok()
    }

    /// 造一个 InstalledDist（不落盘）
    fn dist(name: &str, ver: &str, reqs: &[&str]) -> InstalledDist {
        let mut t = format!("Metadata-Version: 2.1\nName: {name}\nVersion: {ver}\n");
        for r in reqs {
            t.push_str(&format!("Requires-Dist: {r}\n"));
        }
        InstalledDist {
            name: metadata::canonicalize_name(name),
            display_name: name.to_string(),
            version: ver.to_string(),
            dist_info: PathBuf::from("lib").join(format!("{name}-{ver}.dist-info")),
            metadata: metadata::parse_metadata(&t),
            direct_url: None,
            editable: false,
            requested: true,
            installer: Some("rip".into()),
        }
    }

    /// 最小 wheel：demo 包 + console_scripts + .data/scripts
    fn demo_wheel(dir: &Path, fname: &str, tag: &str) -> PathBuf {
        let p = dir.join(fname);
        let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
        let items: Vec<(String, String)> = vec![
            (
                "demo/__init__.py".into(),
                "def main():\n    return 0\n".into(),
            ),
            (
                "demo-1.0.dist-info/METADATA".into(),
                "Metadata-Version: 2.1\nName: demo\nVersion: 1.0\nSummary: demo pkg\n".into(),
            ),
            (
                "demo-1.0.dist-info/WHEEL".into(),
                format!(
                    "Wheel-Version: 1.0\nGenerator: rip-test\nRoot-Is-Purelib: true\nTag: {tag}\n"
                ),
            ),
            (
                "demo-1.0.dist-info/entry_points.txt".into(),
                "[console_scripts]\ndemo = demo:main\n".into(),
            ),
            (
                "demo-1.0.data/scripts/demo-tool.py".into(),
                "#!/usr/bin/env python\nprint('hi')\n".into(),
            ),
        ];
        for (n, c) in items {
            z.start_file(n, SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        p
    }

    #[test]
    fn table_pads() {
        let h = vec!["Name".to_string(), "Version".to_string()];
        let rows = vec![
            vec!["requests".to_string(), "2.31.0".to_string()],
            vec!["包".to_string(), "1.0".to_string()],
        ];
        let t = format_table(&h, &rows);
        assert_eq!(
            t,
            "Name     Version\n-------- -------\nrequests 2.31.0\n包        1.0\n"
        );
    }

    #[test]
    fn scheme_target_and_user() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let s = scheme_for(&inf, Some(tmp.path()), false, None).unwrap();
        assert_eq!(s.purelib, tmp.path());
        assert_eq!(s.platlib, tmp.path());
        assert_eq!(s.data, tmp.path());
        let sub = if cfg!(windows) { "Scripts" } else { "bin" };
        assert_eq!(s.scripts, tmp.path().join(sub));
        let p = installed_paths(&inf, Some(tmp.path()), false).unwrap();
        assert_eq!(p, vec![tmp.path().to_path_buf()]);

        let u = scheme_for(&inf, None, true, None).unwrap();
        assert!(u.purelib.ends_with("site-packages"));
        let mm = format!("{}{}", inf.major, inf.minor);
        let xy = format!("{}.{}", inf.major, inf.minor);
        let up = slash(&u.purelib);
        assert!(up.contains(&format!("Python{mm}")) || up.contains(&format!("python{xy}")));

        let pre = scheme_for(&inf, None, false, Some(tmp.path())).unwrap();
        assert!(pre.scripts.ends_with(sub));
    }

    #[test]
    fn wheel_install_then_uninstall() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let whl = demo_wheel(tmp.path(), "demo-1.0-py3-none-any.whl", "py3-none-any");
        let tags = TagSet::for_interp(&inf);
        let sc = scheme_for(&inf, Some(tmp.path()), false, None).unwrap();
        let opts = InstallOptions {
            compile: false,
            no_warn_script_location: true,
            ..Default::default()
        };
        let it = Installer::new(&inf, &tags, sc.clone(), opts);
        let out = it.install_wheel(&whl, true, None, false).unwrap();
        assert_eq!(out.name, "demo");
        assert_eq!(out.version, "1.0");
        assert!(!out.reinstalled);
        assert!(sc.purelib.join("demo").join("__init__.py").exists());
        let didir = sc.purelib.join("demo-1.0.dist-info");
        let rec = fs::read_to_string(didir.join("RECORD")).unwrap();
        assert!(rec.contains("demo/__init__.py,sha256="));
        // RECORD 自身出现一次且 hash 留空（与 pip 一致）
        assert_eq!(
            rec.matches("demo-1.0.dist-info/RECORD,,").count(),
            1,
            "RECORD 应只列自身一次"
        );
        // scripts 记绝对路径
        let sd = format!("{}/", slash(sc.scripts.as_path()));
        let abs_script = rec.lines().any(|l| {
            l.strip_prefix(&sd)
                .map(|r| r.starts_with("demo") && l.contains("sha256="))
                .unwrap_or(false)
        });
        assert!(abs_script, "script not recorded as absolute path: {rec}");
        assert_eq!(
            fs::read_to_string(didir.join("INSTALLER")).unwrap(),
            "rip\n"
        );
        assert!(didir.join("REQUESTED").exists());
        if cfg!(windows) {
            assert!(sc.scripts.join("demo.exe").exists());
            assert!(sc.scripts.join("demo-tool.py").exists());
            assert!(sc.scripts.join("demo-tool.py.exe").exists());
        } else {
            assert!(sc.scripts.join("demo").exists());
            assert!(sc.scripts.join("demo-tool.py").exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let m = fs::metadata(sc.scripts.join("demo"))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_ne!(m & 0o111, 0);
            }
        }

        // 生成的启动器能真的跑起来
        let tool = if cfg!(windows) {
            sc.scripts.join("demo-tool.py.exe")
        } else {
            sc.scripts.join("demo-tool.py")
        };
        let r = std::process::Command::new(&tool).output().unwrap();
        assert_eq!(r.status.code(), Some(0));
        assert_eq!(String::from_utf8_lossy(&r.stdout).trim(), "hi");

        let d = metadata::list_installed(std::slice::from_ref(&sc.purelib))
            .unwrap()
            .into_iter()
            .find(|d| d.name == "demo")
            .expect("demo not installed");
        let del = it.uninstall(&d, false).unwrap();
        assert!(del.iter().any(|p| p.ends_with("__init__.py")));
        assert!(!sc.purelib.join("demo").exists());
        assert!(!didir.exists());
    }

    #[test]
    fn wheel_rejects_unsafe_path() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("bad-1.0-py3-none-any.whl");
        let mut z = zip::ZipWriter::new(File::create(&p).unwrap());
        let items = [
            (
                "bad-1.0.dist-info/WHEEL",
                "Wheel-Version: 1.0\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
            ),
            ("../evil.py", "print(1)\n"),
        ];
        for (n, c) in items {
            z.start_file(n, SimpleFileOptions::default()).unwrap();
            z.write_all(c.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let tags = TagSet::for_interp(&inf);
        let sc = scheme_for(&inf, Some(tmp.path()), false, None).unwrap();
        let it = Installer::new(&inf, &tags, sc, InstallOptions::default());
        let e = it.install_wheel(&p, false, None, false).unwrap_err();
        assert!(e.to_string().contains("unsafe path in wheel"));
    }

    #[test]
    fn wheel_rejects_other_platform() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let whl = demo_wheel(
            tmp.path(),
            "demo-1.0-cp27-cp27m-manylinux1_x86_64.whl",
            "cp27-cp27m-manylinux1_x86_64",
        );
        let tags = TagSet::for_interp(&inf);
        let sc = scheme_for(&inf, Some(tmp.path()), false, None).unwrap();
        let it = Installer::new(&inf, &tags, sc, InstallOptions::default());
        let e = it.install_wheel(&whl, false, None, false).unwrap_err();
        assert!(e
            .to_string()
            .contains("is not a supported wheel on this platform"));
    }

    #[test]
    fn dry_run_writes_nothing() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let whl = demo_wheel(tmp.path(), "demo-1.0-py3-none-any.whl", "py3-none-any");
        let tags = TagSet::for_interp(&inf);
        let tgt = tmp.path().join("tgt");
        let sc = scheme_for(&inf, Some(tgt.as_path()), false, None).unwrap();
        let it = Installer::new(
            &inf,
            &tags,
            sc.clone(),
            InstallOptions {
                dry_run: true,
                compile: false,
                ..Default::default()
            },
        );
        let out = it.install_wheel(&whl, true, None, false).unwrap();
        assert_eq!(out.name, "demo");
        assert!(out.files.is_empty());
        assert!(!sc.purelib.exists());
    }

    #[test]
    fn freeze_sorts_and_marks_editable() {
        let dists = vec![
            dist("Flask", "2.0.0", &[]),
            dist("attrs", "21.2.0", &[]),
            dist("Django", "3.2", &[]),
        ];
        let l = freeze_lines(&dists, &FreezeOptions::default());
        assert_eq!(l, vec!["attrs==21.2.0", "Django==3.2", "Flask==2.0.0"]);
        let l = freeze_lines(
            &dists,
            &FreezeOptions {
                skip: vec!["FLASK".into()],
                ..Default::default()
            },
        );
        assert_eq!(l, vec!["attrs==21.2.0", "Django==3.2"]);
        let only = freeze_lines(
            &dists,
            &FreezeOptions {
                local_only: true,
                ..Default::default()
            },
        );
        assert!(only.is_empty());

        // editable 从 direct_url.json 现读
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        fs::create_dir_all(&proj).unwrap();
        let du = format!(
            "{{\"url\":\"{}\",\"dir_info\":{{\"editable\":true}}}}",
            url::Url::from_directory_path(&proj).unwrap()
        );
        let di = tmp.path().join("edit-1.0.dist-info");
        fs::create_dir_all(&di).unwrap();
        fs::write(
            di.join("METADATA"),
            "Metadata-Version: 2.1\nName: edit\nVersion: 1.0\n",
        )
        .unwrap();
        fs::write(di.join("direct_url.json"), du).unwrap();
        let ed = metadata::list_installed(std::slice::from_ref(&tmp.path().to_path_buf())).unwrap();
        assert_eq!(ed.len(), 1);
        assert!(ed[0].editable);
        let l = freeze_lines(&ed, &FreezeOptions::default());
        assert_eq!(
            l,
            vec![
                format!(
                    "# Editable install with no version control ({}=={})",
                    ed[0].display_name, ed[0].version
                ),
                format!("-e {}", normcase(&proj))
            ]
        );
        let l = freeze_lines(
            &ed,
            &FreezeOptions {
                exclude_editable: true,
                ..Default::default()
            },
        );
        assert!(l.is_empty());
    }

    /// 可编辑与不可编辑的 direct_url 形态（PEP 610 三选一）
    #[test]
    fn wheel_direct_url_shape() {
        let Some(inf) = info() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let whl = demo_wheel(tmp.path(), "demo-1.0-py3-none-any.whl", "py3-none-any");
        let tags = TagSet::for_interp(&inf);
        let sc = scheme_for(&inf, Some(tmp.path()), false, None).unwrap();
        let opts = InstallOptions {
            compile: false,
            no_warn_script_location: true,
            ..Default::default()
        };
        let it = Installer::new(&inf, &tags, sc.clone(), opts);
        let f = sc
            .purelib
            .join("demo-1.0.dist-info")
            .join("direct_url.json");
        // 普通本地目录：dir_info{}（与 pip 一致，不是 archive_info）
        it.install_wheel(&whl, true, Some("file:///proj"), false)
            .unwrap();
        let t = fs::read_to_string(&f).unwrap();
        assert!(t.contains("dir_info"), "{t}");
        assert!(!t.contains("\"editable\":true"), "{t}");
        assert!(!t.contains("archive_info"), "{t}");
        // 本地归档：archive_info
        it.install_wheel(
            &whl,
            true,
            Some("file:///x/demo-1.0-py3-none-any.whl"),
            false,
        )
        .unwrap();
        let t = fs::read_to_string(&f).unwrap();
        assert!(t.contains("archive_info"), "{t}");
        // 可编辑目录安装：dir_info{editable:true}
        it.install_wheel(&whl, true, Some("file:///proj"), true)
            .unwrap();
        let t = fs::read_to_string(&f).unwrap();
        assert!(t.contains("dir_info"), "{t}");
        assert!(t.contains("\"editable\":true"), "{t}");
        assert!(!t.contains("archive_info"), "{t}");
    }

    /// direct_url 四种形态的 freeze 行
    #[test]
    fn freeze_direct_url_forms() {
        let mut a = dist("vcs1", "0.1.0", &[]);
        a.direct_url = Some(metadata::DirectUrl {
            url: "file:///r".into(),
            dir_info: None,
            vcs_info: Some(serde_json::json!({"vcs": "git", "commit_id": "abc"})),
        });
        // 非可编辑 VCS
        assert_eq!(
            freeze_lines(&[a.clone()], &FreezeOptions::default()),
            vec!["vcs1 @ git+file:///r@abc"]
        );
        // commit_id 缺失时不留 @
        let mut f = a.clone();
        f.direct_url.as_mut().unwrap().vcs_info = Some(serde_json::json!({"vcs": "git"}));
        assert_eq!(
            freeze_lines(&[f], &FreezeOptions::default()),
            vec!["vcs1 @ git+file:///r"]
        );
        // 可编辑 VCS：带 #egg，requested_revision 不参与
        let mut b = a.clone();
        b.editable = true;
        b.direct_url.as_mut().unwrap().vcs_info = Some(
            serde_json::json!({"vcs": "git", "commit_id": "abc", "requested_revision": "main"}),
        );
        assert_eq!(
            freeze_lines(&[b], &FreezeOptions::default()),
            vec!["-e git+file:///r@abc#egg=vcs1"]
        );
        // 普通本地目录安装：pip 打 `name @ file:///…`
        let mut c = dist("plain1", "0.1.0", &[]);
        c.direct_url = Some(metadata::DirectUrl {
            url: "file:///p".into(),
            dir_info: Some(serde_json::json!({})),
            vcs_info: None,
        });
        assert_eq!(
            freeze_lines(&[c], &FreezeOptions::default()),
            vec!["plain1 @ file:///p"]
        );
        // 可编辑目录：-e <本地路径>
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        fs::create_dir_all(&proj).unwrap();
        let mut d = dist("dir1", "0.1.0", &[]);
        d.editable = true;
        d.direct_url = Some(metadata::DirectUrl {
            url: url::Url::from_directory_path(&proj).unwrap().to_string(),
            dir_info: Some(serde_json::json!({"editable": true})),
            vcs_info: None,
        });
        let note = format!(
            "# Editable install with no version control ({}=={})",
            d.display_name, d.version
        );
        assert_eq!(
            freeze_lines(&[d], &FreezeOptions::default()),
            vec![note, format!("-e {}", normcase(&proj))]
        );
    }

    #[test]
    fn check_reports_missing_and_version() {
        let env = MarkerEnv::from_pairs(&[("python_version", "3.12"), ("extra", "")]);
        let dists = vec![
            dist(
                "alpha",
                "1.0",
                &["beta>=2", "gamma", "delta; python_version<'3'"],
            ),
            dist("beta", "1.0", &[]),
        ];
        // 与 pip 一致：先报没装的，再报版本冲突
        let out = check_requirements(&dists, &env);
        assert_eq!(
            out,
            vec![
                "alpha 1.0 requires gamma, which is not installed.",
                "alpha 1.0 has requirement beta>=2, but you have beta 1.0.",
            ]
        );
        let dists = vec![dist("alpha", "1.0", &["beta>=2"]), dist("beta", "2.5", &[])];
        assert!(check_requirements(&dists, &env).is_empty());
        // 非 extra 的 marker 会被求值：命中就照报
        let dists = vec![dist(
            "alpha",
            "1.0",
            &["gamma; python_version>='3'", "epsilon; extra=='build'"],
        )];
        assert_eq!(
            check_requirements(&dists, &env),
            vec!["alpha 1.0 requires gamma, which is not installed."]
        );
    }

    #[test]
    fn show_has_fields() {
        let d = dist("demo", "1.0", &["other[extra]>=1"]);
        let s = show_dist(&d, false, false);
        assert!(s.starts_with("Name: demo\nVersion: 1.0\n"));
        assert!(s.contains("Requires: other\n"));
        assert!(s.contains("Required-by: \n"));
        assert!(s.ends_with("Required-by: \n"));
    }
}
