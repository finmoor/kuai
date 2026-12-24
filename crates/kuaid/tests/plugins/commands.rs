//! 命令能放的位置、对着的对象，和做完了交给发起的那一端的事。

use super::*;

/// 开发模式下运行一个插件：清单里 `more` 接在共同的几行后面，代码是 `code`。
pub(super) fn dev(home: &Home, name: &str, more: &str, code: &str) {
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

/// 连接方式没做 `connect.test` 的：测试时说不支持，不说内部的方法名。
#[test]
fn 连接方式_没做测试的说得清() {
    let Some(home) = Home::new() else { return };
    dev(
        &home,
        "site",
        r#"
[[connect]]
id = "site"
name = "网页"
views = ["web"]

[[connect.field]]
id = "url"
label = "网址"
"#,
        r#"require("./kuai.js").serve({ "connect.open": () => ({}) });"#,
    );
    let to = [
        "--connect",
        "site/site",
        "--with",
        "url=http://127.0.0.1:9/",
    ];
    home.kuai(&[&["ssh", "host", "add", "前台"][..], &to].concat());
    let err = home.fails(&["ssh", "host", "test", "前台"]);
    assert!(err.contains("此连接方式不支持测试连接"), "{err}");
    assert!(!err.contains("connect.test"), "{err}");
}

/// 从消息存成提示词，在输入框里打名称插回来；要填的先问。
#[test]
fn 命令_prompts_存_填_插() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    home.add("prompts");
    let term = pi.open("prompts", json!({}));
    let said = "审查 {{目录=src}}";
    pi.send(&term, said);
    pi.said(&term, &format!("收到：{said}"));
    let items = pi.items(&term);
    let item = items.iter().rfind(|item| item["kind"] == "user").unwrap();
    let id = item["id"].as_str().unwrap();
    let on = |command: &'static str| ["plugin", "run", command, "--session", &term];
    let save = [&on("prompts/save")[..], &["--message", id, "--answer"]].concat();
    // 几行的字照样存下
    let text = "text=审查 {{目录=src}}\n只看改动";
    let all = [&save[..], &["name=审查", "--answer", text]].concat();
    assert_eq!(home.kuai(&all), "已存为提示词");
    // 没有对应的会话画面：写出来，不往终端里贴
    let insert = [
        &on("prompts/insert")[..],
        &["--input", "审", "--answer", "v0=web"],
    ]
    .concat();
    assert_eq!(home.kuai(&insert), "审查 web\n只看改动");
    let shown = home.kuai(&["plugin", "view", "prompts/prompts"]);
    assert!(shown.contains("审查") && shown.contains("1"), "{shown}");
}

/// 各处都有的一条命令，把收到的对象写成一句话。
const ECHO: (&str, &str) = (
    r#"
[[command]]
id = "all"
name = "对着谁"
where = ["session", "file", "repo", "commit", "branch", "message", "link", "input", "app", "later"]
slash = "who"

[[command]]
id = "none"
name = "以后才有"
where = ["later"]
"#,
    r#"require("./kuai.js").serve({ "command.run": ({ target }) => ({ message: JSON.stringify(target) }) });"#,
);

#[test]
fn 命令的位置_对着的对象照给的补齐() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    let term = pi.open("places", json!({}));
    pi.send(&term, "你好");
    pi.said(&term, "收到：你好");
    dev(home, "echo", ECHO.0, ECHO.1);

    // 不认得的位置：别的几处照样有，一处都不认得的整条没有，都说得出
    let shown = home.kuai(&["plugin", "show", "echo"]);
    for said in [
        "command[0].where = later",
        "command[1].where = later",
        "此版本不支持：命令 none",
    ] {
        assert!(shown.contains(said), "没有 {said}：{shown}");
    }
    let listed = |place: &str| home.kuai(&["plugin", "commands", place, "-q"]);
    for place in ["session", "commit", "input", "app"] {
        assert_eq!(listed(place), "echo/all", "{place}");
    }
    let err = home.fails(&["plugin", "commands", "later"]);
    assert!(err.contains("没有这个位置：later"), "{err}");
    let table = home.kuai(&["plugin", "commands"]);
    assert!(table.contains("输入框 /who、快速打开"), "{table}");

    let run = |on: &[&str]| home.run(&[&["plugin", "run", "echo/all"][..], on].concat());
    let target = |on: &[&str]| -> Value {
        let (ok, out, err) = run(on);
        assert!(ok, "{on:?}：{err}");
        serde_json::from_str(&out).unwrap()
    };
    let fails = |on: &[&str], said: &str| {
        let (ok, out, err) = run(on);
        assert!(!ok && err.contains(said), "{on:?}：{out}\n{err}");
    };
    assert_eq!(target(&["--app"]), json!({ "kind": "app" }));
    fails(&[], "请指定对象");

    // 会话里的几种：名字、程序、目录照会话的
    let inside = |more: Value| {
        let mut all = target(&["--session", &term]);
        assert_eq!(
            (&all["kind"], &all["session"], &all["program"]),
            (&json!("session"), &json!(term), &json!("pi-agent/pi"))
        );
        assert_eq!(all["path"], json!(pi.code));
        for (key, value) in more.as_object().unwrap() {
            all[key] = value.clone();
        }
        all
    };
    let items = pi.items(&term);
    let one = |kind: &str| items.iter().rfind(|item| item["kind"] == kind).unwrap();
    for (kind, role) in [("user", "user"), ("assistant", "assistant")] {
        let item = one(kind);
        let wanted = json!({
            "kind": "message", "item": item["id"], "role": role, "text": item["text"],
        });
        let id = item["id"].as_str().unwrap();
        let on = ["--session", &term, "--message", id];
        assert_eq!(target(&on), inside(wanted));
    }
    fails(&["--session", &term, "--message", "none"], "未找到这条消息");
    let on = ["--session", &term, "--input", " 买 菜 "];
    let wanted = json!({ "kind": "input", "text": "买 菜" });
    assert_eq!(target(&on), inside(wanted));
    let on = ["--session", &term, "--link", "https://a.example/x:8"];
    let wanted = json!({ "kind": "link", "url": "https://a.example/x:8" });
    assert_eq!(target(&on), inside(wanted));
    // 会话里的路径就是文件，另有是哪个会话的
    home.write("app/a.txt", "x");
    let file = home.dir.join("app").join("a.txt");
    let file = file.to_string_lossy().into_owned();
    let lined = format!("{file}:12");
    let wanted = json!({ "kind": "file", "path": file, "line": 12 });
    assert_eq!(target(&["--file", &lined]), wanted);
    let wanted = json!({ "kind": "file", "path": file, "session": term });
    assert_eq!(target(&["--session", &term, "--file", &file]), wanted);
    fails(&["--session", "t999", "--file", &file], "未找到终端会话");
    fails(&["--session", "t999", "--input", "x"], "未找到终端会话");

    // 仓库里的两种：真有这个提交、分支才给插件，编号写成完整的
    let root = home.dir.join("app");
    let path = root.to_string_lossy().into_owned();
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "x"]);
    git(
        &root,
        &["remote", "add", "up/stream", "https://a.example/x/y.git"],
    );
    git(
        &root,
        &["update-ref", "refs/remotes/up/stream/feat/a", "HEAD"],
    );
    let commit = git(&root, &["rev-parse", "HEAD"]);
    let at = |more: Value| {
        let mut all = json!({ "path": path });
        for (key, value) in more.as_object().unwrap() {
            all[key] = value.clone();
        }
        all
    };
    assert_eq!(
        target(&["--repo", &path, "--commit", &commit[..7]]),
        at(json!({ "kind": "commit", "commit": commit }))
    );
    let gone = "0".repeat(40);
    for wrong in ["none", "--all", &gone] {
        let wrong = format!("--commit={wrong}");
        fails(&["--repo", &path, &wrong], "未找到提交");
    }
    assert_eq!(
        target(&["--repo", &path, "--branch", "main"]),
        at(json!({ "kind": "branch", "branch": "main" }))
    );
    let remote = at(json!({ "kind": "branch", "branch": "feat/a", "remote": "up/stream" }));
    assert_eq!(
        target(&["--repo", &path, "--branch", "up/stream/feat/a"]),
        remote
    );
    for wrong in ["feat/a", "main~0", "up/stream"] {
        fails(&["--repo", &path, "--branch", wrong], "未找到分支");
    }
}

#[test]
fn 命令_todo_从消息_输入框_快速打开() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    home.add("todo");
    assert_eq!(
        home.kuai(&["plugin", "commands", "input", "-q"]),
        "todo/note"
    );
    let term = pi.open("todo", json!({}));
    pi.send(&term, "修一下登录");
    pi.said(&term, "收到：修一下登录");
    let run = ["plugin", "run", "todo/note", "--session", &term, "--input"];
    assert_eq!(home.kuai(&[&run[..], &["买菜"]].concat()), "已添加待办");
    let items = pi.items(&term);
    let said = items.iter().rfind(|item| item["kind"] == "user").unwrap();
    let id = said["id"].as_str().unwrap();
    // 填好的就是那条消息：不改就确定
    let args = ["plugin", "run", "todo/add", "--session", &term, "--message"];
    let answered = [&args[..], &[id, "--answer", "text=修一下登录"]].concat();
    assert_eq!(home.kuai(&answered), "已添加待办");
    // 会话里的网址、文件路径：来自会话、来自那个文件的第几行
    home.write("app/a.txt", "x");
    let lined = format!("{}:12", home.dir.join("app").join("a.txt").display());
    for on in [["--link", "https://a.example/x"], ["--file", &lined]] {
        let add = [&args[..5], &on, &["--answer", "text=看这里"]].concat();
        assert_eq!(home.kuai(&add), "已添加待办");
    }
    let shown = home.kuai(&["plugin", "view", "todo/todo"]);
    for text in ["买菜", "修一下登录", "看这里", "a.txt:12"] {
        assert!(shown.contains(text), "没有 {text}：{shown}");
    }
    let open = home.json(&["plugin", "run", "todo/open", "--app"]);
    assert_eq!(open, json!({ "open": { "page": "todo/todo" } }));
    let done = home.kuai(&["plugin", "run", "todo/clear", "--app"]);
    assert_eq!(done, "没有已完成的待办");
}
