// 依赖解析：回溯式求解器（PEP 440 约束 + PEP 425 兼容 + extras/marker）
use crate::core::error::{Result, RipError};
use crate::core::index::{FileLink, IndexClient};
use crate::core::metadata;
use crate::core::pep425::TagSet;
use crate::core::pep440::{SpecifierSet, Version};
use crate::core::pep508::{MarkerEnv, Requirement};
use crate::core::pyenv::InterpInfo;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

const MAX_VISITS: usize = 80_000;
const MAX_VERSIONS: usize = 40;

#[derive(Debug, Clone, Default)]
pub struct ResolveOptions {
    pub upgrade: bool,
    pub pre: bool,
    pub no_deps: bool,
    pub ignore_installed: bool,
    /// `--only-binary` 命中即只接受 wheel（`:all:` 表示全部）
    pub only_binary: Vec<String>,
    pub no_binary: Vec<String>,
    /// `--prefer-binary`：有 wheel 的旧版本优先于只有 sdist 的新版本
    pub prefer_binary: bool,
    /// `--upgrade-strategy eager`：传递依赖也不保留已安装版本
    pub eager: bool,
    /// `--ignore-requires-python`：跳过 Requires-Python 过滤
    pub ignore_requires_python: bool,
    pub quiet: bool,
}

#[derive(Debug, Clone)]
pub struct ResolvedDist {
    pub name: String,
    pub display_name: String,
    pub version: String,
    pub link: Option<FileLink>,
    pub local_path: Option<PathBuf>,
    pub requested: bool,
    pub direct_url: Option<String>,
    pub already_satisfied: Option<String>,
}

#[derive(Debug, Clone)]
struct Candidate {
    name: String,
    display: String,
    version: Version,
    version_s: String,
    wheel: Option<FileLink>,
    sdist: Option<FileLink>,
    yanked: bool,
    from_installed: bool,
}

#[derive(Debug, Clone)]
struct Req {
    req: Requirement,
    origin: String,
    /// origin 是 root 时为 true
    root: bool,
}

pub struct Resolver<'a> {
    pub client: &'a IndexClient,
    pub tags: &'a TagSet,
    pub info: &'a InterpInfo,
    /// canonical name -> 已安装版本
    pub installed: HashMap<String, String>,
    /// canonical name -> 已安装的 Requires-Dist 原文
    pub installed_reqs: HashMap<String, Vec<String>>,
    pub opts: ResolveOptions,
    pub env: MarkerEnv,
}

struct Ctx<'a, 'b> {
    r: &'b Resolver<'a>,
    constraints: HashMap<String, Vec<SpecifierSet>>,
    chosen: HashMap<String, Candidate>,
    extras: HashMap<String, BTreeSet<String>>,
    leaves: Vec<String>,
    cand_cache: HashMap<String, Vec<Candidate>>,
    deps_cache: HashMap<(String, String), Vec<Requirement>>,
    built: HashMap<(String, String), PathBuf>,
    requested: BTreeSet<String>,
    visits: usize,
    last_conflict: Option<String>,
}

fn name_matches(pattern: &str, name: &str) -> bool {
    if pattern == ":all:" || pattern == ":none:" {
        return pattern == ":all:";
    }
    metadata::canonicalize_name(pattern) == name
}

impl<'a, 'b> Ctx<'a, 'b> {
    fn new(r: &'b Resolver<'a>) -> Self {
        Ctx {
            r,
            constraints: HashMap::new(),
            chosen: HashMap::new(),
            extras: HashMap::new(),
            leaves: Vec::new(),
            cand_cache: HashMap::new(),
            deps_cache: HashMap::new(),
            built: HashMap::new(),
            requested: BTreeSet::new(),
            visits: 0,
            last_conflict: None,
        }
    }

    fn py_full(&self) -> Version {
        Version::parse(&self.r.info.version).unwrap_or(Version {
            epoch: 0,
            release: vec![self.r.info.major as u64, self.r.info.minor as u64],
            pre: None,
            post: None,
            dev: None,
            local: None,
        })
    }

    fn py_ok(&self, req_py: &str) -> bool {
        let s = match SpecifierSet::parse(req_py) {
            Ok(s) => s,
            Err(_) => return true,
        };
        if s.is_empty() {
            return true;
        }
        let v = self.py_full();
        s.specs.iter().all(|sp| sp.contains(&v, Some(true)))
    }

    fn only_binary(&self, name: &str) -> bool {
        self.r
            .opts
            .only_binary
            .iter()
            .any(|p| name_matches(p, name))
    }
    fn no_binary(&self, name: &str) -> bool {
        self.r.opts.no_binary.iter().any(|p| name_matches(p, name))
    }

    /// 收集某项目所有可用候选（按版本降序）
    fn candidates(&mut self, name: &str) -> Result<Vec<Candidate>> {
        if let Some(c) = self.cand_cache.get(name) {
            return Ok(c.clone());
        }
        // 索引全挂时要把真实网络错误抛出去，不能被吞成"找不到版本"
        let mut links = self.r.client.project_files(name)?;
        if let Ok(mut more) = self.r.client.find_links_files(name) {
            links.append(&mut more);
        }
        let mut by_ver: HashMap<String, Candidate> = HashMap::new();
        let mut order: Vec<String> = Vec::new();
        for l in links {
            if l.yanked.is_some() {
                continue;
            }
            let (mut disp, ver_s, tag_str) = match l.wheel_parts() {
                Some((n, v, t)) => (n, v, Some(t)),
                None => match sdist_parts(&l.filename) {
                    Some((n, v)) => (n, v, None),
                    None => continue,
                },
            };
            disp = disp.replace('_', "-");
            if metadata::canonicalize_name(&disp) != name {
                continue;
            }
            if let Some(rp) = &l.requires_python {
                if !self.r.opts.ignore_requires_python && !self.py_ok(rp) {
                    continue;
                }
            }
            let v = match Version::parse(&ver_s) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let is_wheel = tag_str.is_some();
            let score = match &tag_str {
                Some(t) => match self.r.tags.best_for(t) {
                    Some((s, _)) => s,
                    None => continue,
                },
                None => usize::MAX,
            };
            if is_wheel && self.no_binary(name) {
                continue;
            }
            if !is_wheel && self.only_binary(name) {
                continue;
            }
            let key = ver_s.clone();
            let ent = by_ver.entry(key.clone()).or_insert_with(|| {
                order.push(key.clone());
                Candidate {
                    name: name.to_string(),
                    display: disp.clone(),
                    version: v.clone(),
                    version_s: ver_s.clone(),
                    wheel: None,
                    sdist: None,
                    yanked: false,
                    from_installed: false,
                }
            });
            if is_wheel {
                let cur = ent
                    .wheel
                    .as_ref()
                    .map(|w| {
                        w.wheel_tag_str()
                            .and_then(|t| self.r.tags.best_for(&t).map(|(s, _)| s))
                            .unwrap_or(usize::MAX)
                    })
                    .unwrap_or(usize::MAX);
                if score < cur {
                    ent.wheel = Some(l);
                }
            } else if ent.sdist.is_none() {
                ent.sdist = Some(l);
            }
        }
        let mut cands: Vec<Candidate> = by_ver.into_values().collect();
        cands.sort_by(|a, b| b.version.cmp(&a.version));
        // --prefer-binary：有兼容 wheel 的版本排在只有 sdist 的版本前面（稳定排序保留版本降序）
        if self.r.opts.prefer_binary {
            cands.sort_by_key(|c| c.wheel.is_none());
        }
        cands.truncate(MAX_VERSIONS);
        // 不支持预发布时过滤掉预发布，除非没有别的选择
        if !self.r.opts.pre {
            let stable: Vec<Candidate> = cands
                .iter()
                .filter(|c| !c.version.is_prerelease())
                .cloned()
                .collect();
            if !stable.is_empty() {
                cands = stable;
            }
        }
        let cands = cands;
        self.cand_cache.insert(name.to_string(), cands.clone());
        Ok(cands)
    }

    /// 候选的依赖列表（Requires-Dist 求值前的原文 Requirement）
    fn deps_of(&mut self, c: &Candidate) -> Result<Vec<Requirement>> {
        let key = (c.name.clone(), c.version_s.clone());
        if let Some(d) = self.deps_cache.get(&key) {
            return Ok(d.clone());
        }
        let raw: Vec<String> = if c.from_installed {
            self.r
                .installed_reqs
                .get(&c.name)
                .cloned()
                .unwrap_or_default()
        } else if let Some(w) = &c.wheel {
            self.metadata_of_link(&w.url, Some(w))?
        } else if let Some(s) = &c.sdist {
            self.sdist_metadata(s, &key)?
        } else {
            Vec::new()
        };
        let mut out = Vec::new();
        for line in raw {
            match Requirement::parse(&line) {
                Ok(r) => out.push(r),
                Err(_) => continue,
            }
        }
        self.deps_cache.insert(key, out.clone());
        Ok(out)
    }

    /// 优先 PEP 658 元数据旁路，其次下载 wheel 读 METADATA
    fn metadata_of_link(&mut self, url: &str, link: Option<&FileLink>) -> Result<Vec<String>> {
        let meta_url = format!("{url}.metadata");
        if let Ok(t) = self.r.client.fetch_text(&meta_url) {
            if t.contains("Requires-Dist") || t.contains("Metadata-Version") {
                return Ok(metadata::parse_metadata(&t).requires_dist);
            }
        }
        let l = match link {
            Some(l) => l.clone(),
            None => return Ok(Vec::new()),
        };
        let dir = self.r.client.cache().wheel_dir();
        let p = self.r.client.download(&l, &dir)?;
        let (md, _) = metadata::read_metadata_from_wheel(&p)?;
        Ok(md.requires_dist)
    }

    /// sdist：先试 PEP 658，再真正构建 wheel
    fn sdist_metadata(&mut self, s: &FileLink, key: &(String, String)) -> Result<Vec<String>> {
        let meta_url = format!("{}.metadata", s.url);
        if let Ok(t) = self.r.client.fetch_text(&meta_url) {
            if t.contains("Metadata-Version") {
                return Ok(metadata::parse_metadata(&t).requires_dist);
            }
        }
        let dir = self.r.client.cache().wheel_dir();
        let sd = self.r.client.download(s, &dir)?;
        let whl = crate::core::sdist::build_wheel(&sd, self.r.info, &dir, self.r.opts.quiet, &[])?;
        self.built.insert(key.clone(), whl.clone());
        let (md, _) = metadata::read_metadata_from_wheel(&whl)?;
        Ok(md.requires_dist)
    }

    fn dep_applies(&self, d: &Requirement, extras: &BTreeSet<String>) -> bool {
        match &d.marker {
            None => true,
            Some(m) => {
                let mut e = self.r.env.clone();
                e.insert("extra", "");
                if m.evaluate(&e) {
                    return true;
                }
                for x in extras {
                    let mut e2 = self.r.env.clone();
                    e2.insert("extra", x);
                    if m.evaluate(&e2) {
                        return true;
                    }
                }
                false
            }
        }
    }

    fn conflict_in(&self, pending: &[Req]) -> Option<String> {
        for p in pending {
            if let Some(c) = self.chosen.get(&p.req.canonical_name) {
                if p.req.specifier.is_empty() {
                    continue;
                }
                let pre = p.req.specifier.prereleases().unwrap_or(false);
                if !p
                    .req
                    .specifier
                    .specs
                    .iter()
                    .all(|s| s.contains(&c.version, Some(pre)))
                {
                    return Some(format!(
                        "{} {} {} conflicts with {} {}",
                        p.origin, p.req.canonical_name, p.req.specifier, c.name, c.version_s
                    ));
                }
            }
        }
        for (n, cs) in &self.constraints {
            if let Some(c) = self.chosen.get(n) {
                for s in cs {
                    if s.is_empty() {
                        continue;
                    }
                    let pre = s.prereleases().unwrap_or(false);
                    if !s.specs.iter().all(|sp| sp.contains(&c.version, Some(pre))) {
                        return Some(format!("{n} {} does not satisfy {}", c.version_s, s));
                    }
                }
            }
        }
        None
    }

    fn solve(&mut self, pending: Vec<Req>) -> Result<bool> {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err(RipError::msg(
                "ERROR: resolution exceeded iteration budget (too many conflicting requirements)",
            ));
        }
        // 丢掉已被满足的待办
        let mut pend: Vec<Req> = Vec::new();
        for p in pending {
            let n = p.req.canonical_name.clone();
            let satisfied = match self.chosen.get(&n) {
                Some(c) => req_ok_set(&p.req.specifier, &c.version),
                None => false,
            };
            if satisfied {
                // 新出现的 extras 需要在已选候选上补算依赖
                let need = {
                    let ex = self.extras.get(&n).cloned().unwrap_or_default();
                    p.req.extras.iter().any(|x| !ex.contains(x))
                };
                if need {
                    self.add_extras(&n, &p.req.extras);
                    let c2 = self.chosen.get(&n).cloned().unwrap();
                    let ex = self.extras.get(&n).cloned().unwrap_or_default();
                    let mut np = pend.clone();
                    for d in self.deps_of(&c2)? {
                        if self.dep_applies(&d, &ex) {
                            np.push(Req {
                                req: d,
                                origin: format!("{} {}", c2.display, c2.version_s),
                                root: false,
                            });
                        }
                    }
                    pend = np;
                }
                continue;
            }
            pend.push(p);
        }
        if pend.is_empty() {
            return Ok(true);
        }
        if let Some(c) = self.conflict_in(&pend) {
            self.last_conflict = Some(c);
            return Ok(false);
        }
        let head = pend.remove(0);
        let name = head.req.canonical_name.clone();
        if !head.req.extras.is_empty() {
            self.add_extras(&name, &head.req.extras);
        }
        if head.root {
            self.requested.insert(name.clone());
        }
        if !self.leaves.contains(&name) {
            self.leaves.push(name.clone());
        }
        let mut cands = self.candidates(&name)?;
        // 已安装版本优先：--ignore-installed 一律不保留；eager 策略下所有包都不保留；
        // only-if-needed（默认）只升级用户点名的包，依赖满足的话留在原地
        let keep_inst = if self.r.opts.ignore_installed || self.r.opts.eager {
            false
        } else if self.r.opts.upgrade {
            !head.root
        } else {
            true
        };
        if keep_inst {
            if let Some(iv) = self.r.installed.get(&name) {
                if let Ok(v) = Version::parse(iv) {
                    let all_ok = |cs: &[SpecifierSet]| {
                        cs.iter().all(|s| {
                            s.is_empty() || s.specs.iter().all(|sp| sp.contains(&v, Some(true)))
                        })
                    };
                    let ok = all_ok(
                        self.constraints
                            .get(&name)
                            .map(|x| x.as_slice())
                            .unwrap_or(&[]),
                    ) && req_ok_set(&head.req.specifier, &v);
                    if ok {
                        if let Some(pos) = cands.iter().position(|c| c.version_s == *iv) {
                            let mut c = cands.remove(pos);
                            if self.no_binary(&name) && c.wheel.is_some() {
                                c.wheel = None;
                            }
                            cands.insert(0, c);
                        } else {
                            let disp = name.replace('-', "_");
                            cands.insert(
                                0,
                                Candidate {
                                    name: name.clone(),
                                    display: disp,
                                    version: v.clone(),
                                    version_s: iv.clone(),
                                    wheel: None,
                                    sdist: None,
                                    yanked: false,
                                    from_installed: true,
                                },
                            );
                        }
                    }
                }
            }
        }
        // 只接受能同时满足已累积约束的候选
        let mut tried = 0usize;
        for cand in cands {
            if !req_ok_set(&head.req.specifier, &cand.version) {
                continue;
            }
            let cs = self.constraints.get(&name).cloned().unwrap_or_default();
            let sok = cand.from_installed
                || cs.iter().all(|s| {
                    s.is_empty()
                        || s.specs
                            .iter()
                            .all(|sp| sp.contains(&cand.version, Some(sp.prereleases())))
                });
            if !sok {
                continue;
            }
            tried += 1;
            if tried > MAX_VERSIONS {
                break;
            }
            let prev_chosen = self.chosen.insert(name.clone(), cand.clone());
            self.constraints
                .entry(name.clone())
                .or_default()
                .push(head.req.specifier.clone());
            let ex = self.extras.get(&name).cloned().unwrap_or_default();
            let deps = self.deps_of(&cand)?;
            let mut np = pend.clone();
            for d in deps {
                if self.dep_applies(&d, &ex) {
                    np.push(Req {
                        req: d,
                        origin: format!("{} {}", cand.display, cand.version_s),
                        root: false,
                    });
                }
            }
            let bad = self.conflict_in(&np);
            if bad.is_none() {
                if self.solve(np)? {
                    return Ok(true);
                }
            } else {
                self.last_conflict = bad;
            }
            // 回滚
            if let Some(v) = prev_chosen {
                self.chosen.insert(name.clone(), v);
            } else {
                self.chosen.remove(&name);
            }
            self.constraints.get_mut(&name).unwrap().pop();
        }
        Ok(false)
    }

    fn add_extras(&mut self, name: &str, extras: &[String]) -> Vec<String> {
        let e = self.extras.entry(name.to_string()).or_default();
        let mut added = Vec::new();
        for x in extras {
            if e.insert(x.clone()) {
                added.push(x.clone());
            }
        }
        added
    }
}

fn req_ok_set(s: &SpecifierSet, v: &Version) -> bool {
    if s.is_empty() {
        return true;
    }
    let pre = s.prereleases().unwrap_or(false);
    s.specs.iter().all(|sp| sp.contains(v, Some(pre)))
}

/// 从 sdist 文件名取 (name, version)
pub fn sdist_parts(fname: &str) -> Option<(String, String)> {
    let base = fname
        .strip_suffix(".tar.gz")
        .or_else(|| fname.strip_suffix(".zip"))
        .or_else(|| fname.strip_suffix(".tar.bz2"))
        .or_else(|| fname.strip_suffix(".tgz"))?;
    let (n, v) = base.rsplit_once('-')?;
    Some((n.to_string(), v.to_string()))
}

impl<'a> Resolver<'a> {
    pub fn resolve(&self, roots: &[Requirement]) -> Result<Vec<ResolvedDist>> {
        let mut ctx = Ctx::new(self);
        let mut pending: Vec<Req> = Vec::new();
        for r in roots {
            if let Some(m) = &r.marker {
                if !m.evaluate(&self.env) {
                    continue;
                }
            }
            if r.url.is_some() {
                continue;
            }
            pending.push(Req {
                req: r.clone(),
                origin: "The user requested".to_string(),
                root: true,
            });
        }
        let ok = ctx.solve(pending)?;
        if !ok {
            let why = ctx
                .last_conflict
                .clone()
                .unwrap_or_else(|| "conflicting constraints".to_string());
            return Err(RipError::Msg(format!(
                "ERROR: Cannot install the requested packages because of a version conflict.\n{why}"
            )));
        }
        let mut out: Vec<ResolvedDist> = Vec::new();
        // 依赖在前，root 在后（pip 的安装顺序近似）
        for n in ctx.leaves.clone() {
            if let Some(c) = ctx.chosen.get(&n) {
                let ex = ctx.extras.get(&n).cloned().unwrap_or_default();
                let mut extras: Vec<String> = ex.iter().cloned().collect();
                extras.sort();
                let display = if extras.is_empty() {
                    c.display.clone()
                } else {
                    format!("{}[{}]", c.display, extras.join(","))
                };
                let key = (c.name.clone(), c.version_s.clone());
                out.push(ResolvedDist {
                    name: c.name.clone(),
                    display_name: display,
                    version: c.version_s.clone(),
                    link: c.wheel.clone().or_else(|| c.sdist.clone()),
                    local_path: ctx.built.get(&key).cloned(),
                    requested: ctx.requested.contains(&n),
                    direct_url: None,
                    already_satisfied: if c.from_installed {
                        self.installed.get(&n).cloned()
                    } else {
                        None
                    },
                });
            }
        }
        Ok(out)
    }

    /// `rip index versions` 用：可用版本（含是否被 yank 的提示）
    pub fn versions(&self, name: &str) -> Result<Vec<(String, bool)>> {
        let mut ctx = Ctx::new(self);
        let c = ctx.candidates(&metadata::canonicalize_name(name))?;
        Ok(c.into_iter().map(|x| (x.version_s, x.yanked)).collect())
    }
}
