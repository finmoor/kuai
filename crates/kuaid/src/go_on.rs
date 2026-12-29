//! 会话因额度用完停下的，重置后替人发一句「继续」。
//!
//! - 开关：主机上的默认（[`fr_core::store::Store::go_on_off`] 的反面），会话里能单独改（[`pick`]），和停在哪一次
//!   上限上一起记在 `crate::names`（[`Held`]）。
//! - 只管看着它停下的（[`Held::live`]）：早就停在那里的（升级以前的、接着以前的对话开的）不动，人在会话里打开
//!   开关才算。
//! - 重置的时刻记录里没写的查额度，查不到的每小时试一次。到点先关掉程序自己开的菜单；输入区里有人写了一半的话就
//!   等着。人自己接着说了的就不用管了。
//! - 在等的不自动休眠（[`waiting`]）。常驻进程、电脑重启以后照记下的接着等，那时休眠着的到点恢复它；人自己休眠的
//!   不动。
//! - 定时任务开的会话不归这里：运行照它自己的规则（`crate::tasks`），步调（[`Stuck`]、[`Rushed`]）是同一套。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::agent::Rest;
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, SleepReason};
use serde::{Deserialize, Serialize};

use crate::conn::Shared;
use crate::native::Hit;
use crate::sync::LockExt as _;
use crate::term::Session;

/// 多久看一遍
const TICK: Duration = Duration::from_secs(1);
/// 停下这么久以内才看到的，也算看着它停下的（秒）
const FRESH: u64 = 600;
/// 不知道什么时候重置的，隔这么久试一次；重置时刻已经过了、不等就接着跑的也不比这勤
const HOURLY: u64 = 3600;
/// 发了「继续」，这么久还没见它接着说的再发一次
const HEARD: Duration = Duration::from_secs(120);
/// 发几次「继续」都不成的，不再试
const GO_ON: u32 = 10;

/// 记下的：会话停在哪次用量上限上，替不替人继续。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// 记录里的哪一条；没停着是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets: Option<u64>,
    /// 看着它停下的，或者人打开了开关
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live: bool,
    /// 人在这个会话里选的；None 照主机上的默认
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<bool>,
}

impl Held {
    pub fn is_empty(&self) -> bool {
        *self == Held::default()
    }

    /// 到点要继续。`default`：主机上的开关。
    fn on(&self, default: bool) -> bool {
        !self.item.is_empty() && self.live && self.pick.unwrap_or(default)
    }
}

/// 停在用量上限上，什么时候发「继续」。
pub(crate) struct Stuck {
    /// 记录里的哪一条
    pub item: String,
    /// 到这时发（1970 年以来的秒数）；还在查是 None
    due: Option<u64>,
    sent: Option<Instant>,
    tries: u32,
}

/// [`Stuck::next`] 的结果。
pub(crate) enum Next {
    Wait,
    Go,
    /// 试了几次都不成
    Spent,
}

impl Stuck {
    pub fn new(item: String, due: Option<u64>) -> Stuck {
        Stuck {
            item,
            due,
            sent: None,
            tries: 0,
        }
    }

    /// 查到了什么时候重置：到 `due` 发；没查到的（None）过一小时试。
    pub fn found(&mut self, due: Option<u64>, now: u64) {
        self.due = Some(due.unwrap_or(now + HOURLY));
    }

    pub fn next(&mut self, now: u64) -> Next {
        match self.sent {
            // 记录还没跟上
            Some(at) if at.elapsed() < HEARD => return Next::Wait,
            Some(_) => {
                self.sent = None;
                self.tries += 1;
            }
            None => {}
        }
        match self.due {
            Some(due) if now >= due && self.tries >= GO_ON => Next::Spent,
            Some(due) if now >= due => Next::Go,
            _ => Next::Wait,
        }
    }

    /// 发出去了；没发成的（`again`）到那时再试。
    pub fn went(&mut self, again: Option<u64>) {
        match again {
            None => self.sent = Some(Instant::now()),
            Some(due) => {
                self.tries += 1;
                self.due = Some(due);
            }
        }
    }
}

/// 最近一次没等就接着跑的时候（1970 年以来的秒数）。
#[derive(Default)]
pub(crate) struct Rushed(Option<u64>);

impl Rushed {
    /// 查到的重置时刻 `resets` 信不信。已经过了的就是已经重置了，信：马上接着跑；刚这样跑过、又说用完了的
    /// 不信（查到的是旧的）。
    pub fn believe(&mut self, resets: Option<u64>, now: u64) -> Option<u64> {
        let at = resets?;
        if at <= now {
            if self.0.is_some_and(|last| now < last + HOURLY) {
                return None;
            }
            self.0 = Some(now);
        }
        Some(at)
    }
}

/// 一个会话现在等着什么。
#[derive(Default)]
struct Wait {
    stuck: Option<Stuck>,
    rushed: Rushed,
    /// 另起的线程在查额度、在发「继续」
    busy: bool,
    /// 上一遍看时没停在上限上
    calm: bool,
    /// 不知道什么时候重置、接连试了几次
    blind: u32,
}

/// 各会话现在等着什么，按终端的编号。
#[derive(Default)]
pub struct GoOns(Mutex<HashMap<String, Wait>>);

/// 起一直看着的线程（常驻进程启动时）。
pub fn start(shared: &Arc<Shared>) {
    let weak = Arc::downgrade(shared);
    let _ = std::thread::Builder::new()
        .name("kuaid-go-on".into())
        .spawn(move || {
            loop {
                std::thread::sleep(TICK);
                match weak.upgrade() {
                    Some(shared) => step(&shared),
                    None => return,
                }
            }
        });
}

/// 会话 `session` 在等额度重置，到点要接着跑。
pub(crate) fn waiting(shared: &Shared, session: &Session) -> bool {
    (shared.terms.names())
        .held(&session.id, session.created_at())
        .on(!shared.workspaces.get().go_on_off)
}

/// `chat.go_on`：会话 `term` 额度重置后替不替人继续。
pub(crate) fn pick(shared: &Arc<Shared>, term: &str, on: bool) -> Result<()> {
    let session = (shared.terms.get(term)).ok_or_else(|| ApiError::not_found(tr("会话已结束")))?;
    let (names, created) = (shared.terms.names(), session.created_at());
    let mut held = names.held(term, created);
    // 选的和默认一样：照默认，以后跟着它变
    held.pick = (on == shared.workspaces.get().go_on_off).then_some(on);
    held.live |= on && !held.item.is_empty();
    names.hold(term, created, held);
    if let Some(wait) = shared.go_on.0.locked().get_mut(term) {
        wait.blind = 0;
        wait.stuck.take_if(|_| !wait.busy);
    }
    step(shared);
    Ok(())
}

/// 看一遍全部会话。
pub(crate) fn step(shared: &Arc<Shared>) {
    if shared.terms.opens_held() {
        return;
    }
    let default = !shared.workspaces.get().go_on_off;
    let sessions = shared.terms.all();
    let mut waits = shared.go_on.0.locked();
    waits.retain(|id, _| sessions.iter().any(|session| session.id == *id));
    for session in &sessions {
        let wait = waits.entry(session.id.clone()).or_default();
        look(shared, session, wait, default);
    }
}

fn look(shared: &Arc<Shared>, session: &Arc<Session>, wait: &mut Wait, default: bool) {
    if session.ssh.is_some() || session.discarded() {
        return;
    }
    if session.asleep().is_some() {
        return dormant(shared, session, wait, default);
    }
    let (names, id) = (shared.terms.names(), session.id.as_str());
    let hit = match shared.native.limited(id) {
        // 没连着对话，或者刚起来、还没读到记录
        None => return,
        Some(hit) => hit.filter(|_| !shared.tasks.owns(session)),
    };
    let Some(hit) = hit else {
        (wait.calm, wait.stuck) = (true, None);
        let pick = names.held(id, session.created_at()).pick;
        let held = Held {
            pick,
            ..Held::default()
        };
        names.hold(id, session.created_at(), held);
        shared.native.rest(id, None);
        return;
    };
    let now = now_secs();
    let held = match names.held(id, session.created_at()) {
        held if held.item == hit.item => held,
        old => {
            let fresh = std::mem::take(&mut wait.calm) || now < hit.at + FRESH;
            let held = first(old, hit, fresh && wait.blind < GO_ON, now, &mut wait.rushed);
            wait.stuck = None;
            names.hold(id, session.created_at(), held.clone());
            held
        }
    };
    let on = held.on(default);
    let rest = Rest {
        item: held.item.clone(),
        on,
        at: held.resets,
    };
    shared.native.rest(id, Some(rest));
    if wait.busy {
        return;
    }
    if !on {
        wait.stuck = None;
        return;
    }
    let Some(stuck) = &mut wait.stuck else {
        let due = held.resets.map(|at| shared.tasks.due(at, now));
        wait.stuck = Some(Stuck::new(held.item, due));
        if due.is_none() {
            wait.busy = true;
            look_up(shared, session);
        }
        return;
    };
    match stuck.next(now) {
        Next::Wait => {}
        // 输入框里有人写了一半的话：等他
        _ if crate::doze::has_draft(shared, session) => {}
        Next::Spent => give_up(shared, session),
        Next::Go => {
            wait.blind = match held.resets {
                Some(_) => 0,
                None => wait.blind + 1,
            };
            wait.busy = true;
            go(shared, session, held.item);
        }
    }
}

/// 头一次看到停在 `hit` 上：要记的。
fn first(old: Held, hit: Hit, live: bool, now: u64, rushed: &mut Rushed) -> Held {
    Held {
        resets: match live {
            true => rushed.believe(hit.resets, now),
            false => hit.resets,
        },
        item: hit.item,
        live,
        pick: old.pick,
    }
}

/// 休眠着的：电脑、常驻进程重启以前就在等的，到点恢复它，把「继续」交给它。
fn dormant(shared: &Arc<Shared>, session: &Session, wait: &mut Wait, default: bool) {
    let restarted = (session.asleep()).is_some_and(|asleep| {
        asleep.plan.reason == SleepReason::Restart && asleep.next().is_none()
    });
    let held = (shared.terms.names()).held(&session.id, session.created_at());
    let Some(resets) = held.resets.filter(|_| restarted && held.on(default)) else {
        return;
    };
    let now = now_secs();
    let stuck = (wait.stuck).get_or_insert_with(|| {
        let due = shared.tasks.due(resets, now);
        Stuck::new(held.item, Some(due))
    });
    match stuck.next(now) {
        Next::Wait => {}
        Next::Spent => give_up(shared, session),
        Next::Go => {
            crate::daemon::log(&format!(
                "Resuming terminal {} after quota reset",
                session.id
            ));
            stuck.went(None);
            session.send(tr("继续"), false, true);
        }
    }
}

/// 查额度什么时候重置。
fn look_up(shared: &Arc<Shared>, session: &Arc<Session>) {
    let (shared, session) = (shared.clone(), session.clone());
    std::thread::spawn(move || {
        let found = shared.native.quota_resets(&session.id);
        let now = now_secs();
        let mut waits = shared.go_on.0.locked();
        let Some(wait) = waits.get_mut(&session.id) else {
            return;
        };
        wait.busy = false;
        let resets = wait.rushed.believe(found, now);
        let Some(stuck) = &mut wait.stuck else {
            return;
        };
        stuck.found(resets.map(|at| shared.tasks.due(at, now)), now);
        let (names, created) = (shared.terms.names(), session.created_at());
        let held = names.held(&session.id, created);
        if held.item == stuck.item {
            names.hold(&session.id, created, Held { resets, ..held });
        }
    });
}

/// 发「继续」。
fn go(shared: &Arc<Shared>, session: &Arc<Session>, item: String) {
    let (shared, session) = (shared.clone(), session.clone());
    std::thread::spawn(move || {
        let term = &session.id;
        let sent = {
            // 做到一半不换程序
            let _writing = shared.terms.starts().writing();
            // 这一会儿人自己接着说了、关了开关的不发
            let still = matches!(shared.native.limited(term), Some(Some(hit)) if hit.item == item)
                && waiting(&shared, &session);
            still.then(|| shared.native.go_on(term))
        };
        match &sent {
            Some(Ok(())) => {
                crate::daemon::log(&format!("Continued terminal {term} after quota reset"))
            }
            Some(Err(err)) => crate::daemon::log(&format!(
                "Could not continue terminal {term} after quota reset: {err:#}"
            )),
            None => {}
        }
        if let Some(wait) = shared.go_on.0.locked().get_mut(term) {
            wait.busy = false;
            if let (Some(stuck), Some(sent)) = (&mut wait.stuck, sent) {
                let again = || shared.tasks.due(0, now_secs());
                stuck.went(sent.is_err().then(again));
            }
        }
    });
}

/// 试了几次都不成：开关关上，不再试。
fn give_up(shared: &Shared, session: &Session) {
    crate::daemon::log(&format!(
        "Giving up on continuing terminal {} after quota reset",
        session.id
    ));
    let (names, created) = (shared.terms.names(), session.created_at());
    let held = names.held(&session.id, created);
    names.hold(
        &session.id,
        created,
        Held {
            live: false,
            ..held
        },
    );
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(item: &str, resets: Option<u64>) -> Hit {
        Hit {
            item: item.into(),
            which: String::new(),
            resets,
            at: 1000,
        }
    }

    #[test]
    fn 照主机的默认_会话里选过的照选的_早就停着的不动() {
        let mut rushed = Rushed::default();
        let live = first(
            Held::default(),
            hit("e1", Some(5000)),
            true,
            1000,
            &mut rushed,
        );
        assert!(live.on(true) && !live.on(false));
        let picked = |pick| Held {
            pick: Some(pick),
            ..live.clone()
        };
        assert!(picked(true).on(false) && !picked(false).on(true));
        // 又停了一次：选过的留着
        let again = first(picked(true), hit("e2", None), true, 1000, &mut rushed);
        assert_eq!((again.item.as_str(), again.pick), ("e2", Some(true)));
        let stale = first(
            Held::default(),
            hit("e1", Some(5000)),
            false,
            9000,
            &mut rushed,
        );
        assert!(!stale.on(true));
        assert_eq!(stale.resets, Some(5000));
        // 没停着的
        let none = Held {
            pick: Some(true),
            ..Held::default()
        };
        assert!(!none.on(true) && !none.is_empty());
    }

    #[test]
    fn 到点才发_发了等一阵_几次不成就算了() {
        let mut stuck = Stuck::new("e1".into(), None);
        assert!(matches!(stuck.next(1000), Next::Wait));
        stuck.found(None, 1000);
        assert!(matches!(stuck.next(1000 + HOURLY - 1), Next::Wait));
        assert!(matches!(stuck.next(1000 + HOURLY), Next::Go));
        stuck.went(None);
        assert!(matches!(stuck.next(9000), Next::Wait));
        stuck.sent = None;
        for _ in 0..GO_ON {
            assert!(matches!(stuck.next(9000), Next::Go));
            stuck.went(Some(9000));
        }
        assert!(matches!(stuck.next(9000), Next::Spent));
    }

    #[test]
    fn 已经过了的重置时刻_一小时只信一次() {
        let mut rushed = Rushed::default();
        assert_eq!(rushed.believe(None, 1000), None);
        assert_eq!(rushed.believe(Some(2000), 1000), Some(2000));
        assert_eq!(rushed.believe(Some(900), 1000), Some(900));
        assert_eq!(rushed.believe(Some(900), 1500), None);
        // 还没到的照等
        assert_eq!(rushed.believe(Some(2000), 1500), Some(2000));
        assert_eq!(rushed.believe(Some(900), 1000 + HOURLY), Some(900));
    }
}
