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
    pub fn log(&self, level: &str, text: &str) {
        self.0
            .notify("host.log", json!({ "level": level, "text": text }));
    }

    /// 告诉 kuaid 这个会话的记录变了。
    pub fn records_dirty(&self, at: &At) {
        self.0.notify("records.dirty", json!({ "at": at }));
    }

    /// 这台主机上现在的会话：`[{id, name, program, cwd, status}]`（`host.sessions`）。
    pub fn sessions(&self) -> Reply<Value> {
        self.0
            .call("host.sessions", json!({}), Duration::from_secs(10))
    }

    /// 报一件事（`host.notice`）：发给勾了这一类的通知渠道、订了它的插件。`kind` 是清单里
    /// `[[notice]]` 的编号。
    pub fn notice(&self, kind: &str, title: &str, text: &str) -> Reply<Value> {
        let params = json!({ "kind": kind, "title": title, "text": text });
        self.0.call("host.notice", params, Duration::from_secs(10))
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
            screen: ScreenWants::default(),
        }
    }

    // 会话开始、结束、绑定
    fn session_open(&self, open: SessionOpen) -> Reply<()> {
        Ok(())
    }
    fn session_close(&self, close: SessionClose) {}
    fn bind_set(&self, bind: BindSet) {}
    fn session_title(&self, title: SessionTitle) {}

    // 会话组
    fn config_resolve(&self, ctx: Ctx) -> Reply<ConfigResolved> {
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

    /// 上面没有的方法。
    fn other(&self, method: &str, params: Value) -> Reply<Value> {
        Err(RpcError::new(
            RpcError::METHOD_NOT_FOUND,
            format!("没有这个方法：{method}"),
        ))
    }
}

fn request(agent: &dyn Agent, method: &str, params: Value) -> Reply<Value> {
    match method {
        "session.open" => agent.session_open(rpc::params(params)?).map(|()| json!({})),
        "config.resolve" => {
            #[derive(serde::Deserialize)]
            struct Ask {
                ctx: Ctx,
            }
            let ask: Ask = rpc::params(params)?;
            rpc::result(agent.config_resolve(ask.ctx)?)
        }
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
        "preview.open" => rpc::result(agent.preview_open(rpc::params(params)?)?),
        "notify.send" => rpc::result(agent.notify_send(rpc::params(params)?)?),
        "export.render" => rpc::result(agent.export_render(rpc::params(params)?)?),
        "command.run" => rpc::result(agent.command_run(rpc::params(params)?)?),
        "trigger.watch" => rpc::result(agent.trigger_watch(rpc::params(params)?)?),
        "trigger.unwatch" => rpc::result(agent.trigger_unwatch(rpc::params(params)?)?),
        "events.push" => rpc::result(agent.events_push(rpc::params(params)?)?),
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
        "session.close" => {
            if let Ok(close) = serde_json::from_value(params) {
                agent.session_close(close);
            }
        }
        "session.title" => {
            if let Ok(title) = serde_json::from_value(params) {
                agent.session_title(title);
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
