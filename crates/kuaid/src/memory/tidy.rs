//! 整理：从会话里记下以后用得着的，合并重复的，把索引缩短。规则在 [`fr_core::tidy`]。
//!
//! - 一次只整理一个项目，在后台做；几批都问完、核对过才一起写（[`Memory::commit`]）。写以前「取消」都管用。
//! - 按会话记着整理到第几轮：旧会话又聊了的只看新的，写进去以后才往前推。
//! - 改了什么记在 `tidied.json`，逐条能撤销；自动整理要改用户的要求、关于用户的，只列出来等人采用。
//! - 自动的每小时看一次：到了间隔、有新的、没有会话在干活、额度够才做。各台只整理自己的会话。
//! - 手动的连别的主机上的会话一起：摘录由那台算好了给（[`Memory::excerpts`]），借出去的那阵它自己不整理；写完告诉它整理到
//!   哪了（[`Memory::told_reached`]）。没连着的不算。

use std::collections::{BTreeMap, HashMap};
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
use fr_core::tidy::{self as rules, Batch};

use super::{Memory, One, now, refuse};
use crate::private;
use crate::sync::LockExt as _;

/// 自动的多久看一次
const HOUR: Duration = Duration::from_secs(3600);
/// 没整理过的项目：看最近多少天的会话
const FIRST: u64 = 30 * 86_400;
/// 数过的会话个数多久内不重数
const COUNTED: Duration = Duration::from_secs(120);

/// 会话借给别的主机整理，它多久没说整理到哪了就不等了
const LENT: Duration = Duration::from_secs(30 * 60);
/// 一次给别的主机多少（token）：它一次最多看这么多
const GIVE: usize = rules::BATCHES * rules::BATCH_MOST;

/// 一个存着的对话。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Talk {
    /// `<程序>/<会话号>`
    pub id: String,
    pub title: String,
    /// 最近一次写（Unix 毫秒）
    pub updated: u64,
    pub reference: serde_json::Value,
}

/// 读对话、问模型。
pub trait Talks: Send + Sync {
    /// 这几个目录里从 `since`（Unix 毫秒）以后写过的，新的在前。
    fn list(&self, dirs: &[String], since: u64) -> Vec<Talk>;
    fn items(&self, talk: &Talk) -> Result<Vec<Item>>;
    /// 终端里现在连着的
    fn of_term(&self, term: &str) -> Option<Talk>;
    fn ask(&self, prompt: &str, using: Option<Choice>) -> Result<String>;
    /// 用的那家额度还剩百分之几；查不到是 None
    fn room(&self, using: Option<Choice>) -> Option<u8>;
    /// 有没有会话在干活
    fn busy(&self) -> bool;
}

#[derive(Default)]
pub(super) struct Tidying {
    now: Mutex<Option<(Run, Arc<AtomicBool>)>>,
    /// 各个项目还有几个会话没整理，什么时候数的
    counts: Mutex<HashMap<String, (Instant, usize)>>,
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

/// 会话 → 整理到第几轮、那时它最近一次写。
type Marks = Vec<(String, (usize, u64))>;

/// 做了什么（[`super::Edited::did`]）、是哪几条。
type Did = BTreeMap<&'static str, Vec<String>>;

impl Tidying {
    pub fn run(&self) -> Option<Run> {
        self.now.locked().as_ref().map(|(run, _)| run.clone())
    }

    pub fn cancel(&self) {
        if let Some((_, stop)) = &*self.now.locked() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    pub fn waiting(&self, id: &str) -> usize {
        self.counts.locked().get(id).map_or(0, |(_, count)| *count)
    }

    fn lent(&self, id: &str) -> bool {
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
    fn fresh_talks(&self, one: &One) -> Vec<Talk> {
        let since = match one.tidied {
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

    /// 一个会话里没整理过的；暂时读不到的是 None，没有新的是空的一段。
    fn hear(&self, one: &One, talk: &Talk) -> Option<Heard> {
        let items = self.around.talks.items(talk).ok()?;
        let from = one.marks.get(&talk.id).map_or(0, |(turns, _)| *turns);
        Some(Heard {
            id: talk.id.clone(),
            updated: talk.updated,
            digest: rules::digest(&talk.title, &items, from).unwrap_or(rules::Digest {
                turns: from,
                ..Default::default()
            }),
        })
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
        if (self.tidying.run()).is_some_and(|run| one.all.contains(&run.key)) {
            return Err(refuse(ErrorCode::Conflict, tr("正在整理")));
        }
        (self.tidying.lent.locked()).insert(one.id.clone(), Instant::now());
        // Claude Code 写了一半的先收进来，随后同步过去
        self.align(&one, true)?;
        let mut used = 0;
        Ok((self.fresh_talks(&one).iter())
            .filter_map(|talk| self.hear(&one, talk))
            .take_while(|heard| {
                used += tokens(&heard.digest.text);
                used <= GIVE
            })
            .collect())
    }

    /// 借去整理的那台做完了。
    pub(super) fn told_reached(&self, ask: &Reached) -> Result<()> {
        let Some(one) = self.mine(&ask.keys) else {
            return Ok(());
        };
        self.reached(&one, ask.marks.clone())?;
        self.tidying.lent.locked().remove(&one.id);
        self.tidying.counts.locked().remove(&one.id);
        self.count_talks();
        Ok(())
    }

    /// 别的主机上这个项目没整理的会话。连不上的跳过；那台自己正整理着的，这次不做。
    fn hear_others(&self, one: &One) -> Result<Vec<Said>> {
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
                Ok(heard) => made.extend(heard.into_iter().map(|heard| Said {
                    machine: host.machine.clone(),
                    heard,
                })),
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
            let count = self.fresh_talks(one).len();
            let made = (Instant::now(), count);
            self.tidying.counts.locked().insert(one.id.clone(), made);
            if known.is_none_or(|(_, was)| was != count) {
                self.changed();
            }
        }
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
            }
        });
        self.changed();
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
            let mut now = self.tidying.now.locked();
            if now.is_some() || self.tidying.lent(&one.id) {
                return Err(refuse(ErrorCode::Conflict, tr("正在整理")));
            }
            let run = Run {
                key: one.id.clone(),
                ..Run::default()
            };
            *now = Some((run, stop.clone()));
        }
        self.changed();
        let memory = self.clone();
        std::thread::spawn(move || {
            let done = memory.work_out(&one, &ask.scope, auto, &stop);
            *memory.tidying.now.locked() = None;
            memory.tidying.counts.locked().remove(&one.id);
            match done {
                Ok(()) => memory.count_talks(),
                Err(err) => {
                    let stopped = stop.load(Ordering::Relaxed);
                    let why = match (stopped, first) {
                        (true, true) => tr("已导入，未整理").to_string(),
                        (true, false) => String::new(),
                        _ => tf!("整理未完成：{err}", err = format!("{err:#}")),
                    };
                    memory.trouble(&one, &why);
                }
            }
            memory.changed();
        });
        Ok(())
    }

    fn step(&self, done: usize, all: usize) {
        if let Some((run, _)) = &mut *self.tidying.now.locked() {
            (run.done, run.all) = (done, all);
        }
        self.changed();
    }

    /// 从头到尾做一次；出错、取消的什么都没写。
    pub(super) fn work_out(
        &self,
        one: &One,
        scope: &Scope,
        auto: bool,
        stop: &AtomicBool,
    ) -> Result<()> {
        let check = || match stop.load(Ordering::Relaxed) {
            true => Err(refuse(ErrorCode::Cancelled, tr("已取消"))),
            false => Ok(()),
        };
        // 先把 Claude Code 写了一半的收进来
        self.align(one, true)?;
        let whole = self.whole(one);
        let notes = whole.live();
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
            said.extend(self.hear(one, talk).map(|heard| Said {
                machine: String::new(),
                heard,
            }));
        }
        if *scope == Scope::New && !auto {
            said.extend(self.hear_others(one)?);
            check()?;
        }
        // 没有新的那几个不用看，记下看过了
        let (said, old): (Vec<Said>, Vec<Said>) =
            (said.into_iter()).partition(|said| !said.heard.digest.text.is_empty());
        let mark = |said: &Said| {
            let heard = &said.heard;
            let reached = (heard.digest.turns, heard.updated);
            (said.machine.clone(), (heard.id.clone(), reached))
        };
        let mut marked: Vec<_> = old.iter().map(mark).collect();
        let turns: Vec<_> = said.iter().map(mark).collect();
        let names = self.computers();
        let (batches, left) = match scope {
            Scope::Own => (rules::own_batches(&notes), 0),
            _ => {
                let digests = said.into_iter().map(|said| {
                    let mut digest = said.heard.digest;
                    let at = match said.machine.as_str() {
                        "" => self.machine(),
                        machine => machine,
                    };
                    if let Some((_, name)) = names.iter().find(|(machine, _)| machine == at) {
                        digest.on(name);
                    }
                    digest
                });
                rules::batches(digests.collect(), &notes)
            }
        };
        // 排不进这一次的不算整理过
        let seen = turns.len().saturating_sub(left);
        marked.extend(turns.into_iter().take(seen));
        let mut marks: BTreeMap<String, Marks> = BTreeMap::new();
        for (machine, mark) in marked {
            marks.entry(machine).or_default().push(mark);
        }
        let model = self.kept.locked().get().setup.model.clone();
        let (mut used, mut steps) = (0, Vec::<Step>::new());
        for (nth, batch) in batches.iter().enumerate() {
            check()?;
            self.step(nth, batches.len());
            // 前几批要加的也告诉它，免得又加一条
            let known = after(&notes, &steps);
            let (mut ops, cost) = self.ask(batch, &known, model.clone())?;
            used += cost;
            for op in &mut ops {
                // 说的是名称，换成机器标识；认不出的当没说
                let at = names.iter().find(|(_, name)| *name == op.only_on.trim());
                op.only_on = at.map(|(machine, _)| machine.clone()).unwrap_or_default();
            }
            for op in &ops {
                let step = rules::judge(op, &known, batch, auto, now());
                steps.extend(step.filter(|step| !steps.iter().any(|old| old.name == step.name)));
            }
        }
        check()?;
        self.step(batches.len(), batches.len());
        // 什么都没看的，上次的结果留着
        if !batches.is_empty() {
            self.commit(one, steps, used, left)?;
        }
        self.reached(one, marks.remove("").unwrap_or_default())?;
        for (machine, marks) in marks {
            let keys = one.all.clone();
            let told = serde_json::to_value(Reached { keys, marks })
                .map_err(anyhow::Error::from)
                .and_then(|told| (self.around.far)(&machine, method::REACHED, told));
            if let Err(err) = told {
                // 那台以后会再给一遍，已有的不会重复记
                crate::daemon::log(&format!("Memory for {}: {err:#}", one.name));
            }
        }
        Ok(())
    }

    /// 各台的机器标识和名称，交给模型时说是哪台。
    fn computers(&self) -> Vec<(String, String)> {
        let hosts = (self.around.hosts)().into_iter();
        hosts.map(|(host, _)| (host.machine, host.name)).collect()
    }

    fn ask(
        &self,
        batch: &Batch,
        notes: &[Note],
        model: Option<Choice>,
    ) -> Result<(Vec<rules::Op>, usize)> {
        let prompt = rules::prompt(batch, notes, i18n::lang());
        let mut used = 0;
        for _ in 0..2 {
            let answer = self.around.talks.ask(&prompt, model.clone())?;
            used += tokens(&prompt) + tokens(&answer);
            if let Some(ops) = rules::ops(&answer) {
                return Ok((ops, used));
            }
        }
        anyhow::bail!(tr("模型返回的内容无法识别"))
    }

    /// 一起写进去：先记日志，再写各条。读过以后又改了的跳过。
    fn commit(&self, one: &One, steps: Vec<Step>, used: usize, left: usize) -> Result<()> {
        let before = tokens(&self.whole(one).index().0);
        let mut made = Tidied {
            at: now(),
            before,
            used,
            left,
            steps,
            ..Tidied::default()
        };
        {
            let _work = self.work.locked();
            let mut whole = self.whole(one);
            made.steps.retain(|step| {
                let rev = whole.get(&step.name).map(Note::rev);
                rev == step.old.as_ref().map(Note::rev)
            });
            self.keep_tidied(one, &made)?;
            let mut did = Did::new();
            for step in made
                .steps
                .iter()
                .filter(|step| step.state == StepState::Done)
            {
                self.apply(one, &mut whole.state, step, &mut did)?;
            }
            self.keep_state(one, &whole.state)?;
            self.told_all(one, did);
        }
        made.after = tokens(&self.whole(one).index().0);
        self.keep_tidied(one, &made)?;
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.projects.iter_mut().find(|old| old.id == one.id) {
                one.news = made.steps.len();
            }
        })?;
        self.touched(one);
        Ok(())
    }

    /// 记下整理到哪了。
    fn reached(&self, one: &One, marks: Marks) -> Result<()> {
        self.kept.locked().change(|kept| {
            if let Some(one) = kept.projects.iter_mut().find(|old| old.id == one.id) {
                one.tidied = now();
                one.trouble.clear();
                one.marks.extend(marks);
                // 太早以前的不用记了：再聊起来当新的看
                while one.marks.len() > 2000 {
                    let oldest = one.marks.iter().min_by_key(|(_, (_, at))| *at);
                    let Some(id) = oldest.map(|(id, _)| id.clone()) else {
                        break;
                    };
                    one.marks.remove(&id);
                }
            }
        })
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
        made.after = tokens(&self.whole(one).index().0);
        self.keep_tidied(one, &made)?;
        self.touched(one);
        Ok(made)
    }
}

/// 做完这几步以后的各条。
fn after(notes: &[Note], steps: &[Step]) -> Vec<Note> {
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
    }

    impl Talks for Fake {
        fn list(&self, _: &[String], since: u64) -> Vec<Talk> {
            (self.talks.iter().map(|(talk, _)| talk.clone()))
                .filter(|talk| talk.updated > since)
                .collect()
        }

        fn items(&self, talk: &Talk) -> Result<Vec<Item>> {
            let found = self.talks.iter().find(|(one, _)| one.id == talk.id);
            Ok(found.unwrap().1.clone())
        }

        fn of_term(&self, _: &str) -> Option<Talk> {
            self.talks.first().map(|(talk, _)| talk.clone())
        }

        fn ask(&self, prompt: &str, _: Option<Choice>) -> Result<String> {
            self.asked.locked().push(prompt.to_string());
            let mut answers = self.answers.locked();
            match answers.is_empty() {
                true => anyhow::bail!("no answer"),
                false => Ok(answers.remove(0)),
            }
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
            body: Body::User {
                text: said.into(),
                images: Vec::new(),
            },
            ..Item::default()
        };
        (talk, vec![user])
    }
}
