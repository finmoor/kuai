//! 同一家程序几个账号各用一个配置目录：恢复、归档后继续要照会话里现在用着的那个。用假的 Claude Code。

use super::*;

/// 会话 `term` 的对话里有这一句。
fn said(home: &Home, term: &str, text: &str) {
    home.wait(text, || {
        let shown = home.kuai(&["session", "capture", term, "-n", "20"]);
        shown.contains(text).then_some(())
    });
}

/// 会话 `term` 连着的对话，闲下来以后的。
fn talk(home: &Home, term: &str) -> String {
    let shown = home.talking(term, "idle");
    let session = shown["talk"]["session"].as_str();
    session.unwrap_or_else(|| panic!("{shown}")).to_string()
}

#[test]
fn 换过账号的会话_休眠恢复_归档后继续_还是那个账号() {
    let Some(home) = Home::new() else { return };
    let code = home.dir.join("code");
    std::fs::create_dir_all(&code).unwrap();
    let code = code.to_string_lossy().into_owned();
    // 不带 `--settings`：目录照环境变量
    let command = rules::claude(&home);
    let (command, _) = command.split_once(" --settings").unwrap();
    let dir = |name: &str| home.dir.join(name).to_string_lossy().into_owned();
    let (first, second) = (dir("a"), dir("b"));
    let preset = ["--name", "a", "--command", command, "--home", &first];
    home.kuai(&[&["preset", "add"], &preset[..]].concat());
    let term = home.kuai(&["session", "new", "--cwd", &code, "-q", "--preset", "a"]);
    let before = talk(&home, &term);
    assert!(Path::new(&first).join("sessions").is_dir());

    // 退出来，换一个账号再运行
    home.kuai(&["session", "keys", &term, "Ctrl+C"]);
    home.wait("退出", || {
        let left = home.api("term.programs", json!({ "term": term }));
        left["items"].as_array().unwrap().is_empty().then_some(())
    });
    let typed = match cfg!(windows) {
        true => format!("set CLAUDE_CONFIG_DIR={second}&& {command}"),
        false => format!("CLAUDE_CONFIG_DIR='{second}' {command}"),
    };
    home.kuai(&["session", "send", &term, "--no-paste", "--enter", &typed]);
    home.wait("换成新的对话", || {
        let shown = home.json(&["session", "show", &term]);
        let talk = &shown["talk"];
        (talk["status"] == "idle" && talk["session"].is_string() && talk["session"] != before[..])
            .then_some(())
    });
    let now = talk(&home, &term);
    home.kuai(&["session", "send", &term, "换了账号"]);
    said(&home, &term, "收到：换了账号");

    // 休眠再恢复：接着的还是第二个账号的对话
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    home.kuai(&["session", "wake", &term]);
    assert_eq!(talk(&home, &term), now);
    home.kuai(&["session", "send", &term, "醒了"]);
    said(&home, &term, "收到：醒了");

    // 休眠着、常驻进程又重新起来以后归档：照归档里写的命令继续，也是它
    home.talking(&term, "idle");
    home.kuai(&["session", "sleep", &term]);
    home.stop();
    home.archive(&term);
    let list = home.api("archive.list", json!({}));
    let archived = &list["items"][0];
    assert_eq!(archived["resume"], now[..], "{archived}");
    let start = archived["start"]["command"].as_str().unwrap();
    assert!(
        start.starts_with("CLAUDE_CONFIG_DIR=") && start.ends_with(command),
        "{start}"
    );
    let (dir, _) = start.split_once(' ').unwrap();
    let dir = dir.trim_start_matches("CLAUDE_CONFIG_DIR=");
    let shown = second.replace('\\', "/");
    assert!(
        dir.trim_matches('"')
            .replace('\\', "/")
            .ends_with(&shown[shown.len() - 20..]),
        "{dir}"
    );
}
