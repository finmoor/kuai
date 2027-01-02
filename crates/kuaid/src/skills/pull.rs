//! 技能库的另一半：去来源看有没有新的、自动加入新增的、收进各家自有的、放好的链接被人动过怎么办。

use fr_core::exec::{Bounds, Ended};

use super::*;

/// 隔多久去各个来源看一次有没有新的
const AGAIN: Duration = Duration::from_secs(24 * 3600);
/// 问一次 git 最多等多久
const SLOW: Duration = Duration::from_secs(20);

/// 别的工具记着的一个。
pub(super) struct Locked {
    /// `主人/仓库`，或者地址
    pub source: String,
    url: String,
    /// 在仓库里的哪个目录
    path: String,
}

/// `npx skills` 装的，按名称（`~/.agents/.skill-lock.json`）。
pub(super) fn locked() -> BTreeMap<String, Locked> {
    let file = crate::dirs::home_dir().join(".agents/.skill-lock.json");
    let text = std::fs::read_to_string(file).unwrap_or_default();
    read_lock(&text)
}

pub(super) fn read_lock(text: &str) -> BTreeMap<String, Locked> {
    let all: Value = serde_json::from_str(text).unwrap_or_default();
    let skills = all["skills"].as_object().into_iter().flatten();
    (skills.filter_map(|(name, one)| {
        let text = |key: &str| one[key].as_str().unwrap_or_default().to_string();
        let source = Some(text("source")).filter(|source| !source.is_empty())?;
        let url = match (text("sourceUrl"), api::source(&source)) {
            (url, _) if source::is_git(&url) => url,
            (_, Some(Source::Git { url, .. })) => url,
            _ => return None,
        };
        let path = text("skillPath");
        let path = path.trim_end_matches(FILE).trim_end_matches('/');
        Some((
            name.clone(),
            Locked {
                source,
                url: url.trim_end_matches(".git").to_string(),
                path: path.to_string(),
            },
        ))
    }))
    .collect()
}

/// 留在原处的目录在哪个仓库里。
pub(super) struct Spot {
    url: String,
    /// 在仓库里的路径
    under: String,
    remote: Remote,
}

/// 远端有没有它。看本机记着的远程分支，不联网。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Remote {
    Has,
    Lacks,
    /// 被忽略的，不会有
    Ignored,
    /// 没推送、也没取回过，说不准
    Unknown,
}

/// 目录 `dir` 在哪个仓库里：往上找有 `.git` 的。
pub(super) fn top(dir: &Path) -> Option<PathBuf> {
    let dir = plainly(dir)?;
    let mut above = dir.ancestors();
    (above.find(|one| one.join(".git").exists())).map(Path::to_path_buf)
}

/// 走完链接以后的路径，平常的写法。
fn plainly(dir: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(dir).ok()?;
    Some(fr_core::dir::show(&real).into())
}

/// 仓库 `top` 推送、取回过没有：和上次一样就不用再问。
pub(super) fn refs(top: &Path) -> String {
    let (_, shared) = fr_core::watch::git_dirs(top);
    let changed = |name: &str| std::fs::metadata(shared.join(name)).and_then(|one| one.modified());
    let places = [
        "refs/remotes/origin",
        "packed-refs",
        "reftable/tables.list",
        "config",
    ];
    format!("{:?}", places.map(|name| changed(name).ok()))
}

/// 仓库 `top` 里的几个目录各是什么情况，一起问。没有远端的各是 None；git 没答成的整个是 None。
pub(super) fn spots(top: &Path, dirs: &[PathBuf]) -> Option<Vec<Option<Spot>>> {
    const REMOTE: &str = "refs/remotes/origin/";
    let git = |args: &[&str], stdin: String| -> Option<(bool, String)> {
        let bounds = Bounds {
            time: SLOW,
            output: 16 << 20,
            stop: None,
        };
        let stdin = Some(stdin.into_bytes());
        match fr_core::exec::unattended_with(top, args, stdin, &[], bounds).ok()? {
            Ended::Done(out, done) => {
                let out = String::from_utf8_lossy(&out).into_owned();
                Some((done.code == Some(0), out))
            }
            _ => None,
        }
    };
    let (_, url) = git(&["remote", "get-url", "origin"], String::new())?;
    let (url, _) = source::split_login(url.trim());
    if !source::is_git(&url) {
        return Some(dirs.iter().map(|_| None).collect());
    }
    let unders: Vec<Option<String>> = (dirs.iter())
        .map(|dir| {
            let dir = plainly(dir)?;
            let parts = dir.strip_prefix(top).ok()?.components();
            let parts = parts.map(|part| part.as_os_str().to_string_lossy());
            Some(parts.collect::<Vec<_>>().join("/"))
        })
        .collect();
    let known: Vec<&String> = unders.iter().flatten().collect();

    // 别的主机取的是默认分支。`origin/HEAD` 可能没有，也可能还指着改名以前的，所以 main、master 也看；都没有的看全部
    let (_, all) = git(
        &["for-each-ref", "--format=%(refname)", REMOTE],
        String::new(),
    )?;
    let all: Vec<&str> = all.lines().collect();
    let main = |one: &&str| {
        ["HEAD", "main", "master"]
            .map(|name| format!("{REMOTE}{name}"))
            .contains(&one.to_string())
    };
    let mut heads: Vec<&str> = all.iter().copied().filter(main).collect();
    if heads.is_empty() {
        heads = all;
    }
    let asked = known.iter().flat_map(|under| {
        let file = format!("{under}/{FILE}");
        let file = file.trim_start_matches('/').to_string();
        (heads.iter()).map(move |head| format!("{head}:{file}\n"))
    });
    let (_, said) = git(&["cat-file", "--batch-check"], asked.collect())?;
    let said: Vec<&str> = said.lines().collect();
    if said.len() != known.len() * heads.len() {
        return None;
    }
    let has = |at: usize| {
        let mine = &said[at * heads.len()..][..heads.len()];
        mine.iter().any(|line| !line.ends_with(" missing"))
    };
    // 平常都带着「路径按字面」，这条命令不认
    let ignore = ["--no-literal-pathspecs", "check-ignore", "-z", "--stdin"];
    let inside = known.iter().filter(|under| !under.is_empty());
    let (_, ignored) = git(&ignore, inside.map(|under| format!("{under}\0")).collect())?;
    let ignored: BTreeSet<&str> = ignored.split('\0').collect();

    let mut at = 0;
    let mut spot = |under: String| {
        let remote = match has(at) {
            true => Remote::Has,
            false if ignored.contains(under.as_str()) => Remote::Ignored,
            false if heads.is_empty() => Remote::Unknown,
            false => Remote::Lacks,
        };
        at += 1;
        Spot {
            url: url.clone(),
            under,
            remote,
        }
    };
    Some(
        (unders.iter().cloned())
            .map(|under| under.map(&mut spot))
            .collect(),
    )
}

fn stay_at(path: String, spot: Option<Spot>) -> From {
    let spot = spot.filter(|spot| spot.remote != Remote::Ignored);
    let unpushed = (spot.as_ref()).is_some_and(|spot| spot.remote != Remote::Has);
    let (url, under) = spot.map_or_else(Default::default, |spot| (spot.url, spot.under));
    From::Stay {
        path,
        url,
        under,
        unpushed,
    }
}

/// 留在目录 `dir`：在 git 仓库里、有远端的，记下是哪个仓库的哪个目录、推送过没有。
pub(super) fn stay(dir: &Path) -> From {
    let spot = top(dir).and_then(|top| spots(&top, &[dir.to_path_buf()])?.pop()?);
    stay_at(crate::dirs::shown(&fr_core::dir::show(dir)), spot)
}

/// 记着的 `was` 照现在的情况该怎么记；不用改的是 None。已经共用的，地址可能是照别的主机写的，和这里的写法不一样：
/// 就是这个仓库、确实没推送过才改。
pub(super) fn turned(was: &From, spot: Option<Spot>) -> Option<From> {
    let From::Stay {
        path,
        url,
        under,
        unpushed,
    } = was
    else {
        return None;
    };
    let same =
        |spot: &Spot| (&spot.url, &spot.under) == (url, under) && spot.remote != Remote::Unknown;
    let shared = !url.is_empty() && !unpushed;
    if shared && !spot.as_ref().is_some_and(same) {
        return None;
    }
    Some(stay_at(path.clone(), spot)).filter(|now| now != was)
}

/// 整个技能目录链接过去的：动它就是动用户的原件。
fn inside(own: &Own) -> anyhow::Error {
    let why = tf!(
        "{name} 所在的技能目录链接到其他文件夹，请在 {path} 中移动或删除",
        name = own.name.as_str(),
        path = own.link.as_str()
    );
    refuse(ErrorCode::BadRequest, why)
}

impl Lib {
    /// 到时候了就去看一次：跟着默认分支走的换成新的，别的记下有没有新版。此主机的文件夹每次都看。
    pub(super) fn pull(self: &Arc<Self>) {
        self.join_new();
        let due = {
            let mut pulled = self.pulled.locked();
            let due = pulled.is_none_or(|at| at.elapsed() > AGAIN);
            if due {
                *pulled = Some(Instant::now());
            }
            due
        };
        if !due {
            return;
        }
        if let Err(err) = self.check(&[]) {
            crate::daemon::log(&format!("Cannot check skills for updates: {err:#}"));
        }
        let follows: Vec<String> = (self.kept.locked().get().skills.iter())
            .filter(|one| one.follow && !one.newer.is_empty())
            .map(|one| one.name.clone())
            .collect();
        for name in follows {
            let ask = Update {
                name: name.clone(),
                ..Update::default()
            };
            // 有要留意的内容的不自己换：界面上有「更新」
            match self.update(&ask) {
                Ok(findings) if findings.is_empty() => (self.around.changed)(),
                Ok(_) => crate::daemon::log(&format!("Skill {name} has a new version to review")),
                Err(err) => crate::daemon::log(&format!("Cannot update skill {name}: {err:#}")),
            }
        }
    }

    /// 自动加入新增的：开着的几个来源里，以前没见过的装上。头一次看的只记下有哪些。
    pub fn join_new(&self) {
        let sources = (self.around.sources).auto();
        let mut added = self.regroup();
        // 没读成的不算：当成里面没有，读成了以后全是新增的
        let read = (sources.iter()).filter_map(|(url, list)| Some((url, list.as_ref()?)));
        for (url, list) in read {
            let names: BTreeSet<String> = list.iter().map(|one| one.name.clone()).collect();
            let known = self.kept.locked().get().known.get(url).cloned();
            if known.as_ref().is_some_and(|known| names.is_subset(known)) {
                continue;
            }
            let have: BTreeSet<String> = (self.kept.locked().get().skills.iter())
                .map(|one| one.name.clone())
                .collect();
            let fresh = |one: &&Listed| {
                (known.as_ref()).is_some_and(|known| !known.contains(&one.name))
                    && !have.contains(&one.name)
            };
            for one in list.iter().filter(fresh) {
                match self.join(url, one) {
                    Ok(true) => added = true,
                    Ok(false) => {
                        crate::daemon::log(&format!("New skill {} needs a review first", one.name))
                    }
                    Err(err) => {
                        crate::daemon::log(&format!("Cannot add new skill {}: {err:#}", one.name))
                    }
                }
            }
            self.kept.locked().apply(|kept| {
                kept.known.entry(url.clone()).or_default().extend(names);
            });
        }
        // 关掉了的不记：再开从那时算起
        self.kept.locked().apply(|kept| {
            kept.known
                .retain(|url, _| sources.iter().any(|(one, _)| one == url));
        });
        if added {
            self.settle();
            (self.around.changed)();
        }
    }

    /// 名单变了：文件夹里的几个重新看属于哪个来源。有改的回 true。
    fn regroup(&self) -> bool {
        let folders = (self.around.sources).folders();
        let mut moved = false;
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                let source = self.origin(&skill.from, &folders);
                if matches!(skill.from, From::Dir { .. } | From::Stay { .. })
                    && skill.source != source
                {
                    skill.source = source;
                    moved = true;
                }
            }
        });
        moved
    }

    /// 来源 `url` 移除了：`all` 是从它装的一起删，不然留着，不再查更新。
    pub fn left(&self, url: &str, all: bool) -> Result<()> {
        let names: Vec<String> = (self.kept.locked().get().skills.iter())
            .filter(|one| fr_core::library::same(&one.source, url))
            .map(|one| one.name.clone())
            .collect();
        if all {
            for name in &names {
                self.remove(name, false)?;
            }
        } else if !names.is_empty() {
            self.kept.locked().change(|kept| {
                for skill in &mut kept.skills {
                    if names.contains(&skill.name) {
                        skill.newer.clear();
                        kept.left.insert(skill.source.clone());
                    }
                }
            })?;
        }
        if !names.is_empty() {
            (self.around.changed)();
        }
        Ok(())
    }

    /// 装上一个新增的；有要留意的内容的不装，回 false。
    fn join(&self, url: &str, one: &Listed) -> Result<bool> {
        let folder = PathBuf::from(crate::dirs::real(url));
        let ask = Fetch {
            source: match folder.is_dir() {
                true => folder.join(&one.path).to_string_lossy().into_owned(),
                false => url.to_string(),
            },
            only: one.name.clone(),
            ..Fetch::default()
        };
        let got = self.fetch(&ask)?;
        let sound = |found: &Found| found.bad.is_empty() && found.findings.is_empty();
        if !got.list.iter().all(sound) {
            self.stages.locked().remove(&got.key);
            return Ok(false);
        }
        let stage = self.stages.locked().remove(&got.key).ok_or_else(gone)?;
        let add = Add {
            key: got.key,
            names: vec![one.name.clone()],
            stay: folder.is_dir(),
            ..Add::default()
        };
        self.add_from(&stage, &add, None)?;
        self.kept.locked().apply(|kept| {
            if let Some(skill) = kept.skills.iter_mut().find(|skill| skill.name == one.name) {
                skill.fresh = true;
                skill.source = url.to_string();
            }
        });
        Ok(true)
    }

    // ---------- 新版 ----------

    /// 问各个来源有没有新的；问不到的照旧。
    pub(super) fn check(&self, names: &[String]) -> Result<()> {
        let mut heads: BTreeMap<(String, String), Result<String, String>> = BTreeMap::new();
        let mut sites: BTreeMap<String, Option<Vec<Listed>>> = BTreeMap::new();
        let skills = {
            let sources = &self.around.sources;
            let mut kept = self.kept.locked();
            // 又加回来了的照常
            kept.apply(|kept| kept.left.retain(|url| sources.login(url).is_none()));
            let kept = kept.get();
            let left = |one: &&Skill| !kept.left.contains(&one.source);
            kept.skills.iter().filter(left).cloned().collect::<Vec<_>>()
        };
        let mut newer = BTreeMap::new();
        for skill in &skills {
            if !names.is_empty() && !names.contains(&skill.name) {
                continue;
            }
            let (now, latest) = match &skill.from {
                From::Git {
                    url,
                    branch,
                    commit,
                    ..
                } => {
                    let head = heads
                        .entry((url.clone(), branch.clone()))
                        .or_insert_with(|| {
                            let login = self.login(url).0;
                            source::branch_head(url, branch, &login, &self.root)
                        });
                    (commit, head.as_ref().ok().cloned())
                }
                From::Site { url, digest } => {
                    let list = (sites.entry(url.clone()))
                        .or_insert_with(|| (self.around.sources).list(url));
                    let one = (list.iter().flatten()).find(|one| one.name == skill.name);
                    let latest = one.and_then(|one| Some(one.artifact.as_ref()?.digest.clone()));
                    (digest, latest)
                }
                _ => continue,
            };
            if let Some(latest) = latest {
                let new = match latest == *now {
                    true => String::new(),
                    false => latest,
                };
                newer.insert(skill.name.clone(), new);
            }
        }
        self.kept.locked().apply(|kept| {
            for skill in &mut kept.skills {
                if let Some(head) = newer.remove(&skill.name) {
                    skill.newer = head;
                }
            }
        });
        // 一个来源也没问到：说清为什么
        match heads.values().find_map(|one| one.as_ref().err()) {
            Some(why) if heads.values().all(Result::is_err) => {
                Err(refuse(ErrorCode::Failed, why.clone()))
            }
            _ => Ok(()),
        }
    }

    /// 名单上的来源 `url` 怎么登录；不在名单上的都空着。
    pub(super) fn login(&self, url: &str) -> (String, library::Header) {
        (self.around.sources).login(url).unwrap_or_default()
    }

    /// 取 `skill` 现在的一份：放在哪、里面的哪个目录、来历怎么写。
    pub(super) fn latest(&self, skill: &Skill) -> Result<(source::Staged, PathBuf, From)> {
        let failed = |why: String| refuse(ErrorCode::Failed, why);
        let beside = self.root.join("skills-new");
        std::fs::create_dir_all(&beside)?;
        match &skill.from {
            From::Git {
                url, path, branch, ..
            } => {
                let login = self.login(url).0;
                let staged = source::fetch_at(url, branch, &login, &beside).map_err(failed)?;
                let dir = staged.dir().join(path);
                if !dir.join(FILE).is_file() {
                    return Err(failed(tr("来源中已没有此技能").into()));
                }
                let from = From::Git {
                    url: url.clone(),
                    path: path.clone(),
                    branch: branch.clone(),
                    commit: staged.commit.clone(),
                };
                Ok((staged, dir, from))
            }
            From::Site { url, .. } => {
                // 重新读一遍清单再取
                let _ = (self.around.sources).list(url);
                let taken = (self.around.sources).take(url, &skill.name, &beside);
                let taken = taken.ok_or_else(|| failed(tr("来源中已没有此技能").into()))?;
                let (staged, listed) = taken.map_err(failed)?;
                let from = From::Site {
                    url: url.clone(),
                    digest: listed.artifact.unwrap_or_default().digest,
                };
                let dir = staged.dir().to_path_buf();
                Ok((staged, dir, from))
            }
            _ => Err(refuse(ErrorCode::BadRequest, tr("此技能没有更新来源"))),
        }
    }

    // ---------- 各家自有的 ----------

    /// 各家自有的由 Kuai 接着管：留在原处只记下来，移过来的拷进库、原来的位置换成链接。
    pub(super) fn adopt(&self, ask: &Adopt) -> Result<()> {
        let shelf = self.shelf();
        let mut ready = Vec::new();
        for path in &ask.paths {
            let own = (shelf.own.iter().find(|one| one.path == *path)).ok_or_else(gone)?;
            if own.dead {
                return Err(refuse(ErrorCode::BadRequest, tr("原文件夹中已没有此技能")));
            }
            if own.inside && ask.stay == Some(false) {
                return Err(inside(own));
            }
            let at = PathBuf::from(crate::dirs::real(path));
            let body = match own.link.is_empty() {
                true => at.clone(),
                false => PathBuf::from(crate::dirs::real(&own.link)),
            };
            let seen = self.seen_in(&body, &body, &[]);
            // 目录名和里面写的名称不一样的，照目录名：各家认的是目录
            if own.name != seen.name || !seen.bad.is_empty() {
                let why = match seen.bad.is_empty() {
                    true => tr("技能名称与目录名不一致").to_string(),
                    false => seen.bad,
                };
                let why = format!("{}: {why}", own.name);
                return Err(refuse(ErrorCode::BadRequest, why));
            }
            if self.find(&own.name).is_ok() {
                return Err(refuse(
                    ErrorCode::Conflict,
                    tf!("已有同名技能 {name}", name = own.name),
                ));
            }
            ready.push((own, body));
        }
        let mut locked = locked();
        for (own, body) in &ready {
            let stays = ask.stay.unwrap_or(!own.link.is_empty());
            let from = match locked.remove(&own.name) {
                _ if stays => stay(body),
                Some(one) => From::Git {
                    url: one.url,
                    path: one.path,
                    branch: String::new(),
                    commit: String::new(),
                },
                None => From::Dir {
                    path: own.path.clone(),
                },
            };
            if !stays && !self.back_up_all(&own.name, body) {
                return Err(refuse(ErrorCode::Failed, tr("无法备份原有技能")));
            }
            self.keep(&own.name, body, from, None)?;
            // 只给原来就读得到的几家
            self.kept.locked().change(|kept| {
                if let Some(one) = kept.skills.iter_mut().find(|one| one.name == own.name) {
                    one.off = (shelf.programs.iter())
                        .map(|program| program.id.clone())
                        .filter(|id| !own.programs.contains(id))
                        .collect();
                }
            })?;
            if !stays {
                self.vacate(&own.name, body, own.link.is_empty());
            }
        }
        if ask.auto {
            let folders: BTreeSet<&Path> = (ready.iter())
                .filter(|(own, _)| !own.link.is_empty())
                .filter_map(|(_, body)| body.parent())
                .collect();
            for folder in folders {
                if let Err(why) = (self.around.sources).follow(folder) {
                    crate::daemon::log(&format!("Cannot follow {}: {why}", folder.display()));
                }
            }
            self.join_new();
        }
        self.settle();
        Ok(())
    }

    /// 各家的技能目录里叫 `name`、就是 `body` 那一份的，都腾出来：链接只删链接。`real` 是接管的就是真目录（已经备份过），
    /// 也删；接管的是链接时，正文是用户的，哪家的技能目录整个指着它的文件夹也不能删。
    fn vacate(&self, name: &str, body: &Path, real: bool) {
        let known = (self.around.programs)();
        let (_, paths) = self.readers(&known);
        // 真目录放到最后：先删了它，指着它的链接就认不出来了
        let (links, reals): (Vec<PathBuf>, Vec<PathBuf>) = (paths.values())
            .map(|dir| dir.join(name))
            .filter(|at| matches!(links::look(at, body), links::At::Here { .. }))
            .partition(|at| is_link(at));
        for at in links {
            let _ = links::cut(&at);
        }
        for at in reals.iter().filter(|_| real) {
            tree::remove(at);
        }
    }

    /// 整个目录备份一份，程序运行时留下的不算。
    pub(super) fn back_up_all(&self, name: &str, dir: &Path) -> bool {
        let Ok(items) = tree::walk(dir, false) else {
            return false;
        };
        let files: Vec<String> = (items.into_iter().map(|item| item.relative))
            .filter(|file| !pack::litter(file))
            .collect();
        self.back_up(name, dir, &files)
    }

    /// 去掉各家自有的：链接只删链接，真目录先备份。
    pub(super) fn drop_own(&self, paths: &[String]) -> Result<()> {
        let shelf = self.shelf();
        for path in paths {
            let own = (shelf.own.iter().find(|one| one.path == *path)).ok_or_else(gone)?;
            if own.inside {
                return Err(inside(own));
            }
            let at = PathBuf::from(crate::dirs::real(path));
            let failed = |err: std::io::Error| {
                refuse(
                    ErrorCode::Failed,
                    tf!("无法删除 {path}：{err}", path = path.as_str(), err = err),
                )
            };
            if is_link(&at) {
                links::cut(&at).map_err(failed)?;
                continue;
            }
            if !self.back_up_all(&own.name, &at) {
                return Err(refuse(ErrorCode::Failed, tr("无法备份原有技能")));
            }
            tree::remove(&at);
        }
        Ok(())
    }

    /// 放好的链接被人删了、改了：`back` 是放回去，不然照现在的样子，把那一家关掉。
    pub(super) fn mend(&self, ask: &Mend) -> Result<()> {
        let skill = self.find(&ask.name)?;
        let known = (self.around.programs)();
        let (readers, _) = self.readers(&known);
        let dirs: BTreeSet<&String> = (readers.iter())
            .filter(|one| one.id == ask.program)
            .flat_map(|one| &one.dirs)
            .collect();
        let body = self.body(&skill);
        let lost = |one: &Placed| {
            let at = Path::new(&one.dir).join(&skill.name);
            one.link
                && dirs.contains(&dir_key(Path::new(&one.dir)))
                && !matches!(links::look(&at, &body), links::At::Here { .. })
        };
        for one in skill.placed.iter().filter(|one| ask.back && lost(one)) {
            // 指到别处的链接让开；真的目录是别人的，不碰
            let _ = links::cut(&Path::new(&one.dir).join(&skill.name));
        }
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.skills.iter_mut().find(|one| one.name == skill.name) {
                one.placed.retain(|one| !lost(one));
                if !ask.back {
                    one.off.insert(ask.program.clone());
                }
            }
        })?;
        self.settle();
        Ok(())
    }
}
