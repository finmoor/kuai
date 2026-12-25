//! 通知渠道：把一件发生的事（[`fr_core::notice::Notice`]）发到外面。
//!
//! - `webhook`：往一个地址 POST 一段 JSON。`format` 选对方认的写法：原样的（`json`），或 Slack、飞书、
//!   企业微信、钉钉的群机器人要的那种。
//! - `telegram`：经机器人发给一个聊天。

use std::io::Write as _;
use std::process::Stdio;
use std::sync::Arc;

use fr_core::form::Values;
use fr_core::notice::Notice;
use fr_plugin::proto::NotifySend;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Reply};
use serde_json::{Value, json};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: MANIFEST,
    icons: &[],
    agent: || Notify::new(),
    shelf: false,
}];

const TELEGRAM: &str = "https://api.telegram.org";

#[derive(Default)]
pub struct Notify;

impl Notify {
    pub fn new() -> Arc<Notify> {
        Arc::new(Notify)
    }
}

impl Agent for Notify {
    fn notify_send(&self, send: NotifySend) -> Reply<()> {
        let (url, body, auth) = request(&send.channel, &send.values, &send.notice)?;
        post(&url, &body, auth.as_deref()).map_err(|err| {
            // 地址里可能带着令牌：报错里不留
            let mut err = err;
            for secret in ["token", "auth"] {
                if let Some(secret) = text(&send.values, secret).filter(|secret| secret.len() >= 6)
                {
                    err.message = err.message.replace(secret, "***");
                }
            }
            err
        })
    }
}

fn text<'a>(values: &'a Values, id: &str) -> Option<&'a str> {
    (values.get(id).and_then(Value::as_str))
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

/// 两行并成一段，前面写是哪台主机。
fn lines(notice: &Notice) -> String {
    let title = match notice.host.is_empty() {
        true => notice.title.clone(),
        false => format!("[{}] {}", notice.host, notice.title),
    };
    match notice.text.is_empty() {
        true => title,
        false => format!("{title}\n{}", notice.text),
    }
}

/// 这个渠道这一次要发的：地址、内容、`Authorization` 头。
pub fn request(
    channel: &str,
    values: &Values,
    notice: &Notice,
) -> Reply<(String, Value, Option<String>)> {
    let missing = |what: &str| {
        RpcError::new(RpcError::INVALID_PARAMS, format!("没填 {what}"))
            .en(format!("{what} is required"))
    };
    match channel {
        "webhook" => {
            let url = text(values, "url").ok_or_else(|| missing("url"))?;
            let words = lines(notice);
            let body = match text(values, "format").unwrap_or("json") {
                "slack" => json!({ "text": words }),
                "feishu" => json!({ "msg_type": "text", "content": { "text": words } }),
                "wecom" | "dingtalk" => json!({ "msgtype": "text", "text": { "content": words } }),
                _ => {
                    serde_json::to_value(notice).map_err(|err| RpcError::other(err.to_string()))?
                }
            };
            Ok((
                url.to_string(),
                body,
                text(values, "auth").map(str::to_string),
            ))
        }
        "telegram" => {
            let token = text(values, "token").ok_or_else(|| missing("token"))?;
            let chat = text(values, "chat").ok_or_else(|| missing("chat"))?;
            let api = text(values, "api")
                .unwrap_or(TELEGRAM)
                .trim_end_matches('/');
            let body = json!({ "chat_id": chat, "text": lines(notice) });
            Ok((format!("{api}/bot{token}/sendMessage"), body, None))
        }
        _ => Err(RpcError::unsupported()),
    }
}

/// 最多等这么久（秒）
const TIMEOUT: &str = "20";

/// POST 一段 JSON；对方回的不是 2xx 算没发出去。交给主机上的 curl 发：常驻进程是只依赖纯 Rust 库的
/// 静态程序，不带 TLS。地址、请求头、内容从标准输入给它（`--config -`），不进命令行（进程列表里看得到
/// 命令行，地址和头里有令牌）。代理照环境变量走。
fn post(url: &str, body: &Value, auth: Option<&str>) -> Reply<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        let err = RpcError::other("地址要以 http:// 或 https:// 开头")
            .en("The address must start with http:// or https://");
        return Err(err.en("The URL must start with http:// or https://"));
    }
    let mut config = String::new();
    let mut set = |key: &str, value: &str| -> Reply<()> {
        // 一项一行：值里带换行的不发（地址、头里混进别的头）
        if value.contains(['\n', '\r']) {
            let err = RpcError::other("地址、令牌中不能有换行")
                .en("The address and token cannot contain line breaks");
            return Err(err.en("The URL and token cannot contain line breaks"));
        }
        let quoted = value.replace('\\', "\\\\").replace('"', "\\\"");
        config.push_str(&format!("{key} = \"{quoted}\"\n"));
        Ok(())
    };
    set("url", url)?;
    set("header", "Content-Type: application/json")?;
    if let Some(auth) = auth {
        set("header", &format!("Authorization: {auth}"))?;
    }
    set("user-agent", &format!("Kuai/{}", env!("CARGO_PKG_VERSION")))?;
    set("data-binary", &body.to_string())?;

    let mut command = std::process::Command::new("curl");
    command
        // 对方回的内容后面另起一行写状态码
        .args(["--silent", "--show-error", "--max-time", TIMEOUT])
        .args(["--write-out", "\\n%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW：这个进程没有控制台，不加就给 curl 新开一个
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => {
            RpcError::other("此主机上没有 curl").en("curl not found on this host")
        }
        _ => RpcError::other(err.to_string()),
    })?;
    if let Some(mut stdin) = child.stdin.take() {
        // curl 先退出了（参数不认）写不进去：原因在它的报错里
        let _ = stdin.write_all(config.as_bytes());
    }
    let output = (child.wait_with_output()).map_err(|err| RpcError::other(err.to_string()))?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        return Err(RpcError::other(match reason.trim() {
            "" => format!("curl: {}", output.status),
            reason => reason.to_string(),
        }));
    }
    let reply = String::from_utf8_lossy(&output.stdout);
    match reply.trim_end().rsplit('\n').next().unwrap_or_default() {
        code if code.starts_with('2') => Ok(()),
        code => Err(RpcError::other(format!("HTTP {code}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    fn notice() -> Notice {
        Notice {
            seq: 7,
            kind: "ask".into(),
            at: 1_800_000_000_000,
            host: "dev".into(),
            title: "「修登录」等待确认".into(),
            text: "允许运行命令？".into(),
            ..Notice::default()
        }
    }

    fn values(pairs: &[(&str, &str)]) -> Values {
        (pairs.iter())
            .map(|(id, value)| (id.to_string(), json!(value)))
            .collect()
    }

    #[test]
    fn 各种格式的内容() {
        let at = |format: &str| {
            let values = values(&[("url", "http://x/hook"), ("format", format)]);
            request("webhook", &values, &notice()).unwrap().1
        };
        assert_eq!(at("json")["title"], "「修登录」等待确认");
        assert_eq!(at("json")["seq"], 7);
        assert_eq!(
            at("slack"),
            json!({ "text": "[dev] 「修登录」等待确认\n允许运行命令？" })
        );
        assert_eq!(
            at("feishu")["content"]["text"],
            "[dev] 「修登录」等待确认\n允许运行命令？"
        );
        assert_eq!(
            at("dingtalk")["text"]["content"],
            at("wecom")["text"]["content"]
        );
        let telegram = values(&[("token", "123:abc"), ("chat", "42")]);
        let (url, body, _) = request("telegram", &telegram, &notice()).unwrap();
        assert_eq!(url, "https://api.telegram.org/bot123:abc/sendMessage");
        assert_eq!(body["chat_id"], "42");
        // 没填的、没有的渠道
        assert!(request("webhook", &Values::new(), &notice()).is_err());
        assert!(request("pager", &Values::new(), &notice()).is_err());
    }

    /// 本机起一个只答一次的 HTTP 服务：回 `status`，把收到的请求交回来。
    fn serve_once(status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let (mut head, mut length) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).unwrap();
            let mut stream = reader.into_inner();
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            stream.write_all(reply.as_bytes()).unwrap();
            format!("{head}\n{}", String::from_utf8_lossy(&body))
        });
        (url, handle)
    }

    #[test]
    fn 发得出去_带着请求头_对方拒绝的报错里不带密码() {
        let (url, served) = serve_once("200 OK");
        let send = NotifySend {
            channel: "webhook".into(),
            values: values(&[
                ("url", &url),
                ("format", "slack"),
                ("auth", "Bearer s3cret-key"),
            ]),
            notice: notice(),
        };
        Notify.notify_send(send).unwrap();
        let got = served.join().unwrap();
        assert!(
            got.to_ascii_lowercase()
                .contains("authorization: bearer s3cret-key"),
            "{got}"
        );
        assert!(got.contains("允许运行命令？"), "{got}");

        let (url, served) = serve_once("403 Forbidden");
        let api = url.trim_end_matches("/hook").to_string();
        let send = NotifySend {
            channel: "telegram".into(),
            values: values(&[("token", "123456:secret"), ("chat", "42"), ("api", &api)]),
            notice: notice(),
        };
        let err = Notify.notify_send(send).unwrap_err();
        assert_eq!(err.message, "HTTP 403");
        assert!(
            served
                .join()
                .unwrap()
                .contains("/bot123456:secret/sendMessage")
        );
    }
}
