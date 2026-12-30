//! 会话之间互发消息：几台隔离的常驻进程，经替身的 ssh 连着，会话里跑的是假的 Claude Code。

use super::rules::claude;
use super::sync::reaches;
use super::*;

/// 编号是 `code` 的一台，开着一个对话；回会话的编号。
fn desk(home: &Home, code: &str, name: &str) -> String {
    home.kuai(&["host", "code", code]);
    let command = claude(home);
    let config = home.dir.join("fake/config");
    let add = ["preset", "add", "--name", "假", "--program", "claude"];
    let more = ["--home", &*config.to_string_lossy(), "--command", &command];
    home.kuai(&[&add[..], &more[..]].concat());
    let cwd = home.dir.join("code");
    std::fs::create_dir_all(&cwd).unwrap();
    let cwd = cwd.to_string_lossy();
    let new = ["session", "new", "--preset", "假", "--cwd", &cwd];
    let term = home.kuai(&[&new[..], &["--name", name, "-q", "你好"]].concat());
    said(home, &term, "收到：你好");
    home.talking(&term, "idle");
    term
}

/// 对话里的文字。
fn talk(home: &Home, term: &str) -> String {
    home.run(&["session", "capture", term, "-n", "40"]).1
}

/// 等到对话里有 `part`。
fn said(home: &Home, term: &str, part: &str) -> String {
    let check = || {
        let all = talk(home, term);
        all.contains(part).then_some(all)
    };
    home.wait_or(part, check, || {
        format!("{}\n{}", talk(home, term), home.log())
    })
}

/// 在 `term` 里运行 `kuai session send …`。
fn send(home: &Home, term: &str, args: &[&str]) -> (bool, String) {
    let out = home
        .command()
        .env("KUAI_TERM", term)
        .args(["session", "send"])
        .args(args)
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.success(), text(&out.stdout) + &text(&out.stderr))
}

/// `@` 候选里的会话是这几个。
fn lists(home: &Home, ask: &Value, want: &[&str]) {
    let list = || home.api("plugin.mention", ask.clone())["items"].clone();
    let same = || {
        let items = list();
        let all = items.as_array().unwrap().iter();
        (all.map(|item| item["detail"].as_str().unwrap())
            .eq(want.iter().copied()))
        .then_some(())
    };
    home.wait_or("会话的候选", same, || list().to_string())
}

#[test]
fn 两台主机的会话互发_答完自动送回_只连得上一个方向也行() {
    let (Some(mut pc), Some(laptop)) = (Home::new(), Home::new()) else {
        return;
    };
    let far = desk(&laptop, "dev2", "退款页");
    // 只有 pc 的名单里有 laptop
    reaches(&mut pc, &[("laptop", &laptop)]);
    let near = desk(&pc, "desk", "退款回调");
    pc.kuai(&["--host", "laptop", "session", "list"]);
    let number = |home: &Home, term: &str| {
        let shown = home.json(&["session", "show", term]);
        shown["number"].as_str().unwrap().to_string()
    };
    let (there, here) = (number(&laptop, &far), number(&pc, &near));
    assert!(there.starts_with("dev2-t0") && here.starts_with("desk-t0"));

    // 会话号直接当会话用，不用写 --host
    let shown = pc.json(&["session", "show", &there]);
    assert_eq!(shown["term"], json!(far), "{shown}");
    let err = pc.fails(&["session", "show", "nope-t001"]);
    assert!(err.contains("nope"), "{err}");

    // 名单里有对方的一边发
    let (ok, out) = send(&pc, &near, &[&there, "字段定了没有", "--reply"]);
    assert!(ok && out.contains(&there), "{out}");
    let got = said(&laptop, &far, "字段定了没有");
    assert!(got.contains(&here) && got.contains("退款回调"), "{got}");
    let back = said(&pc, &near, "kind=\"reply\"");
    assert!(back.contains(&format!("from=\"{there}\"")), "{back}");
    assert!(back.contains("收到："), "{back}");

    // 名单里没有对方的一边发：等对方来取
    let (ok, out) = send(&laptop, &far, &[&here, "那边改好了吗", "--reply"]);
    assert!(ok, "{out}");
    said(&pc, &near, "那边改好了吗");
    said(&laptop, &far, "kind=\"reply\"");

    // `@` 候选：写着项目和名称，别的主机的加上主机；`limit` 只管插件给的
    let ask = json!({ "query": "", "cwd": pc.dir.join("code"), "limit": 1 });
    lists(&pc, &ask, &["code · 退款回调", "code · 退款页 · laptop"]);
    let ask = json!({ "query": "CODE", "session": near });
    lists(&pc, &ask, &["code · 退款页 · laptop"]);

    // 告知的不送回；没有这个会话的当场说
    let (ok, out) = send(&pc, &near, &[&there, "我先合并了", "--note"]);
    assert!(ok, "{out}");
    said(&laptop, &far, "我先合并了");
    let (ok, out) = send(&pc, &near, &["dev2-t999", "在吗", "--reply"]);
    assert!(!ok && out.contains("会话已结束"), "{out}");
}
