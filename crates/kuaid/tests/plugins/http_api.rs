//! 「HTTP 接口」：灯、按键、脚本经它看会话的状态、停止、发话、运行任务；状态变了请求填好的网址。

use super::starts::Starts;
use super::sync::reaches;
use super::*;

/// 发一个请求（`GET /state`），回状态码和 JSON；连不上是 None。
fn call(port: u16, line: &str, body: &str) -> Option<(u16, Value)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer s3cret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .ok()?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).ok()?;
    let (head, body) = reply.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).ok()?))
}

/// 装上、填好设置，等端口开了，回端口。
fn listening(home: &Home, more: &[String]) -> u16 {
    home.add("http-api");
    let port = listener().local_addr().unwrap().port();
    let port_is = format!("port={port}");
    let mut args = vec!["plugin", "config", "http-api", "token=s3cret", &port_is];
    args.extend(more.iter().map(String::as_str));
    home.kuai(&args);
    home.wait("端口开了", || call(port, "GET /state", ""));
    port
}

#[test]
fn 状态变了请求网址_停止_发话_运行任务() {
    let Some(starts) = Starts::new() else { return };
    let home = &starts.home;
    let lamp = Server::new(|_| (200, json!({})));
    let url = |state: &str| format!("on_{state}={}/{state}", lamp.url);
    let mut more = ["waiting", "running", "idle"].map(url).to_vec();
    more.push("control=true".into());
    let port = listening(home, &more);
    let lit = |state: &str| loop {
        let asked = lamp.next(state);
        if asked.line == format!("POST /{state}") {
            return asked.body;
        }
    };
    // 一个会话都没有：全部空闲
    assert_eq!(lit("idle")["sessions"], json!([]));

    let term = starts.open(&starts.command, "slow");
    let body = lit("running");
    assert_eq!(
        (&body["running"], &body["sessions"][0]["id"]),
        (&json!(1), &json!(term))
    );
    let (_, all) = call(port, "GET /sessions", "").unwrap();
    let one = &all["sessions"][0];
    assert_eq!(
        (&one["state"], &one["program"]),
        (&json!("running"), &json!("claude")),
        "{all}"
    );
    let cancel = format!("POST /sessions/{term}/cancel");
    let stopped = Some((200, json!({ "stopped": [term] })));
    assert_eq!(call(port, &cancel, ""), stopped);
    lit("idle");

    let send = format!("POST /sessions/{term}/send");
    let sent = Some((200, json!({ "sent": term })));
    assert_eq!(call(port, &send, "run: npm test"), sent);
    assert_eq!(lit("waiting")["sessions"][0]["id"], term);
    // 等确认的停不了、批准不了，到 Kuai 里处理
    let (status, why) = call(port, &cancel, "").unwrap();
    let waiting = "The program is waiting for an answer.";
    assert_eq!((status, &why["error"]), (502, &json!(waiting)));
    let approve = format!("POST /sessions/{term}/approve");
    assert_eq!(call(port, &approve, "").unwrap().0, 404);
    let ask = home.api("session.get", json!({ "id": term }))["talk"]["ask"]["ask"].clone();
    let answer = json!({ "id": term, "ask": ask["id"], "choice": ask["choices"][0]["id"] });
    home.api("chat.answer", answer);
    lit("idle");
    assert_eq!(call(port, &send, "你好"), sent);
    starts.heard(&term, "你好");
    // 普通终端不收：字会被当成命令
    let shell = home.kuai(&["session", "new", "-q"]);
    let send = format!("POST /sessions/{shell}/send");
    assert_eq!(call(port, &send, "echo 1").unwrap().0, 404);

    let add = ["task", "add", "--name", "build", "--repo", "-"];
    home.kuai(&[&add[..], &["--command", "echo", "--prompt", "built"]].concat());
    let (status, ran) = call(port, "POST /tasks/build/run", "").unwrap();
    let runs = home.json(&["task", "runs", "build"]);
    assert_eq!(
        (status, &ran["run"]),
        (200, &runs["items"][0]["id"]),
        "{ran}"
    );
}

#[test]
fn 别的主机上的会话也看得到() {
    let (Some(mut pc), Some(server)) = (Home::new(), Starts::new()) else {
        return;
    };
    reaches(&mut pc, &[("server", &server.home)]);
    let port = listening(&pc, &["control=true".into(), "hosts=server".into()]);
    let term = server.open(&server.command, "你好");
    server.heard(&term, "你好");
    let state = |wanted: &str| {
        let id = format!("server:{term}");
        pc.wait_or(
            wanted,
            || {
                let (_, all) = call(port, "GET /sessions", "")?;
                let mut all = all["sessions"].as_array()?.clone().into_iter();
                all.find(|one| one["id"] == id && one["state"] == wanted)
            },
            || format!("{:?}", call(port, "GET /sessions", "")),
        )
    };
    let one = state("idle");
    assert_eq!(
        (&one["host"], &one["program"]),
        (&json!("server"), &json!("claude")),
        "{one}"
    );
    let far = format!("server:{term}");
    let sent = (200, json!({ "sent": far }));
    let send = format!("POST /sessions/{far}/send");
    assert_eq!(call(port, &send, "slow").unwrap(), sent);
    state("running");
    let cancel = format!("POST /sessions/{far}/cancel");
    let stopped = (200, json!({ "stopped": [far] }));
    assert_eq!(call(port, &cancel, "").unwrap(), stopped);
    state("idle");
}
