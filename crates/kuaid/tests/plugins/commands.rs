//! 命令能放的位置、对着的对象，和做完了交给发起的那一端的事。

use super::*;

/// 开发模式下运行一个插件：清单里 `more` 接在共同的几行后面，代码是 `code`。
fn dev(home: &Home, name: &str, more: &str, code: &str) {
    let head = format!(
        "protocol = 4\nname = \"{name}\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n"
    );
    home.write(&format!("{name}/plugin.toml"), &(head + more));
    home.write(&format!("{name}/main.js"), code);
    std::fs::copy(
        repo("plugins/sdk/kuai.js"),
        home.dir.join(name).join("kuai.js"),
    )
    .unwrap();
    home.kuai(&["plugin", "dev", name]);
}

/// 要插的字交回来由发起的那一端插：有对话的会话，命令行写出来，不往终端里贴。
#[test]
fn 插字_有对话的写出来() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let term = pi.open("insert", json!({}));
    dev(
        home,
        "hint",
        r#"
[[command]]
id = "add"
name = "插一句"
where = ["session"]
"#,
        r#"require("./kuai.js").serve({ "command.run": () => ({ insert: { text: "两行\n的字\n" } }) });"#,
    );
    let run = ["plugin", "run", "hint/add", "--session", &term];
    assert_eq!(home.kuai(&run), "两行\n的字");
    let insert = json!({ "session": term, "text": "两行\n的字" });
    assert_eq!(home.json(&run), json!({ "insert": insert }));
    let screen = home.kuai(&["session", "capture", &term, "--area", "screen"]);
    assert!(!screen.contains("两行"), "{screen}");
}
