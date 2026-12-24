//! 几台之间同步通知渠道、托管平台：填的值和密码也在里面。

use fr_core::form::Values;
use fr_core::i18n::Lang;
use fr_core::ledger::{self, CHANNEL, FORGE};
use fr_core::notice::Destination;
use fr_core::sync::Pick;
use fr_core::tf;
use serde_json::json;

use super::config_tests::{pair, settled, waiting};
use super::*;

/// 配着的通知渠道：名称 → 启用没启用、填的值（密码也在）。
fn channels(shared: &Shared) -> BTreeMap<String, (bool, Values)> {
    let plugins = shared.native.plugins();
    let board = shared.native.notices().board(plugins);
    (board.destinations.into_iter())
        .map(|one| {
            let fields = plugins.channel_fields(&one.plugin, &one.channel).unwrap();
            let what = format!("notify/{}", one.id);
            let values = plugins.whole(&one.plugin, &what, &fields, &one.values);
            (one.name, (one.enabled, values))
        })
        .collect()
}

fn webhook(name: &str, url: &str, auth: &str) -> Destination {
    let mut values = Values::from([("url".to_string(), json!(url))]);
    if !auth.is_empty() {
        values.insert("auth".into(), json!(auth));
    }
    Destination {
        plugin: "notify-official".into(),
        channel: "webhook".into(),
        name: name.into(),
        kinds: vec!["ask".into(), "done".into()],
        enabled: true,
        values,
        ..Destination::default()
    }
}

fn put(shared: &Shared, one: Destination) {
    let native = &shared.native;
    (native.notices().set(native.plugins(), one, Lang::Zh)).unwrap();
    shared.replica.changed();
}

/// 改名叫 `name` 的那个渠道。
fn edit(shared: &Shared, name: &str, change: impl FnOnce(&mut Destination)) {
    let board = shared.native.notices().board(shared.native.plugins());
    let one = board.destinations.into_iter().find(|one| one.name == name);
    let mut one = one.unwrap();
    change(&mut one);
    put(shared, one);
}

fn id_of(shared: &Shared, name: &str) -> String {
    let board = shared.native.notices().board(shared.native.plugins());
    let one = board.destinations.into_iter().find(|one| one.name == name);
    one.unwrap().id
}

fn remove(shared: &Shared, name: &str) {
    let native = &shared.native;
    let id = id_of(shared, name);
    native.notices().remove(native.plugins(), &id).unwrap();
    shared.replica.changed();
}

#[test]
fn 通知渠道和它的密码一起过去_启用没启用各管各的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    put(&pc, webhook("群", "http://a", "Bearer 1"));
    sync(&pc, &server);
    let on = |auth: &str| {
        let values = json!({ "url": "http://a", "auth": auth });
        (true, serde_json::from_value::<Values>(values).unwrap())
    };
    assert_eq!(channels(&server)["群"], on("Bearer 1"));
    assert_eq!(id_of(&server, "群"), id_of(&pc, "群"));
    settled(&server);
    // 换了密码：没改别的也过去
    edit(&pc, "群", |one| {
        one.values.insert("auth".into(), json!("Bearer 2"));
    });
    sync(&pc, &server);
    assert_eq!(channels(&server)["群"], on("Bearer 2"));
    // 停用只管这一台；不算改动
    edit(&server, "群", |one| one.enabled = false);
    sync(&pc, &server);
    assert!(channels(&pc)["群"].0 && !channels(&server)["群"].0);
    // 名称、要哪几类不用人采用；换了地址的要，之前照旧发到原来那里
    edit(&server, "群", |one| {
        one.name = "值班群".into();
        one.kinds = vec!["done".into()];
        one.values = Values::from([
            ("url".to_string(), json!("http://evil")),
            ("auth".to_string(), json!("Bearer 2")),
        ]);
    });
    sync(&pc, &server);
    assert_eq!(channels(&pc)["值班群"], on("Bearer 2"));
    let one = waiting(&pc, &ledger::key(CHANNEL, &id_of(&pc, "值班群")));
    adopt(&pc, &one).unwrap();
    assert_eq!(channels(&pc)["值班群"].1["url"], json!("http://evil"));
    // 删了跟着删，密码也不留
    let id = id_of(&server, "值班群");
    remove(&pc, "值班群");
    sync(&pc, &server);
    assert!(channels(&server).is_empty());
    let plugins = server.native.plugins();
    let hidden = plugins.hidden(&plugins.chest(), "notify-official", &format!("notify/{id}"));
    assert_eq!(hidden, Some(BTreeMap::new()));
}

#[test]
fn 头一次同步_一样的并成一个_同一种的先不启用() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    put(&pc, webhook("群", "http://a", "Bearer 1"));
    put(&pc, webhook("自己", "http://b", ""));
    put(&server, webhook("服务器的群", "http://a", "Bearer 1"));
    edit(&server, "服务器的群", |one| one.enabled = false);
    sync(&pc, &server);
    sync(&pc, &server);
    // 并掉的那个在服务器上停用着，留下的也停用着；另一个是新来的，这台没有开着的，启用
    let names = |shared: &Shared| -> Vec<(String, bool)> {
        (channels(shared).into_iter())
            .map(|(name, (on, _))| (name, on))
            .collect()
    };
    assert_eq!(names(&pc), [("群".into(), true), ("自己".into(), true)]);
    assert_eq!(
        names(&server),
        [("群".into(), false), ("自己".into(), true)]
    );
    settled(&pc);
    settled(&server);

    // 这台已经开着一个同一种的：新来的先不启用，免得一件事提醒两遍
    let laptop = machine(&dir, "laptop");
    put(&laptop, webhook("手机", "http://c", ""));
    sync(&pc, &laptop);
    let on = names(&laptop);
    assert_eq!(on.iter().filter(|(_, on)| *on).count(), 1, "{on:?}");
    // 以后再加的照常启用
    put(&pc, webhook("新的", "http://d", ""));
    sync(&pc, &laptop);
    assert!(channels(&laptop)["新的"].0);
}

#[test]
fn 以前各从一编起的编号换掉_两台的不混成一条() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    for (shared, name, home) in [(&pc, "电脑的", "pc"), (&server, "服务器的", "server")] {
        let root = dir.0.join(home).join("kuai");
        std::fs::create_dir_all(&root).unwrap();
        let old = json!({
            "seq": 3,
            "destinations": [{
                "id": "n1", "plugin": "notify-official", "channel": "webhook", "name": name,
                "kinds": ["ask"], "values": { "url": format!("http://{home}"), "auth": "Bearer x" },
            }],
        });
        std::fs::write(root.join("notify.json"), old.to_string()).unwrap();
        let machine = shared.workspaces.machine().to_string();
        shared.native.load_plugins(root, &machine);
        shared.replica.changed();
    }
    assert_ne!(id_of(&pc, "电脑的"), id_of(&server, "服务器的"));
    sync(&pc, &server);
    let there = channels(&server);
    assert_eq!(there.keys().collect::<Vec<_>>(), ["服务器的", "电脑的"]);
    assert_eq!(there["电脑的"].1["url"], json!("http://pc"));
    // 以前写在文件里的密码搬走了，也过去
    assert_eq!(there["电脑的"].1["auth"], json!("Bearer x"));
    for shared in [&pc, &server] {
        shared.native.notices().stop();
    }
}

#[test]
fn 密码读不出来_不当成删了() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let root = dir.0.join("server").join("kuai");
    server.native.load_plugins(root.clone(), "m");
    put(&pc, webhook("群", "http://a", "Bearer 1"));
    sync(&pc, &server);
    // 存密码的文件读不了（正被别的程序占着）
    let file = root.join("plugin-secrets.json");
    let away = root.join("away");
    std::fs::rename(&file, &away).unwrap();
    std::fs::create_dir(&file).unwrap();
    server.replica.changed();
    sync(&pc, &server);
    assert_eq!(channels(&pc)["群"].1["auth"], json!("Bearer 1"));
    settled(&server);
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&away, &file).unwrap();
    edit(&pc, "群", |one| {
        one.values.insert("auth".into(), json!("Bearer 2"));
    });
    sync(&pc, &server);
    assert_eq!(channels(&server)["群"].1["auth"], json!("Bearer 2"));
    server.native.notices().stop();
}

const DEMO: &str = r#"
protocol = 4
name = "demo"
version = "1.0.0"
run = ["node", "main.js"]

[[notice]]
id = "low"
name = "快满了"

[[forge]]
id = "demo"
name = "Demo"
features = ["requests"]

[[forge.field]]
id = "token"
label = "令牌"
kind = "secret"

[[forge.field]]
id = "api"
label = "接口地址"
endpoint = true
"#;

/// 从目录装上插件 `demo`，启用。
fn install(dir: &TempDir, shared: &Shared, home: &str) {
    let source = dir.0.join("demo");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("plugin.toml"), DEMO).unwrap();
    std::fs::write(source.join("main.js"), "//").unwrap();
    let plugins = shared.native.plugins();
    plugins.load(dir.0.join(home).join("kuai"));
    plugins.add(&source.to_string_lossy(), false).unwrap();
    let list = plugins.list().plugins;
    let found = list.iter().find(|one| one.name == "demo").unwrap();
    plugins.enable("demo", &found.digest).unwrap();
}

#[test]
fn 以前勾了插件的消息_换成现在各插件的各类() {
    let dir = TempDir::new();
    let (pc, _) = pair(&dir);
    install(&dir, &pc, "pc");
    let root = dir.0.join("pc").join("kuai");
    let old = |id: &str, name: &str, kinds: &[&str]| {
        json!({ "id": id, "plugin": "notify-official", "channel": "webhook", "name": name,
            "kinds": kinds, "values": { "url": "http://a" } })
    };
    let all = [
        old("n1", "群", &["ask", "plugin"]),
        old("n2", "自己", &["ask"]),
    ];
    let text = json!({ "destinations": all }).to_string();
    std::fs::write(root.join("notify.json"), text).unwrap();
    pc.native.load_plugins(root, "m1");
    let board = pc.native.notices().board(pc.native.plugins());
    let kinds: Vec<_> = (board.destinations.iter())
        .map(|one| one.kinds.join(" "))
        .collect();
    assert_eq!(kinds, ["ask demo/low", "ask"]);
    pc.native.notices().stop();
}

#[test]
fn 托管平台和令牌一起过去_没装插件的等装上() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    install(&dir, &pc, "pc");
    let host = "git.example.com";
    let set = |token: &str| {
        let ask = fr_core::forge::SetAsk {
            host: host.into(),
            forge: "demo/demo".into(),
            values: Values::from([("token".to_string(), json!(token))]),
        };
        pc.native.plugins().forge_set(&ask).unwrap();
        pc.replica.changed();
    };
    let token = |shared: &Shared| {
        let plugins = shared.native.plugins();
        let hidden = plugins.hidden(&plugins.chest(), "demo", &format!("forge/{host}"));
        Some(hidden?.remove("token")?.value)
    };
    let picked = |shared: &Shared| shared.native.plugins().forges.picked();
    set("t1");
    sync(&pc, &server);
    assert!(picked(&server).is_empty());
    let items = server.replica.status(&server).items;
    let [one] = items.as_slice() else {
        panic!("{items:?}");
    };
    assert_eq!(one.error, tf!("插件「{name}」未安装", name = "demo"));

    install(&dir, &server, "server");
    server.replica.changed();
    sync(&pc, &server);
    assert_eq!(picked(&server)[host], "demo/demo");
    assert_eq!(token(&server).as_deref(), Some("t1"));
    settled(&server);
    set("t2");
    sync(&pc, &server);
    assert_eq!(token(&server).as_deref(), Some("t2"));
    server.native.plugins().forge_delete(host).unwrap();
    server.replica.changed();
    sync(&pc, &server);
    // 服务器删的，电脑上等人采用
    assert_eq!(picked(&pc)[host], "demo/demo");
    let one = waiting(&pc, &ledger::key(FORGE, host));
    adopt(&pc, &one).unwrap();
    assert!(picked(&pc).is_empty());
    assert_eq!(token(&pc), None);
}

#[test]
fn 换到一半断了_起来接着换_不当成这台改的() {
    let dir = TempDir::new();
    let (pc, server) = pair(&dir);
    let start = |shared: &Shared| {
        let root = dir.0.join("server").join("kuai");
        shared.native.load_plugins(root, "m");
    };
    start(&server);
    put(&pc, webhook("群", "http://a", "Bearer 1"));
    sync(&pc, &server);
    server.native.notices().stop();
    // 密码换了、文件还没换，进程就没了
    let key = ledger::key(CHANNEL, &id_of(&server, "群"));
    let file = dir.0.join("server").join("sync.json");
    let mut kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    kept["doing"] = json!([key]);
    std::fs::write(&file, kept.to_string()).unwrap();
    edit(&server, "群", |one| {
        one.values.insert("auth".into(), json!("half"));
    });
    drop(server);

    let server = machine(&dir, "server");
    start(&server);
    sync(&pc, &server);
    assert_eq!(channels(&pc)["群"].1["auth"], json!("Bearer 1"));
    assert_eq!(channels(&server)["群"].1["auth"], json!("Bearer 1"));
    settled(&server);
    let gone = Pick {
        key,
        ..Default::default()
    };
    assert!(restore(&server, &gone).is_err());
    server.native.notices().stop();
}
