//! 整理：从会话里记下以后用得着的，合并重复的，把索引缩短。规则在 [`fr_core::tidy`]。
//!
//! - 一次只整理一个项目，在后台做；几批都问完、核对过才一起写（[`Memory::commit`]）。写以前「取消」都管用。
//! - 按会话记着整理到第几轮：旧会话又聊了的只看新的，写进去以后才往前推。
//! - 改了什么记在 `tidied.json`，逐条能撤销；自动整理要改用户的要求、关于用户的，只列出来等人采用。
//! - 自动的每小时看一次：到了间隔、有新的、没有会话在干活、额度够才做。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::agent::Item;
use fr_core::i18n::{self, tr};
use fr_core::memory::*;
use fr_core::oneshot::Choice;
use fr_core::protocol::ErrorCode;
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
}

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
            now() >= one.tidied + u64::from(setup.every) * 3600 && self.tidying.waiting(&one.id) > 0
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
            if now.is_some() {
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
        let mut marks = Vec::new();
        let mut heard = Vec::new();
        for talk in &talks {
            check()?;
            // 暂时读不到的留到下次
            let Ok(items) = self.around.talks.items(talk) else {
                continue;
            };
            let from = one.marks.get(&talk.id).map_or(0, |(turns, _)| *turns);
            match rules::digest(&talk.title, &items, from) {
                Some(digest) => heard.push((talk, digest)),
                None => marks.push((talk.id.clone(), (from, talk.updated))),
            }
        }
        let turns: Vec<_> = (heard.iter())
            .map(|(talk, digest)| (talk.id.clone(), (digest.turns, talk.updated)))
            .collect();
        let (batches, left) = match scope {
            Scope::Own => (rules::own_batches(&notes), 0),
            _ => rules::batches(
                heard.into_iter().map(|(_, digest)| digest).collect(),
                &notes,
            ),
        };
        // 排不进这一次的不算整理过
        let seen = turns.len().saturating_sub(left);
        marks.extend(turns.into_iter().take(seen));
        let model = self.kept.locked().get().setup.model.clone();
        let (mut used, mut steps) = (0, Vec::<Step>::new());
        for (nth, batch) in batches.iter().enumerate() {
            check()?;
            self.step(nth, batches.len());
            // 前几批要加的也告诉它，免得又加一条
            let known = after(&notes, &steps);
            let (ops, cost) = self.ask(batch, &known, model.clone())?;
            used += cost;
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
        self.reached(one, marks)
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
            for step in made
                .steps
                .iter()
                .filter(|step| step.state == StepState::Done)
            {
                self.apply(one, &mut whole.state, step)?;
            }
            self.keep_state(one, &whole.state)?;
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
    fn reached(&self, one: &One, marks: Vec<(String, (usize, u64))>) -> Result<()> {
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

    fn apply(&self, one: &One, state: &mut super::State, step: &Step) -> Result<()> {
        match &step.new {
            Some(note) => {
                let mut note = note.clone();
                if note.host.is_empty() {
                    note.host = self.around.projects.machine().to_string();
                }
                self.write_note(one, &note)?;
                state.archived.remove(&note.name);
                state.clash.remove(&note.name);
            }
            None => {
                state.pinned.remove(&step.name);
                state.archived.insert(step.name.clone());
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
                    self.apply(one, &mut whole.state, step)?;
                    step.state = StepState::Done;
                } else {
                    match (&step.old, &step.new) {
                        (Some(old), Some(_)) => self.write_note(one, old)?,
                        (Some(_), None) => drop(whole.state.archived.remove(&step.name)),
                        (None, _) => {
                            self.drop_note(one, &step.name)?;
                            whole.state.pinned.remove(&step.name);
                        }
                    }
                    step.state = StepState::Undone;
                }
            }
            self.keep_state(one, &whole.state)?;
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
