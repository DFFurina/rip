// Core Metadata / WHEEL / entry_points / RECORD / direct_url 解析
// rip list|show|freeze|uninstall|check 的数据层
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::core::error::{Result, RipError};

/// PEP 503 规范化：小写，连续 [-_.] 折叠成单个 '-'
pub fn canonicalize_name(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut sep = false;
    for ch in s.chars() {
        if ch == '-' || ch == '_' || ch == '.' {
            sep = true;
        } else {
            if sep {
                out.push('-');
            }
            sep = false;
            for c in ch.to_lowercase() {
                out.push(c);
            }
        }
    }
    if sep {
        out.push('-');
    }
    out
}

/// 宽松版本比较用：小写，'_' 归一到 '.'，压缩重复 '.'
pub fn comparable_version(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dot = false;
    for ch in s.trim().chars() {
        let c = if ch == '_' { '.' } else { ch };
        if c == '.' {
            if dot {
                continue;
            }
            dot = true;
        } else {
            dot = false;
        }
        for x in c.to_lowercase() {
            out.push(x);
        }
    }
    out.trim_end_matches('.').to_string()
}

#[derive(Debug, Clone, Default)]
pub struct CoreMetadata {
    pub metadata_version: String,
    pub name: String,
    pub version: String,
    pub summary: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    pub author_email: Option<String>,
    pub maintainer: Option<String>,
    pub maintainer_email: Option<String>,
    pub license: Option<String>,
    pub home_page: Option<String>,
    pub requires_python: Option<String>,
    pub keywords: Option<String>,
    pub classifiers: Vec<String>,
    pub requires_dist: Vec<String>,
    pub provides_extra: Vec<String>,
    pub project_urls: Vec<(String, String)>,
    pub entry_points_raw: Option<String>,
    pub headers: Vec<(String, String)>,
    /// 头块之后的正文字节（pip 的 payload），按 '\n' 拼回、末尾不加多余换行
    pub body: String,
}

/// 单行字段归一：换行与连续空白压成单个空格
fn flat(v: &str) -> String {
    v.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// pip 的 email 解析器对折叠头做的 dedent：textwrap.dedent("        " + v)
/// 单行值原样返回；纯空白行先归一成空行，再按所有行前导空白的公共前缀去掉
pub fn redent(v: &str) -> String {
    if !v.contains('\n') {
        return v.to_string();
    }
    let s = format!("        {v}");
    let lines: Vec<&str> = s.split('\n').collect();
    let mut margin: Option<String> = None;
    for l in &lines {
        if l.trim().is_empty() {
            continue;
        }
        let ind: String = l.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        margin = Some(match margin {
            None => ind,
            Some(m) => {
                let mut o = String::new();
                for (x, y) in m.chars().zip(ind.chars()) {
                    if x != y {
                        break;
                    }
                    o.push(x);
                }
                o
            }
        });
    }
    let m = margin.unwrap_or_default();
    lines
        .iter()
        .map(|l| {
            if l.trim().is_empty() {
                String::new()
            } else {
                l.strip_prefix(m.as_str()).unwrap_or(l).to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 单值 String 字段：只取第一个头
fn set1(slot: &mut String, v: &str) {
    if slot.is_empty() {
        *slot = flat(v);
    }
}

/// 单值 Option 字段：只取第一个非空头
fn seto(slot: &mut Option<String>, v: &str) {
    if slot.is_none() {
        let t = flat(v);
        if !t.is_empty() {
            *slot = Some(t);
        }
    }
}

/// RFC822 风格拆分：返回 (头列表（原顺序、保留重名、续行已展开）, 正文)
/// RFC822 风格拆分：返回 (头列表（原顺序、保留重名、续行已展开）, 正文行)
fn split_headers(text: &str) -> (Vec<(String, String)>, Vec<String>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut hs: Vec<(String, String)> = Vec::new();
    let mut body: Vec<String> = Vec::new();
    let mut in_body = false;
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if in_body {
            body.push(line.to_string());
            continue;
        }
        if line.is_empty() {
            in_body = true;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = hs.last_mut() {
                last.1.push('\n');
                last.1.push_str(line);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            hs.push((k.trim().to_string(), v.trim_start().to_string()));
        }
    }
    (hs, body)
}

/// 解析 Core Metadata（METADATA / PKG-INFO）
pub fn parse_metadata(text: &str) -> CoreMetadata {
    let (hs, lines) = split_headers(text);
    let mut m = CoreMetadata {
        headers: hs,
        body: lines.join("\n"),
        ..Default::default()
    };
    let hs = std::mem::take(&mut m.headers);
    for (k, v) in &hs {
        match k.to_ascii_lowercase().as_str() {
            "metadata-version" => set1(&mut m.metadata_version, v),
            "name" => set1(&mut m.name, v),
            "version" => set1(&mut m.version, v),
            "summary" => seto(&mut m.summary, v),
            "author" => seto(&mut m.author, v),
            "author-email" => seto(&mut m.author_email, v),
            "maintainer" => seto(&mut m.maintainer, v),
            "maintainer-email" => seto(&mut m.maintainer_email, v),
            "home-page" => seto(&mut m.home_page, v),
            "requires-python" => seto(&mut m.requires_python, v),
            "keywords" => seto(&mut m.keywords, v),
            "classifier" => m.classifiers.push(flat(v)),
            "requires-dist" => m.requires_dist.push(flat(v)),
            "provides-extra" => m.provides_extra.push(flat(v)),
            "project-url" => {
                let t = flat(v);
                match t.split_once(',') {
                    Some((a, b)) => m
                        .project_urls
                        .push((a.trim().to_string(), b.trim().to_string())),
                    None => m.project_urls.push((t, String::new())),
                }
            }
            "description" => {
                if m.description.is_none() {
                    let t = redent(v);
                    let t = t.trim();
                    if !t.is_empty() {
                        m.description = Some(t.to_string());
                    }
                }
            }
            "license" => {
                if m.license.is_none() {
                    let t = redent(v);
                    let t = t.trim();
                    if !t.is_empty() {
                        m.license = Some(t.to_string());
                    }
                }
            }
            "entry-points" if m.entry_points_raw.is_none() && !v.trim().is_empty() => {
                m.entry_points_raw = Some(v.clone());
            }
            _ => {}
        }
    }
    m.headers = hs;
    if m.description.is_none() {
        let b = m.body.trim();
        if !b.is_empty() {
            m.description = Some(b.to_string());
        }
    }
    m
}

/// pip 的 METADATA_FIELDS 顺序与多值标记（来自 msg_to_json）
const MD_FIELDS: [(&str, bool); 25] = [
    ("Metadata-Version", false),
    ("Name", false),
    ("Version", false),
    ("Dynamic", true),
    ("Platform", true),
    ("Supported-Platform", true),
    ("Summary", false),
    ("Description", false),
    ("Description-Content-Type", false),
    ("Keywords", false),
    ("Home-page", false),
    ("Download-URL", false),
    ("Author", false),
    ("Author-email", false),
    ("Maintainer", false),
    ("Maintainer-email", false),
    ("License", false),
    ("Classifier", true),
    ("Requires-Dist", true),
    ("Requires-Python", false),
    ("Requires-External", true),
    ("Project-URL", true),
    ("Provides-Extra", true),
    ("Provides-Dist", true),
    ("Obsoletes-Dist", true),
];

fn raw_of(m: &CoreMetadata, field: &str) -> Option<String> {
    m.headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(field))
        .map(|(_, v)| redent(v))
}

fn raws_of(m: &CoreMetadata, field: &str) -> Vec<String> {
    m.headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case(field))
        .map(|(_, v)| redent(v))
        .collect()
}

/// Core Metadata 转 JSON：键名小写、'-' 换 '_'，多值字段给数组
/// 键名与取值范围对齐 pip 的 msg_to_json（METADATA_FIELDS）
pub fn metadata_json(m: &CoreMetadata) -> serde_json::Value {
    let mut o = serde_json::Map::new();
    for (field, multi) in MD_FIELDS {
        let key = field.to_lowercase().replace('-', "_");
        if multi {
            let vs = raws_of(m, field);
            if vs.is_empty() {
                continue;
            }
            o.insert(key, serde_json::json!(vs));
            continue;
        }
        // 正文优先当 Description（pip 的 payload 覆盖同名头）
        let v: Option<String> = if field == "Description" && !m.body.is_empty() {
            Some(m.body.clone())
        } else {
            raw_of(m, field)
        };
        let Some(v) = v else { continue };
        if key == "keywords" {
            let items: Vec<String> = if v.contains(',') {
                v.split(',').map(|x| x.trim().to_string()).collect()
            } else {
                v.split_whitespace().map(|x| x.to_string()).collect()
            };
            o.insert(key, serde_json::json!(items));
        } else {
            o.insert(key, serde_json::json!(v));
        }
    }
    if !m.body.is_empty() {
        o.insert("description".into(), serde_json::json!(m.body));
    }
    serde_json::Value::Object(o)
}

#[derive(Debug, Clone, Default)]
pub struct WheelMeta {
    pub wheel_version: String,
    pub generator: String,
    pub root_is_purelib: bool,
    pub tags: Vec<String>,
}

/// 解析 WHEEL 文件
pub fn parse_wheel_meta(text: &str) -> WheelMeta {
    let (hs, _) = split_headers(text);
    let mut w = WheelMeta::default();
    for (k, v) in &hs {
        match k.to_ascii_lowercase().as_str() {
            "wheel-version" => set1(&mut w.wheel_version, v),
            "generator" => set1(&mut w.generator, v),
            "root-is-purelib" => w.root_is_purelib = flat(v).eq_ignore_ascii_case("true"),
            "tag" => w.tags.push(flat(v)),
            _ => {}
        }
    }
    w
}

fn read_lossy<R: Read>(r: &mut R) -> String {
    let mut b = Vec::new();
    let _ = r.read_to_end(&mut b);
    String::from_utf8_lossy(&b).into_owned()
}

/// 读 wheel 文件里的 METADATA（必要时同时返回 WHEEL）
pub fn read_metadata_from_wheel(path: &Path) -> Result<(CoreMetadata, Option<WheelMeta>)> {
    let f = fs::File::open(path)?;
    let mut z = zip::ZipArchive::new(f)?;
    let mut meta: Option<String> = None;
    let mut wheel: Option<String> = None;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        if e.is_dir() {
            continue;
        }
        let name = e.name().replace('\\', "/");
        // 只认一层前缀，避免匹配到 pkg.data/ 里的同名文件
        let Some((dir, base)) = name.split_once('/') else {
            continue;
        };
        if base.contains('/') || !dir.ends_with(".dist-info") {
            continue;
        }
        match base {
            "METADATA" if meta.is_none() => meta = Some(read_lossy(&mut e)),
            "WHEEL" if wheel.is_none() => wheel = Some(read_lossy(&mut e)),
            _ => {}
        }
    }
    let text = meta
        .ok_or_else(|| RipError::Parse(format!("no .dist-info/METADATA in {}", path.display())))?;
    Ok((
        parse_metadata(&text),
        wheel.as_deref().map(parse_wheel_meta),
    ))
}

/// 读 .dist-info 目录（已解包）里的 METADATA，egg-info 用 PKG-INFO
pub fn read_metadata_from_dist_info(dir: &Path) -> Result<CoreMetadata> {
    for f in ["METADATA", "PKG-INFO"] {
        let p = dir.join(f);
        if p.is_file() {
            return Ok(parse_metadata(&String::from_utf8_lossy(&fs::read(&p)?)));
        }
    }
    Err(RipError::Parse(format!("no METADATA in {}", dir.display())))
}

/// 解析 entry_points.txt，返回 (group, name, value)
pub fn parse_entry_points(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut grp = String::new();
    for raw in text.split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let indented = line.starts_with(' ') || line.starts_with('\t');
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with(';') {
            continue;
        }
        if t.starts_with('[') {
            if let Some(end) = t.find(']') {
                grp = t[1..end].trim().to_string();
            }
            continue;
        }
        match t.split_once('=') {
            Some((k, v)) => {
                let k = k.trim();
                if !k.is_empty() {
                    out.push((grp.clone(), k.to_string(), v.trim().to_string()));
                }
            }
            // 容错：没有方括号时，裸词当分组名；缩进的无 '=' 行是续行，忽略
            None => {
                if !indented && grp.is_empty() {
                    grp = t.to_string();
                }
            }
        }
    }
    out
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct DirectUrl {
    pub url: String,
    #[serde(default)]
    pub dir_info: Option<serde_json::Value>,
    #[serde(default)]
    pub vcs_info: Option<serde_json::Value>,
}

/// 解析 direct_url.json，缺 url 或空 url 返回 None
pub fn parse_direct_url(text: &str) -> Option<DirectUrl> {
    let d: DirectUrl = serde_json::from_str(text).ok()?;
    if d.url.trim().is_empty() {
        return None;
    }
    Some(d)
}

/// 原样读 direct_url.json（inspect 要 pip 的 to_dict 形状：url + 三选一的 *_info）
pub fn raw_direct_url(dir: &Path) -> Option<serde_json::Value> {
    let t = read_text(&dir.join("direct_url.json"))?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    let u = v.get("url").and_then(|x| x.as_str()).unwrap_or("");
    if u.trim().is_empty() {
        return None;
    }
    Some(v)
}

#[derive(Debug, Clone)]
pub struct InstalledDist {
    pub name: String,
    pub display_name: String,
    pub version: String,
    pub dist_info: PathBuf,
    pub metadata: CoreMetadata,
    pub direct_url: Option<DirectUrl>,
    pub editable: bool,
    pub requested: bool,
    pub installer: Option<String>,
}

const SUFFIXES: [&str; 2] = [".dist-info", ".egg-info"];

/// 目录名回退解析 name/version：`x-1.0.dist-info` 这类
fn split_name_ver(stem: &str) -> (String, String) {
    let b = stem.as_bytes();
    for i in 0..b.len() {
        if b[i] == b'-' && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            return (stem[..i].to_string(), stem[i + 1..].to_string());
        }
    }
    match stem.rsplit_once('-') {
        Some((a, c)) => (a.to_string(), c.to_string()),
        None => (stem.to_string(), String::new()),
    }
}

/// 版本近似比较：段按数值优先，用于同名目录取最大版本
fn ver_gt(a: &str, b: &str) -> bool {
    let seg = |s: &str| -> Vec<(u64, String)> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|x| !x.is_empty())
            .map(|x| match x.parse::<u64>() {
                Ok(n) => (n, String::new()),
                Err(_) => (0, x.to_lowercase()),
            })
            .collect()
    };
    let (x, y) = (seg(a), seg(b));
    for i in 0..x.len().max(y.len()) {
        match (x.get(i), y.get(i)) {
            (Some(l), Some(r)) if l == r => continue,
            (Some(l), Some(r)) => return l > r,
            (Some(_), None) => return true,
            _ => return false,
        }
    }
    false
}

/// 读 CRLF 或 LF 文本文件，失败返回 None
fn read_text(p: &Path) -> Option<String> {
    fs::read(p)
        .ok()
        .map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// dist-info/egg-info 目录里的元数据，缺失返回 None
fn read_meta_dir(dir: &Path) -> Option<CoreMetadata> {
    for f in ["METADATA", "PKG-INFO"] {
        if let Some(t) = read_text(&dir.join(f)) {
            return Some(parse_metadata(&t));
        }
    }
    None
}

/// editable 判定：direct_url 的 dir_info.editable，或同级 __editable__ / <canon>.pth 记录
fn is_editable(dir: &Path, canon: &str, du: &Option<DirectUrl>) -> bool {
    if let Some(d) = du {
        if let Some(di) = &d.dir_info {
            if di
                .get("editable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                return true;
            }
        }
    }
    let Some(parent) = dir.parent() else {
        return false;
    };
    let pre = format!("{canon}-");
    let pth = format!("{canon}.pth");
    match fs::read_dir(parent) {
        Ok(rd) => rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            // 只认本 dist 的记录：__editable__.name-1.0.pth / __editable___name_1_0_finder.py
            if let Some(r) = n.strip_prefix("__editable__") {
                let stem = r
                    .trim_start_matches('.')
                    .trim_start_matches('_')
                    .trim_end_matches(".pth")
                    .trim_end_matches(".py");
                let fold = canonicalize_name(stem);
                return fold == canon || fold.starts_with(&pre);
            }
            n == pth
                && e.path().is_file()
                && fs::metadata(e.path()).map(|m| m.len() > 0).unwrap_or(false)
        }),
        Err(_) => false,
    }
}

/// 组装一个 InstalledDist；dn 为目录名
fn build_dist(dir: &Path, dn: &str) -> InstalledDist {
    let stem = SUFFIXES
        .iter()
        .find_map(|s| dn.strip_suffix(s))
        .unwrap_or(dn);
    let (dn_name, dn_ver) = split_name_ver(stem);
    let mut meta = read_meta_dir(dir).unwrap_or_default();
    // 新版 setuptools 的 METADATA 不再写 Entry-points，改从 dist-info/entry_points.txt 取
    if meta.entry_points_raw.is_none() {
        meta.entry_points_raw =
            read_text(&dir.join("entry_points.txt")).filter(|t| !t.trim().is_empty());
    }
    let display = if meta.name.trim().is_empty() {
        dn_name
    } else {
        meta.name.trim().to_string()
    };
    let version = if meta.version.trim().is_empty() {
        dn_ver
    } else {
        meta.version.trim().to_string()
    };
    let canon = canonicalize_name(&display);
    let du = read_text(&dir.join("direct_url.json")).and_then(|t| parse_direct_url(&t));
    let inst = read_installer(dir);
    let editable = is_editable(dir, &canon, &du);
    InstalledDist {
        name: canon,
        display_name: display,
        version,
        dist_info: dir.to_path_buf(),
        metadata: meta,
        direct_url: du,
        editable,
        requested: dir.join("REQUESTED").is_file(),
        installer: inst,
    }
}

/// 枚举 paths 下所有已安装发行版，按 canonical name 去重（先遇到者保留），按名字排序
pub fn list_installed(paths: &[PathBuf]) -> Result<Vec<InstalledDist>> {
    let mut out: Vec<InstalledDist> = Vec::new();
    for p in paths {
        if !p.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(p) else { continue };
        let mut ds: Vec<String> = rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| SUFFIXES.iter().any(|s| n.ends_with(s)))
            .collect();
        ds.sort();
        for dn in ds {
            let d = build_dist(&p.join(&dn), &dn);
            // 按 canonical name 去重，同名取版本最大
            match out.iter_mut().find(|x| x.name == d.name) {
                Some(old) => {
                    if ver_gt(&d.version, &old.version) {
                        *old = d;
                    }
                }
                None => out.push(d),
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// 按名字查已安装发行版，名字先规范化
pub fn find_installed(name: &str, paths: &[PathBuf]) -> Result<Option<InstalledDist>> {
    let want = canonicalize_name(name);
    Ok(list_installed(paths)?.into_iter().find(|d| d.name == want))
}

/// 从 RECORD 读文件清单（相对 dist_info 父目录的路径）；RECORD 不存在时返回空
pub fn installed_files(d: &InstalledDist) -> Result<Vec<String>> {
    let p = d.dist_info.join("RECORD");
    if !p.is_file() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(&p)?;
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes.as_slice());
    let mut out = Vec::new();
    for rec in rdr.records() {
        let rec = rec.map_err(|e| RipError::Parse(e.to_string()))?;
        let f = rec.get(0).unwrap_or("").trim();
        if !f.is_empty() {
            out.push(f.to_string());
        }
    }
    Ok(out)
}

/// 读 INSTALLER 文件内容（去掉首尾空白，空文件返回 None）
pub fn read_installer(dir: &Path) -> Option<String> {
    let t = read_text(&dir.join("INSTALLER"))?;
    let t = t.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const SAMPLE: &str = "Metadata-Version: 2.1\r\nName: Foo.Bar\r\nVersion: 1.0\r\nSummary: demo pkg\r\nHome-page: https://example.com\r\nAuthor: Bee\r\nAuthor-email: bee@example.com\r\nLicense: MIT\r\nClassifier: Programming Language :: Python :: 3\r\nClassifier: License :: OSI Approved :: MIT License\r\nRequires-Python: >=3.8\r\nRequires-Dist: requests>=2\r\nRequires-Dist: tomli; python_version<\"3.11\"\r\nProvides-Extra: dev\r\nProject-URL: Source, https://github.com/DFFurina/rip\r\nProject-URL: Issues, https://github.com/DFFurina/rip/issues\r\nKeywords: pip rust\r\nEntry-points: [console_scripts]\r\n  rip = rip.cli:main\r\n\r\nlong text line1\r\nline2\r\n";

    #[test]
    fn canon_name() {
        assert_eq!(canonicalize_name("Foo.Bar_baz--qux"), "foo-bar-baz-qux");
        assert_eq!(canonicalize_name("Foo.Bar-baz_qux"), "foo-bar-baz-qux");
        assert_eq!(canonicalize_name("Zope.Interface"), "zope-interface");
    }

    #[test]
    fn cmp_version() {
        assert_eq!(comparable_version("1.0.RC_1"), "1.0.rc.1");
        assert_eq!(comparable_version(" 2..0_ "), "2.0");
    }

    #[test]
    fn parse_sample_metadata() {
        let m = parse_metadata(SAMPLE);
        assert_eq!(m.metadata_version, "2.1");
        assert_eq!(m.name, "Foo.Bar");
        assert_eq!(m.version, "1.0");
        assert_eq!(m.summary.as_deref(), Some("demo pkg"));
        assert_eq!(m.author_email.as_deref(), Some("bee@example.com"));
        assert_eq!(m.license.as_deref(), Some("MIT"));
        assert_eq!(m.requires_python.as_deref(), Some(">=3.8"));
        assert_eq!(m.classifiers.len(), 2);
        assert_eq!(m.requires_dist.len(), 2);
        assert_eq!(m.requires_dist[1], "tomli; python_version<\"3.11\"");
        assert_eq!(m.provides_extra, vec!["dev".to_string()]);
        assert_eq!(m.project_urls.len(), 2);
        assert_eq!(m.project_urls[0].0, "Source");
        assert_eq!(
            m.project_urls[1].1,
            "https://github.com/DFFurina/rip/issues"
        );
        assert_eq!(m.description.as_deref(), Some("long text line1\nline2"));
        // 续行展开：Entry-points 的第二行保留在 raw 里
        assert!(m
            .entry_points_raw
            .as_deref()
            .unwrap()
            .contains("rip = rip.cli:main"));
        // 18 个头，重复头都在，正文行不计入
        assert_eq!(m.headers.len(), 18);
    }

    #[test]
    fn dup_and_fold_and_bom() {
        let m = parse_metadata("\u{feff}Name: pkg\r\nnAmE: other\r\nDescription: first\r\n  second\r\nX-Dup: 1\r\nX-Dup: 2\r\n\r\nbody\r\n");
        assert_eq!(m.name, "pkg");
        assert_eq!(m.description.as_deref(), Some("first\nsecond"));
        let dups: Vec<&str> = m
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("x-dup"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(dups, vec!["1", "2"]);
        assert_eq!(m.headers[0].0, "Name");
    }

    #[test]
    fn body_only_metadata() {
        let m = parse_metadata("Name: p\n\n  indented body\n\nx\n");
        assert_eq!(m.name, "p");
        assert_eq!(m.description.as_deref(), Some("indented body\n\nx"));
    }

    #[test]
    fn wheel_meta_parse() {
        let w = parse_wheel_meta("Wheel-Version: 1.0\nGenerator: bdist_wheel (0.37.1)\nRoot-Is-Purelib: true\nTag: py3-none-any\nTag: py2-none-any\n");
        assert_eq!(w.wheel_version, "1.0");
        assert_eq!(w.generator, "bdist_wheel (0.37.1)");
        assert!(w.root_is_purelib);
        assert_eq!(w.tags.len(), 2);
    }

    #[test]
    fn entry_points_tolerant() {
        let e = parse_entry_points("console_scripts\nfoo = pkg.mod:main\n");
        assert_eq!(
            e,
            vec![(
                "console_scripts".to_string(),
                "foo".to_string(),
                "pkg.mod:main".to_string()
            )]
        );

        let e = parse_entry_points("[console_scripts]\r\n# comment\r\nfoo = pkg.mod:main\r\nbar = pkg.mod:bar [extra]\r\n\r\n[gui_scripts]\r\n\r\n  baz = pkg.gui:baz\r\n");
        assert_eq!(e.len(), 3);
        assert_eq!(
            e[1],
            (
                "console_scripts".to_string(),
                "bar".to_string(),
                "pkg.mod:bar [extra]".to_string()
            )
        );
        assert_eq!(e[2].0, "gui_scripts");
        assert_eq!(e[2].1, "baz");
    }

    #[test]
    fn direct_url_parse() {
        let d = parse_direct_url(r#"{"url":"file:///w/x","dir_info":{"editable":true}}"#).unwrap();
        assert_eq!(d.url, "file:///w/x");
        assert!(parse_direct_url(r#"{"dir_info":{}}"#).is_none());
        assert!(parse_direct_url("not json").is_none());
    }

    #[test]
    fn read_wheel_file() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("demo-1.0-py3-none-any.whl");
        {
            let f = fs::File::create(&p).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("demo-1.0.dist-info/METADATA", o).unwrap();
            z.write_all(b"Metadata-Version: 2.1\nName: demo\nVersion: 1.0\nRequires-Dist: tomli\n")
                .unwrap();
            z.start_file("demo-1.0.data/data/README.txt", o).unwrap();
            z.write_all(b"x").unwrap();
            z.start_file("demo-1.0.dist-info/WHEEL", o).unwrap();
            z.write_all(b"Wheel-Version: 1.0\nGenerator: bdist_wheel\nRoot-Is-Purelib: true\nTag: py3-none-any\n")
                .unwrap();
            z.start_file("demo-1.0.dist-info/RECORD", o).unwrap();
            z.write_all(b"demo/__init__.py,sha256=aa,3\n").unwrap();
            z.finish().unwrap();
        }
        let (m, w) = read_metadata_from_wheel(&p).unwrap();
        assert_eq!(m.name, "demo");
        assert_eq!(m.version, "1.0");
        assert_eq!(m.requires_dist, vec!["tomli".to_string()]);
        let w = w.unwrap();
        assert!(w.root_is_purelib);
        assert_eq!(w.tags, vec!["py3-none-any".to_string()]);

        let bad = d.path().join("bad.whl");
        {
            let f = fs::File::create(&bad).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file(
                "demo-1.0.data/data/METADATA",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            z.write_all(b"Name: nope\n").unwrap();
            z.finish().unwrap();
        }
        assert!(read_metadata_from_wheel(&bad).is_err());
        assert!(read_metadata_from_wheel(&d.path().join("missing.whl")).is_err());
    }

    #[test]
    fn dist_info_dir() {
        let d = tempfile::tempdir().unwrap();
        let di = d.path().join("Foo-1.2.dist-info");
        fs::create_dir_all(&di).unwrap();
        fs::write(
            di.join("METADATA"),
            "Name: Foo\nVersion: 1.2\n\nsome text\n",
        )
        .unwrap();
        let m = read_metadata_from_dist_info(&di).unwrap();
        assert_eq!(m.name, "Foo");
        assert_eq!(m.description.as_deref(), Some("some text"));
        assert!(read_metadata_from_dist_info(d.path()).is_err());
    }

    #[test]
    fn list_and_find() {
        let d = tempfile::tempdir().unwrap();
        let di = d.path().join("x-1.0.dist-info");
        fs::create_dir_all(&di).unwrap();
        fs::write(di.join("METADATA"), "Name: X\nVersion: 1.0\n").unwrap();
        fs::write(
            di.join("RECORD"),
            "x.py,sha256=abc,123\n\"pkg/a,b.py\",sha256=def,4\n\n",
        )
        .unwrap();
        fs::write(di.join("INSTALLER"), "pip\n").unwrap();
        fs::write(
            di.join("direct_url.json"),
            r#"{"url":"file:///w/x","dir_info":{"editable":true}}"#,
        )
        .unwrap();

        // 同名 dist 只保留一个
        let di2 = d.path().join("x-0.9.dist-info");
        fs::create_dir_all(&di2).unwrap();
        fs::write(di2.join("METADATA"), "Name: x\nVersion: 0.9\n").unwrap();
        // egg-info 用 PKG-INFO，元数据缺失时用目录名回退
        let ei = d.path().join("Foo.Bar_baz-2.0.egg-info");
        fs::create_dir_all(&ei).unwrap();
        fs::write(ei.join("PKG-INFO"), "Name: Foo.Bar-baz\nVersion: 2.0\n").unwrap();
        // 无元数据：回退目录名
        let ek = d.path().join("no_meta-3.1.egg-info");
        fs::create_dir_all(&ek).unwrap();

        let ds = list_installed(&[d.path().to_path_buf()]).unwrap();
        assert_eq!(ds.len(), 3);
        assert_eq!(ds[0].name, "foo-bar-baz");
        assert_eq!(ds[0].version, "2.0");
        assert_eq!(ds[1].name, "no-meta");
        assert_eq!(ds[1].version, "3.1");
        // 目录名回退：名字取最短，版本含构建尾巴
        assert_eq!(
            split_name_ver("foo-1.0-py3.12"),
            ("foo".to_string(), "1.0-py3.12".to_string())
        );
        assert_eq!(
            split_name_ver("nodash"),
            ("nodash".to_string(), String::new())
        );
        let x = &ds[2];
        assert_eq!(x.name, "x");
        assert_eq!(x.display_name, "X");
        assert_eq!(x.version, "1.0");
        assert!(x.editable);
        // requested 看 REQUESTED 文件，不是 INSTALLER（与 pip 一致）
        assert!(!x.requested);
        assert_eq!(x.installer.as_deref(), Some("pip"));
        assert_eq!(
            installed_files(x).unwrap(),
            vec!["x.py".to_string(), "pkg/a,b.py".to_string()]
        );

        let f = find_installed("Foo.Bar_baz", &[d.path().to_path_buf()])
            .unwrap()
            .unwrap();
        assert_eq!(f.version, "2.0");
        assert!(find_installed("nope", &[d.path().to_path_buf()])
            .unwrap()
            .is_none());
        assert!(list_installed(&[d.path().join("missing")])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn pth_editable_and_files() {
        let d = tempfile::tempdir().unwrap();
        let di = d.path().join("e-1.0.dist-info");
        fs::create_dir_all(&di).unwrap();
        fs::write(di.join("METADATA"), "Name: E\nVersion: 1.0\n").unwrap();
        fs::write(d.path().join("e.pth"), "/src/e\n").unwrap();
        let ds = list_installed(&[d.path().to_path_buf()]).unwrap();
        assert!(ds[0].editable);
        // 无 RECORD 时返回空
        assert!(installed_files(&ds[0]).unwrap().is_empty());
        // 别的 dist 的 __editable__ 记录不算
        fs::remove_file(d.path().join("e.pth")).unwrap();
        fs::write(d.path().join("__editable__.other-2.0.pth"), "/src/other\n").unwrap();
        assert!(!list_installed(&[d.path().to_path_buf()]).unwrap()[0].editable);
        // 本 dist 的两种记录都算
        fs::write(d.path().join("__editable__.e-1.0.pth"), "/src/e\n").unwrap();
        assert!(list_installed(&[d.path().to_path_buf()]).unwrap()[0].editable);
        fs::remove_file(d.path().join("__editable__.e-1.0.pth")).unwrap();
        fs::write(d.path().join("__editable___e_1_0_finder.py"), "").unwrap();
        assert!(list_installed(&[d.path().to_path_buf()]).unwrap()[0].editable);
        // 空 pth 不算
        fs::remove_file(d.path().join("__editable___e_1_0_finder.py")).unwrap();
        fs::write(d.path().join("e.pth"), "").unwrap();
        assert!(!list_installed(&[d.path().to_path_buf()]).unwrap()[0].editable);
        // 无 Entry-points 头时用 entry_points.txt 兜底
        fs::write(
            di.join("entry_points.txt"),
            "[console_scripts]\ne = pkg:main\n",
        )
        .unwrap();
        let ds = list_installed(&[d.path().to_path_buf()]).unwrap();
        let raw = ds[0].metadata.entry_points_raw.clone().unwrap();
        assert_eq!(
            parse_entry_points(&raw),
            vec![(
                "console_scripts".to_string(),
                "e".to_string(),
                "pkg:main".to_string()
            )]
        );
    }

    #[test]
    fn installer_empty_is_none() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("INSTALLER"), "  \n").unwrap();
        assert!(read_installer(d.path()).is_none());
        assert!(read_installer(&d.path().join("nope")).is_none());
    }

    #[test]
    fn fold_keeps_whitespace_only_line() {
        // 折叠头里只有空格的续行不算正文分界（与 pip 的 email 解析器一致），
        // 否则 License 之后的所有头都会被吞进正文
        let m = parse_metadata(
            "Name: c\nVersion: 1\nLicense: first\n        \n        second\nClassifier: X :: Y\n\nbody\n",
        );
        assert_eq!(m.license.as_deref(), Some("first\n\nsecond"));
        assert_eq!(m.classifiers, vec!["X :: Y".to_string()]);
        assert_eq!(m.body, "body\n");
        let o = metadata_json(&m);
        assert_eq!(o["license"], "first\n\nsecond");
        assert_eq!(o["classifier"][0], "X :: Y");
        assert_eq!(o["description"], "body\n");
    }

    #[test]
    fn metadata_json_field_surface() {
        let m = parse_metadata(SAMPLE);
        let o = metadata_json(&m);
        // 键名小写、'-' 换 '_'，多值字段给数组
        let mut ks: Vec<String> = o.as_object().unwrap().keys().cloned().collect();
        ks.sort();
        assert_eq!(
            ks,
            vec![
                "author",
                "author_email",
                "classifier",
                "description",
                "home_page",
                "keywords",
                "license",
                "metadata_version",
                "name",
                "project_url",
                "provides_extra",
                "requires_dist",
                "requires_python",
                "summary",
                "version",
            ]
        );
        assert_eq!(o["name"], "Foo.Bar");
        assert_eq!(o["metadata_version"], "2.1");
        assert_eq!(o["classifier"].as_array().unwrap().len(), 2);
        assert_eq!(o["requires_dist"][1], "tomli; python_version<\"3.11\"");
        assert_eq!(
            o["project_url"][0],
            "Source, https://github.com/DFFurina/rip"
        );
        assert_eq!(o["provides_extra"][0], "dev");
        assert!(o["name"].is_string());
        // keywords 按空格/逗号切成数组
        assert_eq!(o["keywords"], serde_json::json!(["pip", "rust"]));
        // description 取正文（含结尾换行，与 pip 的 payload 一致）
        assert_eq!(o["description"], "long text line1\nline2\n");
        // 没有的头不出现
        assert!(o.get("maintainer_email").is_none());
        assert!(o.get("dynamic").is_none());
        assert!(o.get("description_content_type").is_none());
    }

    #[test]
    fn metadata_json_keywords_comma() {
        let m = parse_metadata("Name: k\nVersion: 1\nKeywords: a, b ,c\n\nbody");
        assert_eq!(
            metadata_json(&m)["keywords"],
            serde_json::json!(["a", "b", "c"])
        );
        // 无 Keywords 头时不写这个键
        let m2 = parse_metadata("Name: k\nVersion: 1\n\nbody");
        assert!(metadata_json(&m2).get("keywords").is_none());
    }

    #[test]
    fn raw_direct_url_shape() {
        let d = tempfile::tempdir().unwrap();
        assert!(raw_direct_url(d.path()).is_none());
        fs::write(d.path().join("direct_url.json"), "not json").unwrap();
        assert!(raw_direct_url(d.path()).is_none());
        fs::write(d.path().join("direct_url.json"), r#"{"url":"  "}"#).unwrap();
        assert!(raw_direct_url(d.path()).is_none());
        fs::write(
            d.path().join("direct_url.json"),
            r#"{"url":"file:///w/x","dir_info":{"editable":true},"subdirectory":"sub"}"#,
        )
        .unwrap();
        let v = raw_direct_url(d.path()).unwrap();
        assert_eq!(v["url"], "file:///w/x");
        assert_eq!(v["dir_info"]["editable"], true);
        assert_eq!(v["subdirectory"], "sub");
    }
}
