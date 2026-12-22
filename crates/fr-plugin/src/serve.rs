//! 用 Rust 写插件时的架子：读标准输入、把请求分给 [`Agent`] 的各个方法、把回答写到标准输出。
//!
//! 请求各在自己的线程里做（处理请求时不能挡住读输入；同时来几个由 kuaid 照握手报的道数管着）；
//! 通知按来的先后当场做。心跳当场回。

use std::io::{BufRead, BufReader, Write};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::proto::*;
use crate::rpc::{self, Incoming, Peer, RpcError};

pub type Reply<T> = Result<T, RpcError>;

/// 插件问 kuaid 的口。
#[derive(Clone)]
pub struct Host(Arc<Peer>);

impl Host {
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
        rpc::params(answer).map(|found: HostSessions| found.sessions)
    }

    /// 报一件事（`host.notice`）。
    pub fn notice(&self, notice: &HostNotice) -> Reply<Value> {
        (self.0).call("host.notice", json!(notice), Duration::from_secs(10))
    }

    /// 告诉 kuaid 这个触发器该运行了（[`TriggerFired`]）。
    pub fn trigger_fired(&self, key: &str, summary: &str) {
        self.0
            .notify("trigger.fired", json!({ "key": key, "summary": summary }));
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
        }
    }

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
    fn handoff_path(&self, ask: HandoffAsk) -> Reply<HandoffPath> {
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
    fn act_answer(&self, act: ActAnswer) -> Reply<()> {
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

    // 菜单里的命令
    fn command_run(&self, run: CommandRun) -> Reply<fr_core::plugins::Outcome> {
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

    // 文件预览
    fn preview_open(&self, ask: PreviewAsk) -> Reply<fr_core::preview::Preview> {
        Err(RpcError::unsupported())
    }

    // 主机来源
    fn hosts_list(&self, ask: HostsAsk) -> Reply<HostsListed> {
        Err(RpcError::unsupported())
    }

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
    fn files_close(&self, close: FilesClose) {}

    /// 上面没有的方法。
    fn other(&self, method: &str, params: Value) -> Reply<Value> {
        Err(RpcError::new(
            RpcError::METHOD_NOT_FOUND,
            format!("没有这个方法：{method}"),
        ))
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
        "handoff.path" => rpc::result(agent.handoff_path(rpc::params(params)?)?),
        "records.image" => rpc::result(agent.records_image(rpc::params(params)?)?),
        "caps" => rpc::result(agent.caps(rpc::params(params)?)?),
        "quota" => rpc::result(agent.quota(rpc::params(params)?)?),
        "view" => rpc::result(agent.view(rpc::params(params)?)?),
        "act.send" => done(agent.act_send(rpc::params(params)?)),
        "act.interrupt" => done(agent.act_interrupt(rpc::params(params)?)),
        "act.answer" => done(agent.act_answer(rpc::params(params)?)),
        "option.set" => done(agent.option_set(rpc::params(params)?)),
        "preview.open" => rpc::result(agent.preview_open(rpc::params(params)?)?),
        "hosts.list" => rpc::result(agent.hosts_list(rpc::params(params)?)?),
        "files.open" => rpc::result(agent.files_open(rpc::params(params)?)?),
        "files.list" => rpc::result(agent.files_list(rpc::params(params)?)?),
        "files.stat" => rpc::result(agent.files_stat(rpc::params(params)?)?),
        "files.get" => done(agent.files_get(rpc::params(params)?)),
        "notify.send" => done(agent.notify_send(rpc::params(params)?)),
        "export.render" => rpc::result(agent.export_render(rpc::params(params)?)?),
        "command.run" => rpc::result(agent.command_run(rpc::params(params)?)?),
        "trigger.watch" => done(agent.trigger_watch(rpc::params(params)?)),
        "trigger.unwatch" => done(agent.trigger_unwatch(rpc::params(params)?)),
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
        "files.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.files_close(close);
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

/// 在标准输入输出上服务，读到头返回。
pub fn serve(agent: Arc<dyn Agent>) {
    serve_on(agent, BufReader::new(std::io::stdin()), std::io::stdout());
}

/// 在给的这一对管子上服务（测试用进程里的管子）。
pub fn serve_on(agent: Arc<dyn Agent>, input: impl BufRead, output: impl Write + Send + 'static) {
    let peer = Peer::new(output);
    let reader = peer.clone();
    reader.read(input, |incoming| match incoming {
        Incoming::Request { id, method, params } => {
            if method == "initialize" {
                let reply = rpc::params::<Initialize>(params)
                    .and_then(|init| rpc::result(agent.initialize(init, Host(peer.clone()))));
                peer.respond(id, reply);
                return;
            }
            let (agent, peer) = (agent.clone(), peer.clone());
            std::thread::spawn(move || {
                let reply = request(agent.as_ref(), &method, params);
                peer.respond(id, reply);
            });
        }
        Incoming::Notify { method, params } => match method.as_str() {
            "ping" => peer.notify("pong", params),
            _ => notified(agent.as_ref(), &method, params),
        },
    });
}
