//! 用 Rust 写插件时的架子：读标准输入、把请求分给 [`Agent`] 的各个方法、把回答写到标准输出。
//!
//! 请求各在自己的线程里做（处理请求时不能挡住读输入；同时来几个由 kuaid 照握手报的道数管着）；
//! 通知按来的先后当场做。心跳当场回。kuaid 不等了的请求记下来，做得久的自己隔一会儿看一眼
//! [`cancelled`]。

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::proto::*;
use crate::rpc::{self, Incoming, Peer, RpcError};

pub type Reply<T> = Result<T, RpcError>;

/// 编进 kuaid 的一个插件。kuaid 用自己这个文件另起进程（`kuaid agent-impl <名字>`），在标准输入输出上和它
/// 说插件协议。一个包里可以有几个，各包导出 `PLUGINS`。
#[derive(Clone, Copy)]
pub struct Builtin {
    /// 清单（`plugin.toml`）
    pub manifest: &'static str,
    /// 清单里写的图标：文件名 → SVG
    pub icons: &'static [(&'static str, &'static str)],
    pub agent: fn() -> Arc<dyn Agent>,
    /// 官方插件源里也有同名的：从那里装过的换成它，设置、令牌、数据接着用；从别处装的同名插件优先于它；能停用
    pub shelf: bool,
}

/// 插件问 kuaid 的口。
#[derive(Clone)]
pub struct Host(Arc<Peer>);

impl Host {
    /// 现在这个线程做的请求是哪个 kuaid 发来的；不是在做请求的没有。
    pub fn here() -> Option<Host> {
        HOST.with_borrow(Clone::clone)
    }

    /// 写一行日志（进 kuaid 的日志）。
    pub fn log(&self, text: &str) {
        self.0.notify("host.log", json!({ "text": text }));
    }

    /// 告诉 kuaid 这个会话的记录变了。
    pub fn records_dirty(&self, at: &At) {
        self.0.notify("records.dirty", json!({ "at": at }));
    }

    /// 这台主机上现在的会话（`host.sessions`）。
    pub fn sessions(&self) -> Reply<Vec<HostSession>> {
        let answer = (self.0).call("host.sessions", json!({}), Duration::from_secs(10))?;
        rpc::answer("host.sessions", answer).map(|found: HostSessions| found.sessions)
    }

    /// 告诉 kuaid：这家的后台服务重启过，登记的 MCP 服务没了（`carry.lost`）。
    pub fn carry_lost(&self, program: &str) {
        self.0.notify("carry.lost", json!({ "program": program }));
    }

    /// 报一件事（`host.notice`）。
    pub fn notice(&self, notice: &HostNotice) -> Reply<Value> {
        (self.0).call("host.notice", json!(notice), Duration::from_secs(10))
    }

    /// 告诉 kuaid 这个触发器该运行了。
    pub fn trigger_fired(&self, fired: &TriggerFired) {
        self.0.notify("trigger.fired", json!(fired));
    }

    /// 告诉 kuaid 盯着的这一个出了问题；None 是又好了（[`TriggerState`]）。
    pub fn trigger_state(&self, key: &str, error: Option<RpcError>) {
        let key = key.to_string();
        self.0
            .notify("trigger.state", json!(TriggerState { key, error }));
    }

    /// 开着的页面、面板里有几样变了（`view.changed`）：请求回答了以后再发。
    pub fn view_changed(&self, changed: &ViewChanged) {
        self.0.notify("view.changed", json!(changed));
    }

    /// 做到一半要人填几样、确认一下（`host.ask`）：等他填完。取消了、没人在场是
    /// [`RpcError::CANCELLED`]。
    pub fn ask(&self, ask: &HostAsk) -> Reply<fr_core::form::Values> {
        // kuaid 那边管着等多久
        let answer = (self.0).call("host.ask", json!(ask), Duration::from_secs(3600))?;
        rpc::answer("host.ask", answer).map(|found: HostAnswer| found.values)
    }

    /// 做到哪了（`host.progress`）。
    pub fn progress(&self, progress: &HostProgress) {
        self.0.notify("host.progress", json!(progress));
    }

    /// 正在做的这一步（`step.run`）的输出，接在后面。`key` 是请求里的。
    pub fn step_output(&self, key: &str, text: &str) {
        let (key, text) = (key.to_string(), text.to_string());
        if !text.is_empty() {
            self.0.notify("step.output", json!(StepSaid { key, text }));
        }
    }

    /// 一次性问答（`oneshot`）的答案新写出来的一段；还在想的给空的。一般用 [`crate::oneshot::Said`]。
    pub fn oneshot_output(&self, key: &str, text: &str) {
        let (key, text) = (key.to_string(), text.to_string());
        self.0
            .notify("oneshot.output", json!(OneshotSaid { key, text }));
    }

    /// 自己存着的密钥 `id`；没存过是 None。
    pub fn kept(&self, id: &str) -> Reply<Option<String>> {
        let answer = self.keep("get", id, "")?;
        rpc::answer("host.keep.get", answer).map(|found: HostKept| found.value)
    }

    /// 存一个自己的密钥；空的是删掉。
    pub fn set_kept(&self, id: &str, value: &str) -> Reply<()> {
        let what = if value.is_empty() { "delete" } else { "set" };
        self.keep(what, id, value).map(drop)
    }

    fn keep(&self, what: &str, id: &str, value: &str) -> Reply<Value> {
        let keep = HostKeep {
            id: id.to_string(),
            value: value.to_string(),
        };
        let method = format!("host.keep.{what}");
        (self.0).call(&method, json!(keep), Duration::from_secs(10))
    }

    /// 各台主机共用的数据（`host.share.*`）：编号 → 内容。
    pub fn shared(&self) -> Reply<BTreeMap<String, Map<String, Value>>> {
        let answer = (self.0).call("host.share.list", json!({}), Duration::from_secs(10))?;
        rpc::answer("host.share.list", answer).map(|found: HostShared| found.items)
    }

    /// 换一条里的几格：写 null 的去掉，没写的不动。
    pub fn share(&self, id: &str, value: Map<String, Value>) -> Reply<()> {
        self.sharing("set", id, value)
    }

    pub fn unshare(&self, id: &str) -> Reply<()> {
        self.sharing("delete", id, Map::new())
    }

    fn sharing(&self, what: &str, id: &str, value: Map<String, Value>) -> Reply<()> {
        let id = id.to_string();
        let method = format!("host.share.{what}");
        let ask = json!(HostShare { id, value });
        (self.0)
            .call(&method, ask, Duration::from_secs(10))
            .map(drop)
    }

    /// 别的 `host.*` 请求。
    pub fn call(&self, method: &str, params: Value, limit: Duration) -> Reply<Value> {
        self.0.call(method, params, limit)
    }
}

/// 一家 agent 实现。没写的方法回「不支持」。
#[allow(unused_variables)]
pub trait Agent: Send + Sync + 'static {
    fn initialize(&self, init: Initialize, host: Host) -> Initialized {
        Initialized {
            protocol: crate::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    /// kuaid 关了标准输入，要停它了：还攒着没说的在这里说（通知发得出去，半秒内要做完）。
    fn closing(&self) {}

    // 会话开始、结束、绑定
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        Ok(())
    }
    fn session_close(&self, close: SessionClose) {}
    fn bind_set(&self, bind: BindSet) {}

    // 会话组
    fn config_resolve(&self, ask: ConfigAsk) -> Reply<ConfigResolved> {
        Err(RpcError::unsupported())
    }
    fn launch(&self, ask: LaunchAsk) -> Reply<Plan> {
        Err(RpcError::unsupported())
    }
    fn resume(&self, ask: LaunchAsk) -> Reply<Plan> {
        Err(RpcError::unsupported())
    }
    fn locate(&self, ask: LocateAsk) -> Reply<Located> {
        Err(RpcError::unsupported())
    }
    fn records_read(&self, ask: RecordsAsk) -> Reply<Records> {
        Err(RpcError::unsupported())
    }
    fn sessions_list(&self, ask: SessionsAsk) -> Reply<Sessions> {
        Err(RpcError::unsupported())
    }
    fn sessions_search(&self, ask: SearchAsk) -> Reply<Searched> {
        Err(RpcError::unsupported())
    }
    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
        Err(RpcError::unsupported())
    }
    fn carry_apply(&self, ask: CarryAsk) -> Reply<CarryPlan> {
        Err(RpcError::unsupported())
    }
    fn carry_sync(&self, ask: CarrySync) -> Reply<CarrySynced> {
        Err(RpcError::unsupported())
    }
    fn carry_own(&self, ctx: Ctx) -> Reply<CarryOwned> {
        Err(RpcError::unsupported())
    }
    fn service_sync(&self, ask: ServiceSync) -> Reply<ServiceSynced> {
        Err(RpcError::unsupported())
    }
    fn oneshot(&self, ask: OneshotAsk) -> Reply<Oneshot> {
        Err(RpcError::unsupported())
    }
    fn records_image(&self, ask: ImageAsk) -> Reply<ImageData> {
        Err(RpcError::unsupported())
    }
    fn caps(&self, ask: CapsQuery) -> Reply<fr_core::agent::Caps> {
        Err(RpcError::unsupported())
    }

    // 额度组
    fn quota(&self, ask: QuotaQuery) -> Reply<QuotaRead> {
        Err(RpcError::unsupported())
    }
    fn quota_reset(&self, ask: QuotaResetAsk) -> Reply<fr_core::quota::Reset> {
        Err(RpcError::unsupported())
    }

    // 画面和操作组
    fn view(&self, ask: ViewAsk) -> Reply<View> {
        Err(RpcError::unsupported())
    }
    // 清单里 `act.*`、`option:*` 没写 `by = "default"` 的
    fn act_send(&self, act: ActSend) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn act_interrupt(&self, act: ActInterrupt) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn act_push(&self, act: ActPush) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn act_answer(&self, act: ActAnswer) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn act_aside(&self, act: ActAside) -> Reply<Asided> {
        Err(RpcError::unsupported())
    }
    fn option_set(&self, set: OptionSet) -> Reply<()> {
        Err(RpcError::unsupported())
    }

    // 通知渠道、订阅的事
    fn notify_send(&self, send: NotifySend) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn events_push(&self, push: EventsPush) -> Reply<()> {
        Ok(())
    }

    // 由插件给选项的字段
    fn field_options(&self, ask: FieldAsk) -> Reply<fr_core::plugins::Options> {
        Err(RpcError::unsupported())
    }

    /// 共用的数据在别的主机上改了。在读消息的线程上叫：不等 kuaid 回答，也不拿等着它的人拿着的锁。
    fn share_changed(&self, changed: ShareChanged) {}

    // 菜单里的命令
    fn command_run(&self, run: CommandRun) -> Reply<fr_core::plugins::Outcome> {
        Err(RpcError::unsupported())
    }

    // 点了链接
    fn link_open(&self, open: LinkOpen) -> Reply<fr_core::plugins::Outcome> {
        Err(RpcError::unsupported())
    }

    // `@` 候选
    fn mention_list(&self, list: MentionList) -> Reply<MentionsListed> {
        Err(RpcError::unsupported())
    }

    // 目录、背景资料
    fn catalog_search(&self, ask: CatalogSearch) -> Reply<CatalogFound> {
        Err(RpcError::unsupported())
    }
    fn context_open(&self, ask: ContextOpen) -> Reply<ContextText> {
        Err(RpcError::unsupported())
    }

    // 密钥来源
    fn secret_list(&self, list: SecretList) -> Reply<fr_core::plugins::Secrets> {
        Err(RpcError::unsupported())
    }
    fn secret_get(&self, get: SecretGet) -> Reply<SecretGot> {
        Err(RpcError::unsupported())
    }

    // 托管平台
    fn forge_requests(&self, ask: ForgeRequests) -> Reply<RequestsListed> {
        Err(RpcError::unsupported())
    }
    fn forge_checks(&self, ask: ForgeChecks) -> Reply<ChecksListed> {
        Err(RpcError::unsupported())
    }
    fn forge_test(&self, ask: ForgeTest) -> Reply<Tested> {
        Err(RpcError::unsupported())
    }
    fn forge_create(&self, ask: ForgeCreate) -> Reply<fr_core::forge::Request> {
        Err(RpcError::unsupported())
    }

    // 导出对话
    fn export_render(&self, render: ExportRender) -> Reply<fr_core::export::Exported> {
        Err(RpcError::unsupported())
    }

    // 触发器
    fn trigger_watch(&self, watch: TriggerWatch) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn trigger_unwatch(&self, unwatch: TriggerUnwatch) -> Reply<()> {
        Ok(())
    }

    // 定时任务
    fn job_plan(&self, ask: JobAsk) -> Reply<JobPlan> {
        Err(RpcError::unsupported())
    }
    fn step_run(&self, ask: StepAsk) -> Reply<StepDone> {
        Err(RpcError::unsupported())
    }

    // 运行环境
    fn runner_wrap(&self, ask: RunnerAsk) -> Reply<RunnerPlan> {
        Err(RpcError::unsupported())
    }
    fn runner_done(&self, ask: RunnerDone) -> Reply<()> {
        Err(RpcError::unsupported())
    }

    // 文件预览
    fn preview_open(&self, ask: PreviewAsk) -> Reply<fr_core::preview::Preview> {
        Err(RpcError::unsupported())
    }

    // 主机来源
    fn hosts_list(&self, ask: HostsAsk) -> Reply<HostsListed> {
        Err(RpcError::unsupported())
    }

    // 接入方式
    fn reach_command(&self, ask: ReachAsk) -> Reply<ReachCommand> {
        Err(RpcError::unsupported())
    }

    // 连接方式
    fn connect_test(&self, test: ConnectTest) -> Reply<Tested> {
        Err(RpcError::unsupported())
    }
    fn connect_open(&self, open: ConnectOpen) -> Reply<ConnectOpened> {
        Err(RpcError::unsupported())
    }
    fn connect_close(&self, close: ConnectClose) {}

    // 页面、面板
    fn view_open(&self, open: ViewOpen) -> Reply<ViewContent> {
        Err(RpcError::unsupported())
    }
    fn view_select(&self, select: ViewSelect) -> Reply<fr_core::view::Changed> {
        Err(RpcError::unsupported())
    }
    fn view_action(&self, action: ViewAction) -> Reply<fr_core::plugins::Outcome> {
        Err(RpcError::unsupported())
    }
    fn view_close(&self, close: ViewClose) {}

    // 当目录打开的文件
    fn files_open(&self, open: FilesOpen) -> Reply<FilesOpened> {
        Err(RpcError::unsupported())
    }
    fn files_list(&self, at: FilesAt) -> Reply<FilesListed> {
        Err(RpcError::unsupported())
    }
    fn files_stat(&self, at: FilesAt) -> Reply<FileEntry> {
        Err(RpcError::unsupported())
    }
    fn files_get(&self, get: FilesGet) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_put(&self, put: FilesPut) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_mkdir(&self, at: FilesAt) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_rename(&self, rename: FilesRename) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_chmod(&self, chmod: FilesChmod) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_remove(&self, remove: FilesRemove) -> Reply<()> {
        Err(RpcError::unsupported())
    }
    fn files_close(&self, close: FilesClose) {}

    /// 上面没有的方法。
    fn other(&self, method: &str, params: Value) -> Reply<Value> {
        Err(RpcError::no_method(method))
    }
}

/// 没有别的要说的回答：`{}`。
fn done(reply: Reply<()>) -> Reply<Value> {
    reply.map(|()| json!({}))
}

fn request(agent: &dyn Agent, method: &str, params: Value) -> Reply<Value> {
    match method {
        "session.open" => done(agent.session_open(rpc::params(params)?)),
        "config.resolve" => rpc::result(agent.config_resolve(rpc::params(params)?)?),
        "launch" => rpc::result(agent.launch(rpc::params(params)?)?),
        "resume" => rpc::result(agent.resume(rpc::params(params)?)?),
        "locate" => rpc::result(agent.locate(rpc::params(params)?)?),
        "records.read" => rpc::result(agent.records_read(rpc::params(params)?)?),
        "sessions.list" => rpc::result(agent.sessions_list(rpc::params(params)?)?),
        "sessions.search" => rpc::result(agent.sessions_search(rpc::params(params)?)?),
        "handoff.path" => rpc::result(agent.handoff_path(rpc::params(params)?)?),
        "carry.apply" => rpc::result(agent.carry_apply(rpc::params(params)?)?),
        "carry.sync" => rpc::result(agent.carry_sync(rpc::params(params)?)?),
        "carry.own" => rpc::result(agent.carry_own(rpc::params(params)?)?),
        "service.sync" => rpc::result(agent.service_sync(rpc::params(params)?)?),
        "records.image" => rpc::result(agent.records_image(rpc::params(params)?)?),
        "caps" => rpc::result(agent.caps(rpc::params(params)?)?),
        "oneshot" => rpc::result(agent.oneshot(rpc::params(params)?)?),
        "quota" => rpc::result(agent.quota(rpc::params(params)?)?),
        "quota.reset" => rpc::result(agent.quota_reset(rpc::params(params)?)?),
        "view" => rpc::result(agent.view(rpc::params(params)?)?),
        "act.send" => done(agent.act_send(rpc::params(params)?)),
        "act.interrupt" => done(agent.act_interrupt(rpc::params(params)?)),
        "act.push" => done(agent.act_push(rpc::params(params)?)),
        "act.answer" => done(agent.act_answer(rpc::params(params)?)),
        "act.aside" => rpc::result(agent.act_aside(rpc::params(params)?)?),
        "option.set" => done(agent.option_set(rpc::params(params)?)),
        "preview.open" => rpc::result(agent.preview_open(rpc::params(params)?)?),
        "hosts.list" => rpc::result(agent.hosts_list(rpc::params(params)?)?),
        "reach.command" => rpc::result(agent.reach_command(rpc::params(params)?)?),
        "connect.test" => rpc::result(agent.connect_test(rpc::params(params)?)?),
        "connect.open" => rpc::result(agent.connect_open(rpc::params(params)?)?),
        "view.open" => rpc::result(agent.view_open(rpc::params(params)?)?),
        "view.select" => rpc::result(agent.view_select(rpc::params(params)?)?),
        "view.action" => rpc::result(agent.view_action(rpc::params(params)?)?),
        "files.open" => rpc::result(agent.files_open(rpc::params(params)?)?),
        "files.list" => rpc::result(agent.files_list(rpc::params(params)?)?),
        "files.stat" => rpc::result(agent.files_stat(rpc::params(params)?)?),
        "files.get" => done(agent.files_get(rpc::params(params)?)),
        "files.put" => done(agent.files_put(rpc::params(params)?)),
        "files.mkdir" => done(agent.files_mkdir(rpc::params(params)?)),
        "files.rename" => done(agent.files_rename(rpc::params(params)?)),
        "files.chmod" => done(agent.files_chmod(rpc::params(params)?)),
        "files.remove" => done(agent.files_remove(rpc::params(params)?)),
        "notify.send" => done(agent.notify_send(rpc::params(params)?)),
        "export.render" => rpc::result(agent.export_render(rpc::params(params)?)?),
        "field.options" => rpc::result(agent.field_options(rpc::params(params)?)?),
        "command.run" => rpc::result(agent.command_run(rpc::params(params)?)?),
        "link.open" => rpc::result(agent.link_open(rpc::params(params)?)?),
        "mention.list" => rpc::result(agent.mention_list(rpc::params(params)?)?),
        "catalog.search" => rpc::result(agent.catalog_search(rpc::params(params)?)?),
        "context.open" => rpc::result(agent.context_open(rpc::params(params)?)?),
        "secret.list" => rpc::result(agent.secret_list(rpc::params(params)?)?),
        "secret.get" => rpc::result(agent.secret_get(rpc::params(params)?)?),
        "forge.requests" => rpc::result(agent.forge_requests(rpc::params(params)?)?),
        "forge.checks" => rpc::result(agent.forge_checks(rpc::params(params)?)?),
        "forge.test" => rpc::result(agent.forge_test(rpc::params(params)?)?),
        "forge.create" => rpc::result(agent.forge_create(rpc::params(params)?)?),
        "trigger.watch" => done(agent.trigger_watch(rpc::params(params)?)),
        "trigger.unwatch" => done(agent.trigger_unwatch(rpc::params(params)?)),
        "job.plan" => rpc::result(agent.job_plan(rpc::params(params)?)?),
        "step.run" => rpc::result(agent.step_run(rpc::params(params)?)?),
        "runner.wrap" => rpc::result(agent.runner_wrap(rpc::params(params)?)?),
        "runner.done" => rpc::result(agent.runner_done(rpc::params(params)?)?),
        "events.push" => done(agent.events_push(rpc::params(params)?)),
        other => agent.other(other, params),
    }
}

fn notified(agent: &dyn Agent, method: &str, params: Value) {
    match method {
        "bind.set" => {
            if let Ok(bind) = serde_json::from_value(params) {
                agent.bind_set(bind);
            }
        }
        "connect.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.connect_close(close);
            }
        }
        "view.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.view_close(close);
            }
        }
        "files.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.files_close(close);
            }
        }
        "share.changed" => {
            if let Ok(changed) = serde_json::from_value(params) {
                agent.share_changed(changed);
            }
        }
        "session.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.session_close(close);
            }
        }
        _ => {}
    }
}

thread_local! {
    /// 这个线程做的请求 kuaid 还等不等
    static STOPPED: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
    /// 现在这个线程做的请求是谁发来的
    static HOST: RefCell<Option<Host>> = const { RefCell::new(None) };
}

/// 现在这个线程做的请求 kuaid 不等了（超时、用户取消、发起的那一端断开）：做得久的看着它停手。
pub fn cancelled() -> bool {
    Stop::here().asked()
}

/// 一个请求 kuaid 还等不等。[`cancelled`] 只认做请求的那个线程，另起的线程要带着它。
#[derive(Clone, Default)]
pub struct Stop(Option<Arc<AtomicBool>>);

impl Stop {
    /// 现在这个线程做的请求的。
    pub fn here() -> Stop {
        Stop(STOPPED.with_borrow(Clone::clone))
    }

    pub fn asked(&self) -> bool {
        (self.0.as_ref()).is_some_and(|flag| flag.load(Ordering::Relaxed))
    }

    /// 这个线程也在做那个请求：里面的 [`cancelled`] 照它答。
    pub fn adopt(self) {
        STOPPED.set(self.0);
    }
}

thread_local! {
    static AFTER: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// 现在这个线程做的请求，回答发出去以后再做 `work`：正在打开的页面变了，要先有回答再说变了。
pub fn after_reply(work: impl FnOnce() + 'static) {
    AFTER.with_borrow_mut(|all| all.push(Box::new(work)));
}

/// 在标准输入输出上服务，读到头返回。
pub fn serve(agent: Arc<dyn Agent>) {
    serve_on(agent, BufReader::new(std::io::stdin()), std::io::stdout());
}

/// 在给的这一对管子上服务（测试用进程里的管子）。
pub fn serve_on(agent: Arc<dyn Agent>, input: impl BufRead, output: impl Write + Send + 'static) {
    let peer = Peer::new(output);
    let reader = peer.clone();
    // 正在做的：请求的编号 → 不等了
    let working: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>> = Arc::default();
    let on = |incoming| match incoming {
        Incoming::Request { id, method, params } => {
            if method == "initialize" {
                let reply = rpc::params::<Initialize>(params)
                    .and_then(|init| rpc::result(agent.initialize(init, Host(peer.clone()))));
                peer.respond(id, reply);
                return;
            }
            let stopped = Arc::new(AtomicBool::new(false));
            let number = id.as_u64().unwrap_or_default();
            (working.lock().unwrap_or_else(|e| e.into_inner())).insert(number, stopped.clone());
            let (agent, peer, working) = (agent.clone(), peer.clone(), working.clone());
            std::thread::spawn(move || {
                STOPPED.set(Some(stopped));
                HOST.set(Some(Host(peer.clone())));
                // panic 的也要答：不答的话 kuaid 等满时限才知道。原因由 panic 的钩子写进日志
                let reply = catch_unwind(AssertUnwindSafe(|| {
                    request(agent.as_ref(), &method, params)
                }));
                let reply = reply.unwrap_or_else(|_| Err(broken()));
                (working.lock().unwrap_or_else(|e| e.into_inner())).remove(&number);
                peer.respond(id, reply);
                for work in AFTER.take() {
                    let _ = catch_unwind(AssertUnwindSafe(work));
                }
            });
        }
        Incoming::Notify { method, params } => match method.as_str() {
            "ping" => peer.notify("pong", params),
            "cancel" => {
                let working = working.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(stopped) = params["id"].as_u64().and_then(|id| working.get(&id)) {
                    stopped.store(true, Ordering::Relaxed);
                }
            }
            // 这个线程没了插件就没了
            _ => drop(catch_unwind(AssertUnwindSafe(|| {
                notified(agent.as_ref(), &method, params)
            }))),
        },
    };
    // kuaid 发来的不会坏，也不限多长
    reader.each(input, usize::MAX, on, |_| {});
    let _ = catch_unwind(AssertUnwindSafe(|| agent.closing()));
    reader.finish();
}

fn broken() -> RpcError {
    RpcError::other("插件内部出错，请查看插件日志")
        .en("The plugin failed internally. See the plugin's log.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 处理时_panic_的_回内部出错_别的照样做() {
        struct Bad;
        impl Agent for Bad {
            fn bind_set(&self, _: BindSet) {
                panic!("通知");
            }
            fn other(&self, method: &str, _: Value) -> Reply<Value> {
                match method {
                    "ok" => Ok(json!(1)),
                    _ => panic!("请求"),
                }
            }
        }
        let bind = BindSet {
            at: At::default(),
            conversation: String::new(),
        };
        let bind = json!({ "method": "bind.set", "params": bind });
        let input = format!("{bind}\n{{\"id\":1,\"method\":\"bad\"}}\n");
        let (answers, out) = std::io::pipe().unwrap();
        let (read, mut write) = std::io::pipe().unwrap();
        std::thread::spawn(move || serve_on(Arc::new(Bad), BufReader::new(read), out));
        write.write_all(input.as_bytes()).unwrap();
        let mut answers = BufReader::new(answers);
        let mut next = || {
            let mut line = String::new();
            answers.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        assert_eq!(next()["error"], json!(broken()));
        writeln!(write, r#"{{"id":2,"method":"ok"}}"#).unwrap();
        assert_eq!(next()["result"], 1);
    }

    #[test]
    fn 一次性问答写出的字_不等下一段也按时报() {
        struct Slow;
        impl Agent for Slow {
            fn other(&self, _: &str, _: Value) -> Reply<Value> {
                let said = crate::oneshot::Said::new("k");
                said.during(|| {
                    said.heard("一");
                    std::thread::sleep(std::time::Duration::from_millis(900));
                });
                Ok(json!(1))
            }
        }
        let (answers, out) = std::io::pipe().unwrap();
        let (read, mut write) = std::io::pipe().unwrap();
        std::thread::spawn(move || serve_on(Arc::new(Slow), BufReader::new(read), out));
        writeln!(write, r#"{{"id":1,"method":"ask"}}"#).unwrap();
        let mut lines = BufReader::new(answers).lines();
        let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        let told = next();
        assert_eq!(told["method"], "oneshot.output");
        assert_eq!(told["params"], json!({ "key": "k", "text": "一" }));
        assert_eq!(next()["result"], 1, "没写字的不报");
    }

    #[test]
    fn 回答以后再做的_在回答后面() {
        struct Later(std::sync::OnceLock<Host>);
        impl Agent for Later {
            fn initialize(&self, _: Initialize, host: Host) -> Initialized {
                let _ = self.0.set(host);
                Initialized {
                    protocol: crate::PROTOCOL,
                    lanes: Lanes::default(),
                    methods: None,
                }
            }
            fn other(&self, _: &str, _: Value) -> Reply<Value> {
                let host = self.0.get().unwrap().clone();
                after_reply(move || host.log("后"));
                Ok(json!("先"))
            }
        }
        let (read, mut write) = std::io::pipe().unwrap();
        let (answers, out) = std::io::pipe().unwrap();
        let later = Arc::new(Later(std::sync::OnceLock::new()));
        std::thread::spawn(move || serve_on(later, BufReader::new(read), out));
        writeln!(
            write,
            r#"{{"id":1,"method":"initialize","params":{{"protocol":4}}}}"#
        )
        .unwrap();
        writeln!(write, r#"{{"id":2,"method":"x"}}"#).unwrap();
        let lines = BufReader::new(answers).lines().skip(1).take(2);
        let said: Vec<Value> = lines
            .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
            .collect();
        assert_eq!(said[0]["result"], "先");
        assert_eq!(said[1]["params"]["text"], "后");
    }

    #[test]
    fn 不等了的请求_做的那个线程看得到() {
        struct Slow;
        impl Agent for Slow {
            fn other(&self, method: &str, _: Value) -> Reply<Value> {
                for _ in 0..500 {
                    if cancelled() {
                        return Ok(json!("停了"));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(RpcError::other(method))
            }
        }
        let (read, mut write) = std::io::pipe().unwrap();
        let (answers, out) = std::io::pipe().unwrap();
        std::thread::spawn(move || serve_on(Arc::new(Slow), BufReader::new(read), out));
        for id in [1, 2] {
            writeln!(write, r#"{{"id":{id},"method":"slow","params":{{}}}}"#).unwrap();
        }
        writeln!(write, r#"{{"method":"cancel","params":{{"id":2}}}}"#).unwrap();
        let mut line = String::new();
        BufReader::new(answers).read_line(&mut line).unwrap();
        let answer: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(
            (&answer["id"], &answer["result"]),
            (&json!(2), &json!("停了"))
        );
    }
}
