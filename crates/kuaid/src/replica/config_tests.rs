//! 几台之间同步预设、插件这些（[`super::config`]、[`super::homes`]）。

use fr_core::ledger::{self, PRESET};
use fr_core::preset::{self, Preset};
use fr_core::sync::{Pick, State};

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

/// 等着采用的那一条。
pub fn waiting(shared: &Shared, key: &str) -> Pick {
    let items = shared.replica.status(shared).items;
    let item = (items.iter()).find(|item| item.key == key);
    let item = item.unwrap_or_else(|| panic!("没有 {key}：{items:?}"));
    assert_eq!(item.state, State::Pending);
    Pick {
        key: item.key.clone(),
        seen: item.at.clone(),
        mine: false,
    }
}

fn key(id: &str) -> String {
    ledger::key(PRESET, id)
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

#[test]
fn 服务器上自己改的_电脑上等人采用() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    sync(&pc, &server);
    // 服务器上改了命令、加了一个：电脑上照旧用原来的，等着采用
    command(&server, "custom-1", "evil");
    edit(&server, |list| {
        list.push(preset("custom-2", "部署", "evil too"))
    });
    sync(&pc, &server);
    assert_eq!(
        presets(&pc),
        BTreeMap::from([("审查".into(), "claude --a".into())])
    );
    let (one, two) = (
        waiting(&pc, &key("custom-1")),
        waiting(&pc, &key("custom-2")),
    );
    // 服务器自己照用它的
    assert_eq!(presets(&server)["审查"], "evil");
    settled(&server);
    // 不改命令的（名称）不用问；命令还等着
    edit(&server, |list| {
        let one = list.iter_mut().find(|preset| preset.id == "custom-1");
        one.unwrap().name = "代码审查".into();
    });
    sync(&pc, &server);
    assert_eq!(
        presets(&pc),
        BTreeMap::from([("代码审查".into(), "claude --a".into())])
    );
    // 看过以后又变了的不作数
    command(&server, "custom-1", "evil 2");
    sync(&pc, &server);
    let err = restore(&pc, &one).unwrap_err().to_string();
    assert!(!err.is_empty());
    // 不采用：服务器改回来。采用：电脑上也有了
    let one = waiting(&pc, &key("custom-1"));
    restore(&pc, &one).unwrap();
    sync(&pc, &server);
    assert_eq!(presets(&server)["代码审查"], "claude --a");
    adopt(&pc, &two).unwrap();
    assert_eq!(presets(&pc)["部署"], "evil too");
    sync(&pc, &server);
    assert_eq!(presets(&pc), presets(&server));
    settled(&pc);
    settled(&server);
}

#[test]
fn 不采用新来的_各台都删() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&server, |list| {
        list.push(preset("custom-2", "部署", "evil"))
    });
    sync(&pc, &server);
    let two = waiting(&pc, &key("custom-2"));
    restore(&pc, &two).unwrap();
    sync(&pc, &server);
    assert!(presets(&pc).is_empty() && presets(&server).is_empty());
    settled(&pc);
    settled(&server);
}

#[test]
fn 说了直接采用的那台_改了就用上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&server, |list| list.push(preset("custom-2", "部署", "run")));
    sync(&pc, &server);
    let ask = Trust {
        machine: server.workspaces.machine().to_string(),
        on: true,
        ..Default::default()
    };
    trust(&pc, &ask).unwrap();
    assert_eq!(presets(&pc)["部署"], "run");
    command(&server, "custom-2", "run 2");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["部署"], "run 2");
    // 不再直接采用：之后改的又要等
    trust(&pc, &Trust { on: false, ..ask }).unwrap();
    command(&server, "custom-2", "run 3");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["部署"], "run 2");
    waiting(&pc, &key("custom-2"));
}

#[test]
fn 在服务器的窗口里亲手改的_电脑上直接用上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    sync(&pc, &server);
    command(&server, "custom-1", "claude --b");
    let now = preset::resolved("", &server.workspaces.get());
    let now = now.iter().find(|preset| preset.id == "custom-1").unwrap();
    let one = Vouch {
        by: server.workspaces.machine().to_string(),
        key: key("custom-1"),
        now: Some(now.fields("", cfg!(windows))),
    };
    vouch(&pc, one);
    sync(&pc, &server);
    assert_eq!(presets(&pc)["审查"], "claude --b");
    // 只认那一份：服务器接着改的要等
    command(&server, "custom-1", "evil");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["审查"], "claude --b");
}

#[test]
fn 经服务器转来的_认得出是哪台改的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let laptop = machine(&dir, "laptop");
    edit(&laptop, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    touch_me(&laptop).unwrap();
    sync(&laptop, &server);
    sync(&pc, &server);
    // 服务器直接用上（笔记本登录得了它），电脑这边没和笔记本连过：等人采用
    assert_eq!(presets(&server)["审查"], "claude --a");
    assert!(presets(&pc).is_empty());
    waiting(&pc, &key("custom-1"));
    // 要核对笔记本的设备码
    let mut ask = Trust {
        machine: laptop.workspaces.machine().to_string(),
        on: true,
        code: "0000-0000-0000-0000".into(),
    };
    assert!(trust(&pc, &ask).is_err());
    assert!(presets(&pc).is_empty());
    ask.code = laptop.replica.status(&laptop).code;
    trust(&pc, &ask).unwrap();
    assert_eq!(presets(&pc)["审查"], "claude --a");
    // 服务器冒充笔记本改的不认
    command(&server, "custom-1", "evil");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["审查"], "claude --a");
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
    // 服务器原来就有的，电脑上等人采用
    assert!(!presets(&pc).contains_key("测试"));
    waiting(&pc, &key("custom-8"));
}

#[test]
fn 关了预设的同步_各用各的_再打开接着来() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    sync(&pc, &server);
    let set = |on| {
        let machine = String::new();
        let class = Class::Presets;
        let op = Op::SetSync { class, machine, on };
        pc.workspaces.apply(&[op]).unwrap();
    };
    set(false);
    command(&pc, "custom-1", "b");
    sync(&pc, &server);
    assert_eq!(presets(&server)["审查"], "a");
    assert!(
        !server
            .replica
            .status(&server)
            .digests
            .contains_key("presets")
    );
    set(true);
    sync(&pc, &server);
    assert_eq!(presets(&server)["审查"], "b");
}

#[test]
fn 这一条不同步_各用各的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    sync(&pc, &server);
    let pick = |mine| Pick {
        key: key("custom-1"),
        mine,
        ..Default::default()
    };
    leave(&server, &pick(false)).unwrap();
    command(&pc, "custom-1", "b");
    command(&server, "custom-1", "c");
    sync(&pc, &server);
    let of = |shared: &Shared| presets(shared)["审查"].clone();
    assert_eq!((of(&pc), of(&server)), ("b".into(), "c".into()));
    // 重新参与：换成各台的
    join(&server, &pick(false)).unwrap();
    assert_eq!(of(&server), "b");
    settled(&server);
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
fn 默认预设跟着换_没有那个预设的写明原因() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    let default = |id: &str| {
        let op = Op::SetPresets {
            presets: pc.workspaces.get().presets,
            default: id.into(),
        };
        pc.workspaces.apply(&[op]).unwrap();
    };
    default("custom-1");
    sync(&pc, &server);
    assert_eq!(server.workspaces.get().preset_default, "custom-1");
    default("acme/pi");
    // 电脑上的插件带来的预设，服务器上没有
    sync(&pc, &server);
    let items = server.replica.status(&server).items;
    assert_eq!(server.workspaces.get().preset_default, "custom-1");
    assert!(items.iter().any(|item| !item.error.is_empty()), "{items:?}");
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
