//! 几台主机之间同步：各是一个隔离的常驻进程，经替身的 ssh 连着。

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

/// 和各台不一样的 `key`：等着采用、没换上。
fn pending(home: &Home, key: &str) -> Option<Value> {
    let listed = home.json(&["sync", "pending"]);
    let mut all = listed["items"].as_array().unwrap().iter();
    all.find(|one| one["key"] == key).cloned()
}

impl Home {
    fn sees<T>(&self, what: &str, check: impl FnMut() -> Option<T>) -> T {
        self.wait_or(what, check, || {
            let said = |args: &[&str]| self.run(args).1;
            let status = said(&["sync", "status", "--json"]);
            format!("{status}\n{}", said(&["sync", "pending", "--json"]))
        })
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

    // 说了不直接采用的：等人采用
    pc.kuai(&["sync", "untrust", "server"]);
    server.kuai(&["preset", "set", "审查", "--command", "echo 2"]);
    let edited = pc.sees("等着采用的预设", || {
        let listed = pc.json(&["sync", "pending"]);
        let mut all = listed["items"].as_array().unwrap().iter();
        let one = all.find(|one| one["name"] == "审查")?;
        Some(one["key"].as_str().unwrap().to_string())
    });
    assert_eq!(preset(&pc, "审查").as_deref(), Some("echo 0"));
    // 不带 --yes 的写明会怎样，不动
    let err = pc.fails(&["sync", "adopt", &edited]);
    assert!(err.contains("echo 2"), "{err}");
    pc.kuai(&["sync", "adopt", &edited, "--yes"]);
    assert_eq!(preset(&pc, "审查").as_deref(), Some("echo 2"));
    pc.sees("都处理完", || {
        let listed = pc.json(&["sync", "pending"]);
        listed["items"].as_array().unwrap().is_empty().then_some(())
    });

    // 另一台电脑经服务器认识这台：先等人采用；核对过设备码以后直接用
    reaches(&mut laptop, &[("server", &server)]);
    laptop.sees("经服务器转来的", || pending(&laptop, "plg:todo"));
    assert_eq!(preset(&laptop, "审查"), None);
    let ours = pc.json(&["sync", "status"]);
    let code = ours["code"].as_str().unwrap();
    let hosts = ours["hosts"].as_array().unwrap();
    let me = hosts.iter().find(|host| host["me"] == true).unwrap();
    let me = me["machine"].as_str().unwrap();
    laptop.sees("认识这台电脑", || {
        let theirs = laptop.json(&["sync", "status"]);
        let mut hosts = theirs["hosts"].as_array().unwrap().iter();
        hosts.any(|host| host["machine"] == me).then_some(())
    });
    let err = laptop.fails(&["sync", "trust", me, "--code", "0000-0000-0000-0000"]);
    assert!(err.contains("设备码不一致"), "{err}");
    laptop.kuai(&["sync", "trust", me, "--code", code]);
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

    // 在服务器上关掉预设的同步：以后各改各的，已有的留着
    pc.kuai(&["sync", "off", "presets", "server"]);
    server.sees("关掉了", || {
        let status = server.json(&["sync", "status"]);
        let mut hosts = status["hosts"].as_array().unwrap().iter();
        let me = hosts.find(|host| host["me"] == true)?;
        (me["classes"]["presets"]["on"] == false).then_some(())
    });
    pc.kuai(&["preset", "add", "--name", "只在这台", "--command", "echo 3"]);
    pc.kuai(&["notify", "set", &channel(&pc), "--name", "值班群"]);
    server.sees("别的照样同步", || {
        let board = server.json(&["notify", "list"]);
        (board["destinations"][0]["name"] == "值班群").then_some(())
    });
    assert_eq!(preset(&server, "只在这台"), None);
    assert!(preset(&server, "审查").is_some());
}

/// 头一个通知渠道的编号。
fn channel(home: &Home) -> String {
    let board = home.json(&["notify", "list"]);
    board["destinations"][0]["id"].as_str().unwrap().to_string()
}
