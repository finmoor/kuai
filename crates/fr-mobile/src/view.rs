//! 手机上开着的一个插件页面、会话的一个面板（`plugin.view.open`：一直不结束，内容一变就来一块）。画什么由公用层
//! 算好（[`fr_front::view`]，和网页端、电脑版同一套），整份推给界面（[`ViewListener`]）；左栏的选择、按钮、
//! 表单经 [`ViewHandle`] 交给插件。
//!
//! 断线的重连上再开，接着看原来那一项。切到后台过一会儿（[`LINGER`]）才放下：去别的 App 复制一段字就回来
//! 的，插件那边开着的不动。内容是终端的不放下，放下就把里面的程序结束了。

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use fr_channel::{Connection, Samples};
use fr_core::i18n::tr;
use fr_core::plugins::{Plugins, Target, method};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::view::{ActionAsk, Chunk, OpenAsk};
use fr_front::view::{Drawn, Open, ViewBlocked, blocked};
use futures::StreamExt as _;
use serde_json::json;

use crate::app::{Core, CoreError, Inner};
use crate::ssh::runtime;
use crate::work::{Job, WorkDone};

/// 内容变了以后最多攒这么久再交给界面
const FRAME: Duration = Duration::from_millis(50);
/// 切到后台这么久才放下
const LINGER: Duration = Duration::from_secs(120);

/// 打开哪一个：`key` 是 `插件/编号`。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum ViewWhat {
    Page {
        key: String,
    },
    /// 会话 `session` 的面板
    Panel {
        key: String,
        session: String,
    },
}

impl ViewWhat {
    /// 界面上写是哪个插件的；随 Kuai 提供的是空的，不写。
    fn by(&self) -> &str {
        let (ViewWhat::Page { key } | ViewWhat::Panel { key, .. }) = self;
        fr_core::offers::by(key)
    }

    fn ask(&self, item: String) -> OpenAsk {
        let ask = OpenAsk {
            item,
            ..OpenAsk::default()
        };
        match self.clone() {
            ViewWhat::Page { key } => OpenAsk { page: key, ..ask },
            ViewWhat::Panel { key, session } => OpenAsk {
                panel: key,
                target: Some(Target {
                    kind: "session".to_string(),
                    session,
                    ..Target::default()
                }),
                ..ask
            },
        }
    }
}

/// 现在的样子。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct ViewState {
    /// 还没收到过内容的没有；断线、重新打开时留着上一份
    pub drawn: Option<Drawn>,
    /// 收到过这一次打开的内容、插件也在运行：按钮能点
    pub ready: bool,
    /// 左栏选着哪一项：点了就是它，不等内容来
    pub chosen: String,
    /// 正在换到那一项
    pub moving: bool,
    /// 没打开、中途断了的原因
    pub error: String,
    /// 主机没连着，重连上自己再开
    pub lost: bool,
}

#[uniffi::export(with_foreign)]
pub trait ViewListener: Send + Sync {
    fn changed(&self, now: ViewState);
    /// 换到左栏的一项没成功：原因
    fn failed(&self, reason: String);
}

/// 开着的一个现在怎么样（不碰网络）。
#[derive(Default)]
struct Now {
    open: Open,
    drawn: Option<Drawn>,
    ready: bool,
    /// 左栏选着的：重开时接着它
    item: String,
    moving: Option<String>,
    error: String,
    lost: bool,
}

impl Now {
    /// 再打开一次：先选着哪一项。
    fn begin(&mut self) -> String {
        self.open = Open::default();
        self.ready = false;
        self.moving = None;
        self.error.clear();
        self.lost = false;
        self.item.clone()
    }

    fn take(&mut self, chunk: Chunk) {
        let drawn = self.open.take(chunk);
        if !drawn.item.is_empty() {
            self.item = drawn.item.clone();
        }
        self.ready = drawn.attempt == 0;
        self.drawn = Some(drawn);
    }

    /// 那个一直开着的请求结束了：连接断了的（没有错误码）等重连上，插件说的原因写出来。
    fn end(&mut self, error: Option<String>) {
        self.ready = false;
        self.moving = None;
        match error {
            Some(error) => self.error = error,
            None => self.lost = true,
        }
    }

    /// 点了左栏的 `item`：要向插件说的是哪个视图；已经选着的、还没打开的不用说。
    fn select(&mut self, item: &str) -> Option<String> {
        if self.chosen() == item {
            return None;
        }
        self.item = item.to_string();
        let view = self.drawn.as_ref()?.view.clone();
        if self.lost {
            return None;
        }
        self.moving = Some(item.to_string());
        Some(view)
    }

    /// 插件答了：又选了别的不算。
    fn selected(&mut self, item: &str) {
        if self.moving.as_deref() == Some(item) {
            self.moving = None;
        }
    }

    fn chosen(&self) -> &str {
        match (&self.moving, &self.drawn) {
            (Some(moving), _) => moving,
            (None, Some(drawn)) if !self.lost => &drawn.item,
            _ => &self.item,
        }
    }

    fn state(&self) -> ViewState {
        ViewState {
            drawn: self.drawn.clone(),
            ready: self.ready,
            chosen: self.chosen().to_string(),
            moving: self.moving.is_some(),
            error: self.error.clone(),
            lost: self.lost,
        }
    }
}

/// 开着的一个（界面拿着 [`ViewHandle`]，关掉时 `close()` 放下；核心记着弱引用：重连时找得到它）。
pub(crate) struct Shared {
    what: ViewWhat,
    listener: Arc<dyn ViewListener>,
    state: Mutex<State>,
    /// 算好、交给界面在这把锁里一起做：晚算的不会被早算的盖掉
    out: Mutex<()>,
}

struct State {
    now: Now,
    conn: Option<Arc<Connection>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 打开过几次：旧的收到的不算
    round: u64,
    /// 在后台放下了：回到前台再开
    paused: bool,
    /// 切到后台了，等一会儿放下
    linger: Option<tokio::task::JoinHandle<()>>,
    scheduled: bool,
    shown: Option<ViewState>,
}

impl Shared {
    pub(crate) fn new(what: ViewWhat, item: String, listener: Arc<dyn ViewListener>) -> Arc<Self> {
        Arc::new(Shared {
            what,
            listener,
            state: Mutex::new(State {
                now: Now {
                    item,
                    lost: true,
                    ..Now::default()
                },
                conn: None,
                pump: None,
                round: 0,
                paused: false,
                linger: None,
                scheduled: false,
                shown: None,
            }),
            out: Mutex::new(()),
        })
    }

    /// 打开（连上时、重连以后、再试一次）。在后台先不开，回到前台再开。
    pub(crate) fn attach(self: &Arc<Self>, conn: Arc<Connection>) {
        {
            let mut state = self.state.lock().unwrap();
            state.stop();
            state.conn = Some(conn.clone());
            state.paused = !crate::term::foreground();
            if !state.paused {
                let ask = self.what.ask(state.now.begin());
                let stream = conn.plugin_view(&ask);
                let weak = Arc::downgrade(self);
                state.pump = Some(runtime().spawn(pump(weak, stream, state.round)));
            }
        }
        self.push();
    }

    /// 主机断开了：内容留着，等重连上再开。
    pub(crate) fn detach(&self) {
        {
            let mut state = self.state.lock().unwrap();
            state.stop();
            state.conn = None;
            state.paused = false;
            state.now.end(None);
        }
        self.push();
    }

    /// 切到后台。
    pub(crate) fn pause(self: &Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        if state.pump.is_none() || state.linger.is_some() {
            return;
        }
        let weak = Arc::downgrade(self);
        state.linger = Some(runtime().spawn(async move {
            tokio::time::sleep(LINGER).await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            let mut state = shared.state.lock().unwrap();
            state.linger = None;
            let terminal = (state.now.drawn.as_ref()).is_some_and(|now| !now.terminal.is_empty());
            if !crate::term::foreground() && !terminal && state.pump.is_some() {
                state.stop();
                state.paused = true;
            }
        }));
    }

    /// 回到前台：放下了的再开。
    pub(crate) fn resume(self: &Arc<Self>) {
        let conn = {
            let mut state = self.state.lock().unwrap();
            if let Some(linger) = state.linger.take() {
                linger.abort();
            }
            match std::mem::take(&mut state.paused) {
                true => state.conn.clone(),
                false => None,
            }
        };
        if let Some(conn) = conn {
            self.attach(conn);
        }
    }

    /// 内容变了：攒 [`FRAME`] 再交给界面。
    fn schedule(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap();
            if std::mem::replace(&mut state.scheduled, true) {
                return;
            }
        }
        let weak = Arc::downgrade(self);
        runtime().spawn(async move {
            tokio::time::sleep(FRAME).await;
            if let Some(shared) = weak.upgrade() {
                shared.state.lock().unwrap().scheduled = false;
                shared.push();
            }
        });
    }

    fn push(&self) {
        let _out = self.out.lock().unwrap();
        let now = {
            let mut state = self.state.lock().unwrap();
            let now = state.now.state();
            if state.shown.as_ref() == Some(&now) {
                return;
            }
            state.shown = Some(now.clone());
            now
        };
        self.listener.changed(now);
    }

    /// 连着的连接、开着的视图；没有的说主机没连着。
    fn live(&self) -> Result<(Arc<Connection>, String), CoreError> {
        let state = self.state.lock().unwrap();
        let view = state.now.drawn.as_ref().map(|drawn| drawn.view.clone());
        match (&state.conn, view) {
            (Some(conn), Some(view)) => Ok((conn.clone(), view)),
            _ => Err(anyhow::anyhow!(tr("主机未连接")).into()),
        }
    }
}

impl State {
    fn stop(&mut self) {
        for task in [self.pump.take(), self.linger.take()].into_iter().flatten() {
            task.abort();
        }
        self.round += 1;
    }
}

/// 界面放下了：流跟着丢弃，插件那边就关了。
impl Drop for Shared {
    fn drop(&mut self) {
        self.state.get_mut().unwrap().stop();
    }
}

async fn pump(weak: Weak<Shared>, mut stream: Samples<Chunk>, round: u64) {
    loop {
        let got = stream.next().await;
        let Some(shared) = weak.upgrade() else {
            return;
        };
        {
            let mut state = shared.state.lock().unwrap();
            if state.round != round {
                return;
            }
            match got {
                Some(Ok(chunk)) => state.now.take(chunk),
                Some(Err(err)) => {
                    let said = ApiError::code_of(&err).map(|_| format!("{err:#}"));
                    log::info!("Plugin {:?} closed: {err:#}", shared.what);
                    state.now.end(said);
                    // 任务自己结束了，不是切到后台能放下的
                    state.pump = None;
                }
                None => {
                    state.pump = None;
                    return;
                }
            }
        }
        shared.schedule();
    }
}

#[derive(uniffi::Object)]
pub struct ViewHandle {
    pub(crate) shared: Arc<Shared>,
    pub(crate) inner: Arc<Inner>,
    pub(crate) host: String,
}

#[uniffi::export]
impl ViewHandle {
    /// 再试一次。
    pub fn retry(&self) {
        let conn = self.inner.conn_of(&self.host);
        match conn {
            Some(conn) => self.shared.attach(conn),
            None => self.shared.detach(),
        }
    }

    /// 点了左栏的一项。
    pub fn select(&self, item: String) {
        let ask = {
            let mut state = self.shared.state.lock().unwrap();
            let view = state.now.select(&item);
            view.zip(state.conn.clone())
        };
        self.shared.push();
        let Some((view, conn)) = ask else {
            return;
        };
        let call = conn.plugin_view_select(&view, &item);
        let weak = Arc::downgrade(&self.shared);
        runtime().spawn(async move {
            let done = call.await;
            let Some(shared) = weak.upgrade() else {
                return;
            };
            shared.state.lock().unwrap().now.selected(&item);
            shared.push();
            // 又选了别的：上一次的作废；断线的重连上再开
            if let Err(err) = done
                && ApiError::code_of(&err).is_some_and(|code| code != ErrorCode::Cancelled)
            {
                shared.listener.failed(format!("{err:#}"));
            }
        });
    }

    /// 执行一个按钮，`name` 是它上面的字，`item` 是表格里那一行的编号。做完才返回；取消了的是空的。
    pub fn act(
        &self,
        name: String,
        action: String,
        item: String,
    ) -> Result<Option<WorkDone>, CoreError> {
        self.run(name, action, item, Default::default())
    }

    /// 交一张表单（`form` 是它的动作）：`typed` 是各格里写着的。没填对的是错误，插件不收的在
    /// [`WorkDone::errors`] 里。
    pub fn submit(
        &self,
        name: String,
        form: String,
        typed: HashMap<String, String>,
    ) -> Result<Option<WorkDone>, CoreError> {
        let typed = typed.into_iter().collect();
        let values = (self.shared.state.lock().unwrap().now.open)
            .submit(&form, &typed)
            .map_err(|err| anyhow::anyhow!(err))?;
        self.run(name, form, String::new(), values)
    }
}

impl ViewHandle {
    fn run(
        &self,
        name: String,
        action: String,
        item: String,
        values: fr_core::form::Values,
    ) -> Result<Option<WorkDone>, CoreError> {
        let (conn, view) = self.shared.live()?;
        let work = conn.plugin_view_action(&ActionAsk {
            view,
            action,
            item,
            values,
        });
        let job = Job {
            name,
            by: self.shared.what.by().to_string(),
        };
        self.inner.work(job, work)
    }
}

/// 没给图标的 `kind`（`page`、`panel`、`command`…）画哪个，在 [`fr_core::view::ICONS`] 里。
#[uniffi::export]
pub fn offer_icon(kind: String) -> String {
    fr_core::offers::icon(&kind).to_string()
}

#[uniffi::export]
impl Core {
    /// 打开插件的一个页面、面板：样子推给 `listener`。`item` 是先选着左栏的哪一项。界面关掉时放下返回的对象
    /// （Kotlin 里 `close()`）。
    pub fn open_view(
        &self,
        host: String,
        what: ViewWhat,
        item: String,
        listener: Arc<dyn ViewListener>,
    ) -> Arc<ViewHandle> {
        let shared = Shared::new(what, item, listener);
        self.inner.keep_view(&host, &shared);
        shared.push();
        Arc::new(ViewHandle {
            shared,
            inner: self.inner.clone(),
            host,
        })
    }

    /// 页面不在了（插件停用了、文件变了、卸掉了）是为什么、能怎么办。
    pub fn view_blocked(&self, host: String, plugin: String) -> Result<ViewBlocked, CoreError> {
        let conn = self.live(&host)?;
        let list: Plugins = runtime().block_on(conn.plugins(method::LIST, json!({})))?;
        Ok(blocked(&list, &plugin))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn chunk(value: serde_json::Value) -> Chunk {
        serde_json::from_value(value).unwrap()
    }

    fn first(item: &str) -> Chunk {
        chunk(json!({
            "view": "v1",
            "state": "up",
            "content": {
                "item": item,
                "side": [{ "id": "a", "text": "甲" }, { "id": "b", "text": "乙" }],
                "blocks": [{ "kind": "text", "text": "内容" }]
            }
        }))
    }

    #[test]
    fn 打开_先没有内容_收到才能点() {
        let mut now = Now::default();
        assert_eq!(now.begin(), "");
        assert_eq!(now.state(), ViewState::default());
        now.take(first("a"));
        let state = now.state();
        assert!(state.ready && !state.moving);
        assert_eq!(state.chosen, "a");
        // 插件退出了：画面留着，点不了
        now.take(chunk(
            json!({ "view": "v1", "state": "restarting", "attempt": 2 }),
        ));
        let state = now.state();
        assert!(!state.ready);
        assert_eq!(state.drawn.unwrap().attempt, 2);
    }

    #[test]
    fn 选一项_点了就选上_答了才不算在换() {
        let mut now = Now::default();
        now.begin();
        now.take(first("a"));
        // 已经选着的不用再问
        assert_eq!(now.select("a"), None);
        assert_eq!(now.select("b").as_deref(), Some("v1"));
        assert_eq!((now.chosen(), now.state().moving), ("b", true));
        // 又点回去：上一次的回答不算
        assert_eq!(now.select("a").as_deref(), Some("v1"));
        now.selected("b");
        assert_eq!((now.chosen(), now.state().moving), ("a", true));
        now.selected("a");
        assert!(!now.state().moving);
    }

    #[test]
    fn 断线_重连上接着看那一项_插件报错的写原因() {
        let mut now = Now::default();
        now.begin();
        now.take(first("a"));
        now.select("b");
        now.end(None);
        let state = now.state();
        assert!(state.lost && state.drawn.is_some() && state.error.is_empty());
        assert_eq!(state.chosen, "b");
        assert_eq!(now.begin(), "b");
        assert!(!now.state().lost);
        now.end(Some("没填令牌".into()));
        assert_eq!(now.state().error, "没填令牌");
        // 再试一次时先收起原因
        now.begin();
        assert_eq!(now.state().error, "");
    }

    #[test]
    fn 打开的请求_页面和面板() {
        let page = ViewWhat::Page {
            key: "todo/list".into(),
        };
        assert_eq!(page.by(), "todo");
        assert_eq!(
            json!(page.ask("a".into())),
            json!({ "page": "todo/list", "item": "a" })
        );
        let panel = ViewWhat::Panel {
            key: "stats/usage".into(),
            session: "t1".into(),
        };
        let ask = json!(panel.ask(String::new()));
        assert_eq!(ask["panel"], "stats/usage");
        assert_eq!(ask["target"]["kind"], "session");
        assert_eq!(ask["target"]["session"], "t1");
    }
}
