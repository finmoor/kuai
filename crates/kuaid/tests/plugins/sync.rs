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
    fn sees<T>(&self, what: &str, check: impl FnMut() -> Option<T>) -> T {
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

/// 换成旧版的常驻进程。
fn older(home: &mut Home, old: &std::path::Path) {
    let bin = home.dir.join(".kuai").join("1.0.0-older");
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
    pc.kuai(&["memory", "on", "--import", "none", "--yes"]);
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
        assert_eq!(home.api("memory.list", json!({}))["on"], true);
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
