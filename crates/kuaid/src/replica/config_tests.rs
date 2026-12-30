//! 几台之间同步预设、插件这些（[`super::config`]、[`super::homes`]）。

use fr_core::i18n::tr;
use fr_core::ledger::{self, PRESET};
use fr_core::look::Part;
use fr_core::preset::{self, Preset};
use fr_core::sync::{Pick, State};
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

/// 菜单里列着的自己加的预设。
fn offered(shared: &Shared) -> Vec<String> {
    (preset::resolved("", &shared.workspaces.get()).into_iter())
        .filter(|preset| preset.id.starts_with(preset::CUSTOM) && preset.shown)
        .map(|preset| preset.name)
        .collect()
}

#[test]
fn 别的主机加的预设不进这台的菜单_打开显示以后一直在() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "甲", "claude --a"))
    });
    edit(&server, |list| {
        list.push(preset("custom-2", "乙", "claude --b"))
    });
    sync(&pc, &server);
    assert_eq!(presets(&pc).len(), 2);
    assert_eq!(presets(&pc), presets(&server));
    assert_eq!(
        (offered(&pc), offered(&server)),
        (vec!["甲".into()], vec!["乙".into()])
    );
    // 打开「显示」只归这台；那边再改也不关上
    edit(&pc, |list| {
        list.iter_mut().for_each(|preset| preset.shown = true)
    });
    command(&server, "custom-2", "claude --c");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["乙"], "claude --c");
    assert_eq!((offered(&pc).len(), offered(&server).len()), (2, 1));
    settled(&pc);
}

/// 直接连过的，谁连谁都一样：那边改的这边直接用上。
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
    assert!(trusts(&pc, &server));
    settled(&pc);
    settled(&server);
    edit(&server, |list| {
        list.retain(|preset| preset.id != "custom-2")
    });
    sync(&pc, &server);
    assert_eq!(presets(&pc).len(), 1);
    settled(&pc);
}

#[test]
fn 说了不直接采用的服务器_改的等人采用() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    wary(&pc, &server);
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
    wary(&pc, &server);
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
fn 改回直接采用的那台_改了就用上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    wary(&pc, &server);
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
    wary(&pc, &server);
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
    wary(&pc, &server);
    command(&server, "custom-1", "evil");
    sync(&pc, &server);
    assert_eq!(presets(&pc)["审查"], "claude --a");
}

/// 三台：电脑、笔记本都能登录服务器，互相没连过。笔记本上加了一个预设，经服务器传到了电脑上，等人采用。
fn three(dir: &TempDir) -> (Arc<Shared>, Arc<Shared>, Arc<Shared>) {
    let (pc, server) = pair(dir);
    let laptop = machine(dir, "laptop");
    edit(&laptop, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    touch_me(&laptop).unwrap();
    sync(&laptop, &server);
    sync(&pc, &server);
    waiting(&pc, &key("custom-1"));
    (pc, server, laptop)
}

fn trusting(of: &Shared, on: bool, code: &str) -> Trust {
    Trust {
        machine: of.workspaces.machine().to_string(),
        on,
        code: code.to_string(),
    }
}

/// `shared` 不直接采用 `of` 的更改。
pub fn wary(shared: &Shared, of: &Shared) {
    trust(shared, &trusting(of, false, "")).unwrap();
}

fn trusts(shared: &Shared, of: &Shared) -> bool {
    let status = shared.replica.status(shared);
    status.trusts(of.workspaces.machine())
}

/// 「等着采用」里说的是哪台改的，核实得了。
fn sure(shared: &Shared, id: &str) -> bool {
    let items = shared.replica.status(shared).items;
    !(items.iter().find(|item| item.key == key(id)).unwrap()).unsure
}

/// 被人控制的服务器说自己就是笔记本，报的是它自己的公钥：信的始终是设备码对得上的那把。
#[test]
fn 冒充别的主机的_设备码对不上() {
    let dir = TempDir::new();
    let (pc, server, laptop) = three(&dir);
    assert!(!sure(&pc, "custom-1"));
    let id = laptop.workspaces.machine();
    let public = |shared: &Shared| shared.replica.config.lock(shared).public(shared);
    let own = public(&server);
    let entry = listed(&pc, server.workspaces.machine());
    exchange_with(&pc, &entry, id, |_| {
        let mut roll = server.workspaces.get().replica.roll();
        let member = roll.members.get_mut(id).unwrap();
        (member.key, member.at) = (own.clone(), now_ms() + 5000);
        // 签名也是它自己签的，对得上
        let signer = server.replica.config.lock(&server).signer(&server).unwrap();
        member.sig = signer.sign(&member.text(id));
        Ok(Exchange {
            from: id.into(),
            key: own.clone(),
            roll,
            ..Exchange::default()
        })
    })
    .unwrap();
    // 名单里的公钥也被它换了：笔记本上看到的设备码对不上
    let code = laptop.replica.status(&laptop).code;
    let why = trust(&pc, &trusting(&laptop, true, &code)).unwrap_err();
    assert_eq!(why.to_string(), tr("设备码不一致"));
    assert!(!sure(&pc, "custom-1") && presets(&pc).is_empty());

    // 笔记本自己也连上了：两台都说自己是它，不写设备码就不知道信哪个
    let twin = Server {
        id: "s-twin".into(),
        name: "笔记本".into(),
        destination: "me@laptop".into(),
        ..Default::default()
    };
    (pc.workspaces.apply(&[Op::AddServer { server: twin }])).unwrap();
    exchange_with(&pc, "s-twin", id, |ask| answer(&laptop, ask.clone())).unwrap();
    assert!(trust(&pc, &trusting(&laptop, true, "")).is_err());
    let code = format!(" {} ", code.to_lowercase().replace('-', " "));
    trust(&pc, &trusting(&laptop, true, &code)).unwrap();
    assert_eq!(presets(&pc)["审查"], "claude --a");
    let kept = std::fs::read(dir.0.join("pc").join("sync.json")).unwrap();
    let kept: serde_json::Value = serde_json::from_slice(&kept).unwrap();
    assert_eq!(kept["trusted"][id], public(&laptop));
}

/// 直接连过的不用核对设备码，换了密钥也认：连的还是那台。
#[test]
fn 直接连过的_不用设备码_换了密钥也认() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&server, |list| list.push(preset("custom-2", "部署", "run")));
    sync(&pc, &server);
    assert!(trusts(&pc, &server));
    assert!(trust(&pc, &trusting(&server, true, "0000")).is_err());
    trust(&pc, &trusting(&server, true, "")).unwrap();
    assert!(trusts(&pc, &server));
    let file = dir.0.join("server").join("sync-key.json");
    drop(server);
    std::fs::remove_file(&file).unwrap();
    let server = machine(&dir, "server");
    command(&server, "custom-2", "run 2");
    sync(&pc, &server);
    assert!(trusts(&pc, &server));
    assert_eq!(presets(&pc)["部署"], "run 2");
    // 没连过、名单里也没有的
    let ask = Trust {
        machine: "nobody".into(),
        on: true,
        code: "1".into(),
    };
    let why = trust(&pc, &ask).unwrap_err().to_string();
    assert_eq!(why, tr("尚未收到该主机的设备码"));
}

/// 用户说了不直接采用的，它登录进来改的也要等，它说打开了哪类也不算；改回来不用再核对。
#[test]
fn 说了不直接采用的_登录进来的也要等() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| list.push(preset("custom-1", "审查", "a")));
    sync(&pc, &server);
    assert!(trusts(&server, &pc));
    trust(&server, &trusting(&pc, false, "")).unwrap();
    assert!(!trusts(&server, &pc));
    // 用着的照用；它再来改的要等
    command(&pc, "custom-1", "b");
    switch(&server, Class::Notify, "", false);
    sync(&pc, &server);
    std::thread::sleep(Duration::from_millis(5));
    switch(&pc, Class::Notify, "", true);
    sync(&pc, &server);
    assert!(!server.workspaces.get().replica.class_on(Class::Notify));
    assert_eq!(presets(&server)["审查"], "a");
    waiting(&server, &key("custom-1"));
    assert!(sure(&server, "custom-1") && !trusts(&server, &pc));
    // 重启以后也一样
    drop(server);
    let server = machine(&dir, "server");
    sync(&pc, &server);
    assert_eq!(presets(&server)["审查"], "a");
    trust(&server, &trusting(&pc, true, "")).unwrap();
    assert!(trusts(&server, &pc));
    assert_eq!(presets(&server)["审查"], "b");
    command(&pc, "custom-1", "c");
    sync(&pc, &server);
    assert_eq!(presets(&server)["审查"], "c");
}

/// 不用了的主机从同步里去掉：各台都不再信它，名单里也没有了。它再来，各台都不接。
#[test]
fn 从同步里去掉的主机_不再信它() {
    let dir = TempDir::new();
    let (pc, server, laptop) = three(&dir);
    let code = laptop.replica.status(&laptop).code;
    trust(&pc, &trusting(&laptop, true, &code)).unwrap();
    assert!(trusts(&pc, &laptop) && trusts(&server, &laptop));
    let gone = |shared: &Shared| Forget {
        machine: shared.workspaces.machine().to_string(),
    };
    // 在主机名单里的、自己，都去不掉
    assert!(forget(&pc, &gone(&server)).is_err() && forget(&pc, &gone(&pc)).is_err());
    // 名单各台共用，经服务器知道的笔记本也在里面：先从名单里删
    assert!(forget(&pc, &gone(&laptop)).is_err());
    let hello = let_in::this(&pc).unwrap();
    let_in::enter(&server, &hello, Default::default(), &|| false).unwrap();
    let id = listed(&pc, laptop.workspaces.machine());
    pc.workspaces.apply(&[Op::RemoveServer { id }]).unwrap();
    forget(&pc, &gone(&laptop)).unwrap();
    sync(&pc, &server);
    let rows = |shared: &Shared| {
        let status = shared.replica.status(shared);
        let rows = fr_core::sync_view::rows(&shared.workspaces.get(), &status, Class::Presets);
        rows.iter()
            .any(|row| row.machine == laptop.workspaces.machine())
    };
    for shared in [&pc, &server] {
        assert!(!trusts(shared, &laptop) && !rows(shared));
    }
    // 已经用上的照旧
    assert_eq!(presets(&pc)["审查"], "claude --a");

    for shared in [&pc, &server] {
        assert!(let_in::refusal(shared, laptop.workspaces.machine()).is_some());
    }
}

/// 有一条一直换不上：每次记账不再反复写盘；用户后来改了那一条，也不当成换到一半的。
#[test]
fn 换不上的一直在_不反复写盘() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    wary(&pc, &server);
    let default = |shared: &Shared, id: &str| {
        let op = Op::SetPresets {
            presets: shared.workspaces.get().presets,
            default: id.into(),
        };
        shared.workspaces.apply(&[op]).unwrap();
    };
    default(&pc, "acme/pi");
    sync(&pc, &server);
    refresh(&server);
    let items = server.replica.status(&server).items;
    assert!(!items[0].error.is_empty(), "{items:?}");
    let file = dir.0.join("server").join("sync.json");
    std::fs::remove_file(&file).unwrap();
    for _ in 0..3 {
        refresh(&server);
    }
    assert!(!file.exists());
    edit(&server, |list| list.push(preset("custom-3", "测试", "t")));
    refresh(&server);
    assert!(file.exists());
    refresh(&server);
    default(&server, "custom-3");
    sync(&pc, &server);
    assert_eq!(server.workspaces.get().preset_default, "custom-3");
    let items = pc.replica.status(&pc).items;
    let one = items.iter().find(|item| item.key == "def:default").unwrap();
    assert_eq!(one.error, tr("此主机上没有该预设"));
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

fn set_look(shared: &Shared, part: Part, fields: serde_json::Value) {
    let fields = serde_json::from_value(fields).unwrap();
    let op = Op::SetLook { part, fields };
    shared.workspaces.apply(&[op]).unwrap();
}

fn look(shared: &Shared, part: Part) -> serde_json::Value {
    let store = shared.workspaces.get();
    serde_json::to_value(store.look.get(part.id())).unwrap()
}

/// 界面设置一项一项地跟着；改回默认的（不写了）也跟着。头一次两台写得不一样的各用各的。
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
    }
    assert_eq!(look(&pc, Part::Keys), json!({ "find": ["ctrl-f"] }));
    assert_eq!(look(&laptop, Part::Keys)["find"], json!(["f3"]));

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

    // 不参与的那台改用各台的
    let keys = ledger::key(ledger::LOOK, Part::Keys.id());
    let pick = Pick {
        key: keys.clone(),
        ..Default::default()
    };
    join(&laptop, &pick).unwrap();
    assert_eq!(look(&laptop, Part::Keys), look(&pc, Part::Keys));
    settled(&laptop);
}

/// 常驻进程先起来、记过账，电脑版后来才打开、报来原来就有的设置：也是头一次，写得不一样的各用各的。
#[test]
fn 界面设置_常驻进程记过账以后才报来的_不一样也各用各的() {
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
    assert_eq!(look(&pc, Part::Theme), dark);
    assert_eq!(look(&laptop, Part::Theme), light);
    let state = |shared: &Shared| {
        let items = shared.replica.status(shared).items;
        items.into_iter().map(|item| item.state).collect::<Vec<_>>()
    };
    assert_eq!(state(&laptop), [State::Alone]);
    assert_eq!(state(&pc), []);
    // 定了照这台的：各台换过去
    let pick = Pick {
        key: ledger::key(ledger::LOOK, Part::Theme.id()),
        mine: true,
        ..Default::default()
    };
    join(&laptop, &pick).unwrap();
    sync(&laptop, &server);
    sync(&pc, &server);
    assert_eq!(look(&pc, Part::Theme), light);

    // 都用着默认的，只有一台改了：别处直接跟着
    set_look(&pc, Part::Terminal, json!({ "font_size": 15 }));
    sync(&pc, &server);
    sync(&laptop, &server);
    assert_eq!(look(&laptop, Part::Terminal), json!({ "font_size": 15 }));
    settled(&laptop);
}

/// 不参与的那条在这台删掉以后，「应用到其他主机」是别处也删，不是把别处的装回来。
#[test]
fn 不参与的删掉了_应用到其他主机就是都删() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    edit(&pc, |list| {
        list.push(preset("custom-1", "审查", "claude --a"))
    });
    edit(&server, |list| {
        list.push(preset("custom-1", "审查", "claude --b"))
    });
    sync(&pc, &server);
    let alone = |shared: &Shared| {
        let items = shared.replica.status(shared).items;
        items.iter().any(|item| item.state == State::Alone)
    };
    let (own, other) = match alone(&pc) {
        true => (&pc, &server),
        false => (&server, &pc),
    };
    assert!(alone(own));
    edit(own, |list| list.retain(|one| one.id != "custom-1"));
    refresh(own);
    let pick = Pick {
        key: key("custom-1"),
        mine: true,
        ..Default::default()
    };
    join(own, &pick).unwrap();
    assert!(presets(own).is_empty());
    sync(&pc, &server);
    if let Some(item) =
        (other.replica.status(other).items.iter()).find(|item| item.state == State::Pending)
    {
        adopt(
            other,
            &Pick {
                key: item.key.clone(),
                seen: item.at.clone(),
                mine: false,
            },
        )
        .unwrap();
    }
    assert!(presets(other).is_empty(), "{:?}", presets(other));
}
