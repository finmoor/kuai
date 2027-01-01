//! 页面、面板：`todo`、`web-page`、`session-stats` 真的装上用一遍；另写一个专给怪东西、会退出、开终端的。

use super::*;

/// `kuai plugin view … --watch --json`：一行一块。丢掉就是关。
pub(super) struct Viewing {
    child: std::process::Child,
    lines: Receiver<Value>,
    /// 现在画着的整份
    now: Value,
}

impl Viewing {
    pub(super) fn new(home: &Home, args: &[&str]) -> Viewing {
        let mut child = (home.command().args(["plugin", "view"]).args(args))
            .args(["--watch", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let _ = tx.send(serde_json::from_str(&line).unwrap());
            }
        });
        let now = lines.recv_timeout(TIMEOUT).expect("打开");
        Viewing { child, lines, now }
    }

    /// 收下一块，回它。
    fn next(&mut self, what: &str) -> Value {
        let chunk = (self.lines.recv_timeout(TIMEOUT)).unwrap_or_else(|_| panic!("等不到：{what}"));
        if chunk["content"].is_object() {
            self.now = chunk["content"].clone();
        }
        for (key, value) in chunk["changed"].as_object().into_iter().flatten() {
            self.now[key] = value.clone();
        }
        chunk
    }

    /// 收到画着的里有 `text` 为止。
    pub(super) fn until(&mut self, text: &str) {
        while !self.now.to_string().contains(text) {
            self.next(text);
        }
    }
}

impl Drop for Viewing {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// 一个 GET，回状态码、头（小写）和正文。
fn get(port: u16, path: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    let reply = String::from_utf8_lossy(&reply).into_owned();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    (status, head.to_lowercase(), body.to_string())
}

/// 等到插件没有开着的。
fn closed(home: &Home, plugin: &str) {
    home.wait("关了就不在用", || {
        let using = home.json(&["plugin", "show", plugin])["using"].clone();
        using.as_array().is_some_and(Vec::is_empty).then_some(())
    });
}

#[test]
fn 页面_todo() {
    let Some(home) = Home::new() else { return };
    home.add("todo");
    let page = |more: &[&str]| home.kuai(&[&["plugin", "view", "todo/todo"], more].concat());
    let json = |more: &[&str]| home.json(&[&["plugin", "view", "todo/todo"], more].concat());
    assert!(page(&[]).contains("暂无待办"));

    // 提交表单；必填的没填、没有这张表单的不行
    let add = |text: &str, more: &[&str]| {
        let value = format!("text={text}");
        json(&[&["--action", "add", "--value", value.as_str()], more].concat())
    };
    let done = add("写文档", &[]);
    assert_eq!(done["outcome"], json!({}));
    // 回来的已经是加上以后的
    assert!(done["content"].to_string().contains("写文档"), "{done}");
    let err = home.fails(&["plugin", "view", "todo/todo", "--action", "add"]);
    assert!(err.contains("事项"), "{err}");
    let err = home.fails(&[
        "plugin",
        "view",
        "todo/todo",
        "--action",
        "add",
        "--value",
        "x=1",
    ]);
    assert!(err.contains("没有「x」") || err.contains('x'), "{err}");

    // 仓库菜单里加的：归在仓库下面，左栏有它；算主仓库
    let root = home.dir.join("app");
    home.write("app/src/main.rs", "\n");
    git(&root, &["init", "-q", "-b", "main"]);
    let file = root.join("src/main.rs");
    let args = [
        "plugin",
        "run",
        "todo/add",
        "--file",
        &file.to_string_lossy(),
    ]
    .map(str::to_string);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = home.kuai(&[&args[..], &["--answer", "text=修登录"]].concat());
    assert_eq!(said, "已添加待办");
    let shown = json(&["--select", &root.to_string_lossy()]);
    assert_eq!(shown["item"], *root.to_string_lossy());
    let text = shown["blocks"].to_string();
    assert!(
        text.contains("修登录") && !text.contains("写文档"),
        "{text}"
    );
    // 选着仓库时加的也归它
    let shown = add("补测试", &["--select", &root.to_string_lossy()]);
    let side = shown["content"]["side"].as_array().unwrap();
    let counts: Vec<&str> = side
        .iter()
        .map(|one| one["detail"].as_str().unwrap())
        .collect();
    assert_eq!(counts, ["3", "1", "2"]);

    // 两处开着的一起变；开着的列得出来
    let mut here = Viewing::new(&home, &["todo/todo"]);
    let mut there = Viewing::new(&home, &["todo/todo", "--select", "loose"]);
    let using = home.json(&["plugin", "show", "todo"])["using"].clone();
    assert_eq!(using.as_array().unwrap().len(), 2, "{using}");
    assert_eq!(using[0]["kind"], "page");
    let rows = &here.now["blocks"][1]["blocks"][0]["rows"];
    let docs = (rows.as_array().unwrap().iter())
        .find(|row| row["cells"][0] == "写文档")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    page(&["--action", "done", "--item", &docs]);
    here.until("已完成 · 1");
    there.until("已完成 · 1");
    // 做到一半问人
    page(&[
        "--action",
        "edit",
        "--item",
        &docs,
        "--answer",
        "text=写完文档",
    ]);
    here.until("写完文档");
    let err = home.fails(&[
        "plugin",
        "view",
        "todo/todo",
        "--action",
        "undo",
        "--item",
        "none",
    ]);
    assert!(err.contains("已被删除"), "{err}");
    drop((here, there));
    closed(&home, "todo");

    // 写了 confirm 的先问；重起以后还在
    let err = home.fails(&["plugin", "view", "todo/todo", "--action", "clear"]);
    assert!(err.contains("--yes"), "{err}");
    page(&["--action", "clear", "--yes"]);
    home.kuai(&["plugin", "disable", "todo"]);
    let err = home.fails(&["plugin", "view", "todo/todo"]);
    assert!(err.contains("todo/todo"), "{err}");
    home.kuai(&["plugin", "enable", "todo", "--yes"]);
    let text = page(&[]);
    assert!(text.contains("修登录") && text.contains("补测试"), "{text}");
    assert!(!text.contains("写完文档"), "{text}");
}

#[test]
fn 面板_session_stats() {
    let Some(home) = Home::new() else { return };
    home.add("session-stats");
    let root = home.dir.join("app");
    home.write("app/src/a.txt", "1\n2\n3\n");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "x"]);
    let term = home.kuai(&["session", "new", "--cwd", &root.to_string_lossy(), "-q"]);
    let view = ["plugin", "view", "session-stats/stats"];
    let err = home.fails(&view);
    assert!(err.contains("--session"), "{err}");
    let err = home.fails(&[&view[..], &["--session", "none"]].concat());
    assert!(err.contains("none"), "{err}");

    let mut panel = Viewing::new(&home, &["session-stats/stats", "--session", &term]);
    assert!(panel.now.to_string().contains("暂无改动"), "{}", panel.now);
    // 开着的时候跟着变：改了的、没加进 git 的都算
    home.write("app/src/a.txt", "1\n3\n4\n5\n");
    home.write("app/docs/b.txt", "1\n2");
    panel.until("docs");
    panel.until("\"src\"");
    let table = &panel.now["blocks"][1];
    assert_eq!(
        table["rows"],
        json!([{ "cells": ["src", "2", "1"] }, { "cells": ["docs", "2", "0"] }])
    );
    let text = home.kuai(&[&view[..], &["--session", &term]].concat());
    assert!(text.contains("2 个文件 · +4 −1"), "{text}");
    // 数靠右
    assert!(text.lines().any(|line| line.ends_with(" 0")), "{text}");
    // 会话结束了的打不开
    home.kuai(&["session", "close", &term, "--yes"]);
    let err = home.fails(&[&view[..], &["--session", &term]].concat());
    assert!(err.contains(&term), "{err}");
}

#[test]
fn 页面_web_page() {
    let Some(home) = Home::new() else { return };
    home.add("web-page");
    let name = || {
        let shown = home.json(&["plugin", "show", "web-page"]);
        shown["plugin"]["offers"][0]["name"].clone()
    };
    assert_eq!(name(), "网页");
    let err = home.fails(&["plugin", "view", "web-page/page"]);
    assert!(err.contains("请在插件的设置中填写网址"), "{err}");

    // 上游：另一个网站连不到
    let site = listener();
    let port = site.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in site.incoming().map_while(Result::ok) {
            let Some(asked) = read_request(&stream) else {
                continue;
            };
            let path = asked.line.split(' ').nth(1).unwrap().to_string();
            let body = format!("<head></head><img src=\"/logo.png\">{path}");
            let _ = write!(
                &stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    let url = format!("url=http://127.0.0.1:{port}/status/now?x=1");
    home.kuai(&["plugin", "config", "web-page", "name=服务状态", &url]);
    assert_eq!(name(), "服务状态");

    let page = Viewing::new(&home, &["web-page/page"]);
    let web = &page.now["web"];
    let (at, path) = (
        web["port"].as_u64().unwrap() as u16,
        web["path"].as_str().unwrap().to_string(),
    );
    let (status, head, _) = get(at, &path);
    assert_eq!(status, 302, "{head}");
    assert!(head.contains("location: o/status/now?x=1"), "{head}");
    let (status, _, body) = get(at, &format!("{path}o/status/now?x=1"));
    assert_eq!(status, 200);
    assert!(
        body.contains("src=\"../logo.png\"") && body.ends_with("/status/now?x=1"),
        "{body}"
    );
    // 不带随机的那段、猜的、往上走的都不给
    let guess = format!("/{}/", "0".repeat(48));
    for wrong in [
        "/",
        "/o/status/now",
        "/status/now",
        &guess,
        &format!("{guess}..{path}"),
    ] {
        assert_eq!(get(at, wrong).0, 403, "{wrong}");
    }
    // 指到别处的还是去填的那个网站
    let (_, _, body) = get(at, &format!("{path}o//127.0.0.1:1/x"));
    assert!(body.ends_with("//127.0.0.1:1/x"), "{body}");
    // 关了就不听了
    drop(page);
    home.wait("关了端口", || {
        TcpStream::connect(("127.0.0.1", at)).is_err().then_some(())
    });
}

/// 页面的终端里运行的：写一句话，开一个端口，不会自己退出。
const INNER: &str = r#"
const server = require("node:net").createServer(() => {}).listen(0, "127.0.0.1", () => {
  console.log(`ready ${process.env.WORD} ${process.env.KUAI_TERM ?? "outside"} ${process.stdout.columns}`);
  require("node:fs").writeFileSync(process.env.PORT_FILE, String(server.address().port));
});
"#;

/// 什么怪东西都给、会退出、开终端的一个。
const ODD: (&str, &str) = (
    r#"
protocol = 4
name = "odd"
version = "0.1.0"
run = ["node", "main.js"]

[[page]]
id = "blocks"
name = "怪"

[[page]]
id = "term"
name = "终端"

[[page]]
id = "web"
name = "网页"

[[page]]
id = "none"
name = "没有内容"
clients = ["mobile"]
"#,
    r#"
const fs = require("node:fs");
const path = require("node:path");
const kuai = require("./kuai.js");

const note = (text) => fs.appendFileSync(path.join(kuai.dataDir(), "log.txt"), `${text}\n`);
const evil = "\u001b]0;坏\u0007\u001b[31m红\u001b[0m\u0000";
const show = ({ again, item, key }) => {
  note(`open ${again === true} ${item ?? ""} ${key}`);
  return {
    title: `${evil}标题\n第二行`,
    side: [{ id: "a", text: "甲" }, { id: "b", text: evil, status: "怎么会" }, { nothing: 1 }],
    item: item || "a",
    blocks: [
      { kind: "text", text: `${evil}\n第二行` },
      { kind: "image", path: "/no/such.png", alt: "没有" },
      { kind: "list", items: [{ text: "坏网址", url: "javascript:alert(1)", path: "relative" }] },
      { kind: "hologram", text: "全息" },
      { kind: "table", rows: "不是表" },
      { kind: "form", id: "f", fields: [{ id: "token", kind: "secret" }, { id: "n", kind: "number" }], values: { token: "s3cret", n: 1 } },
      42,
    ],
    web: { port: 0, path: "/" },
  };
};

kuai.serve(
  {
    "view.open": (params) => {
      if (params.page === "blocks") return show(params);
      if (params.page === "web") return kuai.webPage((req, res) => res.end(String(process.pid)));
      return { title: "终端", side: [{ text: "不要" }], terminal: { argv: ["node", path.join(__dirname, "inner.js")], env: { WORD: "好", PORT_FILE: path.join(kuai.dataDir(), "port") } } };
    },
    "view.select": ({ key, item }) => {
      // 回答之后马上又说变了：不能倒过来
      setImmediate(() => kuai.notify("view.changed", { key, title: `又变了 ${item}` }));
      return { title: `选了 ${item}`, blocks: [] };
    },
    "view.action": ({ key, action, values }) => {
      if (action === "die") process.exit(3);
      if (action === "burst") {
        for (let n = 0; n < 500; n++) kuai.notify("view.changed", { key, title: `第 ${n} 次` });
        return {};
      }
      return { message: JSON.stringify(values) };
    },
  },
  { on: { "view.close": ({ key }) => note(`close ${key}`) } },
);
"#,
);

#[test]
fn 页面_怪东西收拾过再给_退出了重新打开_终端不算会话() {
    let Some(home) = Home::new() else { return };
    home.write("odd/plugin.toml", ODD.0);
    home.write("odd/main.js", ODD.1);
    home.write("odd/inner.js", INNER);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("odd/kuai.js")).unwrap();
    home.kuai(&["plugin", "add", "./odd", "-q"]);
    home.kuai(&["plugin", "enable", "odd", "--yes"]);
    let noted = || {
        let file = home.dir.join(".kuai/plugin-data/odd/log.txt");
        std::fs::read_to_string(file).unwrap_or_default()
    };

    // 怪东西：控制字符没了，地址、路径不对的没了，不认得的写它的 text，写坏的不留种类，密码不给
    let shown = home.json(&["plugin", "view", "odd/blocks"]);
    let text = shown.to_string();
    for bad in [
        "\\u001b",
        "\\u0000",
        "\\u0007",
        "javascript",
        "relative",
        "/no/such",
        "s3cret",
    ] {
        assert!(!text.contains(bad), "{bad}：{text}");
    }
    assert_eq!(shown["title"], "红标题");
    assert_eq!(shown["side"].as_array().unwrap().len(), 2);
    assert!(shown.get("web").is_none());
    let kinds: Vec<&str> = (shown["blocks"].as_array().unwrap().iter())
        .map(|one| one["kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(kinds[..5], ["text", "", "list", "hologram", ""]);
    assert_eq!(shown["blocks"][1]["text"], "没有");
    assert_eq!(shown["blocks"][3]["text"], "全息");
    assert_eq!(shown["blocks"][5]["set"], json!(["token"]));
    assert!(home.log().contains("image.path"), "{}", home.log());
    // 给手机的命令行打不开；没有的、写错的说清楚
    for key in ["odd/none", "odd/nothing", "nobody/x"] {
        assert!(home.fails(&["plugin", "view", key]).contains(key));
    }

    // 回答和紧跟着的变化照先后来；一下变几百次的合成几块，最后一次一定到
    let mut page = Viewing::new(&home, &["odd/blocks", "--select", "b"]);
    page.until("又变了 b");
    assert_eq!(page.now["item"], "b");
    drop(page);
    let burst = home.json(&["plugin", "view", "odd/blocks", "--action", "burst"]);
    assert_eq!(burst["content"]["title"], "第 499 次");
    // 表单照字段查；填过的密码没给是不改
    let act = |values: &[&str]| {
        let mut args = vec!["plugin", "view", "odd/blocks", "--action", "f"];
        for value in values {
            args.extend(["--value", value]);
        }
        home.run(&args)
    };
    let (_, out, _) = act(&["n=2"]);
    assert!(out.starts_with("{\"n\":2}"), "{out}");
    let (ok, _, err) = act(&["n=x"]);
    assert!(!ok, "{err}");

    // 退出了：说正在重起，照原来的 key、选着的那一项再开；点的那个请求报错，重起后能用
    let mut page = Viewing::new(&home, &["odd/blocks"]);
    // 上一个页面的 close 可能晚到：只看 open
    let opened = noted();
    let first = opened.lines().rfind(|line| line.starts_with("open "));
    let key = first.unwrap().rsplit(' ').next().unwrap().to_string();
    let ask = json!({ "view": key, "item": "b" });
    home.api("plugin.view.select", ask);
    page.until("又变了 b");
    let die = json!({ "view": key, "action": "die" }).to_string();
    let err = home.fails(&["api", "plugin.view.action", &die]);
    assert!(err.contains("已退出"), "{err}");
    let down = page.next("正在重起");
    assert_eq!(
        (&down["state"], &down["attempt"]),
        (&json!("restarting"), &json!(1))
    );
    let up = page.next("重起好了");
    assert_eq!(
        (&up["state"], &up["content"]["title"]),
        (&json!("up"), &json!("红标题"))
    );
    assert_eq!(page.now["item"], "b");
    assert!(
        noted().ends_with(&format!("open true b {key}\n")),
        "{}",
        noted()
    );
    drop(page);
    home.wait("告诉插件关了", || {
        noted().contains(&format!("close {key}\n")).then_some(())
    });
    let err = home.fails(&["api", "plugin.view.action", &die]);
    assert!(err.contains("页面已关闭"), "{err}");

    // 网页：重起后换了端口
    let mut page = Viewing::new(&home, &["odd/web"]);
    let web = |now: &Value| {
        (
            now["web"]["port"].as_u64().unwrap() as u16,
            now["web"]["path"].as_str().unwrap().to_string(),
        )
    };
    let (port, path) = web(&page.now);
    let (_, _, pid) = get(port, &path);
    let key = home.json(&["plugin", "show", "odd"])["using"][0].clone();
    assert_eq!(key["name"], "网页");
    let mut other = Viewing::new(&home, &["odd/blocks"]);
    let id = noted()
        .lines()
        .last()
        .unwrap()
        .rsplit(' ')
        .next()
        .unwrap()
        .to_string();
    home.fails(&[
        "api",
        "plugin.view.action",
        &json!({ "view": id, "action": "die" }).to_string(),
    ]);
    while page.now["web"]["path"] == path.as_str() {
        page.next("换了地址");
    }
    let (port, path) = web(&page.now);
    let (status, _, now) = get(port, &path);
    assert!(status == 200 && now != pid, "{now}");
    other.until("红标题");
    drop((page, other));

    // 终端：接得上，不在会话列表里，插件退出不影响，关了页面程序就结束
    let page = Viewing::new(&home, &["odd/term"]);
    assert_eq!(
        (&page.now["title"], page.now.get("side")),
        (&json!("终端"), None)
    );
    let term = page.now["terminal"]["term"].as_str().unwrap().to_string();
    assert_eq!(home.kuai(&["session", "list", "-q"]), "");
    home.fails(&["session", "show", &term]);
    home.fails(&["session", "archive", &term, "--yes"]);
    let port: u16 = home.wait("终端里的程序起来", || {
        let file = home.dir.join(".kuai/plugin-data/odd/port");
        std::fs::read_to_string(file).ok()?.parse().ok()
    });
    let screen = home.dir.join("screen.txt");
    let mut attached = (home.command().args(["api", "term.attach"]))
        .arg(json!({ "term": term, "cols": 90, "rows": 24 }).to_string())
        .arg("--output")
        .arg(&screen)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    drop(page);
    home.wait("终端里的程序结束", || {
        TcpStream::connect(("127.0.0.1", port))
            .is_err()
            .then_some(())
    });
    // 接着的那一头也到头了
    attached.wait().unwrap();
    let seen = String::from_utf8_lossy(&std::fs::read(&screen).unwrap()).into_owned();
    assert!(seen.contains("ready 好 outside 80"), "{seen}");
}

#[test]
fn 页面_开发时改了文件重新打开_停用了说原因() {
    let Some(home) = Home::new() else { return };
    let code = |word: &str| {
        format!(
            r#"
const kuai = require("./kuai.js");
const pages = kuai.pages({{ a: {{ show: (view) => ({{ blocks: [{{ kind: "text", text: "{word}" + view.item }}] }}) }} }});
kuai.serve(pages.methods, {{ on: pages.on }});
"#
        )
    };
    let manifest = |name: &str| {
        format!(
            "protocol = 4\nname = \"{name}\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n[[page]]\nid = \"a\"\nname = \"甲\"\n"
        )
    };
    for name in ["dev", "added"] {
        home.write(&format!("{name}/plugin.toml"), &manifest(name));
        home.write(&format!("{name}/main.js"), &code("旧的"));
        let sdk = home.dir.join(name).join("kuai.js");
        std::fs::copy(repo("plugins/sdk/kuai.js"), sdk).unwrap();
    }
    home.kuai(&["plugin", "dev", "dev"]);
    let mut page = Viewing::new(&home, &["dev/a", "--select", "x"]);
    page.until("旧的x");
    home.write("dev/main.js", &code("新的"));
    page.until("新的x");
    // 改坏了：几次起不来，写明原因
    home.write("dev/main.js", "throw new Error('坏')");
    let ended = page.child.wait().unwrap();
    assert!(!ended.success());

    home.kuai(&["plugin", "add", "./added", "-q"]);
    home.kuai(&["plugin", "enable", "added", "--yes"]);
    let mut page = Viewing::new(&home, &["added/a"]);
    let err = home.fails(&["plugin", "disable", "added"]);
    assert!(err.contains("--yes"), "{err}");
    home.kuai(&["plugin", "disable", "added", "--yes"]);
    let ended = page.child.wait().unwrap();
    assert!(!ended.success());
    let last = std::iter::from_fn(|| page.lines.recv().ok()).last();
    assert_eq!(last.unwrap()["state"], "restarting");
}
