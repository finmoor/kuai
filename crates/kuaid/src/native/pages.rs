//! 插件的页面、面板（`plugin.view.*`）：打开一个就一直占着一个请求（[`Native::open_view`]），内容和之后的
//! 变化都从它那里来，关了就告诉插件（`view.close`）。
//!
//! 插件退出了的，把它起起来、照原来的 `key` 再开（带 `again`），几次都不成才算打不开。终端不用：程序是
//! kuaid 起的，插件不在了它接着跑。
//!
//! 插件的回答和 `view.changed` 都由读它的那个线程照来的先后放进 [`Mail`]，占着请求的线程再取出来收拾
//! （[`tidy`]）、合进现在的一份、发给客户端：回答了马上又说变了的，不会倒过来盖住新的。

mod tidy;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::form;
use fr_core::i18n::tr;
use fr_core::offers::What;
use fr_core::plugins::{Outcome, Target};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_core::view::{ActionAsk, Chunk, Content, OpenAsk, SelectAsk, Shape, State, Terminal};
use fr_plugin::proto::{TerminalPlan, ViewAction, ViewClose, ViewOpen, ViewSelect};
use fr_plugin::rpc::{Heard, RpcError};
use serde_json::{Map, Value};

use super::Native;
use super::caller::{self, Caller};
use super::connects::find_program;
use super::open::Held;
use super::points::failed;
use super::running::{Running, exited};
use crate::sync::{CondvarExt as _, LockExt as _};
use crate::term::{Size, ViewTerm};

/// 两块之间至少隔这么久：插件一秒说几百次变了，合成几块
const GAP: Duration = Duration::from_millis(100);
/// 没变化时隔这么久看一眼插件还在不在
const LOOK: Duration = Duration::from_millis(300);
/// 隔这么久看一次代理变没变，开发模式的还看目录
const RELOAD: Duration = Duration::from_secs(1);
/// 插件退出了，第几次再开之前先等多久；都不成就算打不开
const RETRY: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_secs(1),
    Duration::from_secs(3),
];
/// 开着这么久没退出过的，再退出从头数
const STEADY: Duration = Duration::from_secs(30);
/// 点了左栏一项，最多等这么久看到换好的内容
const SEEN: Duration = Duration::from_secs(5);

/// 插件说的，等着取。
#[derive(Default)]
pub struct Mail {
    inside: Mutex<Letters>,
    came: Condvar,
}

#[derive(Default)]
struct Letters {
    /// 变了的几样，后来的盖住先来的
    raw: Map<String, Value>,
    /// 里面有整份的（`view.open` 的回答）
    whole: bool,
    /// 放过几次、取到第几次、发给客户端到第几次
    put: u64,
    seen: u64,
}

impl Mail {
    fn put(&self, value: &Value, whole: bool) -> u64 {
        let mut letters = self.inside.locked();
        if whole {
            letters.raw.clear();
            letters.whole = true;
        }
        for (key, value) in value.as_object().into_iter().flatten() {
            letters.raw.insert(key.clone(), value.clone());
        }
        letters.put += 1;
        self.came.notify_all();
        letters.put
    }

    /// 插件说变了。
    pub fn changed(&self, value: Value) {
        self.put(&value, false);
    }

    /// 取走现在的；没有就等，最多 `limit`。回的是放到第几次。
    fn take(&self, limit: Duration) -> Option<(Map<String, Value>, bool, u64)> {
        let mut letters = self.inside.locked();
        if letters.raw.is_empty() && !letters.whole {
            letters = self.came.wait_timeout_locked(letters, limit).0;
        }
        if letters.raw.is_empty() && !letters.whole {
            return None;
        }
        let raw = std::mem::take(&mut letters.raw);
        Some((raw, std::mem::take(&mut letters.whole), letters.put))
    }

    /// 到第 `put` 次的都发出去了。
    fn sent(&self, put: u64) {
        self.inside.locked().seen = put;
        self.came.notify_all();
    }

    /// 放到第几次了。
    fn count(&self) -> u64 {
        self.inside.locked().put
    }

    /// 等第 `put` 次的发出去。
    fn wait(&self, put: u64, limit: Duration) {
        let until = Instant::now() + limit;
        let mut letters = self.inside.locked();
        while letters.seen < put {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            letters = self.came.wait_timeout_locked(letters, left).0;
        }
    }
}

/// 开着的一个：选、点的请求照 `key` 找到它。
struct Page {
    plugin: String,
    /// 面板对着的会话；页面是空的
    session: String,
    mail: Arc<Mail>,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    content: Content,
    state: State,
    attempt: u32,
    /// 开在哪个进程里；正在重新起的没有
    running: Option<Arc<Running>>,
}

impl Page {
    /// 现在的整份。
    fn whole(&self, view: &str) -> Chunk {
        let now = self.now.locked();
        Chunk {
            view: view.to_string(),
            state: now.state,
            attempt: now.attempt,
            content: Some(now.content.clone()),
            changed: None,
        }
    }

    fn running(&self) -> Result<Arc<Running>> {
        (self.now.locked().running.clone())
            .filter(|running| running.alive())
            .ok_or_else(|| {
                ApiError::new(ErrorCode::Failed, tr("插件正在重新启动，请稍后重试")).into()
            })
    }
}

#[derive(Default)]
pub struct Pages(Mutex<HashMap<String, Arc<Page>>>);

impl Pages {
    fn find(&self, view: &str) -> Result<Arc<Page>> {
        (self.0.locked().get(view).cloned())
            .ok_or_else(|| ApiError::not_found(tr("页面已关闭")).into())
    }
}

/// 打开着；丢掉就是关：告诉插件，页面里的终端也结束。
struct Opened<'a> {
    native: &'a Native,
    held: Held,
    page: Arc<Page>,
    terminal: Option<ViewTerm>,
    /// 发过 `view.open` 的那个进程
    told: Option<Arc<Running>>,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        let key = &self.held.key;
        self.native.0.pages.0.locked().remove(key);
        // 还在等的别等了
        self.page.mail.sent(u64::MAX);
        if let Some(running) = self.told.take() {
            running.deliver(key, None);
            running.notify("view.close", ViewClose { key: key.clone() });
        }
    }
}

/// 一块交给客户端：这一块，和发得慢、前面的还没发出去时换成的整份。
pub type Show<'a> = dyn FnMut(Chunk, &dyn Fn() -> Chunk) + 'a;

impl Native {
    /// 会话 `session` 当命令、面板对着的对象：名字、目录、里面的程序照会话列表的填。
    pub fn target(&self, session: &str) -> Result<Target> {
        let gone = || ApiError::not_found(tr("未找到终端会话（可能已结束）"));
        let terms = self.0.terms.get().ok_or_else(gone)?;
        let info = (terms.sessions().into_iter())
            .find(|info| info.term == session)
            .ok_or_else(gone)?;
        let program = (info.talk.as_ref())
            .map(|talk| talk.agent)
            .or_else(|| info.slept.as_ref().and_then(|slept| slept.talk()))
            .map(|agent| agent.id.to_string());
        Ok(Target {
            kind: "session".into(),
            session: session.to_string(),
            name: fr_core::session_name::shown(&info),
            program: program.unwrap_or_default(),
            path: info.cwd,
            ..Target::default()
        })
    }

    /// `plugin.view.open`：打开，内容和变化一块块交给 `show`，`stopped` 说不看了才返回。打不开、插件反复
    /// 退出、停用了是 Err。
    pub fn open_view(
        &self,
        ask: OpenAsk,
        stopped: &dyn Fn() -> bool,
        show: &mut Show<'_>,
    ) -> Result<()> {
        let plugins = &self.0.plugins;
        let (kind, key) = match (ask.page.as_str(), ask.panel.as_str()) {
            (page, "") => ("page", page),
            ("", panel) => ("panel", panel),
            _ => ("", ""),
        };
        let offer = (key.split_once('/'))
            .and_then(|(plugin, id)| plugins.offer(plugin, kind, id))
            .ok_or_else(|| match (kind, key.split_once('/')) {
                ("panel", Some(_)) => ApiError::not_found(tr("未找到此面板")),
                _ => ApiError::not_found(tr("未找到此页面")),
            })?;
        let target = match &offer.what {
            What::Panel { .. } => {
                Some(self.target(ask.target.as_ref().map_or("", |target| &target.session))?)
            }
            _ => None,
        };
        let held = plugins.opens.add(&offer.plugin, kind, offer.shown());
        let page = Arc::new(Page {
            plugin: offer.plugin.clone(),
            session: (target.as_ref()).map_or(String::new(), |target| target.session.clone()),
            mail: Arc::default(),
            now: Mutex::default(),
        });
        (self.0.pages.0.locked()).insert(held.key.clone(), page.clone());
        let mut opened = Opened {
            native: self,
            held,
            page,
            terminal: None,
            told: None,
        };
        let mut open = ViewOpen {
            key: opened.held.key.clone(),
            target,
            item: ask.item,
            ..ViewOpen::default()
        };
        match kind {
            "panel" => open.panel = offer.id.clone(),
            _ => open.page = offer.id.clone(),
        }
        let size = match (ask.cols, ask.rows) {
            (0, _) | (_, 0) => Size::new(80, 24),
            (cols, rows) => Size::new(cols, rows),
        };
        self.start_view(&mut opened, &open, size)?;
        show(opened.page.whole(&open.key), &|| {
            opened.page.whole(&open.key)
        });
        open.again = true;
        // 之后重开都不是他点的，不弹出来问
        let _caller = caller::scoped(caller::current().map(Caller::silent));
        let mut since = Instant::now();
        let mut tries = 0;
        loop {
            match self.watch_view(&mut opened, stopped, show) {
                Left::Closed => return Ok(()),
                // 改了代理、开发模式改了文件：不算退出
                Left::Reload => tries = 0,
                Left::Quit => {
                    if since.elapsed() >= STEADY {
                        tries = 0;
                    }
                    if tries >= RETRY.len() {
                        return Err(failed(&offer.plugin, "page")(exited()).into());
                    }
                }
            }
            loop {
                let wait = Instant::now() + RETRY[tries.min(RETRY.len() - 1)];
                tries += 1;
                {
                    let mut now = opened.page.now.locked();
                    now.running = None;
                    now.state = State::Restarting;
                    now.attempt = tries as u32;
                    open.item = now.content.item.clone();
                }
                opened.held.lost();
                let restarting = Chunk {
                    content: None,
                    ..opened.page.whole(&open.key)
                };
                show(restarting, &|| opened.page.whole(&open.key));
                while Instant::now() < wait && !stopped() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if stopped() {
                    return Ok(());
                }
                match self.start_view(&mut opened, &open, size) {
                    Ok(()) => break,
                    // 停用了、卸了、文件变了要重新确认、要更新 kuaid：再试也一样
                    Err(err)
                        if tries >= RETRY.len()
                            || plugins.closing()
                            || plugins.offer(&offer.plugin, kind, &offer.id).is_none() =>
                    {
                        return Err(err);
                    }
                    Err(_) => {}
                }
            }
            show(opened.page.whole(&open.key), &|| {
                opened.page.whole(&open.key)
            });
            since = Instant::now();
        }
    }

    /// 把插件起起来、发 `view.open`，收下它回的内容。
    fn start_view(&self, opened: &mut Opened<'_>, open: &ViewOpen, size: Size) -> Result<()> {
        let (key, page) = (open.key.as_str(), opened.page.clone());
        let not_open = failed(&page.plugin, "page");
        let running = (self.0.plugins.get(&page.plugin)).map_err(&not_open)?;
        // 它可能还没回答就说变了
        running.deliver(key, Some(page.mail.clone()));
        opened.told = Some(running.clone());
        let mail = page.mail.clone();
        let heard: Heard = Box::new(move |answer| {
            mail.put(answer, true);
        });
        let _: Value = (running.call_open("view.open", open, ("view.close", key), Some(heard)))
            .map_err(&not_open)?;
        opened.held.opened(&running);
        let Some((raw, _, put)) = page.mail.take(Duration::ZERO) else {
            return Err(not_open(RpcError::other("没有内容").en("No content")).into());
        };
        let done = tidy::tidy(raw);
        note(&running, &done.faults);
        let mut content = Content::default();
        content.take(done.changed);
        match (&content.web, done.terminal) {
            (Some(web), _) => {
                let web = web.clone();
                (opened.held.web(web)).map_err(|said| not_open(RpcError::other(said)))?;
            }
            (None, Some(plan)) => {
                let term = self.view_term(&page.plugin, plan, size)?;
                content = Content {
                    title: content.title,
                    terminal: Some(Terminal {
                        term: term.id().to_string(),
                    }),
                    ..Content::default()
                };
                opened.terminal = Some(term);
            }
            (None, None) => opened.held.no_web(),
        }
        *page.now.locked() = Now {
            content,
            state: State::Up,
            attempt: 0,
            running: Some(running),
        };
        page.mail.sent(put);
        Ok(())
    }

    fn view_term(&self, plugin: &str, mut plan: TerminalPlan, size: Size) -> Result<ViewTerm> {
        if plan.argv.first().is_none_or(|program| program.is_empty()) {
            let empty = tf!("插件「{name}」未给出要运行的程序", name = plugin);
            return Err(ApiError::new(ErrorCode::Failed, empty).into());
        }
        find_program(&mut plan)?;
        let cwd = match plan.cwd.is_empty() {
            true => crate::dirs::home(),
            false => plan.cwd,
        };
        let terms = (self.0.terms.get())
            .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, tr("无法打开终端")))?;
        terms.open_view(plan.argv, plan.env.into_iter().collect(), cwd, size)
    }

    /// 把变化一块块交出去，到不看了、插件退出了为止。
    fn watch_view(
        &self,
        opened: &mut Opened<'_>,
        stopped: &dyn Fn() -> bool,
        show: &mut Show<'_>,
    ) -> Left {
        let (page, key) = (opened.page.clone(), opened.held.key.clone());
        let mut looked = Instant::now();
        loop {
            if stopped() {
                return Left::Closed;
            }
            let running = page.now.locked().running.clone();
            let alive = running.as_ref().is_some_and(|running| running.alive());
            // 终端是 kuaid 起的，不跟着插件走
            if !alive && opened.terminal.is_none() {
                return Left::Quit;
            }
            if looked.elapsed() >= RELOAD
                && let Some(running) =
                    (running.as_ref()).filter(|one| alive && (!one.stamp.is_empty() || one.dated()))
            {
                looked = Instant::now();
                let now = self.0.plugins.get(&page.plugin);
                if now.map_or(true, |now| now.instance != running.instance)
                    && opened.terminal.is_none()
                {
                    return Left::Reload;
                }
            }
            let Some((raw, _, put)) = page.mail.take(LOOK) else {
                continue;
            };
            let done = tidy::tidy(raw);
            if let Some(running) = &running {
                note(running, &done.faults);
            }
            let mut changed = done.changed;
            if opened.terminal.is_some() {
                changed = fr_core::view::Changed {
                    title: changed.title,
                    ..Default::default()
                };
            }
            if !changed.is_empty() {
                let other = {
                    let mut now = page.now.locked();
                    let was = now.content.web.is_some();
                    now.content.take(changed.clone());
                    match &now.content.web {
                        Some(web) => drop(opened.held.web(web.clone())),
                        None if was => opened.held.no_web(),
                        None => {}
                    }
                    was != now.content.web.is_some()
                };
                // 几块换成了网页、网页换成了几块：给整份
                let chunk = match other {
                    true => page.whole(&key),
                    false => Chunk {
                        content: None,
                        changed: Some(changed),
                        ..page.whole(&key)
                    },
                };
                show(chunk, &|| page.whole(&key));
            }
            page.mail.sent(put);
            std::thread::sleep(GAP);
        }
    }

    /// `plugin.view.select`：换成的内容经 [`Self::open_view`] 那个请求发出去了才返回。
    pub fn select_view(&self, ask: &SelectAsk) -> Result<()> {
        let page = self.0.pages.find(&ask.view)?;
        let running = page.running()?;
        let select = ViewSelect {
            key: ask.view.clone(),
            item: ask.item.clone(),
        };
        let put = Arc::new(AtomicU64::new(0));
        let (mail, told, item) = (page.mail.clone(), put.clone(), ask.item.clone());
        let _: Value = (running.call_heard("view.select", &select, move |answer| {
            // 选着哪一项不用插件说；它说了别的照它的
            let mut answer = answer.as_object().cloned().unwrap_or_default();
            answer.entry("item").or_insert_with(|| Value::from(item));
            told.store(mail.put(&Value::Object(answer), false), Ordering::Release);
        }))
        .map_err(failed(&page.plugin, "page"))?;
        page.mail.wait(put.load(Ordering::Acquire), SEEN);
        Ok(())
    }

    /// `plugin.view.action`。
    pub fn act_view(&self, ask: ActionAsk) -> Result<Outcome> {
        let page = self.0.pages.find(&ask.view)?;
        let running = page.running()?;
        let (fields, chosen) = {
            let now = page.now.locked();
            let fields = (now.content.form(&ask.action)).and_then(|block| match &block.what {
                Shape::Form { fields, set, .. } => Some((fields.clone(), set.clone())),
                _ => None,
            });
            (fields, now.content.item.clone())
        };
        let values = match fields {
            Some((mut fields, set)) => {
                // 填过的密码空着是不改
                for field in &mut fields {
                    if field.kind == form::Kind::Secret && set.contains(&field.id) {
                        field.required = false;
                    }
                }
                let values = form::filled(&fields, &ask.values);
                form::check(&fields, &values)
                    .map_err(|said| ApiError::new(ErrorCode::BadRequest, said))?;
                let values = (self.0.plugins.reveal(&fields, values))
                    .map_err(failed(&page.plugin, "page"))?;
                running.hide(&fields, &values);
                values
            }
            None if ask.values.is_empty() => form::Values::new(),
            None => return Err(ApiError::new(ErrorCode::BadRequest, tr("未找到此表单")).into()),
        };
        let action = ViewAction {
            key: ask.view,
            action: ask.action,
            item: match ask.item.is_empty() {
                true => chosen,
                false => ask.item,
            },
            values,
            by: Default::default(),
        };
        let put = Arc::new(AtomicU64::new(0));
        let (mail, told) = (page.mail.clone(), put.clone());
        let done: Outcome = (running.call_heard("view.action", &action, move |_| {
            told.store(mail.count(), Ordering::Release);
        }))
        .map_err(failed(&page.plugin, "page"))?;
        // 做这件事时说过变了的，先发出去：回答到了，画着的已经是新的
        page.mail.wait(put.load(Ordering::Acquire), SEEN);
        self.finish(done, &page.session)
    }
}

/// 为什么不接着看了。
enum Left {
    Closed,
    Quit,
    Reload,
}

/// 插件写得不对的记进日志。
fn note(running: &Running, faults: &[String]) {
    for fault in faults {
        crate::daemon::log(&format!("Plugin page {}: {fault}", running.label));
        running.note(|| tf!("页面：{fault}", fault = fault.as_str()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 收件处_照来的先后合在一起_发出去了才算看过() {
        let mail = Arc::new(Mail::default());
        assert!(mail.take(Duration::ZERO).is_none());
        // 没回答就说变了的，被整份盖住
        mail.changed(json!({ "title": "早", "item": "a" }));
        mail.put(&json!({ "title": "整份" }), true);
        mail.changed(json!({ "blocks": [] }));
        let (raw, whole, put) = mail.take(Duration::ZERO).unwrap();
        assert!(whole);
        assert_eq!(Value::Object(raw), json!({ "title": "整份", "blocks": [] }));
        let waiting = mail.clone();
        let done = std::thread::spawn(move || {
            let since = Instant::now();
            waiting.wait(put, Duration::from_secs(20));
            since.elapsed()
        });
        std::thread::sleep(Duration::from_millis(50));
        mail.sent(put);
        assert!(done.join().unwrap() < Duration::from_secs(10));
        // 等不到的到时候了也回
        mail.wait(put + 1, Duration::from_millis(1));
    }
}
