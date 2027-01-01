use serde_json::json;

use super::*;

/// 一台主机：在用的几条，和它的账。签名就是「机器/内容」。
#[derive(Clone)]
struct Host {
    me: &'static str,
    wall: u64,
    here: Vec<(String, Fields)>,
    ledger: Ledger,
}

fn all() -> BTreeSet<Class> {
    Class::ALL.into()
}

fn fields(value: Value) -> Fields {
    serde_json::from_value(value).unwrap()
}

impl Host {
    fn new(me: &'static str) -> Host {
        Host {
            me,
            wall: 1_000,
            here: Vec::new(),
            ledger: Ledger::default(),
        }
    }

    /// 原来就有这几条的，`wall` 是头一次记账的时刻。
    fn with(me: &'static str, wall: u64, here: &[(&str, Value)]) -> Host {
        let mut host = Host::new(me);
        host.wall = wall;
        for (key, value) in here {
            host.here.push((key.to_string(), fields(value.clone())));
        }
        host.record();
        host
    }

    /// 用这台的身份做一件事。
    fn act<T>(&mut self, run: impl FnOnce(&mut Ledger, &Hand) -> T) -> T {
        self.wall += 10;
        let me = self.me;
        let sign = move |text: &str| format!("{me}/{text}");
        let hand = Hand {
            me,
            wall: self.wall,
            sign: &sign,
        };
        run(&mut self.ledger, &hand)
    }

    fn items(&self) -> Vec<Item> {
        let item = |(key, fields): &(String, Fields)| Item {
            key: key.clone(),
            fields: fields.clone(),
            since: None,
        };
        self.here.iter().map(item).collect()
    }

    /// 常驻进程重启，头一次读；`old`：存预设的文件换回了旧的一份。
    fn restart(&mut self, old: bool) {
        let here = self.items();
        self.act(|ledger, _| {
            for class in Class::ALL {
                match (class, old) {
                    (Class::Presets, false) => {}
                    (Class::Presets, true) => ledger.recover(class, &here, true),
                    _ => ledger.recover(class, &here, false),
                }
            }
        });
        self.record();
        self.follow();
    }

    fn record(&mut self) {
        let here = self.items();
        self.act(|ledger, hand| {
            for class in Class::ALL {
                ledger.record(class, &here, hand);
            }
        });
    }

    /// 用户在这台改：`value` 是 None 就是删。
    fn set(&mut self, key: &str, value: Option<Value>) {
        let at = self.here.iter().position(|(one, _)| one == key);
        match (at, value.map(fields)) {
            (Some(at), Some(value)) => self.here[at].1 = value,
            (None, Some(value)) => self.here.push((key.to_string(), value)),
            (Some(at), None) => drop(self.here.remove(at)),
            (None, None) => {}
        }
        self.record();
    }

    /// 改一个字段。
    fn put(&mut self, key: &str, field: &str, value: Value) {
        let mut now = self.get(key).unwrap().clone();
        now.insert(field.into(), value);
        self.set(key, Some(json!(now)));
    }

    fn get(&self, key: &str) -> Option<&Fields> {
        self.here.iter().find(|(one, _)| one == key).map(|(_, v)| v)
    }

    fn field(&self, key: &str, field: &str) -> String {
        match self.get(key) {
            None => "没有".into(),
            Some(row) => row.get(field).map(canonical).unwrap_or_default(),
        }
    }

    /// 照账上的换。
    fn follow(&mut self) -> Vec<Step> {
        let steps = self.ledger.steps(&all());
        for step in &steps {
            assert_eq!(self.get(&step.key), step.from.as_ref(), "{step:?}");
            self.here.retain(|(key, _)| *key != step.key);
            if let Some(to) = &step.to {
                self.here.push((step.key.clone(), to.clone()));
            }
            self.ledger.applied(step);
        }
        let again = self.ledger.steps(&all());
        assert_eq!(again, [], "换过一遍就没有了");
        // 换上的不是这台改的
        let before = self.ledger.clone();
        self.record();
        assert_eq!(self.ledger, before);
        steps
    }
}

/// `a` 登录 `b` 换一次：先发过去，再收回来。
fn meet(a: &mut Host, b: &mut Host) {
    a.record();
    b.record();
    let part = a.ledger.part(&all());
    b.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    b.follow();
    let part = b.ledger.part(&all());
    a.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    a.follow();
}

/// 换到两台的账一样。
fn settle(a: &mut Host, b: &mut Host) {
    for _ in 0..3 {
        meet(a, b);
        if same(a, b) {
            for class in Class::ALL {
                a.ledger.met(class);
                b.ledger.met(class);
            }
            return;
        }
    }
    panic!("换了三次还不一样：\n{:#?}\n{:#?}", a.ledger, b.ledger);
}

fn same(a: &Host, b: &Host) -> bool {
    (Class::ALL.into_iter()).all(|class| a.ledger.digest(class) == b.ledger.digest(class))
}

fn preset(name: &str, command: &str) -> Value {
    json!({ "name": name, "command": command })
}

fn pair() -> (Host, Host) {
    (Host::new("pc"), Host::new("srv"))
}

#[test]
fn 两台电脑经服务器转() {
    let [mut pc, mut lap, mut srv] = ["pc", "lap", "srv"].map(Host::new);
    pc.set("pre:a", Some(preset("a", "one")));
    settle(&mut pc, &mut srv);
    settle(&mut lap, &mut srv);
    assert_eq!(lap.field("pre:a", "command"), r#""one""#);
    pc.put("pre:a", "command", json!("two"));
    settle(&mut pc, &mut srv);
    settle(&mut lap, &mut srv);
    assert_eq!(lap.field("pre:a", "command"), r#""two""#);
}

#[test]
fn 同时改的取后改的_钟慢的也排在见过的后面() {
    let (mut pc, mut srv) = pair();
    pc.set(
        "frg:git.x",
        Some(json!({ "forge": "gitlab", "set.api": "u" })),
    );
    pc.set("pre:a", Some(preset("a", "one")));
    settle(&mut pc, &mut srv);
    // 分开的时候各改各的字段：都在
    srv.wall = 5_000;
    srv.put("pre:a", "icon", json!("star"));
    pc.wall = 6_000;
    pc.put("pre:a", "name", json!("新名字"));
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.field("pre:a", "icon"), r#""star""#);
        assert_eq!(host.field("pre:a", "name"), r#""新名字""#);
    }
    // 电脑的钟慢了很多，改的照样算后面的
    srv.wall = 900_000;
    srv.put("pre:a", "name", json!("服务器起的"));
    settle(&mut pc, &mut srv);
    pc.wall = 2_000;
    pc.put("pre:a", "name", json!("电脑起的"));
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("pre:a", "name"), r#""电脑起的""#);
    // 一台删、一台后改：留着
    pc.set("frg:git.x", None);
    srv.wall = 2_000_000;
    srv.put("frg:git.x", "set.api", json!("v"));
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("frg:git.x", "set.api"), r#""v""#);
    assert_eq!(pc.field("frg:git.x", "set.api"), r#""v""#);
}

#[test]
fn 原来各有一份的_先建的作数_以后加入的用现有的() {
    // 预设复制过去改了命令，两台同一个编号；托管平台各配各的令牌；一样的那条不算
    let mut pc = Host::with(
        "pc",
        1_000,
        &[
            ("pre:c", preset("Claude", "claude")),
            ("frg:git.x", json!({ "forge": "gitlab", "hid.token": "t1" })),
            ("pre:same", preset("一样", "same")),
        ],
    );
    let mut srv = Host::with(
        "srv",
        9_000,
        &[
            ("pre:c", preset("Claude", "/opt/claude")),
            ("frg:git.x", json!({ "forge": "gitlab", "hid.token": "t2" })),
            ("pre:same", preset("一样", "same")),
        ],
    );
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.field("pre:c", "command"), r#""claude""#);
        assert_eq!(host.field("frg:git.x", "hid.token"), r#""t1""#);
        assert_eq!(host.field("pre:same", "command"), r#""same""#);
    }
    // 后来加入的主机：没有的收下，不一样的换成现有的；它的建得再早也一样
    let mut third = Host::with("srv3", 10, &[("pre:c", preset("Claude", "claude3"))]);
    settle(&mut srv, &mut third);
    assert_eq!(third.field("pre:c", "command"), r#""claude""#);
    assert_eq!(third.field("pre:same", "command"), r#""same""#);
    assert_eq!(third.field("frg:git.x", "hid.token"), r#""t1""#);
    // 之后就是一份：在哪台改都改
    third.put("pre:c", "command", json!("claude --x"));
    settle(&mut srv, &mut third);
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("pre:c", "command"), r#""claude --x""#);
}

#[test]
fn 原来各装了同一个插件_并起来() {
    let plugin = |commit: &str, more: Value| {
        let mut all = fields(json!({ "source": "u", "path": "plugins/todo", "commit": commit }));
        all.extend(fields(more));
        json!(all)
    };
    // 电脑上装得早、填了设置；服务器上是后来的版本，没填
    let mut pc = Host::with(
        "pc",
        1_000,
        &[
            (
                "plg:todo",
                plugin("c1", json!({ "set.n": 3, "hid.token": "t" })),
            ),
            ("plg:other", plugin("o1", json!({ "set.n": 1 }))),
            ("src:x", json!({ "url": "https://x/y", "hid.login": "l" })),
            ("def:default", json!({ "preset": "claude" })),
        ],
    );
    let mut srv = Host::with(
        "srv",
        9_000,
        &[
            ("plg:todo", plugin("c2", json!({}))),
            ("plg:other", plugin("o1", json!({ "set.n": 2 }))),
            ("src:x", json!({ "url": "https://x/y.git" })),
            ("def:default", json!({ "preset": "codex" })),
        ],
    );
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.field("plg:todo", "commit"), r#""c2""#);
        assert_eq!(host.field("plg:todo", "hid.token"), r#""t""#);
        assert_eq!(host.field("src:x", "url"), r#""https://x/y.git""#);
        assert_eq!(host.field("src:x", "hid.login"), r#""l""#);
    }
    // 各填了各的设置、各选了各的默认：先有的作数
    assert_eq!(srv.field("plg:other", "set.n"), "1");
    assert_eq!(srv.field("def:default", "preset"), r#""claude""#);
    // 清空了设置是改动，各台一起清
    let mut bare = pc.get("plg:todo").unwrap().clone();
    bare.retain(|name, _| !name.contains('.'));
    pc.set("plg:todo", Some(json!(bare)));
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("plg:todo", "hid.token"), "");
}

#[test]
fn 现在参与不了的_不发不收_能参与了再收() {
    let (mut pc, mut srv) = pair();
    pc.set("plg:x", Some(json!({ "source": "u", "commit": "c1" })));
    settle(&mut pc, &mut srv);
    // 服务器上换成了正在开发的那份：读出来没有它
    let apart = Aside {
        apart: ["plg:x".to_string()].into(),
        ..Aside::default()
    };
    srv.ledger.aside(Class::Plugins, apart);
    srv.set("plg:x", None);
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("plg:x", "commit"), r#""c1""#);
    pc.put("plg:x", "commit", json!("c2"));
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("plg:x", "commit"), "没有");
    // 不开发了：换成各台的
    srv.ledger.aside(Class::Plugins, Aside::default());
    srv.record();
    srv.follow();
    assert_eq!(srv.field("plg:x", "commit"), r#""c2""#);
}

#[test]
fn 头一次记账就参与不了的_也不发() {
    let mut pc = Host::new("pc");
    let apart = Aside {
        apart: ["mcp:x".to_string()].into(),
        ..Aside::default()
    };
    pc.ledger.aside(Class::Mcp, apart);
    pc.set("mcp:x", Some(json!({ "name": "x", "only": null })));
    pc.record();
    assert!(pc.ledger.rows.is_empty(), "{:?}", pc.ledger.rows);
    // 范围放开了：当作刚加的
    pc.ledger.aside(Class::Mcp, Aside::default());
    pc.set("mcp:x", Some(json!({ "name": "x" })));
    pc.record();
    assert!(pc.ledger.rows.contains_key("mcp:x"));
}

#[test]
fn 原来就有的_别处删了也留着() {
    let mut pc = Host::with("pc", 1_000, &[("pre:c", preset("Claude", "claude"))]);
    let mut srv = Host::with("srv", 1_000, &[("pre:c", preset("Claude", "claude"))]);
    pc.wall = 50_000;
    pc.set("pre:c", None);
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("pre:c", "command"), r#""claude""#);
    assert_eq!(pc.field("pre:c", "command"), r#""claude""#);
    // 对过以后再删，就都删
    pc.set("pre:c", None);
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("pre:c", "command"), "没有");
}

#[test]
fn 各自加的一样的并成一条_同一台加的不并() {
    let bot =
        json!({ "plugin": "notify", "channel": "telegram", "name": "手机", "hid.token": "t" });
    let mut pc = Host::with("pc", 1_000, &[("not:p1", bot.clone())]);
    let mut srv = Host::with("srv", 9_000, &[]);
    let mut other = fields(bot.clone());
    other.insert("name".into(), json!("我的手机"));
    srv.set("not:s1", Some(json!(other)));
    srv.set("pre:x", Some(preset("一样", "same")));
    srv.set("pre:y", Some(preset("一样", "same")));
    srv.record();
    pc.record();
    let part = pc.ledger.part(&all());
    srv.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    let steps = srv.follow();
    // 先加的留下，引用另一条的改指它；先有了留下的，再删并掉的
    let brief: Vec<_> = (steps.iter())
        .map(|step| (step.key.as_str(), step.to.is_some(), step.into.as_deref()))
        .collect();
    assert_eq!(
        brief,
        [("not:p1", true, None), ("not:s1", false, Some("p1"))]
    );
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(
            host.here
                .iter()
                .filter(|(key, _)| key.starts_with("not:"))
                .count(),
            1
        );
        // 名字照留下的
        assert_eq!(host.field("not:p1", "name"), r#""手机""#);
        assert_eq!(
            host.here
                .iter()
                .filter(|(key, _)| key.starts_with("pre:"))
                .count(),
            2
        );
    }
    let mut lap = Host::with("lap", 20_000, &[("not:l1", bot)]);
    settle(&mut lap, &mut srv);
    assert_eq!(lap.field("not:p1", "hid.token"), r#""t""#);
    assert_eq!(lap.field("not:l1", "name"), "没有");
    assert!(lap.get("pre:x").is_some() && lap.get("pre:y").is_some());
}

#[test]
fn 并掉的那条后来改过的_带到留下的() {
    let bot = |name: &str| json!({ "plugin": "notify", "channel": "telegram", "name": name, "hid.token": "t" });
    let mut pc = Host::with("pc", 1_000, &[("not:p1", bot("手机"))]);
    let mut srv = Host::with("srv", 9_000, &[("not:s1", bot("我的手机"))]);
    let mut tab = Host::with("tab", 10_000, &[]);

    settle(&mut tab, &mut srv);
    assert_eq!(tab.field("not:s1", "name"), r#""我的手机""#);
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("not:p1", "name"), r#""手机""#);
    // 还不知道并掉了的那台改了名
    tab.set("not:s1", Some(bot("值班")));
    settle(&mut tab, &mut srv);
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv, &tab] {
        assert_eq!(host.field("not:p1", "name"), r#""值班""#);
        assert_eq!(host.field("not:s1", "name"), "没有");
    }
}

#[test]
fn 换到一半断了_不算这台改的() {
    let bot = |url: &str| json!({ "plugin": "notify", "channel": "webhook", "set.url": url });
    let mut pc = Host::with("pc", 1_000, &[("not:p1", bot("a")), ("not:p2", bot("x"))]);
    let mut srv = Host::with("srv", 9_000, &[]);
    settle(&mut pc, &mut srv);
    let at = srv.here.iter().position(|(key, _)| key == "not:p1");
    srv.here[at.unwrap()].1 = fields(bot("half"));
    let items = srv.items();
    srv.ledger.retake(&["not:p1".to_string()].into(), &items);
    srv.record();
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.field("not:p1", "set.url"), r#""a""#);
    }
}

#[test]
fn 关了的类不收() {
    let (mut pc, mut srv) = pair();
    pc.set("pre:a", Some(preset("a", "one")));
    pc.set(
        "not:n",
        Some(json!({ "plugin": "notify", "channel": "ntfy", "name": "n" })),
    );
    let notify = BTreeSet::from([Class::Notify]);
    let part = pc.ledger.part(&notify);
    assert_eq!(part.rows.keys().collect::<Vec<_>>(), ["not:n"]);
    // 对方多发的不收
    srv.record();
    let whole = pc.ledger.part(&all());
    srv.act(|ledger, hand| ledger.merge(&notify, &whole, hand));
    srv.follow();
    assert_eq!(srv.here.len(), 1);

    settle(&mut pc, &mut srv);
    assert_eq!(srv.here.len(), 2);
}

#[test]
fn 换好了还没存账就断了电_不当成这台改的() {
    let (mut pc, mut srv) = pair();
    pc.set("pre:a", Some(preset("a", "one")));
    pc.set("pre:b", Some(preset("b", "two")));
    settle(&mut pc, &mut srv);
    pc.set("pre:a", Some(preset("a", "three")));
    pc.set("pre:b", None);
    pc.set("pre:c", Some(preset("c", "four")));
    let part = pc.ledger.part(&all());
    srv.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    let merged = srv.ledger.clone();
    srv.follow();
    let done = srv.ledger.clone();
    assert_ne!(merged, done);
    srv.ledger = merged;
    srv.record();
    assert_eq!(srv.ledger, done);
}

#[test]
fn 存它的文件丢了的_照账上的补回来() {
    let (mut pc, mut srv) = pair();
    let plugin = |commit: &str| json!({ "source": "https://x/a", "commit": commit, "set.url": "u", "hid.token": "t" });
    pc.set("plg:one", Some(plugin("1")));
    pc.set(
        "plg:two",
        Some(json!({ "source": "https://x/b", "commit": "1" })),
    );
    pc.set("pre:a", Some(preset("a", "one")));
    pc.set("pre:b", Some(preset("b", "two")));
    settle(&mut pc, &mut srv);
    let before = srv.ledger.clone();
    let mut whole = srv.here.clone();
    whole.sort_by(|a, b| a.0.cmp(&b.0));
    let sorted = |host: &Host| {
        let mut here = host.here.clone();
        here.sort_by(|a, b| a.0.cmp(&b.0));
        here
    };

    // 插件一个都没有了：文件丢了，不是用户删的
    srv.here.retain(|(key, _)| !key.starts_with("plg:"));
    srv.restart(false);
    assert_eq!((sorted(&srv), &srv.ledger), (whole.clone(), &before));
    // 令牌没了、填的值都没了
    for lost in [&["hid.token"][..], &["hid.token", "set.url"]] {
        let one = (srv.here.iter_mut()).find(|(key, _)| key == "plg:one");
        one.unwrap()
            .1
            .retain(|name, _| !lost.contains(&name.as_str()));
        srv.restart(false);
        assert_eq!((sorted(&srv), &srv.ledger), (whole.clone(), &before));
    }
    // 只少了一个、预设都没了的，是用户删的；重启后改了的是用户改的
    srv.here.retain(|(key, _)| key == "plg:one");
    srv.here[0].1.insert("set.url".into(), json!("v"));
    srv.restart(false);
    assert_eq!(srv.here.len(), 1);
    assert_eq!(
        srv.ledger.gone.keys().collect::<Vec<_>>(),
        ["plg:two", "pre:a", "pre:b"]
    );
    assert_eq!(srv.field("plg:one", "set.url"), r#""v""#);

    // 换回了以前的一份：改过的、删过的都不倒回去
    let mut srv = Host::new("srv");
    settle(&mut pc, &mut srv);
    let old = srv.here.clone();
    pc.set("pre:a", Some(preset("a", "three")));
    pc.set("pre:b", None);
    pc.set("pre:c", Some(preset("c", "four")));
    settle(&mut pc, &mut srv);
    let (before, whole) = (srv.ledger.clone(), sorted(&srv));
    srv.here = old;
    srv.restart(true);
    assert_eq!((sorted(&srv), srv.ledger), (whole, before));
}

#[test]
fn 写坏了的不收() {
    let (mut pc, _) = pair();
    let mut part = Part::default();
    let row = |at: u64, by: &str| Row {
        fields: fields(preset("x", "x")),
        meta: Meta {
            base: Stamp { at, by: by.into() },
            ..Meta::default()
        },
        seals: BTreeMap::new(),
    };
    part.rows.insert("pre:far".into(), row(u64::MAX, "srv"));
    part.rows.insert("pre:who".into(), row(5, ""));
    part.rows.insert("xxx:new".into(), row(5, "srv"));
    part.rows.insert("pre:".into(), row(5, "srv"));
    part.rows.insert("pre:ok".into(), row(5, "srv"));
    pc.record();
    pc.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    assert_eq!(pc.ledger.rows.keys().collect::<Vec<_>>(), ["pre:ok"]);
    assert!(pc.ledger.clock < 100_000);
    pc.follow();
    assert_eq!(pc.field("pre:ok", "command"), r#""x""#);
}

#[test]
fn 没换成的下次还在_用着的密码都算上() {
    let (mut pc, mut srv) = pair();
    pc.set(
        "frg:g",
        Some(json!({ "forge": "gitlab", "hid.token": "t1" })),
    );
    settle(&mut pc, &mut srv);
    pc.put("frg:g", "hid.token", json!("t2"));
    let part = pc.ledger.part(&all());
    srv.act(|ledger, hand| ledger.merge(&all(), &part, hand));
    let steps = srv.ledger.steps(&all());
    assert_eq!(steps.len(), 1);
    // 存不下来，没换成：不当成服务器改回去了，旧的密码也还要
    srv.record();
    assert_eq!(srv.ledger.steps(&all()), steps);
    let wanted = |host: &Host| host.ledger.wanted().into_iter().collect::<Vec<String>>();
    assert_eq!(wanted(&srv), ["t1", "t2"]);
    srv.follow();
    assert_eq!(srv.field("frg:g", "hid.token"), r#""t2""#);
    assert_eq!(wanted(&srv), ["t2"]);
    // 摘要和存的先后无关
    let a = json!({ "b": 1, "a": [{ "y": 1, "x": 2 }] });
    let b: Value = serde_json::from_str(r#"{"a":[{"x":2,"y":1}],"b":1}"#).unwrap();
    assert_eq!(canonical(&a), canonical(&b));
}

fn forge(token: &str) -> Value {
    json!({ "forge": "gitea/gitea", "hid.token": token })
}

/// 时间戳顶到头的一条：不收，之后两台的改动照常往来。刚好在限度里的收下，也还改得动。
#[test]
fn 时间戳顶到头的_不收_之后照常往来() {
    let (mut pc, mut srv) = pair();
    pc.set("pre:a", Some(preset("a", "one")));
    settle(&mut pc, &mut srv);
    let before = pc.ledger.clone();
    let limit = pc.wall + 10 + AHEAD;
    let said = |at: u64| {
        let mut part = srv.ledger.part(&all());
        let row = part.rows.get_mut("pre:a").unwrap();
        row.fields.insert("name".into(), json!("far"));
        let at = Stamp {
            at,
            by: "srv".into(),
        };
        row.meta.fields.insert("name".into(), at.clone());
        let grave = Grave {
            seal: Seal {
                at,
                sig: String::new(),
            },
            born: Stamp::default(),
            name: "没有的".into(),
        };
        part.gone.insert("pre:none".into(), grave);
        part
    };
    for at in [u64::MAX, u64::MAX - 1, 1 << 48, limit + 1] {
        pc.act(|ledger, hand| ledger.merge(&all(), &said(at), hand));
        assert_eq!(pc.ledger, before, "{at}");
        pc.wall -= 10;
    }
    pc.act(|ledger, hand| ledger.merge(&all(), &said(limit), hand));
    assert_eq!(pc.ledger.rows["pre:a"].fields["name"], json!("far"));
    pc.follow();
    for (at, name) in ["b", "c", "d"].into_iter().enumerate() {
        let host = if at % 2 == 0 { &mut pc } else { &mut srv };
        host.put("pre:a", "name", json!(name));
        settle(&mut pc, &mut srv);
        for host in [&pc, &srv] {
            assert_eq!(host.field("pre:a", "name"), format!("{name:?}"));
        }
    }
}

fn blind(key: &str) -> Aside {
    Aside {
        blind: [key.to_string()].into(),
        ..Aside::default()
    }
}

/// 做它的插件没装着，读不出来：不当成删了，别处改了先不换；读得出来了再换。
#[test]
fn 读不出来的_先不动_读得出来了再换() {
    let (mut pc, mut srv) = pair();
    pc.set("frg:g", Some(forge("t1")));
    settle(&mut pc, &mut srv);
    srv.ledger.aside(Class::Forges, blind("frg:g"));
    let here = std::mem::take(&mut srv.here);
    settle(&mut pc, &mut srv);
    pc.put("frg:g", "hid.token", json!("t2"));
    settle(&mut pc, &mut srv);
    assert!(srv.here.is_empty());
    srv.here = here;
    srv.ledger.aside(Class::Forges, Aside::default());
    srv.record();
    srv.follow();
    assert_eq!(srv.field("frg:g", "hid.token"), r#""t2""#);
    // 别处删了的也一样
    srv.ledger.aside(Class::Forges, blind("frg:g"));
    let here = std::mem::take(&mut srv.here);
    pc.set("frg:g", None);
    settle(&mut pc, &mut srv);
    srv.here = here;
    srv.ledger.aside(Class::Forges, Aside::default());
    srv.record();
    srv.follow();
    assert!(srv.here.is_empty());
}

/// 早就配过、一直读不出来的，读得出来的时候别处已经填了新的：不拿旧的盖掉。
#[test]
fn 一直读不出来的旧设置_不盖掉别处新填的() {
    for old in [forge("old"), forge("new")] {
        let (mut pc, mut srv) = pair();
        srv.ledger.aside(Class::Forges, blind("frg:g"));
        srv.record();
        pc.set("frg:g", Some(forge("new")));
        settle(&mut pc, &mut srv);
        assert!(srv.here.is_empty(), "读不出来，先不换");
        srv.here.push(("frg:g".into(), fields(old)));
        srv.ledger.aside(Class::Forges, Aside::default());
        settle(&mut pc, &mut srv);
        assert_eq!(pc.field("frg:g", "hid.token"), r#""new""#);
        assert_eq!(srv.get("frg:g"), Some(&fields(forge("new"))));
    }
    // 别处没有的：算原来就有的，照常给别处
    let (mut pc, mut srv) = pair();
    srv.ledger.aside(Class::Forges, blind("frg:g"));
    settle(&mut pc, &mut srv);
    srv.here.push(("frg:g".into(), fields(forge("old"))));
    srv.ledger.aside(Class::Forges, Aside::default());
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("frg:g", "hid.token"), r#""old""#);
}

/// 令牌找不到了、插件连数据一起删过：不算用户清掉的，照账上的补回来。
#[test]
fn 丢了的照账上的补() {
    let (mut pc, mut srv) = pair();
    srv.set("frg:g", Some(forge("t1")));
    settle(&mut pc, &mut srv);
    let lost = Aside {
        lost: ["frg:g".to_string()].into(),
        ..Aside::default()
    };
    let bare = fields(json!({ "forge": "gitea/gitea" }));
    for now in [Some(bare), None] {
        pc.here.clear();
        pc.here.extend(now.map(|now| ("frg:g".to_string(), now)));
        pc.ledger.aside(Class::Forges, lost.clone());
        let before = pc.ledger.rows.clone();
        pc.record();
        assert_eq!(pc.ledger.rows, before);
        // 补上以前又重启过
        let kept = serde_json::to_string(&pc.ledger).unwrap();
        pc.ledger = serde_json::from_str(&kept).unwrap();
        assert_eq!(pc.follow().len(), 1);
        assert_eq!(pc.field("frg:g", "hid.token"), r#""t1""#);
        settle(&mut pc, &mut srv);
        assert_eq!(srv.field("frg:g", "hid.token"), r#""t1""#);
    }
    // 没丢，是用户清掉的：各台跟着清
    pc.ledger.aside(Class::Forges, Aside::default());
    pc.set("frg:g", Some(json!({ "forge": "gitea/gitea" })));
    settle(&mut pc, &mut srv);
    assert_eq!(srv.field("frg:g", "hid.token"), "");
}

/// 几台随便改、随便碰，最后账都一样，在用的就是账上的。
#[test]
fn 怎么转达都得到同一份() {
    // 固定的随机数，挂了能重来
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut roll = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    fn write(roll: &mut dyn FnMut(usize) -> usize, key: &str) -> Value {
        let one = ["one", "two", "three"][roll(3)];
        let name = ["甲", "乙"][roll(2)];
        match &key[..3] {
            "pre" => preset(name, one),
            "plg" => json!({ "commit": one, "set.n": roll(2) }),
            "frg" => json!({ "forge": one }),
            _ => json!({ "plugin": "p", "channel": one, "name": name }),
        }
    }
    fn touch(hosts: &mut [Host], a: usize, b: usize) {
        if a != b {
            let mut other = std::mem::replace(&mut hosts[b], Host::new("空"));
            meet(&mut hosts[a], &mut other);
            hosts[b] = other;
        }
    }
    let names = ["pc", "lap", "srv", "box"];
    let keys = [
        "pre:a", "pre:b", "pre:c", "plg:x", "plg:y", "frg:g", "not:1", "not:2",
    ];
    for round in 0..60 {
        let mut hosts: Vec<Host> = Vec::new();
        for me in names {
            let mut host = Host::new(me);
            host.wall = 1_000 + roll(2_000) as u64;
            for key in keys {
                if roll(3) == 0 {
                    let value = write(&mut roll, key);
                    host.here.push((key.into(), fields(value)));
                }
            }
            host.record();
            hosts.push(host);
        }
        for _ in 0..40 {
            let at = roll(hosts.len());
            let key = keys[roll(keys.len())];
            match roll(5) {
                0 | 1 => {
                    let value = (roll(4) != 0).then(|| write(&mut roll, key));
                    hosts[at].set(key, value);
                }
                _ => touch(&mut hosts, at, roll(names.len())),
            }
        }
        for _ in 0..4 {
            for a in 0..hosts.len() {
                for b in 0..hosts.len() {
                    touch(&mut hosts, a, b);
                }
            }
        }
        for at in 0..hosts.len() {
            let me = format!("第 {round} 轮 {}", hosts[at].me);
            assert!(same(&hosts[0], &hosts[at]), "{me} 和 pc 不一样");
            let host = &hosts[at];
            let here: BTreeSet<&String> = host.here.iter().map(|(key, _)| key).collect();
            for key in host.ledger.rows.keys().chain(here) {
                let agreed = host.ledger.rows.get(key).map(|row| &row.fields);
                assert_eq!(host.get(key), agreed, "{me} {key}");
            }
        }
    }
}

fn server(name: &str) -> Value {
    json!({ "name": name, "run": { "url": { "url": "https://x.example.com/mcp" } } })
}

#[test]
fn 断开时一台改名_一台关掉一家_两样都留下() {
    let (mut pc, mut srv) = pair();
    settle(&mut pc, &mut srv);
    pc.set("mcp:docs", Some(server("docs")));
    settle(&mut pc, &mut srv);
    // 谁先谁后都一样
    for (index, gap) in [(100, 200), (200, 100)].into_iter().enumerate() {
        let (name, off) = (json!(format!("文档{index}")), json!([format!("pi{index}")]));
        (pc.wall, srv.wall) = (pc.wall + gap.0, srv.wall + gap.1);
        pc.put("mcp:docs", "name", name.clone());
        srv.put("mcp:docs", "off", off.clone());
        settle(&mut pc, &mut srv);
        for host in [&pc, &srv] {
            assert_eq!(host.get("mcp:docs").unwrap()["name"], name);
            assert_eq!(host.get("mcp:docs").unwrap()["off"], off);
        }
    }
    // 都允许了：那一组空了，也要传到
    let mut now = srv.get("mcp:docs").unwrap().clone();
    now.remove("off");
    srv.set("mcp:docs", Some(json!(now)));
    settle(&mut pc, &mut srv);
    assert!(!pc.get("mcp:docs").unwrap().contains_key("off"));
}

#[test]
fn 以前的分组记的_当作头一次记() {
    let (mut pc, mut srv) = pair();
    settle(&mut pc, &mut srv);
    pc.set("mcp:docs", Some(server("docs")));
    pc.set("mcp:old", Some(server("old")));
    pc.set("pre:a", Some(preset("测试", "npm test")));
    settle(&mut pc, &mut srv);
    let preset = srv.ledger.rows["pre:a"].clone();
    for host in [&mut pc, &mut srv] {
        for (key, row) in &mut host.ledger.rows {
            if key.starts_with("mcp:") {
                row.seals.retain(|group, _| group == "run");
                row.seals.get_mut("run").unwrap().sig = "以前的".into();
            }
        }
        host.ledger.regroup();
        assert_eq!(host.ledger.rows.keys().collect::<Vec<_>>(), ["pre:a"]);
    }
    assert_eq!(srv.ledger.rows["pre:a"], preset, "别的类不动");
    pc.wall += 500;
    settle(&mut pc, &mut srv);
    assert_eq!(pc.ledger.rows["mcp:docs"], srv.ledger.rows["mcp:docs"]);
    // 之后照常
    srv.put("mcp:docs", "name", json!("文档"));
    pc.set("mcp:old", None);
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("mcp:docs", "name"), r#""文档""#);
    assert!(srv.get("mcp:old").is_none());
    // 记好了的不再忘
    let before = pc.ledger.clone();
    pc.ledger.regroup();
    assert_eq!(pc.ledger, before);
}

/// 内置预设在各台是各自新加的一条：各台写的「原来用没用着」凑得齐，后加的也不盖掉已经选过的；先后不影响结果。
#[test]
fn 用在哪几台的几格_没写的不算删了() {
    let kind = Kind::of(&key(PRESET, "pi")).unwrap();
    let row = |at: &str, name: &str, value: Value| Row {
        fields: Fields::from([(name.to_string(), value)]),
        meta: Meta {
            base: serde_json::from_value(at.into()).unwrap(),
            ..Meta::default()
        },
        ..Row::default()
    };
    let joined = |rows: [&Row; 3]| {
        let mut all = rows[0].clone();
        rows[1..]
            .iter()
            .for_each(|row| merge_row(kind, &mut all, row));
        all
    };
    let (a, b) = (
        row("5.a", "was.a", true.into()),
        row("7.b", "was.b", false.into()),
    );
    let c = row("9.c", "was.c", true.into());
    let all = joined([&a, &b, &c]);
    assert_eq!(
        all.fields.keys().collect::<Vec<_>>(),
        ["was.a", "was.b", "was.c"]
    );
    assert_eq!(all, joined([&c, &a, &b]));
    let picked = row("6.a", HOSTS, json!(["a"]));
    let all = joined([&picked, &b, &c]);
    assert_eq!(all.fields[HOSTS], json!(["a"]));
    assert_eq!(all, joined([&c, &b, &picked]));
}

/// 内置预设账上只有用在哪几台，看着都一样：只有一台有的（它的插件带来的）不并进别的。
#[test]
fn 内置预设只认编号_不因为看着一样就并掉() {
    let was = |machine: &str, on: bool| json!({ format!("was.{machine}"): on });
    let mut pc = Host::with("pc", 1_000, &[("pre:claude", was("pc", true))]);
    let mut srv = Host::with(
        "srv",
        9_000,
        &[
            ("pre:claude", was("srv", true)),
            ("pre:tool/run", was("srv", false)),
        ],
    );
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.field("pre:claude", "was.srv"), "true");
        assert_eq!(host.field("pre:tool/run", "was.srv"), "false");
    }
}

/// 一台升级后删了预设，另一台之后才升级、补上自己原来用没用着：不因为补了这一格又回来。
#[test]
fn 删了的预设_不因为别的主机晚升级又回来() {
    let (mut pc, mut srv) = pair();
    pc.set("pre:custom-a", Some(preset("a", "one")));
    settle(&mut pc, &mut srv);
    pc.set("pre:custom-a", None);
    pc.record();
    srv.wall += 1_000;
    srv.put("pre:custom-a", "was.srv", json!(true));
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        assert_eq!(host.get("pre:custom-a"), None);
    }
    // 真改过的照旧：后改的赢
    let (mut pc, mut srv) = pair();
    pc.set("pre:custom-a", Some(preset("a", "one")));
    settle(&mut pc, &mut srv);
    pc.set("pre:custom-a", None);
    pc.record();
    srv.wall += 1_000;
    srv.put("pre:custom-a", "name", json!("b"));
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("pre:custom-a", "name"), r#""b""#);
}

/// 只改过名称的两份也都留着。
#[test]
fn 原来同一个编号_只有名称不同_也留两份() {
    let mut pc = Host::with("pc", 1_000, &[("pre:custom-a", preset("甲", "one"))]);
    let mut srv = Host::with("srv", 9_000, &[("pre:custom-a", preset("乙", "one"))]);
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        let mut names: Vec<_> = (host.here.iter())
            .map(|(key, _)| host.field(key, "name"))
            .collect();
        names.sort();
        assert_eq!(names, [r#""乙""#, r#""甲""#]);
    }
}

/// 记忆的开关、名单两台各写各的，头一次对上时凑起来。
#[test]
fn 记忆的设置_两台原来的凑起来() {
    let mut pc = Host::with(
        "pc",
        1_000,
        &[(
            "mst:all",
            json!({ "on": true, "picked": true, "pick.x": true }),
        )],
    );
    let mut srv = Host::with(
        "srv",
        9_000,
        &[(
            "mst:all",
            json!({ "auto": true, "picked": true, "pick.y": true }),
        )],
    );
    settle(&mut pc, &mut srv);
    for host in [&pc, &srv] {
        for name in ["on", "auto", "pick.x", "pick.y"] {
            assert_eq!(host.field("mst:all", name), "true", "{name}");
        }
    }
    // 之后在哪台关掉都关掉
    srv.set(
        "mst:all",
        Some(json!({ "auto": true, "picked": true, "pick.y": true })),
    );
    settle(&mut pc, &mut srv);
    assert_eq!(pc.field("mst:all", "on"), "");
    assert_eq!(pc.field("mst:all", "pick.x"), "");
}

/// 默认预设和先后在一条里：另一台只有先后，没设过默认的，不当成清空了它。
#[test]
fn 只有一台设过默认预设_留着它_先后凑起来() {
    let mine = json!({ "preset": "custom-a", "order": ["custom-a"] });
    let theirs = json!({ "order": ["claude", "custom-b"] });
    // 原来就有的、后来才写上的，谁先谁后都一样
    for (a, b, late) in [
        (1_000, 9_000, false),
        (9_000, 1_000, false),
        (1_000, 9_000, true),
    ] {
        let (mut pc, mut srv) = match late {
            true => (Host::with("pc", a, &[]), Host::with("srv", b, &[])),
            false => (
                Host::with("pc", a, &[("def:default", mine.clone())]),
                Host::with("srv", b, &[("def:default", theirs.clone())]),
            ),
        };
        if late {
            pc.record();
            srv.record();
            pc.set("def:default", Some(mine.clone()));
            pc.record();
            srv.set("def:default", Some(theirs.clone()));
            srv.record();
        }
        settle(&mut pc, &mut srv);
        for host in [&pc, &srv] {
            assert_eq!(host.field("def:default", "preset"), r#""custom-a""#);
        }
        // 清空是明着做的，各台跟着
        srv.set("def:default", Some(theirs.clone()));
        settle(&mut pc, &mut srv);
        assert_eq!(pc.field("def:default", "preset"), "");
    }
}
