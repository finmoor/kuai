//! 几台之间同步预设、插件这些（[`super::config`]、[`super::homes`]）。

use fr_core::look::Part;
use fr_core::preset::{self, Preset};
use fr_core::span::Span;
use serde_json::json;

use super::*;

fn preset(id: &str, name: &str, command: &str) -> Preset {
    let one = serde_json::json!({ "id": id, "name": name, "command": command });
    serde_json::from_value(one).unwrap()
}

/// 自己加的预设：名称 → 命令。
fn presets(shared: &Shared) -> BTreeMap<String, String> {
    (preset::resolved("", &shared.workspaces.get()).into_iter())
        .filter(|preset| preset.id.starts_with(preset::CUSTOM))
        .map(|preset| (preset.name, preset.command))
        .collect()
}

/// 在这台上改预设（各端整份换）。
fn edit(shared: &Shared, change: impl FnOnce(&mut Vec<Preset>)) {
    let store = shared.workspaces.get();
    let mut list = preset::resolved("", &store);
    change(&mut list);
    let op = Op::SetPresets {
        presets: Some(list),
        default: store.preset_default.clone(),
    };
    shared.workspaces.apply(&[op]).unwrap();
}

fn command(shared: &Shared, id: &str, command: &str) {
    edit(shared, |list| {
        let one = list.iter_mut().find(|preset| preset.id == id).unwrap();
        one.command = command.into();
    });
}

/// 没有和各台不一样的。
pub fn settled(shared: &Shared) {
    let items = shared.replica.status(shared).items;
    assert!(items.is_empty(), "{items:?}");
}

/// `pc` 能登录 `server`。
pub fn pair(dir: &TempDir) -> (Arc<Shared>, Arc<Shared>) {
    (machine(dir, "pc"), machine(dir, "server"))
}

#[test]
fn 电脑上加的预设_服务器上直接能用() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    sync(&pc, &server);
    assert_eq!(presets(&server), presets(&pc));
    assert_eq!(presets(&server)["审查"], "claude --a");
    settled(&pc);
    settled(&server);
    // 改了、删了都跟着
    command(&pc, "custom-1", "claude --b");
    sync(&pc, &server);
    assert_eq!(presets(&server)["审查"], "claude --b");
    edit(&pc, |list| list.retain(|preset| preset.id != "custom-1"));
    sync(&pc, &server);
    assert!(presets(&server).is_empty());
    settled(&server);
}

/// 菜单里列着的自己加的预设。
fn offered(shared: &Shared) -> Vec<String> {
    (preset::resolved("", &shared.workspaces.get()).into_iter())
        .filter(|preset| preset.id.starts_with(preset::CUSTOM) && preset.shown)
        .map(|preset| preset.name)
        .collect()
}

/// 列着的内置预设。
fn shown(shared: &Shared) -> Vec<String> {
    (preset::resolved("", &shared.workspaces.get()).into_iter())
        .filter(|preset| preset.builtin() && preset.shown)
        .map(|preset| preset.id)
        .collect()
}

fn span(shared: &Shared, id: &str, span: Span) {
    edit(shared, |list| {
        let one = list.iter_mut().find(|preset| preset.id == id).unwrap();
        one.span = span;
    });
}

#[test]
fn 预设用在哪几台_各台共用_以后加的主机照样算() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let me = |shared: &Shared| shared.workspaces.machine().to_string();
    edit(&pc, |list| {
        list.push(preset("custom-1", "甲", "claude --a"))
    });
    sync(&pc, &server);
    assert_eq!(
        (offered(&pc), offered(&server)),
        (vec!["甲".into()], vec!["甲".into()])
    );
    // 只给服务器：在哪台上改都一样
    span(&pc, "custom-1", Span::only([me(&server)]));
    span(&pc, "codex", Span::only([me(&pc)]));
    sync(&pc, &server);
    assert_eq!((offered(&pc).len(), offered(&server).len()), (0, 1));
    assert!(shown(&pc).contains(&"codex".into()) && !shown(&server).contains(&"codex".into()));
    let laptop = machine(&dir, "laptop");
    sync(&laptop, &server);
    assert!(offered(&laptop).is_empty() && !shown(&laptop).contains(&"codex".into()));
    // 改回所有主机，新来的也有
    span(&server, "custom-1", Span::default());
    span(&server, "codex", Span::default());
    sync(&laptop, &server);
    sync(&pc, &server);
    for shared in [&pc, &server, &laptop] {
        assert_eq!(offered(shared).len(), 1);
        assert_eq!(shown(shared).len(), 5);
        settled(shared);
    }
    // 先后也一样
    edit(&laptop, |list| list.rotate_right(1));
    sync(&laptop, &server);
    sync(&pc, &server);
    let ids = |shared: &Shared| -> Vec<String> {
        let list = preset::resolved("", &shared.workspaces.get());
        list.into_iter().map(|preset| preset.id).collect()
    };
    assert_eq!(ids(&laptop)[0], "custom-1");
    assert_eq!((ids(&pc), ids(&server)), (ids(&laptop), ids(&laptop)));
}

/// 谁连谁都一样：那边改的这边直接用上。
#[test]
fn 服务器上自己改的_电脑上直接用上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    sync(&pc, &server);
    command(&server, "custom-1", "claude --b");
    edit(&server, |list| list.push(preset("custom-2", "部署", "run")));
    sync(&pc, &server);
    assert_eq!(presets(&pc)["审查"], "claude --b");
    assert_eq!(presets(&pc)["部署"], "run");
    settled(&pc);
    settled(&server);
    edit(&server, |list| {
        list.retain(|preset| preset.id != "custom-2")
    });
    sync(&pc, &server);
    assert_eq!(presets(&pc).len(), 1);
    settled(&pc);
}

/// 三台：电脑、笔记本都能登录服务器，互相没连过。笔记本上加的经服务器传到电脑上，直接用上。
#[test]
fn 经服务器转来的_也直接用上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let laptop = machine(&dir, "laptop");
    edit(&laptop, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    sync(&laptop, &server);
    sync(&pc, &server);
    for shared in [&pc, &server] {
        assert_eq!(presets(shared)["审查"], "claude --a");
        settled(shared);
    }
}

#[test]
fn 头一次开_一样的合成一条_不一样的各留各的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"));
        list.push(preset("custom-2", "部署", "pc"));
    });
    edit(&server, |list| {
        list.push(preset("custom-9", "审查", "claude --a"));
        list.push(preset("custom-8", "测试", "server"));
    });
    // 服务器的默认预设是并掉的那个：跟着改成留下的
    let op = Op::SetPresets {
        presets: server.workspaces.get().presets,
        default: "custom-9".into(),
    };
    server.workspaces.apply(&[op]).unwrap();
    sync(&pc, &server);
    sync(&pc, &server);
    let ids = |shared: &Shared| -> BTreeSet<String> {
        (preset::resolved("", &shared.workspaces.get()).into_iter())
            .filter(|preset| preset.id.starts_with(preset::CUSTOM))
            .map(|preset| preset.id)
            .collect()
    };
    assert_eq!(ids(&server).len(), 3);
    assert_eq!(presets(&server)["部署"], "pc");
    let kept = server.workspaces.get().preset_default;
    assert!(ids(&server).contains(&kept), "{kept}");
    // 服务器原来就有的，电脑上也有了
    assert_eq!(presets(&pc)["测试"], "server");
    assert_eq!(ids(&pc), ids(&server));
}

#[test]
fn 状态文件换回了旧的_不当成删了() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    sync(&pc, &server);
    let old = std::fs::read(server.workspaces.path()).unwrap();
    edit(&pc, |list| list.push(preset("custom-2", "部署", "b")));
    sync(&pc, &server);
    assert_eq!(presets(&server).len(), 2);
    // 服务器的文件换回加第二个之前的：补回来，电脑上的不会跟着删
    std::fs::write(server.workspaces.path(), old).unwrap();
    server.replica.changed();
    sync(&pc, &server);
    sync(&pc, &server);
    assert_eq!(presets(&pc).len(), 2);
    assert_eq!(presets(&server).len(), 2);
}

#[test]
fn 默认预设各台共用_这台没有的先用别的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let me = |shared: &Shared| shared.workspaces.machine().to_string();
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    let default = |id: &str| {
        let op = Op::SetPresets {
            presets: pc.workspaces.get().presets,
            default: id.into(),
        };
        pc.workspaces.apply(&[op]).unwrap();
    };
    let used = |shared: &Shared| -> Option<String> {
        let store = shared.workspaces.get();
        let list = preset::resolved("", &store);
        Some(preset::default_in(&list, &store.preset_default)?.id.clone())
    };
    default("custom-1");
    sync(&pc, &server);
    assert_eq!(used(&server).as_deref(), Some("custom-1"));
    // 只给电脑用：服务器上用头一个列着的，记着的还是它
    span(&pc, "custom-1", Span::only([me(&pc)]));
    sync(&pc, &server);
    assert_eq!(used(&pc).as_deref(), Some("custom-1"));
    assert_eq!(server.workspaces.get().preset_default, "custom-1");
    assert!(used(&server).is_some_and(|id| id != "custom-1"));
    settled(&server);
    // 电脑上的插件带来的预设，服务器上没有
    default("acme/pi");
    sync(&pc, &server);
    assert_eq!(server.workspaces.get().preset_default, "acme/pi");
    assert!(used(&server).is_some());
    settled(&server);
}

#[test]
fn 新来的主机照排好的先后_不盖掉大家的() {
    let dir = TempDir::new();
    let (pc, laptop) = pair(&dir);
    let order = |shared: &Shared| -> Vec<String> {
        (preset::resolved("", &shared.workspaces.get()).into_iter())
            .map(|preset| preset.id)
            .collect()
    };
    // 自己加的排在最前，头一个是默认的
    edit(&pc, |list| {
        list.insert(0, preset("custom-1", "审查", "a"));
        list.insert(0, preset("custom-2", "部署", "b"));
    });
    let op = Op::SetPresets {
        presets: pc.workspaces.get().presets,
        default: "custom-2".into(),
    };
    pc.workspaces.apply(&[op]).unwrap();
    let was = order(&pc);
    assert_eq!(was[..2], ["custom-2", "custom-1"]);
    for _ in 0..3 {
        sync(&laptop, &pc);
    }
    assert_eq!(order(&pc), was);
    assert_eq!(order(&laptop), was);
    assert_eq!(laptop.workspaces.get().preset_default, "custom-2");
    // 删掉默认的、另选一个，一次过去
    edit(&pc, |list| list.retain(|preset| preset.id != "custom-2"));
    let op = Op::SetPresets {
        presets: pc.workspaces.get().presets,
        default: "custom-1".into(),
    };
    pc.workspaces.apply(&[op]).unwrap();
    for _ in 0..2 {
        sync(&laptop, &pc);
    }
    assert_eq!(pc.workspaces.get().preset_default, "custom-1");
    assert_eq!(laptop.workspaces.get().preset_default, "custom-1");
    assert_eq!(order(&laptop), order(&pc));
    settled(&pc);
    settled(&laptop);
}

#[test]
fn 各台恰好同一个编号的_另起一条_用着它的任务跟着() {
    use fr_core::tasks::{Task, TaskOp};
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "pc")));
    edit(&server, |list| list.push(preset("custom-1", "部署", "srv")));
    for shared in [&pc, &server] {
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": "t1", "name": "t1", "repo": "", "dir": "t1", "prompt": "做事",
            "schedule": { "kind": "manual" },
            "preset": { "id": "custom-1", "name": "p", "command": "x" },
            "launch": { "command": "x", "prompt": "paste" },
        }))
        .unwrap();
        let task = Box::new(task);
        (shared.tasks.apply(&[TaskOp::Set { task, new: true }])).unwrap();
    }
    for _ in 0..3 {
        sync(&pc, &server);
    }
    assert_eq!(presets(&pc), presets(&server));
    assert_eq!(presets(&pc).len(), 2);
    // 各台的任务还运行原来那个
    for (shared, command) in [(&pc, "pc"), (&server, "srv")] {
        let used = shared.tasks.get().tasks[0].preset.id.clone();
        let list = preset::resolved("", &shared.workspaces.get());
        let now = list.iter().find(|preset| preset.id == used).unwrap();
        assert_eq!(now.command, command, "{used}");
    }
}

#[test]
fn 删了预设_用着它的任务留住运行环境() {
    use fr_core::runners::Picked;
    use fr_core::tasks::{Task, TaskOp};
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let runner = Picked {
        runner: "docker-runner/docker".into(),
        ..Default::default()
    };
    edit(&pc, |list| {
        list.push(Preset {
            runner: Some(runner.clone()),
            ..preset("custom-1", "审查", "a")
        });
    });
    sync(&pc, &server);
    let task = |id: &str, preset: &str| {
        let task: Task = serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "repo": "", "dir": id, "prompt": "做事",
            "schedule": { "kind": "manual" },
            "preset": { "id": preset, "name": "p", "command": "codex" },
            "launch": { "command": "codex", "prompt": "paste" },
        }))
        .unwrap();
        let task = Box::new(task);
        TaskOp::Set { task, new: true }
    };
    let ops = [task("t1", "custom-1"), task("t2", "claude")];
    server.tasks.apply(&ops).unwrap();
    edit(&pc, |list| list.retain(|preset| preset.id != "custom-1"));
    sync(&pc, &server);
    assert!(presets(&server).is_empty());
    let tasks = server.tasks.get().tasks;
    assert_eq!(tasks[0].runner, Some(runner));
    assert_eq!(tasks[1].runner, None);
}

fn set_look(shared: &Shared, part: Part, fields: serde_json::Value) {
    let fields = serde_json::from_value(fields).unwrap();
    let op = Op::SetLook { part, fields };
    shared.workspaces.apply(&[op]).unwrap();
}

fn look(shared: &Shared, part: Part) -> serde_json::Value {
    let store = shared.workspaces.get();
    serde_json::to_value(store.look.get(part.id())).unwrap()
}

/// 界面设置一项一项地跟着；改回默认的（不写了）也跟着。头一次两台写得不一样的，照先对过的那台。
#[test]
fn 界面设置_一项一项地跟着() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let laptop = machine(&dir, "laptop");
    set_look(
        &pc,
        Part::Theme,
        json!({ "theme": "dark", "ui_font_size": 15 }),
    );
    set_look(&pc, Part::Keys, json!({ "find": ["ctrl-f"] }));
    sync(&pc, &server);
    // 服务器上没有电脑版，只替着转达
    assert_eq!(look(&server, Part::Theme), look(&pc, Part::Theme));
    set_look(&laptop, Part::Theme, json!({ "tab_width": 8 }));
    set_look(&laptop, Part::Keys, json!({ "find": ["f3"], "close": [] }));
    sync(&laptop, &server);
    sync(&pc, &server);
    let both = json!({ "theme": "dark", "ui_font_size": 15, "tab_width": 8 });
    for shared in [&pc, &server, &laptop] {
        assert_eq!(look(shared, Part::Theme), both);
        assert_eq!(look(shared, Part::Keys)["find"], json!(["ctrl-f"]));
        settled(shared);
    }

    // 两台各改一项，都留着；改回默认的也过去
    set_look(
        &pc,
        Part::Theme,
        json!({ "ui_font_size": 15, "tab_width": 8 }),
    );
    set_look(
        &laptop,
        Part::Theme,
        json!({ "theme": "dark", "ui_font_size": 15, "tab_width": 2 }),
    );
    for _ in 0..2 {
        sync(&pc, &server);
        sync(&laptop, &server);
    }
    let both = json!({ "ui_font_size": 15, "tab_width": 2 });
    for shared in [&pc, &server, &laptop] {
        assert_eq!(look(shared, Part::Theme), both);
    }
}

/// 常驻进程先起来、记过账，电脑版后来才打开、报来原来就有的设置：也是头一次，照先对过的那台。
#[test]
fn 界面设置_常驻进程记过账以后才报来的_照先对过的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let laptop = machine(&dir, "laptop");
    for shared in [&pc, &server, &laptop] {
        refresh(shared);
    }
    sync(&pc, &server);
    sync(&laptop, &server);
    let (dark, light) = (json!({ "theme": "dark" }), json!({ "theme": "light" }));
    set_look(&pc, Part::Theme, dark.clone());
    set_look(&laptop, Part::Theme, light.clone());
    refresh(&laptop);
    sync(&pc, &server);
    sync(&laptop, &server);
    sync(&pc, &server);
    for shared in [&pc, &server, &laptop] {
        assert_eq!(look(shared, Part::Theme), dark);
    }

    // 都用着默认的，只有一台改了：别处直接跟着
    set_look(&pc, Part::Terminal, json!({ "font_size": 15 }));
    sync(&pc, &server);
    sync(&laptop, &server);
    assert_eq!(look(&laptop, Part::Terminal), json!({ "font_size": 15 }));
    settled(&laptop);
}

/// 写成升级以前的样子：`off` 是关着同步的几类，`alone` 是单独不参与的几条。
fn older(dir: &TempDir, name: &str, off: &[&str], alone: &[&str]) {
    let home = dir.0.join(name);
    let change = |file: &str, change: &dyn Fn(&mut serde_json::Value)| {
        let path = home.join(file);
        let text = std::fs::read(&path).unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&text).unwrap();
        change(&mut value);
        std::fs::write(&path, value.to_string()).unwrap();
    };
    change("sync.json", &|sync| {
        sync.as_object_mut().unwrap().remove("one");
        sync["ledger"]["alone"] = json!(alone);
        // 那时没有用在哪几台这一格
        let rows = sync["ledger"]["rows"].as_object_mut().unwrap();
        for row in rows.values_mut() {
            row["fields"].as_object_mut().unwrap().remove("hosts");
        }
    });
    let me = std::fs::read_to_string(home.join(fr_core::store::MACHINE_FILE)).unwrap();
    change("workspaces.json", &|store| {
        for preset in store["presets"].as_array_mut().into_iter().flatten() {
            preset.as_object_mut().unwrap().remove("span");
        }
        for class in off {
            store["replica"]["members"][me.trim()]["switches"][class] =
                json!({ "off": true, "at": "5.m1" });
        }
    });
}

/// 起来、升级好的 `name`。
fn upgraded(dir: &TempDir, name: &str) -> Arc<Shared> {
    let home = dir.0.join(name);
    unify::prepare(&home.join("workspaces.json"), &home.join("kuai"));
    let shared = machine(dir, name);
    refresh(&shared);
    shared
}

/// 很早的版本没有同步预设的账：照样当成升级，不列的预设不冒出来。
#[test]
fn 从没有账的版本升级_不列的照旧不列() {
    let dir = TempDir::new();
    let pc = machine(&dir, "pc");
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    refresh(&pc);
    drop(pc);
    older(&dir, "pc", &[], &[]);
    let home = dir.0.join("pc");
    std::fs::remove_file(home.join("sync.json")).unwrap();
    let state = home.join("workspaces.json");
    let mut store: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    let list = store["presets"].as_array_mut().unwrap();
    list.iter_mut().find(|preset| preset["id"] == "pi").unwrap()["shown"] = json!(false);
    std::fs::write(&state, store.to_string()).unwrap();
    let pc = upgraded(&dir, "pc");
    assert!(!shown(&pc).contains(&"pi".into()) && shown(&pc).contains(&"claude".into()));
    assert_eq!(presets(&pc)["审查"], "a");
    assert!(home.join("kuai/backup").is_dir());
    assert!(!home.join("upgrading.json").exists());
}

/// 电脑上有两个预设，服务器关着预设的同步、改过其中一个的命令，又自己加了一个：升级以后各台能用的和原来一样。
#[test]
fn 升级成共用_各台能用的和原来一样() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"));
        list.push(preset("custom-2", "部署", "run"));
    });
    sync(&pc, &server);
    command(&server, "custom-1", "claude --b");
    edit(&server, |list| {
        list.push(preset("custom-3", "服务器的", "srv"));
        list.retain(|preset| preset.id != "custom-2");
    });
    refresh(&server);
    drop((pc, server));
    older(&dir, "pc", &[], &[]);
    older(&dir, "server", &["presets"], &[]);
    // 在这台上不列的内置预设
    let state = dir.0.join("server").join("workspaces.json");
    let mut store: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
    let list = store["presets"].as_array_mut().unwrap();
    list.iter_mut().find(|preset| preset["id"] == "pi").unwrap()["shown"] = json!(false);
    std::fs::write(&state, store.to_string()).unwrap();

    let (pc, server) = (upgraded(&dir, "pc"), upgraded(&dir, "server"));
    // 电脑上重新连着服务器的那条还在名单里
    for _ in 0..3 {
        sync(&pc, &server);
    }
    let all = presets(&pc);
    let listed = |shared: &Shared| -> BTreeMap<String, String> {
        (preset::resolved("", &shared.workspaces.get()).into_iter())
            .filter(|preset| preset.id.starts_with(preset::CUSTOM) && preset.shown)
            .map(|preset| (preset.name, preset.command))
            .collect()
    };
    assert_eq!(all, presets(&server));
    let text = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        (pairs.iter())
            .map(|(name, command)| (name.to_string(), command.to_string()))
            .collect()
    };
    assert_eq!(
        listed(&pc),
        text(&[("审查", "claude --a"), ("部署", "run")])
    );
    assert_eq!(
        listed(&server),
        text(&[("审查", "claude --b"), ("服务器的", "srv")])
    );
    assert!(shown(&pc).contains(&"pi".into()) && !shown(&server).contains(&"pi".into()));
    settled(&pc);
    settled(&server);

    // 备份了一份，只升级一次
    let home = dir.0.join("server");
    let backups = || std::fs::read_dir(home.join("kuai/backup")).unwrap().count();
    assert_eq!(backups(), 1);
    assert!(!home.join("upgrading.json").exists());
    drop(server);
    upgraded(&dir, "server");
    assert_eq!(backups(), 1);

    // 新来的主机：各台都有的才有
    let laptop = machine(&dir, "laptop");
    sync(&laptop, &pc);
    assert!(listed(&laptop).is_empty(), "{:?}", listed(&laptop));
    assert!(!shown(&laptop).contains(&"pi".into()) && shown(&laptop).len() == 4);
}
