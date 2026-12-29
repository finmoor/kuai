//! 收场规则（[`fr_core::rules`]）在运行里怎么照着做：自动回答、等人回答的时限、额度用完了等重置。
//! 没成的重试由 [`fr_core::tasks::TaskFile::owe`] 排、[`Tasks::start_owed`] 启动。
//!
//! 只管第一轮：答完了的（记上了 [`Run::end`]）、转成普通会话的不管，人接着聊时问什么都等人。调度线程
//! 每 [`MIND`] 看一遍；回答、发「继续」、查额度要等一会儿，另起线程。
//!
//! [`Tasks::minds`] 的锁里面可以再拿任务文件的锁，不能反过来。

use fr_core::agent::{Answer, AskKind, ChoiceKind};
use fr_core::rules::{self, Answered, Do, On, Quota, Rule, Rules};
use fr_core::tasks::Limited;

use super::*;
use crate::native::{Asked, Hit, Wanted};

/// 多久看一遍
pub(super) const MIND: Duration = Duration::from_secs(1);
/// 看不清问的是什么（记录可能慢一点）的，再看这么久
const LOOK: Duration = Duration::from_secs(3);
/// 上一个常驻进程就在等人的：对话接上（最多等 `BIND`）以后再看这么久，才当作答过了
const SETTLE: Duration = Duration::from_secs(5);
const BIND: Duration = Duration::from_secs(60);
/// 读不了对话、只知道在等人的提问
const HOOK: &str = "hook";
/// 刚替人答过，这么久以后再看答没答上、这一轮完没完
const REST: Duration = Duration::from_secs(3);
/// 回答几次都没答上的等人
const TRIES: u32 = 3;
/// 不知道什么时候重置的，隔这么久试一次；重置时刻已经过了、不等就接着跑的也不比这勤
const HOURLY: u64 = 3600;
/// 发了「继续」，这么久还没见它接着说的再发一次
const HEARD: Duration = Duration::from_secs(120);
/// 发几次「继续」都不成的，算这次没成
const GO_ON: u32 = 10;

/// 一次运行现在等着什么。
#[derive(Default)]
pub(super) struct Mind {
    term: String,
    /// 在等的那个提问；空的是没有
    ask: String,
    since: Option<Instant>,
    /// 规则答不了，等人
    human: bool,
    /// 照这些规则判的
    rules: Vec<Rule>,
    tries: u32,
    /// 答上了、记过了的那个提问
    noted: String,
    /// 时限是照几秒算的；0 是还没算
    wait: u64,
    /// 运行记录里的时限就是这个提问的（上一个常驻进程定的）：接着算
    carried: bool,
    born: Option<Instant>,
    /// 对话接上了、没在等人，从什么时候起
    calm: Option<Instant>,
    stuck: Option<Stuck>,
    /// 最近一次没等就接着跑的时候（1970 年以来的秒数），见 [`Self::believe`]
    rushed: Option<u64>,
    /// 另起的线程在回答、在发「继续」
    busy: bool,
    rest: Option<Instant>,
}

impl Mind {
    /// 查到的重置时刻 `resets` 信不信。已经过了的就是已经重置了，信：马上接着跑；刚这样跑过、又说用完了的
    /// 不信（查到的是旧的）。
    fn believe(&mut self, resets: Option<u64>, now: u64) -> Option<u64> {
        let at = resets?;
        if at <= now {
            if self.rushed.is_some_and(|last| now < last + HOURLY) {
                return None;
            }
            self.rushed = Some(now);
        }
        Some(at)
    }
}

/// 停在用量上限上。
struct Stuck {
    /// 记录里的哪一条
    item: String,
    /// 到这时发「继续」（1970 年以来的秒数）；还在查是 None
    due: Option<u64>,
    sent: Option<Instant>,
    tries: u32,
}

impl Mind {
    /// 正替人动着它：这一轮完没完先不判断。
    fn touching(&self) -> bool {
        self.busy || self.stuck.is_some() || self.rest.is_some_and(|until| Instant::now() < until)
    }
}

impl Tasks {
    /// 正替人动着的运行。
    pub(super) fn minding(&self) -> HashSet<String> {
        (self.minds.locked().iter())
            .filter(|(_, mind)| mind.touching())
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn mind(&self, shared: &Arc<Shared>) {
        if self.closing.load(Ordering::SeqCst) || shared.terms.opens_held() {
            return;
        }
        let open: Vec<(Task, Run, Arc<Session>)> = {
            let file = self.file.locked();
            (file.runs.iter())
                .filter(|run| run.ruled())
                .filter_map(|run| {
                    let task = file.task(&run.task)?.clone();
                    let session = self.session_of(shared, run)?;
                    session.is_alive().then(|| (task, run.clone(), session))
                })
                .collect()
        };
        let mut minds = self.minds.locked();
        minds.retain(|id, mind| {
            let kept = open.iter().any(|(_, run, _)| run.id == *id);
            if !kept {
                shared.native.guard(&mind.term, false);
            }
            kept
        });
        for (task, run, session) in open {
            let mind = minds.entry(run.id.clone()).or_default();
            mind.born.get_or_insert_with(Instant::now);
            mind.term = session.id.clone();
            (shared.native).guard(&session.id, !task.rules.answers.is_empty());
            if mind.busy {
                continue;
            }
            match shared.native.limited(&session.id) {
                Some(Some(hit)) => {
                    self.stuck(shared, &task, &run, &session, mind, hit);
                    continue;
                }
                // 接着干了
                Some(None) if run.limit.is_some() => {
                    mind.stuck = None;
                    self.edit(&run.id, |run| run.limit = None);
                }
                Some(None) => mind.stuck = None,
                // 刚起来，还没读到记录
                None if run.limit.is_some() => continue,
                None => {}
            }
            self.asked(shared, &task, &run, &session, mind);
        }
    }

    // ---------- 等人回答 ----------

    fn asked(
        &self,
        shared: &Arc<Shared>,
        task: &Task,
        run: &Run,
        session: &Session,
        mind: &mut Mind,
    ) {
        use fr_core::protocol::HookState;
        let pending = shared.native.pending(&session.id);
        let bound = shared.native.bound(&session.id);
        let (id, title) = match &pending {
            Some(pending) => (pending.ask.id.clone(), pending.title.clone()),
            // 读不了对话的只知道在等人；往终端报的还写着等什么
            None if !bound && session.hook_state() == Some(HookState::Asking) => {
                let what = session.told().map(|told| told.msg).unwrap_or_default();
                (format!("{HOOK}{what}"), what)
            }
            None => {
                // 刚换成新程序，还没看清它在不在等人
                let settling = match bound {
                    true => mind.calm.get_or_insert_with(Instant::now).elapsed() < SETTLE,
                    false => mind.born.is_some_and(|at| at.elapsed() < BIND),
                };
                let left = mind.ask.is_empty() && run.deadline.is_some() && settling;
                if !left && (!mind.ask.is_empty() || run.deadline.is_some()) {
                    mind.ask.clear();
                    self.edit(&run.id, Run::heard);
                }
                return;
            }
        };
        if mind.ask != id {
            // 上一个常驻进程就在等的、先只知道在等人后来才看清的，还是那一件
            let first = mind.ask.is_empty() || mind.ask == HOOK;
            let same = title.is_empty() || run.asked.is_empty() || run.asked == title;
            mind.carried = first && same && run.deadline.is_some();
            mind.ask = id;
            mind.since = Some(Instant::now());
            mind.human = false;
            (mind.tries, mind.wait) = (0, 0);
        }
        // 规则改了的重新判
        if mind.rules != task.rules.answers {
            mind.rules = task.rules.answers.clone();
            if std::mem::take(&mut mind.human) {
                mind.since = Some(Instant::now());
                mind.tries = 0;
            }
        }
        if mind.rest.is_some_and(|until| Instant::now() < until) {
            return;
        }
        if !mind.human {
            let verdict = match (&pending, run_cwd(task, run)) {
                (Some(pending), Ok(root)) if mind.tries < TRIES => {
                    judge(&task.rules, &root, pending)
                }
                _ => Verdict::Human,
            };
            match verdict {
                Verdict::Unclear if mind.since.is_some_and(|at| at.elapsed() < LOOK) => return,
                Verdict::Say(said) => {
                    mind.busy = true;
                    self.say(shared, &run.id, &session.id, &mind.ask, *said);
                    return;
                }
                Verdict::Human | Verdict::Unclear => {
                    mind.human = true;
                    shared.native.show_ask(&session.id, &mind.ask);
                }
            }
        }
        self.time(shared, task, run, mind, &title);
    }

    /// 等人回答的时限。
    fn time(&self, shared: &Shared, task: &Task, run: &Run, mind: &mut Mind, title: &str) {
        let (wait, now) = (task.rules.wait, now_secs());
        let left = match (run.deadline, mind.wait) {
            _ if wait == 0 => {
                if run.deadline.is_some() {
                    self.edit(&run.id, Run::heard);
                }
                mind.wait = 0;
                return;
            }
            (Some(at), 0) if mind.carried => Some(at),
            (Some(at), old) if old == wait => Some(at),
            // 改了时限
            (Some(at), old) if old > 0 => Some((at + wait).saturating_sub(old)),
            _ => None,
        };
        mind.wait = wait;
        let deadline = left.unwrap_or(now + wait);
        if now >= deadline {
            let why = tf!("等待确认超过 {time}", time = rules::span(wait));
            self.give_up(shared, &run.id, End::Timeout, why, true);
            return;
        }
        let remind = left.is_some() && !run.reminded && now + task.rules.lead() >= deadline;
        let named = !title.is_empty() && run.asked != title;
        if left.is_none() || run.deadline != left || remind || named {
            self.edit(&run.id, |run| {
                if named || left.is_none() {
                    run.asked = title.to_string();
                }
                run.deadline = Some(deadline);
                run.reminded = remind || left.is_some() && run.reminded;
            });
        }
        if remind {
            (shared.native).task_asks(about(task, &run.id), title);
        }
    }

    /// 替人回答；答上了记进这次运行。
    fn say(&self, shared: &Arc<Shared>, run: &str, term: &str, ask: &str, said: Said) {
        let (shared, id) = (shared.clone(), run.to_string());
        let answer = Answer {
            id: term.to_string(),
            ask: ask.to_string(),
            choice: said.choice,
            message: said.message,
            answers: said.answers,
            ..Answer::default()
        };
        let note = said.note;
        std::thread::spawn(move || {
            let tasks = &shared.tasks;
            let done = shared.native.answer(&answer);
            let mut noted = false;
            if let Some(mind) = tasks.minds.locked().get_mut(&id) {
                mind.busy = false;
                mind.rest = Some(Instant::now() + REST);
                mind.tries += 1;
                noted = std::mem::replace(&mut mind.noted, answer.ask.clone()) == answer.ask;
                if done.is_err() {
                    mind.noted.clear();
                }
            }
            match done {
                Ok(()) if !noted => {
                    tasks.edit(&id, |run| {
                        run.answered.push(note);
                        let over = run.answered.len().saturating_sub(Answered::KEPT);
                        run.answered.drain(..over);
                    });
                }
                Ok(()) => {}
                Err(err) => crate::daemon::log(&format!(
                    "Automatic reply for scheduled task {id} failed: {err:#}"
                )),
            }
        });
    }

    // ---------- 额度用完了 ----------

    fn stuck(
        &self,
        shared: &Arc<Shared>,
        task: &Task,
        run: &Run,
        session: &Arc<Session>,
        mind: &mut Mind,
        hit: Hit,
    ) {
        let now = now_secs();
        if task.rules.quota == Quota::Stop {
            let why = fr_core::agent_view::limit_reached(&hit.which).to_string();
            self.give_up(shared, &run.id, End::Failed, why, false);
            return;
        }
        let first = mind.stuck.is_none();
        let stuck = match &mut mind.stuck {
            Some(stuck) if stuck.item == hit.item => stuck,
            _ => {
                // 上一个常驻进程就在等的，照它查到的
                let known = run.limit.as_ref().filter(|_| first);
                let resets = hit.resets.or(known.and_then(|limit| limit.resets));
                let resets = mind.believe(resets, now);
                mind.stuck = Some(Stuck {
                    item: hit.item,
                    due: resets.map(|at| self.due(at, now)),
                    sent: None,
                    tries: 0,
                });
                let limit = Limited {
                    which: hit.which,
                    resets,
                };
                if run.limit.as_ref() != Some(&limit) {
                    self.edit(&run.id, |run| run.limit = Some(limit));
                }
                if resets.is_none() {
                    mind.busy = true;
                    self.look_up(shared, &run.id, &session.id);
                }
                return;
            }
        };
        match stuck.sent {
            // 记录还没跟上
            Some(at) if at.elapsed() < HEARD => return,
            Some(_) => {
                stuck.sent = None;
                stuck.tries += 1;
            }
            None => {}
        }
        // 输入框里有人写了一半的话：等他
        if stuck.due.is_none_or(|due| now < due) || crate::doze::has_draft(shared, session) {
            return;
        }
        if stuck.tries >= GO_ON {
            let why = tr("额度重置后未能继续").to_string();
            self.give_up(shared, &run.id, End::Failed, why, true);
            return;
        }
        mind.busy = true;
        let (shared, id, term) = (shared.clone(), run.id.clone(), session.id.clone());
        std::thread::spawn(move || {
            let sent = shared.native.go_on(&term);
            if let Err(err) = &sent {
                crate::daemon::log(&format!(
                    "Could not resume after quota reset ({id}): {err:#}"
                ));
            }
            let tasks = &shared.tasks;
            if let Some(mind) = tasks.minds.locked().get_mut(&id) {
                mind.busy = false;
                if let Some(stuck) = &mut mind.stuck {
                    match sent {
                        Ok(()) => stuck.sent = Some(Instant::now()),
                        Err(_) => {
                            stuck.tries += 1;
                            stuck.due = Some(tasks.due(0, now_secs()));
                        }
                    }
                }
            }
        });
    }

    /// `resets` 重置的，什么时候接着跑：晚一点，至少等一会儿。
    fn due(&self, resets: u64, now: u64) -> u64 {
        let lag = self.resume.as_secs();
        (resets + lag).max(now + 2 * lag)
    }

    /// 记录里没写什么时候重置：查额度。
    fn look_up(&self, shared: &Arc<Shared>, run: &str, term: &str) {
        let (shared, id, term) = (shared.clone(), run.to_string(), term.to_string());
        std::thread::spawn(move || {
            let tasks = &shared.tasks;
            let found = shared.native.quota_resets(&term);
            let now = now_secs();
            let mut resets = None;
            if let Some(mind) = tasks.minds.locked().get_mut(&id) {
                mind.busy = false;
                resets = mind.believe(found, now);
                if let Some(stuck) = &mut mind.stuck {
                    stuck.due = Some(resets.map_or(now + HOURLY, |at| tasks.due(at, now)));
                }
            }
            if resets.is_some() {
                tasks.edit(&id, |run| {
                    if let Some(limit) = &mut run.limit {
                        limit.resets = resets;
                    }
                });
            }
        });
    }

    // ---------- 收场 ----------

    /// 不等了：结束这次运行的会话，记成 `end`，报出去；`retry`：照规则再排一次。
    fn give_up(&self, shared: &Shared, id: &str, end: End, why: String, retry: bool) {
        let (task, run) = {
            let mut file = self.file.locked();
            let Some(run) = file.run_mut(id).filter(|run| run.ruled()) else {
                return;
            };
            run.end = Some(end);
            run.reason = why;
            run.skip_rest();
            self.close_run(shared, &mut file, id, true);
            if retry {
                file.owe(id, now_secs());
            }
            file.trim_snaps();
            if self.commit(&file) {
                self.prune_screens(&file);
            }
            let Some(run) = file.runs.iter().find(|run| run.id == id).cloned() else {
                return;
            };
            (file.task(&run.task).cloned(), run)
        };
        self.report(shared, task.as_ref(), &run);
    }

    /// 这次运行停在那里等人（回答一句、批准一样）。
    pub(super) fn asking(&self, shared: &Shared, run: &Run, session: &Session) -> bool {
        use fr_core::protocol::HookState;
        run.ruled()
            && (shared.native.pending(&session.id).is_some()
                || session.hook_state() == Some(HookState::Asking))
    }
}

pub(super) fn about(task: &Task, run: &str) -> fr_core::notice::TaskRef {
    fr_core::notice::TaskRef {
        id: task.id.clone(),
        name: task.name.clone(),
        run: run.to_string(),
    }
}

// ---------- 照规则判断 ----------

enum Verdict {
    Say(Box<Said>),
    /// 看不清问的是什么
    Unclear,
    Human,
}

/// 替人答什么。
struct Said {
    choice: String,
    message: String,
    answers: Vec<Vec<String>>,
    note: Answered,
}

/// `root`：这次运行的目录。
fn judge(rules: &Rules, root: &str, pending: &Asked) -> Verdict {
    let answers = rules.answers.as_slice();
    if answers.is_empty() {
        return Verdict::Human;
    }
    let dir = Path::new(root);
    let (on, asked, judged) = match &pending.what {
        Wanted::Unclear => return Verdict::Unclear,
        Wanted::Question => return reply(answers, &pending.ask.kind),
        Wanted::Command { line, cwd } => {
            let here = cwd.is_empty() || rules::within(dir, cwd);
            let judged = here
                .then(|| rules::command(answers, line, cfg!(windows)))
                .flatten();
            (On::Command, line.clone(), judged)
        }
        Wanted::Edit(files) => {
            let paths: Vec<&str> = (files.iter())
                .flat_map(|file| [file.path.as_str(), file.to.as_str()])
                .filter(|path| !path.is_empty())
                .collect();
            let spots: Option<Vec<rules::Spot>> = (paths.iter())
                .map(|path| rules::spot(dir, dir, path))
                .collect();
            let judged =
                spots.and_then(|spots| rules::edit(answers, &crate::dirs::home_dir(), &spots));
            let shown: Vec<String> = (paths.iter())
                .map(|path| fr_core::agent_view::short_path(path, root))
                .collect();
            (On::Edit, shown.join("\n"), judged)
        }
        Wanted::Web(url) => (On::Web, url.clone(), rules::web(answers, url)),
    };
    let (Some(judged), AskKind::Approve { choices, .. }) = (judged, &pending.ask.kind) else {
        return Verdict::Human;
    };
    // 只选「这一次」：记住的会管到别的命令、别的会话
    let pick = |kind: ChoiceKind| choices.iter().find(|choice| choice.kind == kind);
    let choice = match judged.allow {
        true => pick(ChoiceKind::Allow),
        false => pick(ChoiceKind::Deny).or_else(|| pick(ChoiceKind::Abort)),
    };
    let Some(choice) = choice else {
        return Verdict::Human;
    };
    let by: Vec<Rule> = judged.by.iter().map(|at| answers[*at].clone()).collect();
    let r#do = if judged.allow { Do::Allow } else { Do::Deny };
    let message = match judged.allow {
        true => String::new(),
        false => (by.iter())
            .find(|rule| rule.r#do == Do::Deny && !rule.text.is_empty())
            .map_or_else(|| rules::refusal().to_string(), |rule| rule.text.clone()),
    };
    Verdict::Say(Box::new(Said {
        choice: choice.id.clone(),
        message,
        answers: Vec::new(),
        note: Answered::new(now_secs(), on, &asked, r#do, by),
    }))
}

/// 提问：每个问题都有规则才答。
fn reply(rules: &[Rule], kind: &AskKind) -> Verdict {
    let AskKind::Question { questions } = kind else {
        return Verdict::Human;
    };
    let mut answers = Vec::new();
    let mut by: Vec<Rule> = Vec::new();
    for question in questions {
        let Some(at) = rules::question(rules, &question.text) else {
            return Verdict::Human;
        };
        let rule = &rules[at];
        let same = |label: &str| label.trim() == rule.text;
        let text = match rule.r#do {
            Do::First => question.options.first().map(|option| &option.label),
            _ => (question.options.iter())
                .map(|option| &option.label)
                .find(|label| same(label))
                .or(question.other.then_some(&rule.text)),
        };
        let Some(text) = text else {
            return Verdict::Human;
        };
        answers.push(vec![text.clone()]);
        if !by.contains(rule) {
            by.push(rule.clone());
        }
    }
    let Some(first) = by.first() else {
        return Verdict::Human;
    };
    let asked: Vec<&str> = questions.iter().map(|one| one.text.as_str()).collect();
    let mut note = Answered::new(
        now_secs(),
        On::Question,
        &asked.join("\n"),
        first.r#do,
        by.clone(),
    );
    note.text = answers.concat().join("\n");
    Verdict::Say(Box::new(Said {
        choice: String::new(),
        message: String::new(),
        answers,
        note,
    }))
}

#[cfg(test)]
#[path = "mind_tests.rs"]
mod tests;
