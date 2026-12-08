// PEP 440 版本号与版本约束（Version / Specifier / SpecifierSet）
use crate::core::error::{Result, RipError};
use regex::Regex;
use std::cmp::Ordering;
use std::fmt;
use std::sync::OnceLock;

fn version_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?ix)^\s*v?
            (?:(?P<epoch>[0-9]+)!)?
            (?P<release>[0-9]+(?:\.[0-9]+)*)
            (?P<pre>[-_.]?(?P<pre_l>alpha|a|beta|b|preview|pre|c|rc)[-_.]?(?P<pre_n>[0-9]+)?)?
            (?P<post>(?:-(?P<post_n1>[0-9]+))|(?:[-_.]?(?P<post_l>post|rev|r)[-_.]?(?P<post_n2>[0-9]+)?))?
            (?P<dev>[-_.]?(?P<dev_l>dev)[-_.]?(?P<dev_n>[0-9]+)?)?
            (?:\+(?P<local>[a-z0-9]+(?:[-_.][a-z0-9]+)*))?
            \s*$",
        )
        .unwrap()
    })
}

fn spec_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(===|==|!=|~=|<=|>=|<|>)\s*([^\s,]+)\s*$").unwrap())
}

/// 预发布类型，顺序 a < b < rc
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pre {
    A,
    B,
    Rc,
}

impl Pre {
    pub fn as_str(&self) -> &'static str {
        match self {
            Pre::A => "a",
            Pre::B => "b",
            Pre::Rc => "rc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LocalSeg {
    /// 字符串段，排序低于数字段
    Str,
    Num,
}

/// 排序键：NegInf < Value < Inf
#[derive(Debug, Clone, PartialEq, Eq)]
enum K<T> {
    NegInf,
    Val(T),
    Inf,
}

impl<T: Ord> Ord for K<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        use K::*;
        match (self, other) {
            (NegInf, NegInf) | (Inf, Inf) => Ordering::Equal,
            (NegInf, _) => Ordering::Less,
            (_, NegInf) => Ordering::Greater,
            (Inf, _) => Ordering::Greater,
            (_, Inf) => Ordering::Less,
            (Val(a), Val(b)) => a.cmp(b),
        }
    }
}

impl<T: Ord> PartialOrd for K<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone)]
pub struct Version {
    pub epoch: u64,
    pub release: Vec<u64>,
    pub pre: Option<(Pre, u64)>,
    pub post: Option<u64>,
    pub dev: Option<u64>,
    /// 本地版本段：数字或字符串
    pub local: Option<Vec<LocalPart>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPart {
    Num(u64),
    Str(String),
}

/// cmp_key 的排序键：epoch / release / pre / post / dev / local
type CmpKey = (
    u64,
    Vec<u64>,
    K<(Pre, u64)>,
    K<u64>,
    K<u64>,
    K<Vec<(K<u64>, String)>>,
);

impl Version {
    pub fn parse(s: &str) -> Result<Version> {
        let s = s.trim();
        let caps = version_re()
            .captures(s)
            .ok_or_else(|| RipError::Parse(format!("invalid version '{s}'")))?;
        let epoch = caps
            .name("epoch")
            .map(|m| m.as_str().parse::<u64>().unwrap_or(0))
            .unwrap_or(0);
        let release: Vec<u64> = caps
            .name("release")
            .unwrap()
            .as_str()
            .split('.')
            .map(|x| x.parse::<u64>().unwrap_or(0))
            .collect();
        let pre = caps.name("pre_l").map(|m| {
            let kind = match m.as_str().to_ascii_lowercase().as_str() {
                "a" | "alpha" => Pre::A,
                "b" | "beta" => Pre::B,
                _ => Pre::Rc,
            };
            let n = caps
                .name("pre_n")
                .map(|x| x.as_str().parse::<u64>().unwrap_or(0))
                .unwrap_or(0);
            (kind, n)
        });
        let post = if let Some(m) = caps.name("post_n1") {
            Some(m.as_str().parse::<u64>().unwrap_or(0))
        } else if caps.name("post_l").is_some() {
            Some(
                caps.name("post_n2")
                    .map(|x| x.as_str().parse::<u64>().unwrap_or(0))
                    .unwrap_or(0),
            )
        } else {
            None
        };
        let dev = caps.name("dev_l").map(|_| {
            caps.name("dev_n")
                .map(|x| x.as_str().parse::<u64>().unwrap_or(0))
                .unwrap_or(0)
        });
        let local = caps.name("local").map(|m| {
            m.as_str()
                .split(['.', '-', '_'])
                .map(|seg| match seg.parse::<u64>() {
                    Ok(n) => LocalPart::Num(n),
                    Err(_) => LocalPart::Str(seg.to_ascii_lowercase()),
                })
                .collect::<Vec<_>>()
        });
        Ok(Version {
            epoch,
            release,
            pre,
            post,
            dev,
            local,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        self.pre.is_some() || self.dev.is_some()
    }
    pub fn is_postrelease(&self) -> bool {
        self.post.is_some()
    }
    pub fn is_devrelease(&self) -> bool {
        self.dev.is_some()
    }

    /// epoch + release，去掉 pre/post/dev/local
    pub fn base_version(&self) -> Version {
        Version {
            epoch: self.epoch,
            release: self.release.clone(),
            pre: None,
            post: None,
            dev: None,
            local: None,
        }
    }

    /// 去掉本地版本
    pub fn public(&self) -> Version {
        Version {
            local: None,
            ..self.clone()
        }
    }

    fn cmp_key(&self) -> CmpKey {
        let mut rel = self.release.clone();
        while rel.len() > 1 && *rel.last().unwrap() == 0 {
            rel.pop();
        }
        if rel.is_empty() {
            rel.push(0);
        }
        let pre = {
            match (&self.pre, self.post, self.dev) {
                (None, None, Some(_)) => K::NegInf,
                (None, _, _) => K::Inf,
                (Some(p), _, _) => K::Val(*p),
            }
        };
        let post = match self.post {
            None => K::NegInf,
            Some(p) => K::Val(p),
        };
        let dev = match self.dev {
            None => K::Inf,
            Some(d) => K::Val(d),
        };
        let local = match &self.local {
            None => K::NegInf,
            Some(parts) => K::Val(
                parts
                    .iter()
                    .map(|p| match p {
                        LocalPart::Num(n) => (K::Val(*n), String::new()),
                        LocalPart::Str(s) => (K::NegInf, s.clone()),
                    })
                    .collect(),
            ),
        };
        (self.epoch, rel, pre, post, dev, local)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Version {}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.cmp_key().cmp(&other.cmp_key())
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = String::new();
        if self.epoch != 0 {
            s.push_str(&format!("{}!", self.epoch));
        }
        s.push_str(
            &self
                .release
                .iter()
                .map(|x| x.to_string())
                .collect::<Vec<_>>()
                .join("."),
        );
        if let Some((p, n)) = self.pre {
            s.push_str(&format!("{}{}", p.as_str(), n));
        }
        if let Some(p) = self.post {
            s.push_str(&format!(".post{p}"));
        }
        if let Some(d) = self.dev {
            s.push_str(&format!(".dev{d}"));
        }
        if let Some(l) = &self.local {
            s.push('+');
            s.push_str(
                &l.iter()
                    .map(|p| match p {
                        LocalPart::Num(n) => n.to_string(),
                        LocalPart::Str(x) => x.clone(),
                    })
                    .collect::<Vec<_>>()
                    .join("."),
            );
        }
        write!(f, "{s}")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Le,
    Ge,
    Lt,
    Gt,
    Compatible,
    Arbitrary,
}

impl Op {
    pub fn as_str(&self) -> &'static str {
        match self {
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Le => "<=",
            Op::Ge => ">=",
            Op::Lt => "<",
            Op::Gt => ">",
            Op::Compatible => "~=",
            Op::Arbitrary => "===",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Specifier {
    pub op: Op,
    pub version: Version,
    /// `==1.4.*` / `!=1.4.*` 的前缀段数
    pub wildcard: Option<usize>,
    pub raw: String,
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

fn strip_trailing_zero(v: &mut Vec<u64>) {
    while v.len() > 1 && *v.last().unwrap() == 0 {
        v.pop();
    }
}

impl Specifier {
    pub fn parse(s: &str) -> Result<Specifier> {
        let s = s.trim();
        let caps = spec_re()
            .captures(s)
            .ok_or_else(|| RipError::Parse(format!("invalid specifier '{s}'")))?;
        let op = match caps.get(1).unwrap().as_str() {
            "==" => Op::Eq,
            "!=" => Op::Ne,
            "<=" => Op::Le,
            ">=" => Op::Ge,
            "<" => Op::Lt,
            ">" => Op::Gt,
            "~=" => Op::Compatible,
            "===" => Op::Arbitrary,
            other => return Err(RipError::Parse(format!("invalid operator '{other}'"))),
        };
        let vs = caps.get(2).unwrap().as_str().to_string();
        if op == Op::Arbitrary {
            let v = Version {
                epoch: 0,
                release: vec![0],
                pre: None,
                post: None,
                dev: None,
                local: None,
            };
            return Ok(Specifier {
                op,
                version: v,
                wildcard: None,
                raw: vs,
            });
        }
        let wildcard = if vs.ends_with(".*") {
            if !matches!(op, Op::Eq | Op::Ne) {
                return Err(RipError::Parse(format!(
                    "wildcard '*' is not allowed with '{op}' in '{s}'"
                )));
            }
            Some(vs.trim_end_matches(".*").split('.').count())
        } else {
            None
        };
        let core = vs.trim_end_matches(".*");
        let version = Version::parse(core)?;
        if version.local.is_some() && !matches!(op, Op::Eq | Op::Ne) {
            return Err(RipError::Parse(format!(
                "local version label can only be used with == or != operators in '{s}'"
            )));
        }
        if op == Op::Compatible && version.release.len() < 2 {
            return Err(RipError::Parse(format!(
                "compatible release operator '~=' needs at least two release segments in '{s}'"
            )));
        }
        Ok(Specifier {
            op,
            version,
            wildcard,
            raw: vs,
        })
    }

    /// 约束自身是否指向预发布
    pub fn prereleases(&self) -> bool {
        match self.op {
            Op::Eq | Op::Ne | Op::Compatible => false,
            Op::Arbitrary => false,
            _ => self.version.is_prerelease(),
        }
    }

    fn cmp_prefix(&self, prospect: &Version, prefix_len: usize) -> bool {
        if prospect.epoch != self.version.epoch {
            return false;
        }
        let mut p = prospect.release.clone();
        let mut q = self.version.release.clone();
        while p.len() < prefix_len {
            p.push(0);
        }
        while q.len() < prefix_len {
            q.push(0);
        }
        p.truncate(prefix_len);
        q.truncate(prefix_len);
        p == q
    }

    pub fn contains(&self, prospect: &Version, prereleases: Option<bool>) -> bool {
        let pre_ok = prereleases.unwrap_or(self.prereleases());
        if !pre_ok && prospect.is_prerelease() {
            return false;
        }
        match self.op {
            Op::Arbitrary => self.raw == prospect.to_string(),
            Op::Eq => {
                if let Some(n) = self.wildcard {
                    return self.cmp_prefix(prospect, n);
                }
                if self.version.local.is_none() {
                    prospect.public() == self.version
                } else {
                    prospect == &self.version
                }
            }
            Op::Ne => {
                if let Some(n) = self.wildcard {
                    return !self.cmp_prefix(prospect, n);
                }
                let eq = if self.version.local.is_none() {
                    prospect.public() == self.version
                } else {
                    prospect == &self.version
                };
                !eq
            }
            Op::Le => prospect.public() <= self.version,
            Op::Ge => prospect.public() >= self.version,
            Op::Lt => {
                if !(prospect.public() < self.version) {
                    return false;
                }
                if !self.version.is_prerelease()
                    && prospect.is_prerelease()
                    && prospect.base_version() == self.version.base_version()
                {
                    return false;
                }
                true
            }
            Op::Gt => {
                let p = prospect.public();
                if !(p > self.version) {
                    return false;
                }
                if !self.version.is_postrelease()
                    && prospect.is_postrelease()
                    && prospect.base_version() == self.version.base_version()
                {
                    return false;
                }
                if prospect.local.is_some()
                    && prospect.base_version() == self.version.base_version()
                {
                    return false;
                }
                true
            }
            Op::Compatible => {
                if !(prospect.public() >= self.version) {
                    return false;
                }
                // ~=X.Y[.Z] 等价于 >=X.Y[.Z] 且前缀匹配 X.Y.*（去掉最后一段）
                let mut rel = self.version.release.clone();
                rel.pop();
                let n = rel.len().max(1);
                let mut spec = self.clone();
                spec.op = Op::Eq;
                spec.version.release = rel;
                spec.wildcard = Some(n);
                spec.contains(prospect, Some(true))
            }
        }
    }

    /// `~=X.Y` 的等价下界/上界（用于错误信息展示）
    pub fn to_string_lossy(&self) -> String {
        format!("{}{}", self.op.as_str(), self.raw)
    }
}

impl fmt::Display for Specifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.op.as_str(), self.raw)
    }
}

#[derive(Debug, Clone, Default)]
pub struct SpecifierSet {
    pub specs: Vec<Specifier>,
}

impl SpecifierSet {
    pub fn parse(s: &str) -> Result<SpecifierSet> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(SpecifierSet::default());
        }
        let mut specs = Vec::new();
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            specs.push(Specifier::parse(part)?);
        }
        Ok(SpecifierSet { specs })
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    pub fn prereleases(&self) -> Option<bool> {
        if self.specs.is_empty() {
            return None;
        }
        Some(self.specs.iter().any(|s| s.prereleases()))
    }

    pub fn contains(&self, v: &Version) -> bool {
        let pre = self.prereleases();
        if pre != Some(true) && v.is_prerelease() {
            return false;
        }
        self.specs.iter().all(|s| s.contains(v, pre))
    }

    pub fn contains_any_pre(&self, v: &Version, allow_pre: bool) -> bool {
        if !allow_pre && v.is_prerelease() {
            return false;
        }
        self.specs.iter().all(|s| s.contains(v, Some(true)))
    }
}

impl fmt::Display for SpecifierSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            self.specs
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}

/// 版本集合求交集存在性检查：候选是否可能满足全部约束
pub fn satisfies_all(v: &Version, sets: &[&SpecifierSet]) -> bool {
    sets.iter().all(|s| {
        let pre = s.prereleases();
        s.specs.iter().all(|sp| sp.contains(v, pre))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn parse_basic() {
        assert_eq!(v("1.0").release, vec![1, 0]);
        assert_eq!(v("v1.2.3").release, vec![1, 2, 3]);
        assert_eq!(v("1.0rc1").pre, Some((Pre::Rc, 1)));
        assert_eq!(v("1.0.post2").post, Some(2));
        assert_eq!(v("1.0.dev3").dev, Some(3));
        assert_eq!(v("2!1.0").epoch, 2);
        assert!(v("1.0+abc.1").local.is_some());
        assert!(Version::parse("not-a-version").is_err());
    }

    #[test]
    fn canonical_str() {
        assert_eq!(v("1.0.0").to_string(), "1.0.0");
        assert_eq!(v("1.0alpha1").to_string(), "1.0a1");
        assert_eq!(v("1.0-1").to_string(), "1.0.post1");
        assert_eq!(v("1.0rc1").to_string(), "1.0rc1");
    }

    #[test]
    fn ordering() {
        let order = [
            "1.0.dev1",
            "1.0a1",
            "1.0a2",
            "1.0b1",
            "1.0rc1",
            "1.0",
            "1.0.post1",
            "1.1",
        ];
        for w in order.windows(2) {
            assert!(v(w[0]) < v(w[1]), "{} < {}", w[0], w[1]);
        }
        assert_eq!(v("1.0"), v("1.0.0"));
        assert!(v("1.0") != v("1.0.1"));
    }

    #[test]
    fn spec_contains() {
        assert!(Specifier::parse(">=1.0").unwrap().contains(&v("1.0"), None));
        assert!(!Specifier::parse(">1.0").unwrap().contains(&v("1.0"), None));
        assert!(Specifier::parse("==1.4.*")
            .unwrap()
            .contains(&v("1.4.9"), None));
        assert!(!Specifier::parse("==1.4.*")
            .unwrap()
            .contains(&v("1.5"), None));
        assert!(Specifier::parse("~=1.4.2")
            .unwrap()
            .contains(&v("1.4.9"), None));
        assert!(!Specifier::parse("~=1.4.2")
            .unwrap()
            .contains(&v("1.5.0"), None));
        assert!(!Specifier::parse(">=1.0")
            .unwrap()
            .contains(&v("1.1a1"), None));
        assert!(Specifier::parse(">=1.0")
            .unwrap()
            .contains(&v("1.1a1"), Some(true)));
    }

    #[test]
    fn spec_set() {
        let ss = SpecifierSet::parse(">=1.0,<2.0").unwrap();
        assert!(ss.contains(&v("1.5")));
        assert!(!ss.contains(&v("2.0")));
        assert!(!ss.contains(&v("1.5rc1")));
        assert!(!SpecifierSet::parse("~=2")
            .map(|x| x.contains(&v("2.1")))
            .unwrap_or(false));
        let pre = SpecifierSet::parse(">=1.0a1").unwrap();
        assert!(pre.contains(&v("1.0b1")));
    }

    #[test]
    fn post_and_local_rules() {
        assert!(!Specifier::parse(">1.7")
            .unwrap()
            .contains(&v("1.7.post1"), None));
        assert!(Specifier::parse(">1.7.post1")
            .unwrap()
            .contains(&v("1.7.post2"), None));
        assert!(Specifier::parse("==1.0")
            .unwrap()
            .contains(&v("1.0+local"), None));
        assert!(!Specifier::parse("==1.0+other")
            .unwrap()
            .contains(&v("1.0+local"), None));
    }
}
