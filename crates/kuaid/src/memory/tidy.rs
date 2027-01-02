//! 整理：先看没看过的会话，记下以后用得着的；再把现有的各条通看一遍，过时的归档，重叠的合并，长的写短。规则、提示词在
//! [`fr_core::tidy`]。
//!
//! - 一次只整理一个项目，在后台做，分几批问。做完一批写一批（[`Memory::commit`]）：没成的、取消的（马上停）不影响做完的
//!   几批。做到哪了、模型写出了什么记在 [`Run`] 里。
//! - 会话从旧到新看，后说的盖过先说的；长的分几段，都看。按会话记着看到什么时候的：又聊了的只看新的，写进去以后才往前
//!   推，没做完的留到下次（[`One::seen`]）。定时任务自己跑的不算、不看，人后来在里面说的照看。
//! - 通看时给它对照的（[`Memory::facts`]）：项目说明、上次通看以后的提交、正文里提到而现在没有的文件。
//! - 改了什么记在 `tidied.json`，逐条能撤销；自动整理要改用户的要求、关于用户的，只列出来等人采用。
//! - 自动的每小时看一次：到了间隔、有新的、没有会话在干活、额度够才做。一次最多看 [`rules::BATCHES`] 批会话，隔
//!   [`REVIEW`] 通看一遍，不看用户的要求、关于用户的。各台只整理自己的会话。
//! - 手动的连别的主机上的会话一起：摘录由那台算好了给（[`Memory::excerpts`]），借出去的那阵它自己不整理；写完告诉它整理到
//!   哪了（[`Memory::told_reached`]）。没连着的不算。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::agent::Item;
use fr_core::i18n::{self, tr};
use fr_core::memory::*;
use fr_core::oneshot::Choice;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_core::tidy as rules;

use super::{Memory, One, now, refuse};
use crate::private;
use crate::sync::LockExt as _;

/// 自动的多久看一次
const HOUR: Duration = Duration::from_secs(3600);
/// 没整理过的项目：看最近多少天的会话
const FIRST: u64 = 30 * 86_400;
/// 数过的会话个数多久内不重数
const COUNTED: Duration = Duration::from_secs(120);

/// 自动的隔多久通看一遍
const REVIEW: u64 = 7 * 86_400;
/// 会话借给别的主机整理，它多久没说整理到哪了就不等了
const LENT: Duration = Duration::from_secs(30 * 60);
/// 一次给别的主机多少（token）
const GIVE: usize = 150_000;

/// 一个存着的对话。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Talk {
    /// `<程序>/<会话号>`
    pub id: String,
    pub title: String,
    /// 最近一次写（Unix 毫秒）
    pub updated: u64,
    pub reference: serde_json::Value,
    /// 定时任务起的：不算进没整理的
    pub scheduled: bool,
}

/// 读对话、问模型。
pub trait Talks: Send + Sync {
    /// 这几个目录里从 `since`（Unix 毫秒）以后写过的，新的在前。
    fn list(&self, dirs: &[String], since: u64) -> Vec<Talk>;
    /// 人和 AI 在 `since`（Unix 毫秒）以后说的，和其中定时任务发的是哪几条（[`Item::id`]）；前面会多出一段
    fn items(&self, talk: &Talk, since: u64) -> Result<(Vec<Item>, BTreeSet<String>)>;
    /// 终端里现在连着的
    fn of_term(&self, term: &str) -> Option<Talk>;
    /// 问一句。`stop` 置位了马上不等；答案边写边把新的一段给 `heard`
    fn ask(
        &self,
        prompt: &str,
        using: Option<Choice>,
        stop: &Arc<AtomicBool>,
        heard: &dyn Fn(&str),
    ) -> Result<String>;
    /// 实际用哪家、哪个模型，和它叫什么
    fn using(&self, using: Option<Choice>) -> Option<(Choice, String)>;
    /// 用的那家额度还剩百分之几；查不到是 None
    fn room(&self, using: Option<Choice>) -> Option<u8>;
    /// 有没有会话在干活
    fn busy(&self) -> bool;
}

#[derive(Default)]
pub(super) struct Tidying {
    now: Mutex<Option<(Run, Arc<AtomicBool>)>>,
    /// 各个项目还有几个会话没整理，什么时候数的
    pub(super) counts: Mutex<HashMap<String, (Instant, usize)>>,
    /// 刚用上的项目还没数
    pub(super) uncounted: AtomicBool,
    /// Claude Code 自己的目录里有几条还没导入
    own: AtomicUsize,
    /// 项目的会话借给别的主机整理了，什么时候借的
    lent: Mutex<HashMap<String, Instant>>,
}

/// 要看的一个会话；`machine` 是在哪台主机上聊的，这台的空着。
struct Said {
    machine: String,
    heard: Heard,
}

/// 会话 → 看到第几轮、什么时候的（[`Heard::updated`]）。
type Marks = Vec<(String, (usize, u64))>;

/// 在哪台主机上（这台的空着）的哪个会话看到哪了。
type Mark = (String, (String, (usize, u64)));

/// 说的是几个会话：长的有几段。
fn talks_in(marks: &[Mark]) -> usize {
    let talks: BTreeSet<_> = marks.iter().map(|(at, (id, _))| (at, id)).collect();
    talks.len()
}

/// 借了会话来的各台（机器标识）→ 整理到哪了。
type Theirs = BTreeMap<String, Marks>;

/// 停在半路：前面几批已经写进去了。
#[derive(Debug)]
pub(super) struct Halt {
    /// 做完了几批
    pub done: usize,
    /// 后面还有没整理的会话
    pub more: bool,
    pub err: anyhow::Error,
}

impl From<anyhow::Error> for Halt {
    fn from(err: anyhow::Error) -> Halt {
        Halt {
            done: 0,
            more: false,
            err,
        }
    }
}

impl Halt {
    /// 写给人看的。`first`：刚导入的。
    fn said(&self, stopped: bool, first: bool) -> String {
        let err = format!("{:#}", self.err);
        let err = err.trim_end_matches(['。', '.']);
        match (stopped, self.done) {
            (true, 0) if first => tr("已导入，未整理").into(),
            (true, 0) => String::new(),
            (true, n) => tf!("整理已取消，已完成的 {n} 批已保存", n),
            (false, 0) => tf!("整理未完成：{err}", err),
            (false, n) => tf!(
                "整理未完成：第 {nth} 批，{err}。已完成的 {n} 批已保存。",
                nth = n + 1,
                err,
                n
            ),
        }
    }
}

/// 做了什么（[`super::Edited::did`]）、是哪几条。
type Did = BTreeMap<&'static str, Vec<String>>;

impl Tidying {
    pub fn run(&self) -> Option<Run> {
        self.now.locked().as_ref().map(|(run, _)| run.clone())
    }

    /// 正在整理编号是 `all` 的这个项目。
    pub fn on(&self, all: &[String]) -> bool {
        (self.now.locked().as_ref()).is_some_and(|(run, _)| all.contains(&run.key))
    }

    pub fn cancel(&self) {
        if let Some((_, stop)) = &*self.now.locked() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn waiting(&self, id: &str) -> usize {
        self.counts.locked().get(id).map_or(0, |(_, count)| *count)
    }

    pub(super) fn lent(&self, id: &str) -> bool {
        (self.lent.locked().get(id)).is_some_and(|at| at.elapsed() < LENT)
    }
}

/// 数会话、到点自动整理。
pub(super) fn start(memory: &Arc<Memory>) {
    let weak = Arc::downgrade(memory);
    std::thread::spawn(move || {
        let mut looked: Option<Instant> = None;
        loop {
            std::thread::sleep(Duration::from_secs(60));
            let Some(memory) = weak.upgrade() else {
                return;
            };
            if looked.is_none_or(|at| at.elapsed() >= HOUR) {
                looked = Some(Instant::now());
                memory.on_time();
            }
        }
    });
}

impl Memory {
    /// 这个项目的目录：主仓库和它的各个工作树。
    fn dirs(&self, one: &One) -> Vec<String> {
        if one.dir.is_empty() {
            return Vec::new();
        }
        let trees = std::path::Path::new(&one.dir)
            .join(".git")
            .join("worktrees");
        let trees = (std::fs::read_dir(trees).into_iter().flatten().flatten())
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("gitdir")).ok())
            .filter_map(|text| {
                Some(
                    text.trim()
                        .strip_suffix(".git")?
                        .trim_end_matches(['/', '\\'])
                        .to_string(),
                )
            });
        std::iter::once(one.dir.clone()).chain(trees).collect()
    }

    /// 有新内容、还没整理的会话。
    pub(super) fn fresh_talks(&self, one: &One) -> Vec<Talk> {
        let since = match one.seen {
            0 => now().saturating_sub(FIRST),
            at => at,
        };
        (self
            .around
            .talks
            .list(&self.dirs(one), since * 1000)
            .into_iter())
        .filter(|talk| (one.marks.get(&talk.id)).is_none_or(|(_, at)| talk.updated > *at))
        .collect()
    }

    /// 数一数 Claude Code 自己的目录里还没导入的：开启时写给人看。只看文件名，不读。
    pub(super) fn count_own(&self) {
        let configs = (self.around.claude)();
        let fresh = |one: &One| -> usize {
            (self.own_dirs(one, &configs).iter())
                .flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
                .filter(|path| !path.ends_with(INDEX))
                .filter(|path| !one.took.contains_key(&*path.to_string_lossy()))
                .count()
        };
        let count = self.ones().iter().map(fresh).sum();
        self.tidying.own.store(count, Ordering::Relaxed);
    }

    /// 告诉别的主机的（[`fr_core::replica::Member::memory`]）。
    pub fn report(&self) -> Report {
        let counts = self.tidying.counts.locked();
        Report {
            own: self.tidying.own.load(Ordering::Relaxed),
            talks: (counts.iter())
                .filter(|(_, (_, count))| *count > 0)
                .map(|(id, (_, count))| (id.clone(), *count))
                .collect(),
            ..Report::default()
        }
    }

    /// 一个会话里没整理过的，长的分几段；没有新的是空的一段，暂时读不到的没有。
    fn hear(&self, one: &One, talk: &Talk) -> Vec<Heard> {
        let seen = one.marks.get(&talk.id).copied().unwrap_or_default();
        let Ok((items, sent)) = self.around.talks.items(talk, seen.1) else {
            return Vec::new();
        };
        let mut pieces = rules::digest(&talk.title, &items, seen, &sent);
        if pieces.is_empty() {
            pieces.push(rules::Digest {
                turns: seen.0,
                ..Default::default()
            });
        }
        let last = pieces.len() - 1;
        let heard = |digest: rules::Digest| Heard {
            id: talk.id.clone(),
            // 后面还有的只算看到这一段：停在半路的，下次从这里接着
            updated: match digest.nth == last {
                true => talk.updated,
                false => digest.at,
            },
            digest,
        };
        pieces.into_iter().map(heard).collect()
    }

    /// 这几个编号说的、这台上有目录的那个项目。
    fn mine(&self, keys: &[String]) -> Option<One> {
        (keys.iter().filter_map(|key| self.find(key, "").ok()))
            .find(|one| !one.dir.is_empty() && one.on)
    }

    /// 别的主机要整理：这台上没整理的会话给它。
    pub(super) fn excerpts(&self, ask: &Excerpts) -> Result<Vec<Heard>> {
        let Some(one) = self.mine(&ask.keys) else {
            return Ok(Vec::new());
        };
        if self.tidying.on(&one.all) {
            return Err(refuse(ErrorCode::Conflict, tr("正在整理")));
        }
        (self.tidying.lent.locked()).insert(one.id.clone(), Instant::now());
        // Claude Code 写了一半的先收进来，随后同步过去
        self.align(&one, true)?;
        let mut used = 0;
        // 从旧到新：给不完的下次接着
        Ok((self.fresh_talks(&one).iter().rev())
            .flat_map(|talk| self.hear(&one, talk))
            .take_while(|heard| {
                used += tokens(&heard.digest.text);
                used <= GIVE
            })
            .collect())
    }

    /// 借去整理的那台做完了，或者停了。
    pub(super) fn told_reached(self: &Arc<Self>, ask: &Reached) -> Result<()> {
        let Some(one) = self.mine(&ask.keys) else {
            return Ok(());
        };
        self.tidying.lent.locked().remove(&one.id);
        if !ask.marks.is_empty() {
            self.reached(&one, ask.marks.clone())?;
            self.edit(&one, |one| {
                one.tidied = now();
                one.trouble.clear();
            })?;
        }
        // 那台等着回话，说它做完了：不让它等这里列会话
        let memory = self.clone();
        std::thread::spawn(move || memory.caught_up(&one));
        Ok(())
    }

    /// 别的主机上这个项目没整理的会话。连不上的跳过；那台自己正整理着的，这次不做。借了的记进 `theirs`。
    fn hear_others(&self, one: &One, theirs: &mut Theirs) -> Result<Vec<Said>> {
        let view = self.around.projects.view();
        let has = |machine: &str| {
            let mut spots = view.spots.iter();
            spots.any(|(at, spot)| at == machine && one.all.contains(&spot.id))
        };
        let ask = serde_json::to_value(Excerpts {
            keys: one.all.clone(),
        })?;
        let mut made = Vec::new();
        for (host, _) in (self.around.hosts)() {
            if host.machine == self.machine() || !host.live || !has(&host.machine) {
                continue;
            }
            let got = (self.around.far)(&host.machine, method::EXCERPTS, ask.clone())
                .and_then(|got| Ok(serde_json::from_value::<Vec<Heard>>(got)?));
            match got {
                Ok(heard) => {
                    theirs.entry(host.machine.clone()).or_default();
                    made.extend(heard.into_iter().map(|heard| Said {
                        machine: host.machine.clone(),
                        heard,
                    }));
                }
                Err(err) if ApiError::code_of(&err) == Some(ErrorCode::Conflict) => {
                    return Err(refuse(
                        ErrorCode::Conflict,
                        tf!("{host} 正在整理此项目", host = host.name),
                    ));
                }
                Err(err) => crate::daemon::log(&format!(
                    "Memory for {}: no sessions from another host: {err:#}",
                    one.name
                )),
            }
        }
        Ok(made)
    }

    /// 重新数一遍各个项目没整理的会话，数目变了告诉界面。
    pub fn count_talks(&self) {
        for one in &self.live() {
            let known = self.tidying.counts.locked().get(&one.id).copied();
            if known.is_some_and(|(at, _)| at.elapsed() < COUNTED) {
                continue;
            }
            self.recount(one);
        }
    }

    /// 列出项目没整理的会话，数目变了告诉界面。要问各家的插件，几秒到几十秒。
    fn recount(&self, one: &One) -> Vec<Talk> {
        let left = self.fresh_talks(one);
        let count = left.iter().filter(|talk| !talk.scheduled).count();
        let made = (Instant::now(), count);
        let was = (self.tidying.counts.locked()).insert(one.id.clone(), made);
        if was.is_none_or(|(_, was)| was != count) {
            self.changed();
        }
        left
    }

    /// 到点了没有。
    fn on_time(self: &Arc<Self>) {
        self.count_talks();
        let setup = self.kept.locked().get().setup.clone();
        if !setup.auto || self.tidying.run().is_some() || self.around.talks.busy() {
            return;
        }
        let due = |one: &&One| {
            now() >= one.tidied + u64::from(setup.every) * 3600
                && self.tidying.waiting(&one.id) > 0
                && !self.tidying.lent(&one.id)
        };
        let Some(one) = self.live().iter().find(due).cloned() else {
            return;
        };
        if setup.floor > 0 {
            let why = match self.around.talks.room(setup.model.clone()) {
                None => tr("自动整理已跳过：无法读取额度"),
                Some(left) if left < setup.floor => tr("自动整理已跳过：额度不足"),
                Some(_) => "",
            };
            if !why.is_empty() {
                self.trouble(&one, why);
                return;
            }
        }
        let ask = Tidy {
            key: one.id.clone(),
            scope: Scope::New,
            ..Tidy::default()
        };
        if let Err(err) = self.launch(ask, true, false) {
            self.trouble(&one, &format!("{err:#}"));
        }
    }

    pub(super) fn trouble(&self, one: &One, why: &str) {
        self.kept.locked().apply(|kept| {
            if let Some(one) = kept.projects.iter_mut().find(|old| old.id == one.id) {
                one.trouble = why.to_string();
                (one.halted, one.cancelled) = (false, false);
            }
        });
        self.changed();
    }

    /// 改存着的这个项目。
    fn edit(&self, one: &One, change: impl FnOnce(&mut One)) -> Result<()> {
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.projects.iter_mut().find(|old| old.id == one.id) {
                change(one);
            }
        })
    }

    /// 停在半路：为什么停的写在结果里；没有做完的批数的，结果还是上次的，只在项目上写着。
    fn halted(&self, one: &One, halt: &Halt, said: &str, cancelled: bool) -> Result<()> {
        if halt.done > 0 {
            let _work = self.work.locked();
            let mut made = self.tidied(one);
            made.trouble = said.to_string();
            self.keep_tidied(one, &made)?;
        }
        self.edit(one, |one| {
            one.trouble = said.to_string();
            one.halted = halt.done > 0 && halt.more;
            one.cancelled = cancelled;
        })
    }

    /// 开始整理。`first`：刚导入的，取消了要说一声没整理。
    pub(super) fn launch(self: &Arc<Self>, ask: Tidy, auto: bool, first: bool) -> Result<()> {
        let mut one = self.find(&ask.key, &ask.dir)?;
        if !one.on {
            return Err(refuse(ErrorCode::Conflict, tr("此项目未使用记忆")));
        }
        // 头一次用上的先导入，也才有地方记整理到哪了
        if !one.opened && !one.dir.is_empty() {
            self.admit(&mut one)?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut doing = self.tidying.now.locked();
            if doing.is_some() || self.tidying.lent(&one.id) {
                return Err(refuse(ErrorCode::Conflict, tr("正在整理")));
            }
            let run = Run {
                key: one.id.clone(),
                since: now(),
                ..Run::default()
            };
            *doing = Some((run, stop.clone()));
        }
        self.changed();
        let memory = self.clone();
        std::thread::spawn(move || {
            let done = memory.work_out(&one, &ask.scope, auto, &stop);
            if let Err(halt) = done {
                let cancelled = stop.load(Ordering::Relaxed);
                let said = halt.said(cancelled, first);
                if let Err(err) = memory.halted(&one, &halt, &said, cancelled) {
                    crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
                }
            }
            // 先写好结果再说做完了：等着的一看到做完就来读
            *memory.tidying.now.locked() = None;
            memory.changed();
            memory.caught_up(&one);
        });
        Ok(())
    }

    /// 正在做的这一次变了：告诉界面。
    fn tell(&self, change: impl FnOnce(&mut Run)) {
        if let Some((run, _)) = &mut *self.tidying.now.locked() {
            change(run);
        }
        self.changed();
    }

    fn tell_part(&self, nth: usize, change: impl FnOnce(&mut Part)) {
        self.tell(|run| {
            if let Some(part) = run.parts.get_mut(nth) {
                change(part);
            }
        });
    }

    /// 从头到尾做一次。没成的、取消的说停在哪：前面几批已经写进去了。
    pub(super) fn work_out(
        &self,
        one: &One,
        scope: &Scope,
        auto: bool,
        stop: &Arc<AtomicBool>,
    ) -> Result<(), Halt> {
        let mut theirs = Theirs::new();
        let done = self.work_through(one, (scope, auto), stop, &mut theirs);
        // 做没做完都告诉借了会话的各台：它们等着，这阵自己不整理
        for (machine, marks) in theirs {
            let keys = one.all.clone();
            let told = serde_json::to_value(Reached { keys, marks })
                .map_err(anyhow::Error::from)
                .and_then(|told| (self.around.far)(&machine, method::REACHED, told));
            if let Err(err) = told {
                // 那台以后会再给一遍，已有的不会重复记
                crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
            }
        }
        done
    }

    fn work_through(
        &self,
        one: &One,
        (scope, auto): (&Scope, bool),
        stop: &Arc<AtomicBool>,
        theirs: &mut Theirs,
    ) -> Result<(), Halt> {
        let check = || match stop.load(Ordering::Relaxed) {
            true => Err(refuse(ErrorCode::Cancelled, tr("已取消"))),
            false => Ok(()),
        };
        let model = self.kept.locked().get().setup.model.clone();
        if let Some((using, called)) = self.around.talks.using(model.clone()) {
            self.tell(|run| (run.using, run.called) = (Some(using), called));
        }
        // 先把 Claude Code 写了一半的收进来
        self.align(one, true)?;
        let talks = match scope {
            Scope::Own => Vec::new(),
            Scope::New => self.fresh_talks(one),
            Scope::Session(term) => {
                let talk = self.around.talks.of_term(term);
                vec![talk.ok_or_else(|| refuse(ErrorCode::NotFound, tr("未找到会话记录")))?]
            }
        };
        let mut said = Vec::new();
        for talk in &talks {
            check()?;
            // 暂时读不到的留到下次
            said.extend(self.hear(one, talk).into_iter().map(|heard| Said {
                machine: String::new(),
                heard,
            }));
        }
        if *scope == Scope::New && !auto {
            said.extend(self.hear_others(one, theirs)?);
            check()?;
        }
        // 从旧到新：后说的盖过先说的。一个会话的几段挨着
        let mut last: HashMap<(String, String), u64> = HashMap::new();
        let talk = |said: &Said| (said.machine.clone(), said.heard.id.clone());
        for said in &said {
            let at = last.entry(talk(said)).or_default();
            *at = said.heard.updated.max(*at);
        }
        said.sort_by_key(|said| last[&talk(said)]);
        rules::drop_repeats(said.iter_mut().map(|said| &mut said.heard.digest).collect());
        // 没有新的那几个不用看，记下看过了
        let (said, old): (Vec<Said>, Vec<Said>) =
            (said.into_iter()).partition(|said| !said.heard.digest.text.is_empty());
        let mark = |said: &Said| -> Mark {
            let heard = &said.heard;
            let reached = (heard.digest.turns, heard.updated);
            (said.machine.clone(), (heard.id.clone(), reached))
        };
        let old: Vec<Mark> = old.iter().map(mark).collect();
        self.looked(one, &old, &[], theirs)?;
        let marks: Vec<Mark> = said.iter().map(mark).collect();
        let mut marks = &marks[..];
        let names = self.computers();
        let called = |at: &str| {
            let found = names.iter().find(|(machine, _)| machine == at);
            found.map(|(_, name)| name.clone()).unwrap_or_default()
        };
        let digests = said.into_iter().map(|said| {
            let mut digest = said.heard.digest;
            let name = called(match said.machine.as_str() {
                "" => self.machine(),
                machine => machine,
            });
            if !name.is_empty() {
                digest.on(&name);
                if !said.machine.is_empty() {
                    digest.head.host = name;
                }
            }
            digest
        });
        let most = if auto { rules::BATCHES } else { usize::MAX };
        let (mut batches, over) = rules::batches(digests.collect(), &self.whole(one).live(), most);
        // 看完会话再通看；只看一个会话的不用
        let review = match scope {
            Scope::Session(_) => false,
            _ => !auto || now() >= one.reviewed + REVIEW,
        };
        let reviews = || {
            let mut notes = self.whole(one).live();
            notes.retain(|note| !(auto && note.kind.personal()));
            rules::reviews(&notes)
        };
        let heard = batches.len();
        if review {
            batches.extend(reviews());
        }
        let parts = |batches: &[rules::Batch]| -> Vec<Part> {
            let part = |batch: &rules::Batch| {
                let mut talks: Vec<Head> = Vec::new();
                for talk in &batch.talks {
                    // 同一个会话的几段写成一个
                    match talks.last_mut().filter(|_| talk.nth > 0) {
                        Some(last) => last.turns += talk.head.turns,
                        None => talks.push(talk.head.clone()),
                    }
                }
                Part {
                    talks,
                    notes: batch.shown.len(),
                    ..Part::default()
                }
            };
            batches.iter().map(part).collect()
        };
        self.tell(|run| (run.all, run.parts) = (batches.len(), parts(&batches)));
        let mut facts = rules::Facts {
            now: now(),
            ..rules::Facts::default()
        };
        let mut made = Tidied {
            at: now(),
            before: tokens(&self.whole(one).index(Reader::Tools).text),
            left: talks_in(marks),
            ..Tidied::default()
        };
        for nth in 0.. {
            if review && nth == heard {
                // 刚记下的也一起看
                batches.truncate(heard);
                batches.extend(reviews());
                let doubts = std::mem::take(&mut facts.doubts);
                facts = self.facts(one);
                facts.doubts = doubts;
                self.tell(|run| {
                    run.parts.truncate(heard);
                    run.parts.extend(parts(&batches[heard..]));
                    run.all = batches.len();
                });
            }
            let Some(mut batch) = batches.get_mut(nth).map(std::mem::take) else {
                break;
            };
            let started = Instant::now();
            let halt = |err| Halt {
                done: nth,
                more: *scope != Scope::Own,
                err,
            };
            check().map_err(halt)?;
            self.tell_part(nth, |part| {
                (part.state, part.since) = (PartState::Thinking, now());
            });
            // 照现在的各条来：前几批改了的已经写进去，等人采用的也告诉它，免得又加一条
            let asked = (made.steps.iter()).filter(|step| step.state == StepState::Asked);
            let known = after(&self.whole(one).live(), asked);
            batch.refresh(&known);
            if batch.talks.is_empty() {
                // 前一批都并走了的
                if batch.shown.is_empty() {
                    self.tell(|run| run.done = nth + 1);
                    self.tell_part(nth, |part| part.state = PartState::Done);
                    continue;
                }
                facts.gone = self.gone(one, &batch.shown);
            }
            let judge = |mut op: rules::Op| {
                // 说的是名称，换成机器标识；认不出的当没说
                let at = names.iter().find(|(_, name)| *name == op.only_on.trim());
                op.only_on = at.map(|(machine, _)| machine.clone()).unwrap_or_default();
                rules::judge(&op, &known, &batch, auto, now())
            };
            let prompt = rules::prompt(&batch, &known, &facts, &called, i18n::lang());
            let (ops, cost) = (self.ask(&prompt, model.clone(), nth, stop, &judge))
                .and_then(|got| check().map(|()| got))
                .map_err(halt)?;
            made.used += cost;
            facts.doubts.extend(rules::doubts(&ops));
            let steps = rules::steps(ops, judge);
            // 排不进这一次的不算整理过
            let (seen, rest) = marks.split_at(batch.talks.len());
            marks = rest;
            made.left = talks_in(rest);
            let did = (self.commit(one, &mut made, steps))
                .and_then(|did| self.looked(one, seen, rest, theirs).map(|()| did))
                .map_err(halt)?;
            self.tell(|run| {
                run.done = nth + 1;
                if let Some(part) = run.parts.get_mut(nth) {
                    part.state = PartState::Done;
                    part.spent = started.elapsed().as_secs();
                    part.ops = did;
                }
            });
        }
        debug_assert!(marks.len() == over);
        self.edit(one, |one| {
            one.tidied = now();
            if review {
                one.reviewed = one.tidied;
            }
            one.halted = false;
            one.trouble.clear();
        })?;
        Ok(())
    }

    /// 通看时给它对照的。项目不在这台上的只有日期。
    fn facts(&self, one: &One) -> rules::Facts {
        let mut made = rules::Facts {
            now: now(),
            ..rules::Facts::default()
        };
        let root = Path::new(&one.dir);
        if one.dir.is_empty() || !root.is_dir() {
            return made;
        }
        let read = |name: &str| {
            let text = std::fs::read_to_string(root.join(name)).unwrap_or_default();
            masked(text.trim())
        };
        // 两份一样的只给一遍
        let mut told: Vec<String> = Vec::new();
        for name in ["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md", "GEMINI.md"] {
            let text = read(name);
            if !text.is_empty() && !told.contains(&text) {
                told.push(text);
            }
        }
        made.rules = rules::fitted(&told.join("\n\n"), rules::RULES_MOST).to_string();
        let since = format!("--since=@{}", one.reviewed.saturating_sub(86_400));
        let mut args = vec!["log", "--no-merges", "--format=%as %s", "-n", "1000"];
        args.extend((one.reviewed > 0).then_some(since.as_str()));
        let log = fr_core::git::command(root, &args)
            .stdin(std::process::Stdio::null())
            .output();
        if let Ok(log) = log {
            let log = masked(&String::from_utf8_lossy(&log.stdout));
            let log = rules::fitted(&log, rules::COMMITS_MOST).lines();
            made.commits = log.map(str::to_string).collect();
        }
        if one.reviewed == 0 {
            let names: &[&str] = match i18n::lang().is_chinese() {
                true => &["CHANGELOG.zh-CN.md", "CHANGELOG.zh.md", "CHANGELOG.md"],
                false => &["CHANGELOG.md"],
            };
            let text = names.iter().map(|name| read(name) + "\n");
            let text = text.into_iter().find(|text| text.len() > 1);
            let text = text.unwrap_or_default();
            made.changes = rules::fitted(&text, rules::CHANGES_MOST).to_string();
        }
        made
    }

    /// 各条正文里提到、现在没有的文件。相对路径只认项目里有它头一级目录的：别的多半不是从项目根写起的。
    fn gone(&self, one: &One, notes: &[Note]) -> BTreeMap<String, Vec<String>> {
        let (root, home) = (Path::new(&one.dir), crate::dirs::home_dir());
        let mut made = BTreeMap::new();
        for note in notes
            .iter()
            .filter(|_| !one.dir.is_empty() && root.is_dir())
        {
            let here = note.host == self.machine();
            let lost = |path: &&str| {
                if let Some(rest) = path.strip_prefix("~/") {
                    return here && !home.join(rest).exists();
                }
                if Path::new(path).is_absolute() {
                    return here && !Path::new(path).exists();
                }
                let top = path.split(['/', '\\']).next().unwrap_or_default();
                root.join(top).is_dir() && !root.join(path).exists()
            };
            let list = rules::paths(&note.text).into_iter().filter(lost);
            let list: Vec<String> = list.map(str::to_string).collect();
            if !list.is_empty() {
                made.insert(note.name.clone(), list);
            }
        }
        made
    }

    /// 各台的机器标识和名称，交给模型时说是哪台。
    fn computers(&self) -> Vec<(String, String)> {
        let hosts = (self.around.hosts)().into_iter();
        hosts.map(|(host, _)| (host.machine, host.name)).collect()
    }

    /// 第 `nth` 批问一次模型，回它答的和大约用了多少。答案边写边照 `judge` 看，认得出的几处先给人看。
    fn ask(
        &self,
        prompt: &str,
        model: Option<Choice>,
        nth: usize,
        stop: &Arc<AtomicBool>,
        judge: &dyn Fn(rules::Op) -> Option<Step>,
    ) -> Result<(Vec<rules::Op>, usize)> {
        let mut used = 0;
        for _ in 0..2 {
            // 写到这里了、其中看过几处；还没开始写是 None
            let so_far = RefCell::new((String::new(), None));
            let heard = |text: &str| {
                let (answer, seen) = &mut *so_far.borrow_mut();
                answer.push_str(text);
                let ops = rules::begun(answer);
                let now = (answer.contains('{')).then_some(ops.len());
                if *seen == now {
                    return;
                }
                let was = std::mem::replace(seen, now).unwrap_or(0);
                let fresh: Vec<Glimpse> = (ops.into_iter().skip(was))
                    .filter_map(|op| Some(rules::glimpse(&judge(op)?)))
                    .collect();
                self.tell_part(nth, |part| {
                    part.state = PartState::Writing;
                    part.ops.extend(fresh);
                });
            };
            let answer = (self.around.talks).ask(prompt, model.clone(), stop, &heard)?;
            used += tokens(prompt) + tokens(&answer);
            if let Some(ops) = rules::ops(&answer) {
                return Ok((ops, used));
            }
            self.tell_part(nth, |part| {
                part.state = PartState::Thinking;
                part.ops.clear();
            });
        }
        anyhow::bail!(tr("模型返回的内容无法识别"))
    }

    /// 写进去一批，接在 `made` 后面：先记日志，再写各条。读过以后又改了的跳过；前几批改过的并成一处。回写了的、等人采用的几处。
    fn commit(&self, one: &One, made: &mut Tidied, steps: Vec<Step>) -> Result<Vec<Glimpse>> {
        let mut fresh: Vec<Step> = Vec::new();
        // 这次新增、后来又归档了的：删掉，不算一处
        let mut dropped: Vec<String> = Vec::new();
        {
            let _work = self.work.locked();
            let mut whole = self.whole(one);
            for step in steps {
                let is = whole.get(&step.name).map(Note::rev);
                let same = |note: &Option<Note>| is == note.as_ref().map(Note::rev);
                match made.steps.iter_mut().find(|old| old.name == step.name) {
                    None if same(&step.old) => {
                        made.steps.push(step.clone());
                        fresh.push(step);
                    }
                    // 做了的现在该是改以后的，等人采用的还是改以前的
                    Some(first)
                        if same(match first.state {
                            StepState::Done => &first.new,
                            _ => &first.old,
                        }) =>
                    {
                        match rules::merged(first, &step) {
                            Some(both) if both.old.is_none() && both.new.is_none() => {
                                dropped.push(both.name);
                            }
                            Some(both) => {
                                *first = both.clone();
                                fresh.push(both);
                            }
                            None => {}
                        }
                    }
                    _ => {}
                }
            }
            (made.steps).retain(|step| !dropped.contains(&step.name));
            self.keep_tidied(one, made)?;
            let mut did = Did::new();
            for step in fresh.iter().filter(|step| step.state == StepState::Done) {
                // 这次先改过再归档的：留着的是改以前的
                if let (None, Some(old)) = (&step.new, &step.old)
                    && whole
                        .get(&step.name)
                        .is_some_and(|is| is.rev() != old.rev())
                {
                    self.write_note(one, old)?;
                }
                self.apply(one, &mut whole.state, step, &mut did)?;
            }
            for name in &dropped {
                self.drop_note(one, name)?;
                whole.state.pinned.remove(name);
                did.entry("remove").or_default().push(name.clone());
            }
            self.keep_state(one, &whole.state)?;
            self.told_all(one, did);
            made.after = tokens(&self.whole(one).index(Reader::Tools).text);
            self.keep_tidied(one, made)?;
        }
        self.edit(one, |one| {
            one.news = made.steps.len();
            one.tidied = now();
        })?;
        self.touched(one);
        Ok(fresh.iter().map(rules::glimpse).collect())
    }

    /// `seen` 看过了，`rest` 还没看：这台的记下，别的主机的攒着，做完一起告诉它。没整理的还剩几个跟着减，不等重新列。
    fn looked(&self, one: &One, seen: &[Mark], rest: &[Mark], theirs: &mut Theirs) -> Result<()> {
        let (mine, others): (Vec<&Mark>, Vec<&Mark>) =
            seen.iter().partition(|(machine, _)| machine.is_empty());
        for (machine, mark) in others {
            let marks = theirs.entry(machine.clone()).or_default();
            marks.push(mark.clone());
        }
        if mine.is_empty() {
            return Ok(());
        }
        // 后面还有几段的没看完
        let more = |id: &str| {
            rest.iter()
                .any(|(at, (next, _))| at.is_empty() && next == id)
        };
        let done: BTreeSet<&str> = (mine.iter().map(|(_, (id, _))| id.as_str()))
            .filter(|id| !more(id))
            .collect();
        if let Some((_, count)) = self.tidying.counts.locked().get_mut(&one.id) {
            *count = count.saturating_sub(done.len());
        }
        self.reached(
            one,
            mine.into_iter().map(|(_, mark)| mark.clone()).collect(),
        )
    }

    /// 记下看到哪了。
    fn reached(&self, one: &One, marks: Marks) -> Result<()> {
        self.edit(one, |one| {
            one.marks.extend(marks);
            // 太早以前的不用记了：再聊起来当新的看
            while one.marks.len() > 2000 {
                let oldest = one.marks.iter().min_by_key(|(_, (_, at))| *at);
                let Some(id) = oldest.map(|(id, _)| id.clone()) else {
                    break;
                };
                one.marks.remove(&id);
            }
        })
    }

    /// 做完以后重新列一遍：没整理的最早一个以前的都看过了，记下来以后不用再找。
    fn caught_up(&self, one: &One) {
        if let Err(err) = self.try_caught_up(one) {
            crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
        }
    }

    fn try_caught_up(&self, one: &One) -> Result<()> {
        let at = now();
        let one = self.find(&one.id, "")?;
        let left = self.recount(&one);
        let oldest = left
            .iter()
            .map(|talk| talk.updated.saturating_sub(1) / 1000);
        let seen = oldest.min().unwrap_or(at).min(at);
        self.edit(&one, |one| one.seen = one.seen.max(seen))
    }

    fn told_all(&self, one: &One, did: Did) {
        for (did, notes) in did {
            self.happened(one, notes, did);
        }
    }

    fn apply(&self, one: &One, state: &mut super::State, step: &Step, did: &mut Did) -> Result<()> {
        match &step.new {
            Some(note) => {
                let mut note = note.clone();
                if note.host.is_empty() {
                    note.host = match note.only.is_empty() {
                        true => self.machine().to_string(),
                        false => note.only.clone(),
                    };
                }
                self.write_note(one, &note)?;
                state.archived.remove(&note.name);
                state.clash.remove(&note.name);
                did.entry("save").or_default().push(note.name);
            }
            None => {
                state.pinned.remove(&step.name);
                state.archived.insert(step.name.clone());
                did.entry("archive").or_default().push(step.name.clone());
            }
        }
        Ok(())
    }

    fn keep_tidied(&self, one: &One, made: &Tidied) -> Result<()> {
        private::save(&self.dir(one).join("tidied.json"), Some(made))
    }

    pub(super) fn tidied(&self, one: &One) -> Tidied {
        private::load(&self.dir(one).join("tidied.json"))
    }

    /// 撤销做了的，采用等着的。整理以后又改过的不动，标出来。
    pub(super) fn undo(&self, one: &One, ask: &Undo) -> Result<Tidied> {
        if self.tidying.on(&one.all) {
            return Err(refuse(ErrorCode::Conflict, tr("正在整理")));
        }
        let mut made = self.tidied(one);
        {
            let _work = self.work.locked();
            let mut whole = self.whole(one);
            let mut did = Did::new();
            for (at, step) in made.steps.iter_mut().enumerate() {
                let wanted = match ask.accept {
                    true => step.state == StepState::Asked,
                    false => step.state == StepState::Done,
                };
                if !wanted || !ask.steps.is_empty() && !ask.steps.contains(&at) {
                    continue;
                }
                // 现在该是什么样：采用以前是改以前的，撤销以前是改以后的
                let should = match (ask.accept, &step.new) {
                    (false, Some(new)) => Some(new),
                    _ => step.old.as_ref(),
                };
                let is = whole.get(&step.name);
                if is.map(Note::rev) != should.map(Note::rev) {
                    step.state = StepState::Moved;
                    continue;
                }
                if ask.accept {
                    self.apply(one, &mut whole.state, step, &mut did)?;
                    step.state = StepState::Done;
                } else {
                    let back = match (&step.old, &step.new) {
                        (Some(old), Some(_)) => {
                            self.write_note(one, old)?;
                            "save"
                        }
                        (Some(_), None) => {
                            whole.state.archived.remove(&step.name);
                            "restore"
                        }
                        (None, _) => {
                            self.drop_note(one, &step.name)?;
                            whole.state.pinned.remove(&step.name);
                            "remove"
                        }
                    };
                    did.entry(back).or_default().push(step.name.clone());
                    step.state = StepState::Undone;
                }
            }
            self.keep_state(one, &whole.state)?;
            self.told_all(one, did);
        }
        made.after = tokens(&self.whole(one).index(Reader::Tools).text);
        self.keep_tidied(one, &made)?;
        self.touched(one);
        Ok(made)
    }
}

/// 做完这几步以后的各条。
fn after<'a>(notes: &[Note], steps: impl Iterator<Item = &'a Step>) -> Vec<Note> {
    let mut made = notes.to_vec();
    for step in steps {
        made.retain(|note| note.name != step.name);
        made.extend(step.new.clone());
    }
    made
}

#[cfg(test)]
pub(super) mod tests {
    use fr_core::agent::Body;

    use super::*;

    /// 替身：写死的对话和回答。
    #[derive(Default)]
    pub struct Fake {
        pub talks: Vec<(Talk, Vec<Item>)>,
        pub answers: Mutex<Vec<String>>,
        pub asked: Arc<Mutex<Vec<String>>>,
        /// 通看时的回答、问的，和看会话的分开；没写回答的什么都不改
        pub verdicts: Mutex<Vec<String>>,
        pub reviewed: Arc<Mutex<Vec<String>>>,
        /// 第几次问的时候等着，直到叫停；0 是不等
        pub hangs: usize,
    }

    impl Talks for Fake {
        fn list(&self, _: &[String], since: u64) -> Vec<Talk> {
            (self.talks.iter().map(|(talk, _)| talk.clone()))
                .filter(|talk| talk.updated > since)
                .collect()
        }

        fn items(&self, talk: &Talk, _: u64) -> Result<(Vec<Item>, BTreeSet<String>)> {
            let found = self.talks.iter().find(|(one, _)| one.id == talk.id);
            let items = found.unwrap().1.clone();
            let sent = items.first().filter(|_| talk.scheduled);
            let sent = sent.map(|item| item.id.clone()).into_iter().collect();
            Ok((items, sent))
        }

        fn of_term(&self, _: &str) -> Option<Talk> {
            self.talks.first().map(|(talk, _)| talk.clone())
        }

        /// 回答一个字一个字地写。
        fn ask(
            &self,
            prompt: &str,
            _: Option<Choice>,
            stop: &Arc<AtomicBool>,
            heard: &dyn Fn(&str),
        ) -> Result<String> {
            if prompt.contains("Review all of DATA.notes") {
                self.reviewed.locked().push(prompt.to_string());
                let mut verdicts = self.verdicts.locked();
                return Ok(match verdicts.is_empty() {
                    true => "[]".into(),
                    false => verdicts.remove(0),
                });
            }
            let nth = {
                let mut asked = self.asked.locked();
                asked.push(prompt.to_string());
                asked.len()
            };
            let answer = match self.answers.locked() {
                answers if answers.is_empty() => anyhow::bail!("no answer"),
                mut answers => answers.remove(0),
            };
            let mut word = [0; 4];
            (answer.chars()).for_each(|one| heard(one.encode_utf8(&mut word)));
            while nth == self.hangs && !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(answer)
        }

        fn using(&self, _: Option<Choice>) -> Option<(Choice, String)> {
            let program = "codex".to_string();
            let using = Choice {
                program,
                ..Choice::default()
            };
            Some((using, "Codex".into()))
        }

        fn room(&self, _: Option<Choice>) -> Option<u8> {
            None
        }

        fn busy(&self) -> bool {
            false
        }
    }

    pub fn talk(id: &str, updated: u64, said: &str) -> (Talk, Vec<Item>) {
        let talk = Talk {
            id: id.into(),
            title: "Title".into(),
            updated,
            ..Talk::default()
        };
        let user = Item {
            id: said.into(),
            at: updated,
            body: Body::User {
                text: said.into(),
                images: Vec::new(),
            },
            ..Item::default()
        };
        (talk, vec![user])
    }

    /// 一批只放得下两个的：说得长。
    pub fn long(id: &str, updated: u64, said: &str) -> (Talk, Vec<Item>) {
        let text = format!("{id} {said} {}", "word ".repeat(390));
        let (talk, one) = talk(id, updated, &text);
        let said = |nth: u64| Item {
            at: updated - (13 - nth) * 10,
            ..one[0].clone()
        };
        (talk, (0..14).map(said).collect())
    }
}
