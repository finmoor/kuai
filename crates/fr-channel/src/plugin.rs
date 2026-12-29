//! 插件的那几样要途中有来有回的：做一件事带着进度（[`Work`]）、页面和面板（一直开着的流）、做到一半要人填
//! 的表单（[`init_forms`]）。

use std::pin::Pin;
use std::sync::{Arc, OnceLock, Weak};
use std::task::{Context, Poll};

use anyhow::Result;
use fr_core::forge::{self, Board, CreateAsk, Created, Draft, DraftAsk, Range, RangeAsk, SetAsk};
use fr_core::i18n::tr;
use fr_core::library::{
    self, Intro, ListAsk, Listing, Origin, OriginAsk, ShotAsk, ShotInfo, ShowAsk,
};
use fr_core::plugins::{
    self as api, ConnectAsk, Connected, HostSource, MentionAsk, Mentions, Opener, Options,
    OptionsAsk, Outcome, Progress, RepoWeb, Secrets, SecretsAsk, SourceAsk, SourceSet, Sources,
    Using, ViewNow, ViewOpen, WebAsk, method as m,
};
use fr_core::protocol::AskForm;
use fr_core::view::{ActionAsk, Chunk, OpenAsk, SelectAsk};
use futures::channel::mpsc;
use futures::future::BoxFuture;
use futures::{FutureExt as _, Stream, StreamExt as _};
use serde_json::{Value, json};

use crate::Samples;
use crate::remote::{Connection, Inner, parsed};

/// 插件做一件事：途中来几次做到哪了，最后是它回的，出了错是一个错误。丢弃就是取消。
pub struct Work {
    pub(crate) rx: mpsc::UnboundedReceiver<Result<WorkItem>>,
    /// 途中要人填的（[`FormAsk`]）照它认出是哪一件
    pub owner: FormOwner,
    pub(crate) _cancel: Box<dyn Send>,
}

pub enum WorkItem {
    Progress(Progress),
    Done(Value),
}

impl Stream for Work {
    type Item = Result<WorkItem>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.rx).poll_next(cx)
    }
}

/// 打开主机的网页视图（[`Connection::plugin_connect_open`]）时来的一块。
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(untagged)]
pub enum ConnectItem {
    /// 正在连：插件说做到哪了
    Progress {
        progress: Progress,
    },
    Now(ViewNow),
}

impl Connection {
    /// 叫插件做一件事（`plugin.run`、`plugin.view.action`、`plugin.link.open`……）：`params` 里另加上要进度。
    pub fn plugin_work(&self, method: &str, mut params: Value) -> Work {
        params["progress"] = json!(true);
        self.work(method, params)
    }

    /// 打开一个页面、面板（`plugin.view.open`）：一块一块来，一直不结束；插件说的原因是一个错误（带错误码，
    /// 连接断了的不带）。丢弃就是关。
    pub fn plugin_view(&self, ask: &OpenAsk) -> Samples<Chunk> {
        self.samples(m::VIEW_OPEN, json!(ask))
    }

    /// 选左栏的一项：变化先从 [`Self::plugin_view`] 来，回答在后。
    pub fn plugin_view_select(&self, view: &str, item: &str) -> BoxFuture<'static, Result<()>> {
        let ask = SelectAsk {
            view: view.to_string(),
            item: item.to_string(),
        };
        let call = self.call(m::VIEW_SELECT, json!(ask), Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 按钮、表单（`plugin.view.action`），最后回 [`Outcome`]。
    pub fn plugin_view_action(&self, ask: &ActionAsk) -> Work {
        self.plugin_work(m::VIEW_ACTION, json!(ask))
    }

    /// 某种后缀的文件换由谁打开。
    pub fn set_opener(&self, opener: &Opener) -> BoxFuture<'static, Result<()>> {
        let call = self.call(m::OPENER, json!(opener), Vec::new());
        async move { call.await.map(drop) }.boxed()
    }

    /// 插件 `plugin` 现在开着哪些。
    pub fn plugin_using(&self, plugin: &str) -> BoxFuture<'static, Result<Using>> {
        self.read(m::USING, json!({ "plugin": plugin }))
    }

    /// 由插件给选项的字段现在有哪些。
    pub fn plugin_field_options(&self, ask: &OptionsAsk) -> BoxFuture<'static, Result<Options>> {
        self.read(m::FIELD_OPTIONS, json!(ask))
    }

    /// 输入框里打 `@` 时插件给的候选。丢弃就是取消：字变了，上一次的不用再找。
    pub fn plugin_mention(&self, ask: &MentionAsk) -> BoxFuture<'static, Result<Mentions>> {
        finished(self.work(m::MENTION, json!(ask)))
    }

    /// 仓库的网页首页，末尾不带 `/`；没有的是空的。插件加的链接里用得到。
    pub fn plugin_link_web(&self, ask: &WebAsk) -> BoxFuture<'static, Result<String>> {
        let web = self.read::<RepoWeb>(m::LINK_WEB, json!(ask));
        async move { Ok(web.await?.web) }.boxed()
    }

    /// 托管平台的合并请求、检查（`plugin.forge.*`）：问什么由 `fr_front::forge::ForgeBook` 给，结果原样交回它。
    pub fn plugin_forge(&self, method: &str, params: Value) -> BoxFuture<'static, Result<Value>> {
        let call = self.call(method, params, Vec::new());
        async move { Ok(call.await?.0) }.boxed()
    }

    /// 密钥来源里有哪些。
    pub fn plugin_secrets(&self, ask: &SecretsAsk) -> BoxFuture<'static, Result<Secrets>> {
        self.read(m::SECRET_LIST, json!(ask))
    }

    /// 照正填着的试一次能不能连上，最后回 [`Connected`]（[`connected`]）。丢弃就是取消。
    pub fn plugin_connect_test(&self, ask: &ConnectAsk) -> Work {
        self.plugin_work(m::CONNECT_TEST, json!(ask))
    }

    /// 打开「远程」页一台主机的网页视图：一直不结束，变了再来一块；连不上、插件说的原因是一个错误（带错误码，
    /// 连接断了的不带）。丢弃就是关。
    pub fn plugin_connect_open(&self, ask: &ViewOpen) -> Samples<ConnectItem> {
        let mut params = json!(ask);
        params["progress"] = json!(true);
        self.samples(m::CONNECT_OPEN, params)
    }

    /// 主机来源 `source`（`插件/编号`，空的是全部）的设置、上次列的；`refresh`：现在再列一遍。
    pub fn plugin_hosts(&self, source: &str, refresh: bool) -> BoxFuture<'static, Result<Sources>> {
        let ask = SourceAsk {
            hosts: source.to_string(),
        };
        let method = match refresh {
            true => m::HOSTS_REFRESH,
            false => m::HOSTS_GET,
        };
        self.read(method, json!(ask))
    }

    /// 存下主机来源的设置，再列一遍。
    pub fn plugin_hosts_set(&self, set: &SourceSet) -> BoxFuture<'static, Result<Sources>> {
        self.read(m::HOSTS_CONFIGURE, json!(set))
    }

    /// 只要主机来源 `id` 那一个（见 [`Self::plugin_hosts`]）。
    pub fn plugin_source(&self, id: &str, refresh: bool) -> BoxFuture<'static, Result<HostSource>> {
        one_source(self.plugin_hosts(id, refresh), id)
    }

    /// 同 [`Self::plugin_hosts_set`]，只要改的那一个。
    pub fn plugin_source_set(&self, set: &SourceSet) -> BoxFuture<'static, Result<HostSource>> {
        one_source(self.plugin_hosts_set(set), &set.hosts)
    }

    /// 插件库：各个插件源里的插件。
    pub fn plugin_store(&self, ask: &ListAsk) -> BoxFuture<'static, Result<Listing>> {
        self.read(library::method::LIST, json!(ask))
    }

    /// 一个插件的说明和更新记录。
    pub fn plugin_intro(&self, ask: &ShowAsk) -> BoxFuture<'static, Result<Intro>> {
        self.read(library::method::SHOW, json!(ask))
    }

    /// 一张配图是什么，和它的内容。要 [`CAP_PLUGIN_SHOTS`](fr_core::protocol::CAP_PLUGIN_SHOTS)；没有它的主机
    /// 列出来的也没有图。取不到的画占位，不用提示。
    pub fn plugin_shot(&self, ask: &ShotAsk) -> BoxFuture<'static, Result<(ShotInfo, Vec<u8>)>> {
        let call = self.call(library::method::SHOT, json!(ask), Vec::new());
        async move {
            let (info, bytes) = call.await?;
            Ok((parsed(info)?, bytes))
        }
        .boxed()
    }

    /// 添加一个插件源：主机读得到插件才加。
    pub fn add_plugin_source(&self, url: &str) -> BoxFuture<'static, Result<Origin>> {
        let ask = OriginAsk {
            url: url.to_string(),
        };
        self.read(library::method::ADD, json!(ask))
    }

    /// 移除一个插件源：从它装的插件留着。
    pub fn remove_plugin_source(&self, url: &str) -> BoxFuture<'static, Result<()>> {
        let ask = OriginAsk {
            url: url.to_string(),
        };
        self.read(library::method::REMOVE, json!(ask))
    }

    /// 托管平台上的（`plugin.forge.*`）问一样，回的原样交出去：合并请求、检查由界面共用的那一层收。
    pub fn forge_ask(&self, method: &str, params: Value) -> BoxFuture<'static, Result<Value>> {
        self.read(method, params)
    }

    /// 用到了哪些托管平台、能选哪几种；`check` 先把能登录的都试一次。
    pub fn forges(&self, check: bool) -> BoxFuture<'static, Result<Board>> {
        self.board(forge::method::LIST, json!({ "check": check }))
    }

    /// 指定一个主机名是哪种平台、填它要的。
    pub fn set_forge(&self, ask: &SetAsk) -> BoxFuture<'static, Result<Board>> {
        self.board(forge::method::SET, json!(ask))
    }

    /// 主机名 `host` 指定过的、它的令牌都不要了。
    pub fn delete_forge(&self, host: &str) -> BoxFuture<'static, Result<Board>> {
        self.board(forge::method::DELETE, json!({ "host": host }))
    }

    /// 里面的时刻换成这台电脑的钟。
    fn board(&self, method: &str, params: Value) -> BoxFuture<'static, Result<Board>> {
        let read = self.read::<Board>(method, params);
        async move { Ok(read.await?.here(fr_core::store::now_ms())) }.boxed()
    }

    /// 创建合并请求之前先看一眼。
    pub fn forge_draft(&self, ask: &DraftAsk) -> BoxFuture<'static, Result<Draft>> {
        self.read(forge::method::DRAFT, json!(ask))
    }

    /// 创建一个合并请求。丢弃就是取消。
    pub fn forge_create(&self, ask: &CreateAsk) -> BoxFuture<'static, Result<Created>> {
        finished(self.work(forge::method::CREATE, json!(ask)))
    }

    /// 一个合并请求从哪个提交比起。提交还没获取到本地的报 `not_found`。
    pub fn forge_range(&self, ask: &RangeAsk) -> BoxFuture<'static, Result<Range>> {
        self.read(forge::method::RANGE, json!(ask))
    }

    fn read<T: serde::de::DeserializeOwned + 'static>(
        &self,
        method: &str,
        params: Value,
    ) -> BoxFuture<'static, Result<T>> {
        let call = self.call(method, params, Vec::new());
        async move { parsed(call.await?.0) }.boxed()
    }
}

/// 收成 [`Outcome`]。
pub fn outcome(done: Value) -> Result<Outcome> {
    parsed::<api::Outcome>(done)
}

fn one_source(
    read: BoxFuture<'static, Result<Sources>>,
    id: &str,
) -> BoxFuture<'static, Result<HostSource>> {
    let id = id.to_string();
    async move {
        let mut sources = read.await?.sources.into_iter();
        (sources.find(|one| one.found.id == id))
            .ok_or_else(|| anyhow::anyhow!(tr("常驻进程返回的结果格式错误")))
    }
    .boxed()
}

/// 等它做完，途中到哪了不看。丢弃就是取消。
pub fn finished<T: serde::de::DeserializeOwned + 'static>(
    mut work: Work,
) -> BoxFuture<'static, Result<T>> {
    async move {
        while let Some(item) = work.next().await {
            if let WorkItem::Done(done) = item? {
                return parsed(done);
            }
        }
        Err(anyhow::anyhow!(tr("主机连接已断开")))
    }
    .boxed()
}

/// 收成 [`Connected`]。
pub fn connected(done: Value) -> Result<Connected> {
    parsed(done)
}

/// 插件做到一半要人填的（[`AskForm`]）：经 [`init_forms`] 交给界面。
pub enum FormEvent {
    Ask(FormAsk),
    /// 引起提问的那件事结束了（取消、断线也是）：名下还没答的收起来
    End(FormOwner),
}

/// 哪条连接上的哪个请求引起的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FormOwner {
    pub conn: usize,
    pub request: u64,
}

pub struct FormAsk {
    pub form: AskForm,
    pub owner: FormOwner,
    /// 连远程页的主机时问的：kuaid 名单里那台的 id
    pub server: String,
    /// 哪台主机上的插件（`hello.machine`）
    pub machine: String,
    pub(crate) inner: Weak<Inner>,
    pub(crate) id: u64,
}

impl FormAsk {
    /// 填好的（[`fr_core::form::Values`] 的 JSON 文字）；None 是取消。
    pub fn answer(self, answer: Option<String>) {
        if let Some(inner) = self.inner.upgrade() {
            inner.answer(self.id, answer);
        }
    }
}

type FormHandler = Arc<dyn Fn(FormEvent) + Send + Sync>;

static FORM_HANDLER: OnceLock<FormHandler> = OnceLock::new();

/// 程序启动时调用一次：插件要人填的都交给 `handler`（在读连接的线程里调，不能等）。没设的当取消。
pub fn init_forms(handler: impl Fn(FormEvent) + Send + Sync + 'static) {
    if FORM_HANDLER.set(Arc::new(handler)).is_err() {
        log::error!("init_forms can only be called once");
    }
}

pub(crate) fn form_handler() -> Option<FormHandler> {
    FORM_HANDLER.get().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 网页视图的一块_先是进度_开了以后是它的样子() {
        let read = |value: Value| serde_json::from_value::<ConnectItem>(value).unwrap();
        match read(json!({ "progress": { "plugin": "vnc", "text": "正在连接" } })) {
            ConnectItem::Progress { progress } => assert_eq!(progress.text, "正在连接"),
            one => panic!("是进度：{one:?}"),
        }
        let now = json!({ "view": "k", "web": { "port": 5000, "path": "/a/" }, "state": "down", "text": "断了" });
        match read(now) {
            ConnectItem::Now(now) => {
                assert_eq!((now.web.port, now.state), (5000, api::Up::Down));
            }
            one => panic!("是样子：{one:?}"),
        }
    }
}
