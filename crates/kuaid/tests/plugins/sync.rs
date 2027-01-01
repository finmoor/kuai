//! 几台主机之间同步：各是一个隔离的常驻进程，经替身的 ssh 连着。

use std::collections::BTreeMap;

use super::library::{change, hub, official, publish};
use super::*;

/// `home` 能登录 `others`：替身的 ssh 接到它们的常驻进程。
pub(super) fn reaches(home: &mut Home, others: &[(&str, &Home)]) {
    let ssh = stand_in(home, "ssh");
    let exe = ssh.with_extension(std::env::consts::EXE_EXTENSION);
    for (name, path) in [("FR_TEST_SSH", &exe), ("FR_TEST_KUAID", &home.exe)] {
        let path = path.to_string_lossy().into_owned();
        home.env.push((name.to_string(), path));
    }
    let lines: Vec<String> = (others.iter())
        .map(|(name, other)| format!("ops@{name}={}", other.dir.display()))
        .collect();
    std::fs::write(ssh.with_extension("daemons"), lines.join("\n")).unwrap();
    for (name, _) in others {
        home.kuai(&["host", "add", name, &format!("ops@{name}"), "-q"]);
    }
}

/// 装着的 `name`：版本和状态。
fn plugin(home: &Home, name: &str) -> Option<(String, String)> {
    let listed = home.json(&["plugin", "list"]);
    let mut all = listed["plugins"].as_array().unwrap().iter();
    let one = all.find(|one| one["name"] == name)?;
    let text = |field: &str| one[field].as_str().unwrap().to_string();
    Some((text("version"), text("state")))
}

/// 自己加的预设 `name` 的命令。
fn preset(home: &Home, name: &str) -> Option<String> {
    let listed = home.json(&["preset", "list"]);
    let mut all = listed["items"].as_array().unwrap().iter();
    let one = all.find(|one| one["name"] == name)?;
    Some(one["command"].as_str().unwrap().to_string())
}

impl Home {
    pub(super) fn sees<T>(&self, what: &str, check: impl FnMut() -> Option<T>) -> T {
        self.wait_or(what, check, || self.run(&["sync", "status", "--json"]).1)
    }
}

#[test]
fn 插件_预设_通知跟着过去_服务器上改的也用上() {
    let (Some(mut pc), Some(mut server), Some(mut laptop)) =
        (Home::new(), Home::new(), Home::new())
    else {
        return;
    };
    let store = pc.dir.join("store");
    hub(&store, &["todo", "ntfy"]);
    publish(&store);
    for home in [&mut pc, &mut server, &mut laptop] {
        official(home, &store);
    }
    server.kuai(&["plugin", "list"]);
    reaches(&mut pc, &[("server", &server)]);
    let on = |version: &str| Some((version.to_string(), "enabled".to_string()));
    let todo = store.join("plugins/todo");
    let first = super::library::version(&todo);

    // 电脑上装的、加的：服务器上直接能用
    pc.kuai(&["plugin", "add", "todo", "-q"]);
    pc.kuai(&["plugin", "enable", "todo", "--yes"]);
    let add = ["preset", "add", "--name", "审查", "--command", "echo 1"];
    pc.kuai(&add);
    let hook = ["notify", "add", "webhook", "url=http://127.0.0.1:9/x"];
    let (ok, _, err) = pc.typed(
        &[&hook[..], &["auth", "--name", "群"]].concat(),
        "Bearer a\n",
    );
    assert!(ok, "{err}");
    server.sees("插件", || {
        (plugin(&server, "todo") == on(&first)).then_some(())
    });
    server.sees("预设", || preset(&server, "审查"));
    server.sees("通知渠道", || {
        let board = server.json(&["notify", "list"]);
        let one = board["destinations"].as_array()?.first()?.clone();
        let whole = one["name"] == "群" && one["set"] == json!(["auth"]);
        assert!(whole && one["enabled"] == true, "{one}");
        Some(())
    });

    // 服务器上自己装的、改的：电脑上直接用上
    server.kuai(&["plugin", "add", "ntfy", "-q"]);
    server.kuai(&["plugin", "enable", "ntfy", "--yes"]);
    server.kuai(&["preset", "set", "审查", "--command", "echo 0"]);
    pc.sees("服务器上装的", || {
        (plugin(&pc, "ntfy")?.1 == "enabled").then_some(())
    });
    pc.sees("服务器上改的", || {
        (preset(&pc, "审查").as_deref() == Some("echo 0")).then_some(())
    });

    // 另一台电脑经服务器认识这台：一样直接用上
    reaches(&mut laptop, &[("server", &server)]);
    laptop.sees("插件", || {
        (plugin(&laptop, "todo") == on(&first)).then_some(())
    });
    laptop.sees("预设", || preset(&laptop, "审查"));

    // 电脑上更新了、卸了：各台跟着
    change(
        &todo.join("plugin.toml"),
        &format!("version = \"{first}\""),
        "version = \"9.0.0\"",
    );
    publish(&store);
    pc.kuai(&["plugin", "search", "--refresh"]);
    pc.kuai(&["plugin", "update", "todo"]);
    pc.kuai(&["plugin", "enable", "todo", "--yes"]);
    for home in [&server, &laptop] {
        home.sees("新版", || {
            (plugin(home, "todo") == on("9.0.0")).then_some(())
        });
    }
    pc.kuai(&["plugin", "remove", "todo", "--yes"]);
    for home in [&server, &laptop] {
        home.sees("卸载", || plugin(home, "todo").is_none().then_some(()));
    }
}

/// 插件自己的数据（`host.share.*`）：两台改同一条的不同格子，两样都留下；起着的收到 `share.changed`；删了的都没有了。
#[test]
fn 插件的共用数据_各台一份_改了告诉它() {
    let (Some(mut pc), Some(server)) = (Home::new(), Home::new()) else {
        return;
    };
    let commands = ["first", "second", "drop", "show"]
        .map(|id| format!("[[command]]\nid = \"{id}\"\nname = \"{id}\"\nwhere = [\"app\"]\n"));
    let code = r#"
const { ask, serve } = require("./kuai.js");
const seen = [];
const does = {
  first: () => ask("host.share.set", { id: "one", value: { text: "a", tags: ["x"] } }),
  second: () => ask("host.share.set", { id: "one", value: { done: true, tags: null } }),
  drop: () => ask("host.share.delete", { id: "one" }),
  show: () => {},
};
serve({
  "command.run": async ({ command }) => {
    await does[command]();
    return { message: JSON.stringify({ ...(await ask("host.share.list")), seen }) };
  },
}, { on: { "share.changed": ({ ids }) => seen.push(...ids) } });
"#;
    let dev = |home: &Home| super::commands::dev(home, "board", &commands.concat(), code);
    dev(&server);
    reaches(&mut pc, &[("server", &server)]);
    dev(&pc);
    let run = |home: &Home, id: &str| -> Value {
        let said = home.kuai(&["plugin", "run", &format!("board/{id}"), "--app"]);
        serde_json::from_str(&said).unwrap()
    };
    let has = |home: &Home, items: Value| {
        home.sees("共用的数据", || {
            (run(home, "show")["items"] == items).then_some(())
        });
    };
    run(&server, "show");
    let first = json!({ "text": "a", "tags": ["x"] });
    assert_eq!(
        run(&pc, "first"),
        json!({ "items": { "one": first }, "seen": [] })
    );
    has(&server, json!({ "one": first }));
    assert_eq!(run(&server, "show")["seen"], json!(["one"]));
    run(&server, "second");
    has(&pc, json!({ "one": { "text": "a", "done": true } }));
    run(&pc, "drop");
    has(&server, json!({}));
}

/// 一台登录上以后不说话（休眠的笔记本也差不多）：要等到超时，这期间别的主机照样收到改动。
#[test]
fn 一台卡住_别的主机照样同步() {
    let (Some(mut pc), Some(mut server)) = (Home::new(), Home::new()) else {
        return;
    };
    for home in [&mut pc, &mut server] {
        home.env.push(("FR_TEST_NO_BUILTIN".into(), "*".into()));
    }
    server.kuai(&["preset", "list"]);
    reaches(&mut pc, &[("server", &server)]);
    let ssh = pc.dir.join("bin").join("ssh");
    let list = ssh.with_extension("daemons");
    let mut daemons = std::fs::read_to_string(&list).unwrap();
    daemons.push_str("\nops@mute=");
    std::fs::write(&list, daemons).unwrap();
    pc.kuai(&["host", "add", "mute", "ops@mute", "-q"]);
    let add = |name: &str| {
        pc.kuai(&["preset", "add", "--name", name, "--command", "echo 1"]);
        server.sees(name, || preset(&server, name));
    };
    add("一");
    // 这时正在连那一台
    let begun = std::time::Instant::now();
    add("二");
    add("三");
    let used = begun.elapsed();
    std::fs::write(ssh.with_extension("drop"), "").unwrap();
    assert!(used.as_secs() < 25, "等了 {used:?}");
}

/// 某台没装、没登录过、找不到命令的：那台上不列，别的主机写明是哪台、缺什么，补上以后自动就有。
#[test]
fn 某台用不了的不列_写明缺什么_补上就有() {
    let (Some(mut pc), Some(mut server)) = (Home::new(), Home::new()) else {
        return;
    };
    let put = |home: &Home, name: &str| {
        let file = home.dir.join("tools").join(name);
        std::fs::write(file.with_extension(std::env::consts::EXE_EXTENSION), "").unwrap();
    };
    // 只看得到 `tools` 里的程序，不看这台电脑上装了什么
    let only = |home: &mut Home| {
        let tools = home.dir.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        home.env.retain(|(name, _)| name != "FR_TEST_PATH");
        let path = tools.to_string_lossy().into_owned();
        home.env.push(("FR_TEST_PATH".into(), path));
    };
    only(&mut server);
    server.kuai(&["daemon", "start"]);
    reaches(&mut pc, &[("server", &server)]);
    pc.kuai(&["daemon", "stop", "--yes"]);
    only(&mut pc);
    pc.kuai(&["daemon", "start"]);
    for name in ["claude", "codex", "uvx"] {
        put(&pc, name);
    }
    put(&server, "claude");
    let team = pc.dir.join("team");
    std::fs::create_dir_all(&team).unwrap();
    std::fs::write(team.join("settings.json"), "{}").unwrap();
    let team = team.to_string_lossy().into_owned();
    let add = ["preset", "add", "--name", "工作号", "--command", "claude"];
    pc.kuai(&[&add[..], &["--home", &team]].concat());
    pc.kuai(&["mcp", "add", "--name", "fetch", "uvx", "mcp-server-fetch"]);

    let listed = |home: &Home| -> Vec<String> { usable(home).into_keys().collect() };
    server.sees("预设", || preset(&server, "工作号"));
    pc.wait_or(
        "电脑上列的",
        || (listed(&pc) == ["Claude Code", "Codex", "工作号"]).then_some(()),
        || {
            let store = pc.api("state.get", json!({}));
            format!("{:?}\n{:#}", listed(&pc), store["replica"]["members"])
        },
    );
    // 配置目录在电脑的主目录下：记成 `~/team`，服务器上没有
    server.sees("服务器上列的", || {
        (listed(&server) == ["Claude Code"]).then_some(())
    });
    // 电脑知道服务器缺什么
    let lacks = || {
        let status = pc.json(&["sync", "status"]);
        let mut hosts = status["hosts"].as_array()?.iter();
        let server = hosts.find(|one| one["me"] == false)?["machine"].as_str()?;
        let store = pc.api("state.get", json!({}));
        Some(store["replica"]["members"][server]["lacks"].clone())
    };
    pc.sees("电脑知道服务器缺什么", || {
        let lacks = lacks()?;
        let login = lacks.as_object()?.values().any(|one| one["why"] == "login");
        (login && lacks["pre:codex"]["what"] == "Codex" && lacks["mcp:fetch"]["what"] == "uvx")
            .then_some(())
    });
    let table = pc.kuai(&["preset", "list"]);
    let codex = table.lines().find(|line| line.contains("Codex")).unwrap();
    assert!(codex.contains("未安装 Codex"), "{table}");

    put(&server, "codex");
    std::fs::create_dir_all(server.dir.join("team")).unwrap();
    std::fs::write(server.dir.join("team/.claude.json"), "{}").unwrap();
    server.sees("装好、登录好就有", || {
        // 不等它半分钟看一次
        server.kuai(&["sync", "now"]);
        (listed(&server) == ["Claude Code", "Codex", "工作号"]).then_some(())
    });
    pc.sees("电脑不再写它没装", || {
        lacks()?["pre:codex"].is_null().then_some(())
    });
}

/// 在 `home` 的 `name` 目录建一个仓库，登记上；`remote` 是它的远端。回目录。
fn repo(home: &Home, name: &str, remote: Option<&str>) -> String {
    let dir = home.dir.join(name);
    git(&home.dir, &["init", "-q", name]);
    if let Some(url) = remote {
        git(&dir, &["remote", "add", "origin", url]);
    }
    let dir = dir.to_string_lossy().into_owned();
    home.kuai(&["repo", "add", &dir]);
    dir
}

fn remember(home: &Home, dir: &str, name: &str, more: Value) {
    let mut ask =
        json!({ "dir": dir, "name": name, "about": name, "text": format!("Text of {name}") });
    for (field, value) in more.as_object().into_iter().flatten() {
        ask[field] = value.clone();
    }
    home.api("memory.save", ask);
}

/// `home` 看主机 `on`（机器标识）上的项目 `name`。
fn place(home: &Home, on: &str, name: &str) -> Option<Value> {
    let shelf = home.api("memory.list", json!({ "on": on }));
    let mut all = shelf["projects"].as_array()?.iter();
    all.find(|one| one["name"] == name).cloned()
}

/// 名单里别的那台的机器标识。
fn other(home: &Home) -> Option<String> {
    let status = home.json(&["sync", "status"]);
    let mut hosts = status["hosts"].as_array()?.iter();
    let machine = hosts.find(|one| one["me"] == false)?["machine"].as_str()?;
    (!machine.is_empty()).then(|| machine.to_string())
}

/// 各台的记忆都看得到：同一个仓库合成一份、各写各的目录，没有远端的也有。那台停着时照样改得了，起来以后跟着；
/// 改成只用于一台的，另一台的会话里没有它。
#[test]
fn 记忆各台都有一份_停着的也看得到改得了() {
    let (Some(mut pc), Some(server)) = (Home::new(), Home::new()) else {
        return;
    };
    server.kuai(&["daemon", "start"]);
    reaches(&mut pc, &[("server", &server)]);
    let url = Some("https://x.test/me/mochi");
    let (mine, theirs) = (repo(&pc, "mochi", url), repo(&server, "mochi-b", url));
    let notes = repo(&server, "notes", None);
    pc.kuai(&["memory", "on", "--import", "none", "--yes"]);
    server.sees("开关跟着", || {
        (server.api("memory.list", json!({}))["on"] == true).then_some(())
    });
    remember(&pc, &mine, "release", json!({}));
    remember(&server, &theirs, "logs", json!({}));
    remember(&server, &notes, "ideas", json!({}));
    let far = pc.sees("那台的标识", || other(&pc));
    pc.sees("那台的项目，写它自己的名称和目录", || {
        let (web, notes) = (place(&pc, &far, "mochi-b")?, place(&pc, &far, "notes")?);
        let seats = web["seats"].as_array()?.len();
        (web["count"] == 2 && seats == 2 && notes["count"] == 1).then_some(())
    });
    assert!(place(&pc, "", "notes").is_none(), "这台没有的不混进来");

    // 停着时改
    server.kuai(&["daemon", "stop", "--yes"]);
    let key = place(&pc, &far, "notes").unwrap()["key"].clone();
    let note = pc.api("memory.read", json!({ "key": key, "name": "ideas" }));
    let book = pc.api("memory.book", json!({ "key": key, "on": far }));
    assert_eq!(note["text"], "Text of ideas");
    pc.api(
        "memory.save",
        json!({ "key": key, "name": "ideas", "about": "ideas", "text": "Edited here", "rev": book["items"][0]["rev"] }),
    );
    let key = place(&pc, "", "mochi").unwrap()["key"].clone();
    pc.api(
        "memory.change",
        json!({ "key": key, "names": ["logs"], "act": "only", "host": far }),
    );
    server.kuai(&["daemon", "start"]);
    server.sees("起来以后跟着", || {
        let read = server.run(&["memory", "read", "ideas", "--dir", &notes]).1;
        let book = server.api("memory.book", json!({ "dir": theirs }));
        let logs = (book["items"].as_array()?.iter()).find(|one| one["name"] == "logs")?;
        (read.contains("Edited here") && logs["only"] == far).then_some(())
    });
    let counts = [&pc, &server].map(|home| {
        let name = if std::ptr::eq(home, &pc) {
            "mochi"
        } else {
            "mochi-b"
        };
        place(home, "", name).unwrap()["count"].clone()
    });
    assert_eq!(counts, [json!(1), json!(2)], "只算这台用得上的");
}

/// 换成旧版的常驻进程。
fn older(home: &mut Home, old: &std::path::Path) {
    let bin = home.dir.join(".kuai").join("0.9.0-older");
    std::fs::create_dir_all(&bin).unwrap();
    for one in std::fs::read_dir(home.exe.parent().unwrap())
        .unwrap()
        .flatten()
    {
        link(&one.path(), &bin.join(one.file_name()));
    }
    let exe = bin.join(home.exe.file_name().unwrap());
    std::fs::remove_file(&exe).unwrap();
    std::fs::copy(old, &exe).unwrap();
    home.exe = exe;
}

/// 旧版的停下，起新版的 `exe`。
fn upgrade(home: &mut Home, exe: PathBuf) {
    home.kuai(&["daemon", "stop", "--yes"]);
    for (name, value) in &mut home.env {
        if name == "FR_TEST_KUAID" {
            *value = exe.to_string_lossy().into_owned();
        }
    }
    home.exe = exe;
    home.kuai(&["daemon", "start"]);
}

/// 不停下，开着终端换成 `exe`。
fn replace(home: &mut Home, exe: &std::path::Path) {
    for (name, value) in &mut home.env {
        if name == "FR_TEST_KUAID" {
            *value = exe.to_string_lossy().into_owned();
        }
    }
    home.exe = exe.to_path_buf();
    home.kuai(&["daemon", "upgrade", "--yes"]);
}

/// 这台上列得出来的预设：名称 → 命令。列着的不写 `shown`。
fn usable(home: &Home) -> BTreeMap<String, String> {
    let listed = home.json(&["preset", "list"]);
    let text = |one: &Value, field: &str| one[field].as_str().unwrap().to_string();
    (listed["items"].as_array().unwrap().iter())
        .filter(|one| one["shown"] != false)
        .map(|one| (text(one, "name"), text(one, "command")))
        .collect()
}

/// 上一版的三台：同步过，后来两台关了预设的同步，各改各的。一台台换成这一版以后共用一份，什么都不丢，各台能用的和
/// 原来一样。要上一版的 kuaid：`KUAID_OLD=<路径> cargo test -p kuaid --test plugins 从上一版升级 -- --ignored`。
#[test]
#[ignore = "KUAID_OLD 指着上一版的 kuaid 时跑"]
fn 从上一版升级_什么都不丢_各台能用的和原来一样() {
    let old = PathBuf::from(std::env::var_os("KUAID_OLD").expect("KUAID_OLD"));
    let (Some(mut pc), Some(mut server), Some(mut laptop)) =
        (Home::new(), Home::new(), Home::new())
    else {
        return;
    };
    let new = [&pc, &server, &laptop].map(|home| home.exe.clone());
    for home in [&mut pc, &mut server, &mut laptop] {
        older(home, &old);
    }
    // 电脑那台等替身的 ssh 备好再起
    for home in [&server, &laptop] {
        home.kuai(&["daemon", "start"]);
    }
    reaches(&mut pc, &[("server", &server), ("laptop", &laptop)]);
    pc.kuai(&["preset", "add", "--name", "审查", "--command", "echo 1"]);
    for home in [&server, &laptop] {
        home.sees("预设", || preset(home, "审查"));
        home.kuai(&["sync", "off", "presets"]);
    }
    server.kuai(&["preset", "set", "审查", "--command", "echo server"]);
    server.kuai(&["preset", "add", "--name", "服务器的", "--command", "echo s"]);
    server.kuai(&["preset", "set", "codex", "--shown", "no"]);
    laptop.kuai(&["preset", "delete", "审查", "--yes"]);
    pc.kuai(&["preset", "add", "--name", "电脑的", "--command", "echo p"]);
    pc.kuai(&["preset", "set", "opencode", "--shown", "no"]);
    pc.kuai(&["sleep", "enable", "--after", "60"]);
    server.kuai(&["sleep", "disable"]);
    // 3.5 还没有项目记忆
    let memory = pc.run(&["memory", "list"]).0;
    if memory {
        pc.kuai(&["memory", "on", "--import", "none", "--yes"]);
    }
    let before = [&pc, &server, &laptop].map(usable);
    assert!(before.iter().all(|one| one.contains_key("Claude Code")));

    let [a, b, c] = new;
    upgrade(&mut server, b);
    upgrade(&mut pc, a);
    let digests = |home: &Home| home.api("sync.status", json!({}))["digests"].clone();
    pc.sees("两台一样", || {
        (digests(&pc) == digests(&server)).then_some(())
    });
    upgrade(&mut laptop, c);
    pc.wait_or(
        "三台一样",
        || {
            // 刚断开的过一分钟才重连，不等它
            pc.kuai(&["sync", "now"]);
            let all = [&pc, &server, &laptop].map(digests);
            all.iter().all(|one| *one == all[0]).then_some(())
        },
        || format!("{:#?}", [&pc, &server, &laptop].map(digests)),
    );
    assert_eq!([&pc, &server, &laptop].map(usable), before);
    let all = pc.json(&["preset", "list"]);
    let names: Vec<&str> = (all["items"].as_array().unwrap().iter())
        .filter_map(|one| one["name"].as_str())
        .collect();
    for name in ["审查", "服务器的", "电脑的"] {
        assert!(names.contains(&name), "{names:?}");
    }
    let power = |home: &Home| home.json(&["sleep", "status"]);
    assert_eq!(power(&pc), power(&server));
    for home in [&pc, &server, &laptop] {
        assert_eq!(home.api("memory.list", json!({}))["on"], memory);
        let backups = home.dir.join(".kuai/backup");
        assert!(std::fs::read_dir(&backups).is_ok_and(|mut all| all.next().is_some()));
    }
}

/// 先升级的那台删了预设、明着选了所有主机，另一台之后才升级：删了的不回来，选的不被它原来的盖掉。
#[test]
#[ignore = "KUAID_OLD 指着上一版的 kuaid 时跑"]
fn 从上一版升级_晚升级的那台不盖掉已经改了的() {
    let old = PathBuf::from(std::env::var_os("KUAID_OLD").expect("KUAID_OLD"));
    let (Some(mut pc), Some(mut laptop)) = (Home::new(), Home::new()) else {
        return;
    };
    let new = [&pc, &laptop].map(|home| home.exe.clone());
    for home in [&mut pc, &mut laptop] {
        older(home, &old);
    }
    laptop.kuai(&["daemon", "start"]);
    reaches(&mut pc, &[("laptop", &laptop)]);
    for name in ["不要的", "留着的"] {
        pc.kuai(&["preset", "add", "--name", name, "--command", "echo 1"]);
        laptop.sees("预设", || preset(&laptop, name));
    }
    laptop.kuai(&["preset", "set", "codex", "--shown", "no"]);
    laptop.kuai(&["preset", "set", "留着的", "--shown", "no"]);

    let [a, b] = new;
    upgrade(&mut pc, a);
    pc.kuai(&["preset", "delete", "不要的", "--yes"]);
    pc.kuai(&["preset", "set", "codex", "--hosts", "all"]);
    pc.kuai(&["preset", "add", "--name", "新加的", "--command", "echo 2"]);
    upgrade(&mut laptop, b);
    let digests = |home: &Home| home.api("sync.status", json!({}))["digests"].clone();
    pc.sees("两台一样", || {
        pc.kuai(&["sync", "now"]);
        (digests(&pc) == digests(&laptop)).then_some(())
    });
    for home in [&pc, &laptop] {
        assert!(preset(home, "不要的").is_none());
    }
    let (pc, laptop) = (usable(&pc), usable(&laptop));
    assert!(pc.contains_key("留着的") && !laptop.contains_key("留着的"));
    for name in ["Codex", "新加的"] {
        assert!(pc.contains_key(name) && laptop.contains_key(name), "{name}");
    }
}

/// 已经共用一份的两台（3.6.0-preview.9 起）换成这一版，终端开着换：终端还在，原来的内容都在，两台还是一样，复制进
/// Kuai 的技能连内容一起到另一台，原来只留在一台上的记忆各台都看得到、标着是哪台的。
#[test]
#[ignore = "KUAID_OLD 指着已经共用一份的那版 kuaid 时跑"]
fn 从已经共用的升级_终端和内容都在() {
    let old = PathBuf::from(std::env::var_os("KUAID_OLD").expect("KUAID_OLD"));
    let (Some(mut pc), Some(mut server)) = (Home::new(), Home::new()) else {
        return;
    };
    let new = [&pc, &server].map(|home| home.exe.clone());
    for home in [&mut pc, &mut server] {
        older(home, &old);
    }
    server.kuai(&["daemon", "start"]);
    reaches(&mut pc, &[("server", &server)]);
    let skill = pc.dir.join("note");
    std::fs::create_dir_all(&skill).unwrap();
    let text = "---\nname: note\ndescription: Keep notes\n---\n\nWrite it down.\n";
    std::fs::write(skill.join("SKILL.md"), text).unwrap();
    let skill = skill.to_string_lossy().into_owned();
    pc.kuai(&["preset", "add", "--name", "两台", "--command", "echo 1"]);
    server.sees("预设", || preset(&server, "两台"));
    let one = ["preset", "add", "--name", "一台", "--command", "echo 2"];
    pc.kuai(&[&one[..], &["--hosts", "server"]].concat());
    pc.kuai(&["preset", "set", "codex", "--hosts", "none"]);
    pc.kuai(&[
        "mcp",
        "add",
        "--name",
        "docs",
        "https://docs.example.com/mcp",
    ]);
    pc.kuai(&["skill", "add", &skill, "--copy"]);
    let hook = "url=https://hook.example.com/a";
    pc.kuai(&["notify", "add", "webhook", hook, "--name", "钩子"]);
    pc.kuai(&["sleep", "enable", "--after", "45"]);
    let notes = repo(&server, "notes", Some("https://x.test/me/notes"));
    let own = repo(&server, "own", None);
    server.kuai(&["memory", "on", "--import", "none", "--yes"]);
    remember(&server, &notes, "shared", json!({}));
    // 预览版 11 起写是哪台
    let status = server.json(&["sync", "status"]);
    let hosts = status["hosts"].as_array().unwrap();
    let me = hosts.iter().find(|one| one["me"] == true).unwrap()["machine"].clone();
    remember(
        &server,
        &notes,
        "paths",
        json!({ "only_here": true, "only": me }),
    );
    remember(&server, &own, "alone", json!({}));
    server.sees("预设", || preset(&server, "一台"));
    let seen = |home: &Home| {
        let mut servers = home.json(&["mcp", "list"])["servers"].clone();
        for one in servers.as_array_mut().unwrap() {
            *one = one["server"]["name"].clone();
        }
        let notify = home.kuai(&["notify", "list"]);
        let sleep = home.json(&["sleep", "status"]);
        json!([usable(home), servers, notify.contains("钩子"), sleep])
    };
    let before = [&pc, &server].map(seen);
    assert!(
        before[0][1][0] == "docs" && before[0][2] == true,
        "{before:#?}"
    );
    let term = |home: &Home| {
        let cwd = home.dir.to_string_lossy().into_owned();
        home.kuai(&["session", "new", "-q", "--name", "留着的", "--cwd", &cwd])
    };
    let terms = [&pc, &server].map(term);

    replace(&mut server, &new[1]);
    // 一新一旧时两边各改各的，都换好以后合在一起
    pc.kuai(&["preset", "add", "--name", "旧的加", "--command", "echo 3"]);
    server.kuai(&["preset", "add", "--name", "新的加", "--command", "echo 4"]);
    assert_eq!(seen(&pc)[1], before[0][1]);
    replace(&mut pc, &new[0]);
    pc.sees("新的那台加的", || preset(&pc, "新的加"));
    server.sees("旧的那台加的", || preset(&server, "旧的加"));
    for name in ["旧的加", "新的加"] {
        pc.kuai(&["preset", "delete", name, "--yes"]);
    }
    let far = pc.sees("那台的标识", || other(&pc));
    let book = || {
        let (notes, own) = (place(&pc, &far, "notes")?, place(&pc, &far, "own")?);
        let book = pc.api("memory.book", json!({ "key": notes["key"], "on": far }));
        Some((book["items"].clone(), own))
    };
    pc.wait_or(
        "那台的记忆",
        || {
            let (items, own) = book()?;
            let items = items.as_array()?;
            let paths = items.iter().find(|one| one["name"] == "paths")?;
            (items.len() == 2 && own["count"] == 1 && paths["only"] == far).then_some(())
        },
        || format!("{:#?}\n{:#}", book(), pc.api("memory.list", json!({}))),
    );
    for (home, term) in [&pc, &server].into_iter().zip(&terms) {
        assert_eq!(home.json(&["session", "show", term])["alive"], true);
        home.kuai(&[
            "session",
            "send",
            term,
            "echo after-upgrade",
            "--enter",
            "--wait",
        ]);
    }
    let digests = |home: &Home| home.api("sync.status", json!({}))["digests"].clone();
    pc.wait_or(
        "两台一样",
        || {
            pc.kuai(&["sync", "now"]);
            (digests(&pc) == digests(&server)).then_some(())
        },
        || format!("{:#?}", [&pc, &server].map(digests)),
    );
    assert_eq!([&pc, &server].map(seen), before);
    server.sees("技能的内容", || {
        let (ok, out, _) = server.run(&["skill", "show", "note"]);
        (ok && out.contains("Write it down.")).then_some(())
    });
}
