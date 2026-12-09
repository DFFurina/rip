// wheel 兼容 tag（PEP 425）
use std::collections::HashMap;
use std::fmt;

use super::error::{Result, RipError};
use super::pyenv::InterpInfo;

/// 单个 wheel tag
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tag {
    pub interp: String,
    pub abi: String,
    pub plat: String,
}

impl Tag {
    pub fn new(interp: &str, abi: &str, plat: &str) -> Tag {
        Tag {
            interp: interp.to_string(),
            abi: abi.to_string(),
            plat: plat.to_string(),
        }
    }

    /// "cp312-cp312-win_amd64"
    pub fn as_str(&self) -> String {
        format!("{}-{}-{}", self.interp, self.abi, self.plat)
    }

    /// 解析三段式 tag，段数不对返回错
    pub fn parse(s: &str) -> Result<Tag> {
        let p: Vec<&str> = s.trim().split('-').collect();
        if p.len() != 3 || p.iter().any(|x| x.is_empty()) {
            return Err(RipError::Parse(format!("invalid wheel tag: {s}")));
        }
        Ok(Tag::new(p[0], p[1], p[2]))
    }
}

impl fmt::Display for Tag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}-{}", self.interp, self.abi, self.plat)
    }
}

/// 当前解释器的兼容 tag 表，按优先级排序（下标即分数，越小越优先）
#[derive(Debug, Clone)]
pub struct TagSet {
    ranked: Vec<Tag>,
    idx: HashMap<String, usize>,
}

impl TagSet {
    /// 按解释器信息生成排好序的兼容 tag
    pub fn for_interp(info: &InterpInfo) -> TagSet {
        let plats = plat_tags(info);
        let mm = format!("{}{}", info.major, info.minor);
        let cpy = info.implementation.contains("cpython");
        let mut ranked: Vec<Tag> = Vec::new();

        if cpy {
            let abis = abi_tags(info, &mm);
            for p in &plats {
                for a in &abis {
                    ranked.push(Tag::new(&format!("cp{mm}"), a, p));
                }
                if info.major >= 3 {
                    ranked.push(Tag::new(&format!("cp{mm}"), "abi3", p));
                }
                ranked.push(Tag::new(&format!("cp{mm}"), "none", p));
            }
            // abi3 向下兼容：cp311-abi3 一直到 cp32-abi3
            if info.major >= 3 {
                let mut n = info.minor as i32 - 1;
                while n >= 2 {
                    for p in &plats {
                        ranked.push(Tag::new(&format!("cp3{n}"), "abi3", p));
                    }
                    n -= 1;
                }
            }
            // 纯解释器档：pip 的平台列表尾随 any，这里也补一份
            if info.major >= 3 {
                ranked.push(Tag::new(&format!("cp{mm}"), "none", "any"));
            }
        }

        // py 系列：本平台各档 + any
        let mut pp: Vec<&str> = plats.iter().map(|s| s.as_str()).collect();
        if !pp.contains(&"any") {
            pp.push("any");
        }
        let maj = info.major;
        for p in &pp {
            ranked.push(Tag::new(&format!("py{mm}"), "none", p));
            ranked.push(Tag::new(&format!("py{maj}"), "none", p));
            let mut n = info.minor as i32 - 1;
            while n >= 0 {
                ranked.push(Tag::new(&format!("py{maj}{n}"), "none", p));
                n -= 1;
            }
        }

        let mut idx: HashMap<String, usize> = HashMap::new();
        let mut out: Vec<Tag> = Vec::with_capacity(ranked.len());
        for t in ranked {
            let k = t.as_str().to_lowercase();
            if idx.contains_key(&k) {
                continue;
            }
            idx.insert(k, out.len());
            out.push(t);
        }
        TagSet { ranked: out, idx }
    }

    /// 优先级列表，下标即分数
    pub fn ranked(&self) -> &[Tag] {
        &self.ranked
    }

    /// tag 的分数（越小越兼容），不认识返回 None
    pub fn score_of(&self, t: &Tag) -> Option<usize> {
        self.idx.get(&t.as_str().to_lowercase()).copied()
    }

    /// 当前解释器能否装该 tag 的 wheel
    pub fn supports(&self, t: &Tag) -> bool {
        self.score_of(t).is_some()
    }

    /// 展开 PEP 425 压缩 tag 集合，如 py2.py3-none-any
    pub fn expand_tag_str(s: &str) -> Vec<Tag> {
        let parts: Vec<&str> = s.trim().split('-').collect();
        if parts.len() != 3 || parts.iter().any(|x| x.trim().is_empty()) {
            return Vec::new();
        }
        let seg: Vec<Vec<&str>> = parts
            .iter()
            .map(|p| p.split('.').filter(|x| !x.is_empty()).collect())
            .collect();
        if seg.iter().any(|v| v.is_empty()) {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(seg[0].len() * seg[1].len() * seg[2].len());
        for a in &seg[0] {
            for b in &seg[1] {
                for c in &seg[2] {
                    out.push(Tag::new(a, b, c));
                }
            }
        }
        out
    }

    /// wheel 文件名 tag 串里最兼容的那个 (分数, tag)
    pub fn best_for(&self, tag_str: &str) -> Option<(usize, Tag)> {
        Self::expand_tag_str(tag_str)
            .into_iter()
            .filter_map(|t| self.score_of(&t).map(|s| (s, t)))
            .min_by_key(|(s, _)| *s)
    }

    /// 打包 wheel 时写的 tag 段（取最优先 tag）
    pub fn best_filename_tag(&self) -> String {
        match self.ranked.first() {
            Some(t) => t.as_str(),
            None => "py3-none-any".to_string(),
        }
    }
}

/// 平台 tag 列表，按兼容档从具体到宽松
fn plat_tags(info: &InterpInfo) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mach = info.machine.to_lowercase();

    if info.sys_platform.starts_with("win") || info.os_name == "nt" {
        if mach.contains("arm64") {
            v.push("win_arm64".to_string());
        } else if mach.contains("64") {
            v.push("win_amd64".to_string());
        } else {
            v.push("win32".to_string());
        }
    } else if info.sys_platform.contains("linux") {
        let arch = linux_arch(&mach);
        if let Some((maj, min)) = info.glibc {
            if maj == 2 && min >= 5 {
                let mut n = min as i32;
                while n >= 5 {
                    v.push(format!("manylinux_2_{n}_{arch}"));
                    n -= 1;
                }
                if (maj, min) >= (2, 17) {
                    v.push(format!("manylinux2014_{arch}"));
                }
                if (maj, min) >= (2, 12) {
                    v.push(format!("manylinux2010_{arch}"));
                }
                v.push(format!("manylinux1_{arch}"));
            }
        }
        v.push(format!("linux_{arch}"));
    } else if info.sys_platform == "darwin" || info.platform.starts_with("macosx") {
        v.extend(mac_tags(&info.platform, &mach));
    } else {
        let p = info.platform.replace('-', "_").to_lowercase();
        if !p.is_empty() {
            v.push(p);
        }
        v.push("any".to_string());
    }
    v
}

/// machine 名归一成 wheel 用的架构名
fn linux_arch(mach: &str) -> String {
    let m = mach.replace('-', "_");
    match m.as_str() {
        "amd64" | "x86_64" => "x86_64".to_string(),
        "arm64" | "aarch64" => "aarch64".to_string(),
        "i386" | "i486" | "i586" | "i686" | "x86" => "i686".to_string(),
        _ => m,
    }
}

/// macOS 平台档：版本向下兼容，x86_64 额外给 universal2/intel
fn mac_tags(plat: &str, mach: &str) -> Vec<String> {
    let seg: Vec<&str> = plat.split('-').collect();
    let mut maj = 11u32;
    let mut min = 0u32;
    if seg.len() >= 2 {
        let vs: Vec<&str> = seg[1].split('.').collect();
        if let Ok(a) = vs[0].parse::<u32>() {
            maj = a;
        }
        if vs.len() > 1 {
            if let Ok(b) = vs[1].parse::<u32>() {
                min = b;
            }
        }
    }
    let arch = if seg.len() >= 3 && !seg[2].is_empty() {
        seg[2].to_lowercase()
    } else {
        mach.to_string()
    };

    let mut ver: Vec<(u32, u32)> = Vec::new();
    if maj >= 11 {
        let mut n = min as i32;
        while n >= 0 {
            ver.push((maj, n as u32));
            n -= 1;
        }
        let mut k = 15i32;
        while k >= 9 {
            ver.push((10, k as u32));
            k -= 1;
        }
    } else {
        let mut n = min as i32;
        while n >= 9 {
            ver.push((maj, n as u32));
            n -= 1;
        }
    }

    let mut out = Vec::new();
    for (a, b) in ver {
        out.push(format!("macosx_{a}_{b}_{arch}"));
        if arch == "x86_64" {
            out.push(format!("macosx_{a}_{b}_universal2"));
            out.push(format!("macosx_{a}_{b}_intel"));
        } else if arch == "arm64" {
            out.push(format!("macosx_{a}_{b}_universal2"));
        }
    }
    out
}

/// abi 段：cp<mm><flags>，flags 由 abiflags/debug/gil 合成
fn abi_tags(info: &InterpInfo, mm: &str) -> Vec<String> {
    let mut flags = info.abiflags.clone();
    if info.debug && !flags.contains('d') {
        flags.push('d');
    }
    if info.gil_disabled && !flags.contains('t') {
        flags.push('t');
    }
    let mut v = vec![format!("cp{mm}{flags}")];
    if flags != info.abiflags {
        v.push(format!("cp{mm}{}", info.abiflags));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(
        os: &str,
        osp: &str,
        mach: &str,
        plat: &str,
        glibc: Option<(u32, u32)>,
        sfx: &str,
    ) -> InterpInfo {
        InterpInfo {
            executable: "python".to_string(),
            version: "3.12.7".to_string(),
            major: 3,
            minor: 12,
            micro: 7,
            implementation: "cpython".to_string(),
            soabi: None,
            ext_suffix: sfx.to_string(),
            ext_suffixes: vec![sfx.to_string()],
            platform: plat.to_string(),
            machine: mach.to_string(),
            sys_platform: osp.to_string(),
            os_name: os.to_string(),
            purelib: String::new(),
            platlib: String::new(),
            scripts: String::new(),
            include: String::new(),
            data: String::new(),
            prefix: String::new(),
            base_prefix: String::new(),
            in_venv: false,
            glibc,
            gil_disabled: false,
            debug: false,
            abiflags: String::new(),
            sys_path: Vec::new(),
            py_version_nodot: "312".to_string(),
        }
    }

    fn win() -> InterpInfo {
        info(
            "nt",
            "win32",
            "AMD64",
            "win-amd64",
            None,
            ".cp312-win_amd64.pyd",
        )
    }

    fn linux() -> InterpInfo {
        info(
            "posix",
            "linux",
            "x86_64",
            "linux-x86_64",
            Some((2, 17)),
            ".cpython-312-x86_64-linux-gnu.so",
        )
    }

    fn mac() -> InterpInfo {
        info(
            "posix",
            "darwin",
            "arm64",
            "macosx-11.0-arm64",
            None,
            ".cpython-312-darwin.so",
        )
    }

    #[test]
    fn expand_py2_py3() {
        let t = TagSet::expand_tag_str("py2.py3-none-any");
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].as_str(), "py2-none-any");
    }

    #[test]
    fn expand_compressed() {
        let t = TagSet::expand_tag_str("cp36.cp37-abi3-manylinux1_x86_64.manylinux2010_x86_64");
        assert_eq!(t.len(), 4);
        let t2 = TagSet::expand_tag_str("cp312-cp312-win_amd64");
        assert_eq!(t2.len(), 1);
        assert!(TagSet::expand_tag_str("cp312-win_amd64").is_empty());
        assert!(TagSet::expand_tag_str("none-any").is_empty());
    }

    #[test]
    fn win_rank() {
        let ts = TagSet::for_interp(&win());
        let a = ts
            .score_of(&Tag::new("cp312", "cp312", "win_amd64"))
            .unwrap();
        let b = ts.score_of(&Tag::new("py3", "none", "any")).unwrap();
        assert!(a < b);
        assert!(ts.best_for("py3-none-any").is_some());
        assert!(ts.best_for("cp312-cp312-win_amd64").unwrap().0 < b);
        assert!(ts.supports(&Tag::new("cp312", "abi3", "win_amd64")));
        assert!(!ts.supports(&Tag::new("cp312", "cp312", "linux_x86_64")));
    }

    #[test]
    fn win_py2_unsupported() {
        let ts = TagSet::for_interp(&win());
        assert!(ts.best_for("py2-none-any").is_none());
        assert!(ts.score_of(&Tag::new("py2", "none", "any")).is_none());
    }

    #[test]
    fn win_filename_tag() {
        assert!(TagSet::for_interp(&win())
            .best_filename_tag()
            .contains("win_amd64"));
    }

    #[test]
    fn linux_manylinux() {
        let ts = TagSet::for_interp(&linux());
        assert!(ts.supports(&Tag::new("cp312", "cp312", "manylinux_2_17_x86_64")));
        assert!(ts.supports(&Tag::new("cp312", "abi3", "manylinux2014_x86_64")));
        assert!(ts.supports(&Tag::new("cp312", "abi3", "manylinux1_x86_64")));
        assert!(ts.supports(&Tag::new("cp312", "cp312", "manylinux_2_5_x86_64")));
        assert!(!ts.supports(&Tag::new("cp312", "cp312", "manylinux_2_18_x86_64")));
        assert!(ts.supports(&Tag::new("py3", "none", "any")));
        assert!(ts.best_for("cp312-cp312-manylinux1_x86_64").is_some());
        // 压缩集合里挑最小分数
        let (s, _) = ts
            .best_for("cp36.cp312-abi3.cp312-manylinux1_x86_64.manylinux_2_17_x86_64")
            .unwrap();
        assert_eq!(
            s,
            ts.score_of(&Tag::new("cp312", "cp312", "manylinux_2_17_x86_64"))
                .unwrap()
        );
    }

    #[test]
    fn mac_arm() {
        let ts = TagSet::for_interp(&mac());
        assert!(ts.supports(&Tag::new("cp312", "cp312", "macosx_11_0_arm64")));
        assert!(ts.supports(&Tag::new("py3", "none", "macosx_11_0_arm64")));
        assert!(ts.supports(&Tag::new("py3", "none", "macosx_10_9_arm64")));
        assert!(ts.supports(&Tag::new("py3", "none", "any")));
        assert!(!ts.supports(&Tag::new("cp312", "cp312", "macosx_12_0_arm64")));
    }

    #[test]
    fn tag_parse_roundtrip() {
        let t = Tag::parse("cp312-cp312-win_amd64").unwrap();
        assert_eq!(t.as_str(), "cp312-cp312-win_amd64");
        assert_eq!(format!("{t}"), t.as_str());
        assert!(Tag::parse("cp312-win_amd64").is_err());
        assert!(Tag::parse("a-b-c-d").is_err());
    }

    /// 与 pip debug --verbose 同档位：cp 14 + py 28 = 42 条
    #[test]
    fn win_tag_count_matches_pip() {
        let ts = TagSet::for_interp(&win());
        let all: Vec<String> = ts.ranked().iter().map(|t| t.as_str()).collect();
        assert_eq!(all.len(), 42, "{all:?}");
        assert_eq!(all.iter().filter(|t| t.starts_with("cp")).count(), 14);
        assert_eq!(all.iter().filter(|t| t.starts_with("py")).count(), 28);
        assert_eq!(all[0], "cp312-cp312-win_amd64");
        assert_eq!(all[13], "cp312-none-any");
        assert_eq!(all[14], "py312-none-win_amd64");
        assert_eq!(all[41], "py30-none-any");
        assert!(ts.supports(&Tag::new("cp312", "none", "any")));
    }
}
