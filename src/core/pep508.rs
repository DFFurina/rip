// PEP 508 依赖声明与环境标记：Requirement / Marker / MarkerEnv
use crate::core::error::{Result, RipError};
use crate::core::pep440::{SpecifierSet, Version};
use crate::core::pyenv::InterpInfo;
use std::collections::BTreeMap;
use std::fmt;

/// 标记里合法的变量名（小写）
const VARS: [&str; 12] = [
    "python_version",
    "python_full_version",
    "os_name",
    "sys_platform",
    "platform_machine",
    "platform_system",
    "platform_release",
    "platform_version",
    "platform_python_implementation",
    "implementation_name",
    "implementation_version",
    "extra",
];

/// PEP 503 名称规范化，本文件私有副本，避免跨文件耦合
fn canon(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    let mut sep = false;
    for ch in s.chars() {
        if matches!(ch, '-' | '_' | '.') {
            if !sep && !o.is_empty() {
                o.push('-');
                sep = true;
            }
        } else {
            o.push(ch.to_ascii_lowercase());
            sep = false;
        }
    }
    o
}

/// 名称/extra 是否为合法标识：首字符字母数字，其余为字母数字或 -_.
fn valid_name(s: &str) -> bool {
    match s.chars().next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// 拆出顶层 ';' 之后的标记段
fn split_marker(s: &str) -> (&str, Option<&str>) {
    let mut d = 0i32;
    let mut q: Option<char> = None;
    for (i, c) in s.char_indices() {
        match q {
            Some(qc) => {
                if c == qc {
                    q = None;
                }
            }
            None => match c {
                '\'' | '"' => q = Some(c),
                '[' | '(' => d += 1,
                ']' | ')' => d -= 1,
                ';' if d == 0 => return (&s[..i], Some(&s[i + 1..])),
                _ => {}
            },
        }
    }
    (s, None)
}

/// 顶层 '@' 的下标，跳过 extras 括号内
fn at_pos(s: &str) -> Option<usize> {
    let mut d = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '[' => d += 1,
            ']' => d -= 1,
            '@' if d == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// 是否形如 scheme://
fn is_url(s: &str) -> bool {
    match s.find("://") {
        Some(i) => {
            let sch = &s[..i];
            matches!(sch.chars().next(), Some(c) if c.is_ascii_alphabetic())
                && sch
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        }
        None => false,
    }
}

/// 解析 name[extras]，返回 (原样名, canon 后排序去重的 extras, 剩余文本)
fn take_head(h: &str) -> Result<(&str, Vec<String>, &str)> {
    let bs = h.as_bytes();
    let mut i = 0;
    while i < bs.len() && (bs[i].is_ascii_alphanumeric() || matches!(bs[i], b'-' | b'_' | b'.')) {
        i += 1;
    }
    let nm = &h[..i];
    if !valid_name(nm) {
        return Err(RipError::Parse(format!(
            "invalid requirement name in '{h}'"
        )));
    }
    let mut j = i;
    while j < bs.len() && bs[j].is_ascii_whitespace() {
        j += 1;
    }
    let mut ex: Vec<String> = Vec::new();
    if j < bs.len() && bs[j] == b'[' {
        let end = h[j..]
            .find(']')
            .ok_or_else(|| RipError::Parse(format!("unclosed extras in '{h}'")))?
            + j;
        for p in h[j + 1..end]
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|p| !p.is_empty())
        {
            if !valid_name(p) {
                return Err(RipError::Parse(format!("invalid extra '{p}' in '{h}'")));
            }
            let c = canon(p);
            if !ex.contains(&c) {
                ex.push(c);
            }
        }
        ex.sort();
        j = end + 1;
    }
    Ok((nm, ex, &h[j..]))
}

/// 约束串合成 SpecifierSet：逗号或空白分隔，允许 ">= 1.0" 这种断开的写法
fn parse_specs(s: &str) -> Result<SpecifierSet> {
    let mut tk: Vec<String> = Vec::new();
    let mut pend = String::new();
    for t in s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
    {
        if !pend.is_empty() {
            tk.push(format!("{pend}{t}"));
            pend.clear();
        } else if matches!(t, "===" | "==" | "!=" | "~=" | "<=" | ">=" | "<" | ">") {
            pend = t.to_string();
        } else {
            tk.push(t.to_string());
        }
    }
    if !pend.is_empty() {
        return Err(RipError::Parse(format!(
            "dangling specifier operator in '{s}'"
        )));
    }
    if tk.is_empty() {
        return Ok(SpecifierSet::default());
    }
    SpecifierSet::parse(&tk.join(","))
}

/// 剥行尾注释：仅当 '#' 前是空白（URL 片段里的 '#' 不动）
fn strip_comment(s: &str) -> &str {
    let bs = s.as_bytes();
    for i in 1..bs.len() {
        if bs[i] == b'#' && bs[i - 1].is_ascii_whitespace() {
            return &s[..i];
        }
    }
    s
}

/// -e / --editable 之后的目标
fn edit_target(s: &str) -> Option<&str> {
    for p in ["--editable", "-e"] {
        if let Some(r) = s.strip_prefix(p) {
            if r.is_empty() {
                return Some("");
            }
            if r.starts_with(char::is_whitespace) {
                return Some(r.trim());
            }
        }
    }
    None
}

/// sys_platform / os_name 推导 platform_system
fn plat_system(sp: &str, os: &str) -> String {
    match sp {
        "win32" | "cygwin" | "msys" => "Windows".to_string(),
        "linux" | "linux2" => "Linux".to_string(),
        "darwin" | "ios" => "Darwin".to_string(),
        _ => match os {
            "nt" => "Windows".to_string(),
            _ => "Linux".to_string(),
        },
    }
}

#[derive(Debug, Clone)]
pub struct Requirement {
    pub canonical_name: String,
    pub name: String,
    pub extras: Vec<String>,
    pub specifier: SpecifierSet,
    pub marker: Option<Marker>,
    pub url: Option<String>,
}

impl Requirement {
    /// 解析一条 PEP 508 依赖声明，name @ url 与裸 URL 都支持
    pub fn parse(s: &str) -> Result<Requirement> {
        let s = s.trim();
        if s.is_empty() {
            return Err(RipError::Parse("empty requirement".to_string()));
        }
        let (head, mt) = split_marker(s);
        let head = head.trim();
        if head.is_empty() {
            return Err(RipError::Parse(format!("no requirement name in '{s}'")));
        }
        let mut rq = Requirement {
            canonical_name: String::new(),
            name: String::new(),
            extras: Vec::new(),
            specifier: SpecifierSet::default(),
            marker: None,
            url: None,
        };
        if let Some(m) = mt {
            let m = m.trim();
            if m.is_empty() {
                return Err(RipError::Parse(format!("empty marker in '{s}'")));
            }
            rq.marker = Some(Marker::parse(m)?);
        }
        if is_url(head) {
            rq.url = Some(head.to_string());
            return Ok(rq);
        }
        if let Some(at) = at_pos(head) {
            let u = head[at + 1..].trim();
            if u.is_empty() {
                return Err(RipError::Parse(format!("missing url after '@' in '{s}'")));
            }
            let (nm, ex, rest) = take_head(head[..at].trim())?;
            if !rest.trim().is_empty() {
                return Err(RipError::Parse(format!(
                    "unexpected text before '@' in '{s}'"
                )));
            }
            rq.name = nm.to_string();
            rq.canonical_name = canon(nm);
            rq.extras = ex;
            rq.url = Some(u.to_string());
            return Ok(rq);
        }
        let (nm, ex, rest) = take_head(head)?;
        rq.name = nm.to_string();
        rq.canonical_name = canon(nm);
        rq.extras = ex;
        let rest = rest.trim();
        if !rest.is_empty() {
            rq.specifier = parse_specs(rest)?;
        }
        Ok(rq)
    }

    /// 规范化后的 PEP 508 文本
    pub fn to_string(&self) -> String {
        let mut s = String::new();
        if !self.name.is_empty() || self.url.is_none() {
            let nm = if self.name.is_empty() {
                &self.canonical_name
            } else {
                &self.name
            };
            s.push_str(nm);
            if !self.extras.is_empty() {
                s.push('[');
                s.push_str(&self.extras.join(","));
                s.push(']');
            }
        }
        match &self.url {
            Some(u) => {
                if !s.is_empty() {
                    s.push_str(" @ ");
                }
                s.push_str(u);
            }
            None => {
                if !self.specifier.is_empty() {
                    s.push_str(&self.specifier.to_string());
                }
            }
        }
        if let Some(m) = &self.marker {
            s.push_str(" ; ");
            s.push_str(&m.to_string());
        }
        s
    }
}

impl fmt::Display for Requirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&Requirement::to_string(self))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Compatible,
    In,
    NotIn,
}

impl CmpOp {
    fn as_str(&self) -> &'static str {
        match self {
            CmpOp::Eq => "==",
            CmpOp::Ne => "!=",
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            CmpOp::Ge => ">=",
            CmpOp::Compatible => "~=",
            CmpOp::In => "in",
            CmpOp::NotIn => "not in",
        }
    }
}

#[derive(Debug, Clone)]
pub enum Expr {
    Var(String),
    Str(String),
}

#[derive(Debug, Clone)]
pub enum Marker {
    And(Box<Marker>, Box<Marker>),
    Or(Box<Marker>, Box<Marker>),
    Not(Box<Marker>),
    Cmp { lhs: Expr, op: CmpOp, rhs: Expr },
}

impl Marker {
    pub fn parse(s: &str) -> Result<Marker> {
        let t = lex(s)?;
        if t.is_empty() {
            return Err(RipError::Parse(format!("empty marker '{s}'")));
        }
        let mut p = Ps { t, i: 0 };
        let m = p.or_expr()?;
        if p.i < p.t.len() {
            return Err(RipError::Parse(format!("unexpected token in marker '{s}'")));
        }
        Ok(m)
    }

    pub fn evaluate(&self, env: &MarkerEnv) -> bool {
        match self {
            Marker::And(a, b) => a.evaluate(env) && b.evaluate(env),
            Marker::Or(a, b) => a.evaluate(env) || b.evaluate(env),
            Marker::Not(a) => !a.evaluate(env),
            Marker::Cmp { lhs, op, rhs } => eval_cmp(lhs, op, rhs, env),
        }
    }

    pub fn to_string(&self) -> String {
        fmt_m(self, 0)
    }
}

impl fmt::Display for Marker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&fmt_m(self, 0))
    }
}

/// 优先级：or 1 < and 2 < not 3 < 比较 4
fn prec(m: &Marker) -> u8 {
    match m {
        Marker::Or(..) => 1,
        Marker::And(..) => 2,
        Marker::Not(..) => 3,
        Marker::Cmp { .. } => 4,
    }
}

fn fmt_m(m: &Marker, ctx: u8) -> String {
    let s = match m {
        Marker::And(a, b) => format!("{} and {}", fmt_m(a, 2), fmt_m(b, 2)),
        Marker::Or(a, b) => format!("{} or {}", fmt_m(a, 1), fmt_m(b, 1)),
        Marker::Not(a) => format!("not {}", fmt_m(a, 3)),
        Marker::Cmp { lhs, op, rhs } => {
            format!("{} {} {}", fmt_expr(lhs), op.as_str(), fmt_expr(rhs))
        }
    };
    if prec(m) < ctx {
        format!("({s})")
    } else {
        s
    }
}

fn fmt_expr(e: &Expr) -> String {
    match e {
        Expr::Var(k) => k.clone(),
        Expr::Str(s) => format!("\"{s}\""),
    }
}

#[derive(Debug, Clone)]
enum Tk {
    Var(String),
    Str(String),
    Op(CmpOp),
    And,
    Or,
    Not,
    LP,
    RP,
}

/// 标记词法：写死的变量名/字符串/操作符/括号/and or not
fn lex(s: &str) -> Result<Vec<Tk>> {
    let b: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut o: Vec<Tk> = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        match c {
            '(' => {
                o.push(Tk::LP);
                i += 1;
            }
            ')' => {
                o.push(Tk::RP);
                i += 1;
            }
            '\'' | '"' => {
                let q = c;
                i += 1;
                let mut v = String::new();
                while i < b.len() && b[i] != q {
                    v.push(b[i]);
                    i += 1;
                }
                if i >= b.len() {
                    return Err(RipError::Parse("unterminated string in marker".to_string()));
                }
                i += 1;
                o.push(Tk::Str(v));
            }
            '=' | '!' | '<' | '>' | '~' => {
                let two: String = b[i..(i + 2).min(b.len())].iter().collect();
                let op = match two.as_str() {
                    "==" => Some(CmpOp::Eq),
                    "!=" => Some(CmpOp::Ne),
                    "<=" => Some(CmpOp::Le),
                    ">=" => Some(CmpOp::Ge),
                    "~=" => Some(CmpOp::Compatible),
                    _ => None,
                };
                match op {
                    Some(x) => {
                        o.push(Tk::Op(x));
                        i += 2;
                    }
                    None => {
                        let x = match c {
                            '<' => CmpOp::Lt,
                            '>' => CmpOp::Gt,
                            _ => {
                                return Err(RipError::Parse(format!(
                                    "invalid operator '{c}' in marker"
                                )))
                            }
                        };
                        o.push(Tk::Op(x));
                        i += 1;
                    }
                }
            }
            _ if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') => {
                let st = i;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric() || matches!(b[i], '_' | '.' | '-'))
                {
                    i += 1;
                }
                let w: String = b[st..i].iter().collect();
                match w.to_ascii_lowercase().as_str() {
                    "and" => o.push(Tk::And),
                    "or" => o.push(Tk::Or),
                    "in" => o.push(Tk::Op(CmpOp::In)),
                    "not" => {
                        let save = i;
                        let mut j = i;
                        while j < b.len() && b[j].is_whitespace() {
                            j += 1;
                        }
                        let mut k = j;
                        while k < b.len() && b[k].is_ascii_alphabetic() {
                            k += 1;
                        }
                        let nx: String = b[j..k].iter().collect();
                        if nx.eq_ignore_ascii_case("in") {
                            o.push(Tk::Op(CmpOp::NotIn));
                            i = k;
                        } else {
                            o.push(Tk::Not);
                            i = save;
                        }
                    }
                    _ => o.push(Tk::Var(w)),
                }
            }
            _ => {
                return Err(RipError::Parse(format!(
                    "unexpected character '{c}' in marker"
                )))
            }
        }
    }
    Ok(o)
}

fn expr_of(w: &str) -> Expr {
    let lw = w.to_ascii_lowercase();
    if VARS.contains(&lw.as_str()) {
        Expr::Var(lw)
    } else {
        Expr::Str(w.to_string())
    }
}

struct Ps {
    t: Vec<Tk>,
    i: usize,
}

impl Ps {
    fn pk(&self) -> Option<&Tk> {
        self.t.get(self.i)
    }

    fn or_expr(&mut self) -> Result<Marker> {
        let mut m = self.and_expr()?;
        while matches!(self.pk(), Some(Tk::Or)) {
            self.i += 1;
            let r = self.and_expr()?;
            m = Marker::Or(Box::new(m), Box::new(r));
        }
        Ok(m)
    }

    fn and_expr(&mut self) -> Result<Marker> {
        let mut m = self.unit()?;
        while matches!(self.pk(), Some(Tk::And)) {
            self.i += 1;
            let r = self.unit()?;
            m = Marker::And(Box::new(m), Box::new(r));
        }
        Ok(m)
    }

    fn unit(&mut self) -> Result<Marker> {
        match self.pk() {
            Some(Tk::Not) => {
                self.i += 1;
                let a = self.unit()?;
                Ok(Marker::Not(Box::new(a)))
            }
            Some(Tk::LP) => {
                self.i += 1;
                let m = self.or_expr()?;
                if matches!(self.pk(), Some(Tk::RP)) {
                    self.i += 1;
                    Ok(m)
                } else {
                    Err(RipError::Parse("expected ')' in marker".to_string()))
                }
            }
            Some(_) => self.cmp(),
            None => Err(RipError::Parse("unexpected end of marker".to_string())),
        }
    }

    /// 比较式；只有单个变量没有操作符时按「非空」处理
    fn cmp(&mut self) -> Result<Marker> {
        let l = self.atom()?;
        let op = match self.pk() {
            Some(Tk::Op(x)) => {
                let x = x.clone();
                self.i += 1;
                x
            }
            _ => {
                return Ok(Marker::Cmp {
                    lhs: l,
                    op: CmpOp::Ne,
                    rhs: Expr::Str(String::new()),
                })
            }
        };
        let r = self.atom()?;
        Ok(Marker::Cmp { lhs: l, op, rhs: r })
    }

    fn atom(&mut self) -> Result<Expr> {
        match self.pk().cloned() {
            Some(Tk::Var(w)) => {
                self.i += 1;
                Ok(expr_of(&w))
            }
            Some(Tk::Str(s)) => {
                self.i += 1;
                Ok(Expr::Str(s))
            }
            _ => Err(RipError::Parse(
                "expected marker variable or string".to_string(),
            )),
        }
    }
}

fn lookup(e: &Expr, env: &MarkerEnv) -> Option<String> {
    match e {
        Expr::Var(k) => env.get(k).map(|s| s.to_string()),
        Expr::Str(s) => Some(s.clone()),
    }
}

/// ~=X.Y：候选 >= X.Y 且去掉末段的 release 前缀一致
fn compat(c: &Version, s: &Version) -> bool {
    if c.epoch != s.epoch || !(c >= s) {
        return false;
    }
    let mut pre = s.release.clone();
    if pre.len() > 1 {
        pre.pop();
    }
    let mut p = c.release.clone();
    p.truncate(pre.len());
    while p.len() < pre.len() {
        p.push(0);
    }
    p == pre
}

/// 比较语义：两边都能当版本就按版本比，否则按小写字符串比；in/not in 走子串
fn eval_cmp(l: &Expr, op: &CmpOp, r: &Expr, env: &MarkerEnv) -> bool {
    let (lv, rv) = match (lookup(l, env), lookup(r, env)) {
        (Some(a), Some(b)) => (a, b),
        _ => return false,
    };
    if matches!(op, CmpOp::In | CmpOp::NotIn) {
        let hit = rv.to_ascii_lowercase().contains(&lv.to_ascii_lowercase());
        return if *op == CmpOp::In { hit } else { !hit };
    }
    if let (Ok(x), Ok(y)) = (Version::parse(&lv), Version::parse(&rv)) {
        return match op {
            CmpOp::Eq => x == y,
            CmpOp::Ne => x != y,
            CmpOp::Lt => x < y,
            CmpOp::Le => x <= y,
            CmpOp::Gt => x > y,
            CmpOp::Ge => x >= y,
            CmpOp::Compatible => compat(&x, &y),
            _ => false,
        };
    }
    let (a, b) = (lv.to_ascii_lowercase(), rv.to_ascii_lowercase());
    match op {
        CmpOp::Eq => a == b,
        CmpOp::Ne => a != b,
        CmpOp::Lt => a < b,
        CmpOp::Le => a <= b,
        CmpOp::Gt => a > b,
        CmpOp::Ge => a >= b,
        CmpOp::Compatible => false,
        _ => false,
    }
}

#[derive(Debug, Clone, Default)]
pub struct MarkerEnv {
    m: BTreeMap<String, String>,
}

impl MarkerEnv {
    /// 用解释器信息填全部标记变量；machine/release/version 无来源置空
    pub fn for_interp(info: &InterpInfo) -> MarkerEnv {
        let full = if info.version.is_empty() {
            format!("{}.{}.{}", info.major, info.minor, info.micro)
        } else {
            info.version.clone()
        };
        let mut e = MarkerEnv::default();
        e.insert("python_version", &format!("{}.{}", info.major, info.minor));
        e.insert("python_full_version", &full);
        e.insert("implementation_version", &full);
        e.insert("platform_python_implementation", &info.implementation);
        e.insert(
            "implementation_name",
            &info.implementation.to_ascii_lowercase(),
        );
        e.insert("os_name", &info.os_name);
        e.insert("sys_platform", &info.sys_platform);
        e.insert(
            "platform_system",
            &plat_system(&info.sys_platform, &info.os_name),
        );
        e.insert("platform_machine", "");
        e.insert("platform_release", "");
        e.insert("platform_version", "");
        e.insert("extra", "");
        e
    }

    pub fn from_pairs(pairs: &[(&str, &str)]) -> MarkerEnv {
        let mut e = MarkerEnv::default();
        for (k, v) in pairs {
            e.insert(k, v);
        }
        e
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.m.get(&k.to_ascii_lowercase()).map(|s| s.as_str())
    }

    pub fn insert(&mut self, k: &str, v: &str) {
        self.m.insert(k.to_ascii_lowercase(), v.to_string());
    }
}

/// 解析 requirements.txt 的一行；空行/注释返回 Ok(None)
pub fn parse_req_line(line: &str) -> Result<Option<Requirement>> {
    let raw = line.trim();
    if raw.is_empty() || raw.starts_with('#') {
        return Ok(None);
    }
    let body = strip_comment(raw).trim_end();
    if body.is_empty() {
        return Ok(None);
    }
    if let Some(t) = edit_target(body) {
        if t.is_empty() {
            return Err(RipError::Parse(format!(
                "missing path after -e in '{line}'"
            )));
        }
        return Ok(Some(Requirement {
            canonical_name: String::new(),
            name: String::new(),
            extras: Vec::new(),
            specifier: SpecifierSet::default(),
            marker: None,
            url: Some(t.to_string()),
        }));
    }
    if body.starts_with('-') {
        return Err(RipError::Parse(format!(
            "unsupported requirement line '{line}'"
        )));
    }
    Ok(Some(Requirement::parse(body)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(p: &[(&str, &str)]) -> MarkerEnv {
        MarkerEnv::from_pairs(p)
    }

    fn mk(s: &str) -> Marker {
        Marker::parse(s).unwrap()
    }

    #[test]
    fn name_canon() {
        assert_eq!(canon("Zope.Interface"), "zope-interface");
        assert_eq!(canon("Foo__Bar--Baz"), "foo-bar-baz");
        assert_eq!(canon("Requests"), "requests");
    }

    #[test]
    fn req_full() {
        let s = "requests[security,socks]>=2.28,<3 ; python_version >= \"3.8\"";
        let r = Requirement::parse(s).unwrap();
        assert_eq!(r.name, "requests");
        assert_eq!(r.canonical_name, "requests");
        assert_eq!(r.extras, vec!["security", "socks"]);
        assert_eq!(r.specifier.to_string(), ">=2.28,<3");
        assert_eq!(r.specifier.specs.len(), 2);
        assert_eq!(r.url, None);
        assert!(r.marker.is_some());
        let t = r.to_string();
        assert_eq!(t, s);
        let r2 = Requirement::parse(&t).unwrap();
        assert_eq!(r2.canonical_name, r.canonical_name);
        assert_eq!(r2.name, r.name);
        assert_eq!(r2.extras, r.extras);
        assert_eq!(r2.specifier.to_string(), r.specifier.to_string());
        assert_eq!(r2.to_string(), t);
    }

    #[test]
    fn req_plain() {
        let r = Requirement::parse("six").unwrap();
        assert_eq!(r.name, "six");
        assert_eq!(r.canonical_name, "six");
        assert!(r.extras.is_empty());
        assert!(r.specifier.is_empty());
        assert!(r.marker.is_none());
        assert_eq!(r.to_string(), "six");
    }

    #[test]
    fn req_url() {
        let r = Requirement::parse("pkg @ https://example.com/x.whl").unwrap();
        assert_eq!(r.name, "pkg");
        assert_eq!(r.canonical_name, "pkg");
        assert_eq!(r.url.as_deref(), Some("https://example.com/x.whl"));
        assert!(r.specifier.is_empty());
        assert_eq!(r.to_string(), "pkg @ https://example.com/x.whl");
    }

    #[test]
    fn req_url_marker() {
        let r = Requirement::parse("pkg @ https://example.com/x.whl ; os_name == 'nt'").unwrap();
        assert_eq!(r.url.as_deref(), Some("https://example.com/x.whl"));
        assert!(r.marker.is_some());
        let b = Requirement::parse("https://example.com/x-1.0-py3-none-any.whl").unwrap();
        assert_eq!(b.name, "");
        assert_eq!(b.canonical_name, "");
        assert_eq!(
            b.url.as_deref(),
            Some("https://example.com/x-1.0-py3-none-any.whl")
        );
        assert_eq!(b.to_string(), "https://example.com/x-1.0-py3-none-any.whl");
    }

    #[test]
    fn req_extras_canon() {
        let r = Requirement::parse("Zope_Interface[Extra_One,extra.one]<6").unwrap();
        assert_eq!(r.canonical_name, "zope-interface");
        assert_eq!(r.extras, vec!["extra-one"]);
        assert_eq!(r.specifier.to_string(), "<6");
        let r2 = Requirement::parse("pkg[ b , a ]>= 1.0").unwrap();
        assert_eq!(r2.extras, vec!["a", "b"]);
        assert_eq!(r2.specifier.to_string(), ">=1.0");
    }

    #[test]
    fn req_bad() {
        assert!(Requirement::parse("").is_err());
        assert!(Requirement::parse("; python_version > '3'").is_err());
        assert!(Requirement::parse("pkg @").is_err());
        assert!(Requirement::parse("pkg[unclosed").is_err());
        assert!(Requirement::parse("pkg >= ,,").is_err());
    }

    #[test]
    fn marker_py_version() {
        let e12 = env(&[("python_version", "3.12")]);
        let e6 = env(&[("python_version", "3.6")]);
        assert!(mk("python_version >= \"3.8\"").evaluate(&e12));
        assert!(!mk("python_version >= \"3.8\"").evaluate(&e6));
        assert!(mk("python_version < '3.8'").evaluate(&e6));
    }

    #[test]
    fn marker_sys_platform() {
        let w = env(&[("sys_platform", "win32"), ("os_name", "nt")]);
        let l = env(&[("sys_platform", "linux"), ("os_name", "posix")]);
        assert!(mk("sys_platform == \"win32\"").evaluate(&w));
        assert!(!mk("sys_platform == \"win32\"").evaluate(&l));
        assert!(mk("sys_platform != \"win32\"").evaluate(&l));
        assert!(mk("os_name == \"posix\"").evaluate(&l));
        assert!(mk("os_name == \"nt\"").evaluate(&w));
    }

    #[test]
    fn marker_extra() {
        assert!(!mk("extra == \"test\"").evaluate(&env(&[("python_version", "3.12")])));
        assert!(!mk("extra == \"test\"").evaluate(&env(&[])));
        assert!(mk("extra == \"test\"").evaluate(&env(&[("extra", "test")])));
        assert!(!mk("extra == \"test\"").evaluate(&env(&[("extra", "")])));
    }

    #[test]
    fn marker_in() {
        assert!(mk("\"x\" in \"xyz\"").evaluate(&env(&[])));
        assert!(mk("\"xyz\" in \"x\"").evaluate(&env(&[])) == false);
        assert!(mk("\"x\" not in \"xyz\"").evaluate(&env(&[])) == false);
        assert!(mk("\"py\" not in \"xyz\"").evaluate(&env(&[])));
        assert!(mk("\"3.1\" in \"3.10\"").evaluate(&env(&[])));
    }

    #[test]
    fn marker_or_and_prec() {
        let e = env(&[("python_version", "3.12"), ("sys_platform", "linux")]);
        assert!(mk("sys_platform == \"win32\" or python_version >= \"3.8\"").evaluate(&e));
        // and 优先：A or (B and C) 为 true，若按从左到右则为 false
        assert!(mk(
            "python_version >= \"3.8\" or sys_platform == \"win32\" and python_version < \"3.0\""
        )
        .evaluate(&e));
        assert!(!mk("sys_platform == \"win32\" and python_version >= \"3.8\"").evaluate(&e));
        assert!(mk("sys_platform == \"linux\" and python_version >= \"3.8\"").evaluate(&e));
        assert!(mk("not sys_platform == \"win32\"").evaluate(&e));
        assert!(!mk("not sys_platform == \"linux\"").evaluate(&e));
    }

    #[test]
    fn marker_round_trip() {
        let cases = [
            "python_version >= \"3.8\"",
            "(python_version >= \"3.8\" or os_name == \"nt\") and sys_platform == \"win32\"",
            "not os_name == \"nt\"",
            "extra == \"test\" and python_version >= \"3.8\"",
            "os_name == \"posix\" or sys_platform == \"win32\"",
            "\"x\" in \"xyz\"",
        ];
        for s in cases {
            let m = mk(s);
            assert_eq!(m.to_string(), s, "render {s}");
            assert_eq!(mk(&m.to_string()).to_string(), s, "reparse {s}");
        }
        let e = env(&[
            ("os_name", "nt"),
            ("sys_platform", "win32"),
            ("python_version", "3.12"),
        ]);
        assert!(mk(
            "(python_version >= \"3.8\" or os_name == \"nt\") and sys_platform == \"win32\""
        )
        .evaluate(&e));
        assert!(mk(
            "(os_name == \"posix\" or sys_platform == \"win32\") and python_version >= \"3.8\""
        )
        .evaluate(&e));
    }

    #[test]
    fn marker_version_semantics() {
        let e = env(&[("python_full_version", "3.9.1"), ("python_version", "3.9")]);
        // 字符串比较会得到相反结果，这里必须是版本比较
        assert!(mk("python_full_version < \"3.10\"").evaluate(&e));
        assert!(!mk("python_full_version > \"3.10\"").evaluate(&e));
        assert!(mk("python_full_version == \"3.9.1\"").evaluate(&e));
        assert!(mk("python_full_version != \"3.9.2\"").evaluate(&e));
        assert!(mk("python_full_version <= \"3.9.1\"").evaluate(&e));
        assert!(mk("python_full_version >= \"3.9.1\"").evaluate(&e));
    }

    #[test]
    fn marker_compatible() {
        assert!(mk("python_version ~= \"3.9\"").evaluate(&env(&[("python_version", "3.9")])));
        assert!(mk("python_version ~= \"3.9\"").evaluate(&env(&[("python_version", "3.11")])));
        assert!(mk("python_version ~= \"3.8\"").evaluate(&env(&[("python_version", "3.9")])));
        assert!(!mk("python_version ~= \"3.9\"").evaluate(&env(&[("python_version", "3.8")])));
        assert!(!mk("python_version ~= \"3.9\"").evaluate(&env(&[("python_version", "4.0")])));
        assert!(mk("python_full_version ~= \"3.9.1\"")
            .evaluate(&env(&[("python_full_version", "3.9.5")])));
        assert!(!mk("python_full_version ~= \"3.9.1\"")
            .evaluate(&env(&[("python_full_version", "3.10.0")])));
        // 非版本操作数下 ~= 恒为 false
        assert!(!mk("os_name ~= \"posix\"").evaluate(&env(&[("os_name", "posix")])));
    }

    #[test]
    fn marker_case_and_missing() {
        assert!(mk("PYTHON_VERSION >= \"3.8\"").evaluate(&env(&[("Python_Version", "3.12")])));
        let e = env(&[("os_name", "posix")]);
        assert!(!mk("platform_machine == \"x86_64\"").evaluate(&e));
        assert!(!mk("sys_platform == \"win32\" and platform_machine == \"x86_64\"").evaluate(&e));
        assert!(mk("sys_platform == \"win32\" or os_name == \"posix\"").evaluate(&e));
        assert!(Marker::parse("python_version >= ").is_err());
        assert!(Marker::parse("python_version >= \"3.8").is_err());
        assert!(Marker::parse("(python_version >= \"3.8\"").is_err());
        assert!(Marker::parse("python_version @@ \"3\"").is_err());
    }

    #[test]
    fn marker_env_basic() {
        let mut e = MarkerEnv::default();
        assert!(e.get("extra").is_none());
        e.insert("Extra", "dev");
        assert_eq!(e.get("extra"), Some("dev"));
        assert_eq!(e.get("EXTRA"), Some("dev"));
        let e2 = MarkerEnv::from_pairs(&[("os_name", "nt")]);
        assert_eq!(e2.get("os_name"), Some("nt"));
    }

    #[test]
    fn plat_system_derive() {
        assert_eq!(plat_system("win32", "nt"), "Windows");
        assert_eq!(plat_system("linux", "posix"), "Linux");
        assert_eq!(plat_system("darwin", "posix"), "Darwin");
        assert_eq!(plat_system("freebsd12", "posix"), "Linux");
    }

    #[test]
    fn req_line() {
        assert!(parse_req_line("").unwrap().is_none());
        assert!(parse_req_line("    ").unwrap().is_none());
        assert!(parse_req_line("# c").unwrap().is_none());
        assert!(parse_req_line("   # comment here").unwrap().is_none());
        assert_eq!(parse_req_line("six>=1.0   #").unwrap().unwrap().name, "six");

        let r = parse_req_line("six>=1.0  # comment").unwrap().unwrap();
        assert_eq!(r.name, "six");
        assert_eq!(r.specifier.to_string(), ">=1.0");
        assert!(r.marker.is_none());

        let r = parse_req_line("  requests[socks] >= 2.28 ; python_version >= '3.8'  # 说明")
            .unwrap()
            .unwrap();
        assert_eq!(r.canonical_name, "requests");
        assert_eq!(r.extras, vec!["socks"]);
        assert_eq!(r.specifier.to_string(), ">=2.28");
        let e = env(&[("python_version", "3.12")]);
        assert!(r.marker.as_ref().unwrap().evaluate(&e));

        let u = parse_req_line("https://example.com/a.whl#sha256=deadbeef")
            .unwrap()
            .unwrap();
        assert_eq!(
            u.url.as_deref(),
            Some("https://example.com/a.whl#sha256=deadbeef")
        );

        let ed = parse_req_line("-e git+https://example.com/r.git#egg=demo")
            .unwrap()
            .unwrap();
        assert_eq!(ed.name, "");
        assert_eq!(
            ed.url.as_deref(),
            Some("git+https://example.com/r.git#egg=demo")
        );
        let ed2 = parse_req_line("--editable ./local-pkg").unwrap().unwrap();
        assert_eq!(ed2.url.as_deref(), Some("./local-pkg"));

        assert!(parse_req_line("-r other.txt").is_err());
        assert!(parse_req_line("-e").is_err());
    }
}
