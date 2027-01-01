//! 插件库、来源：官方的源换成本机的一个 git 仓库，里面是真的那个里的几个插件。

use super::*;

/// 拷一个目录。
fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let to = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy(&entry.path(), &to),
            false => drop(std::fs::copy(entry.path(), to).unwrap()),
        }
    }
}

pub fn change(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{}：{text}", path.display());
    std::fs::write(path, text.replacen(from, to, 1)).unwrap();
}

/// 清单里写的版本号。
pub fn version(plugin: &Path) -> String {
    let text = std::fs::read_to_string(plugin.join("plugin.toml")).unwrap();
    let line = text.lines().find(|line| line.starts_with("version"));
    line.unwrap().split('"').nth(1).unwrap().to_string()
}

/// 建一个插件源，里面是官方插件里的这几个。
pub fn hub(dir: &Path, names: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    for name in names {
        copy(&extra(name), &dir.join("plugins").join(name));
    }
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
}

/// 里面现在的样子提交上去。
pub fn publish(hub: &Path) {
    git(hub, &["add", "--all"]);
    git(hub, &["commit", "--quiet", "-m", "x"]);
}

/// 官方的插件源换成 `hub`。
pub fn official(home: &mut Home, hub: &Path) -> String {
    let url = hub.to_string_lossy().into_owned();
    let one = ("KUAI_PLUGIN_SOURCE".to_string(), url.clone());
    home.env.push(one);
    url
}

/// `plugin list` 里的 `name`。
fn mine(home: &Home, name: &str) -> Value {
    let listed = home.json(&["plugin", "list"]);
    let mut plugins = listed["plugins"].as_array().unwrap().iter();
    (plugins.find(|one| one["name"] == name).unwrap()).clone()
}

#[test]
fn 插件库_搜索_介绍_安装_更新_离线() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    hub(&store, &["todo", "ntfy", "wsl-reach", "docker-shell"]);
    publish(&store);
    let at = official(&mut home, &store);
    home.kuai(&["plugin", "auto-update", "off"]);
    // 用户不让 git 自己去认裸仓库：照样读得到
    let config = "[safe]\n\tbareRepository = explicit\n";
    std::fs::write(home.dir.join("gitconfig"), config).unwrap();
    // 推之前核对整个仓库
    let checked = home.kuai(&["plugin", "check", &at]);
    assert!(
        checked.contains("ntfy") && !checked.contains("未通过"),
        "{checked}"
    );

    // 搜索：名字、说明、种类
    let names = |query: &[&str]| home.kuai(&[&["plugin", "search", "-q"], query].concat());
    assert_eq!(names(&[]), "docker-shell\nntfy\ntodo\nwsl-reach");
    assert_eq!(names(&["待办"]), "todo");
    assert_eq!(names(&["通知渠道"]), "ntfy");
    assert_eq!(names(&["没有的东西"]), "");
    let table = home.kuai(&["plugin", "search"]);
    let row = |name: &str| table.lines().find(|line| line.starts_with(name)).unwrap();
    let extra = store.join("plugins");
    let now = version(&extra.join("todo"));
    assert!(row("todo").contains(&now) && row("todo").contains("页面"));
    let only = row("wsl-reach").contains("仅支持 Windows");
    assert_eq!(only, !cfg!(windows), "{table}");

    // 没装的：介绍、启用后能做什么、更新记录
    let shown = home.kuai(&["plugin", "show", "ntfy"]);
    for part in [
        "未安装",
        "通知渠道",
        "启用后：",
        "Node.js",
        "公共服务器上的主题没有密码",
        "作者声明会用到：连接 ntfy.sh、任意地址。未声明的不会被阻止。",
        "更新记录",
        "1.0.0 · 2026-12-22",
    ] {
        assert!(shown.contains(part), "缺「{part}」：{shown}");
    }
    let shown = home.json(&["plugin", "show", "todo"]);
    assert_eq!(shown["store"]["name"], "todo");
    assert_eq!(shown["source"]["url"], at);
    assert_eq!(shown["source"]["label"], "Kuai 官方");
    assert!(
        home.fails(&["plugin", "show", "nothing"])
            .contains("nothing")
    );

    // 装上是未确认的，启用以后用一遍
    let failed = home.fails(&["plugin", "add", "nothing"]);
    assert!(failed.contains("插件库中没有「nothing」"), "{failed}");
    assert_eq!(home.kuai(&["plugin", "add", "todo", "-q"]), "todo");
    let one = |home: &Home| mine(home, "todo");
    assert_eq!(one(&home)["state"], "unconfirmed");
    assert_eq!(one(&home)["store"], true);
    home.kuai(&["plugin", "enable", "todo", "--yes"]);
    assert!((home.kuai(&["plugin", "view", "todo/todo"])).contains("暂无待办"));
    let again = home.fails(&["plugin", "add", "todo"]);
    assert!(again.contains("kuai plugin update todo"), "{again}");
    // 装着的照旧显示这台主机上的情况，列表里看得出装着
    assert!(!home.kuai(&["plugin", "show", "todo"]).contains("未安装"));
    let table = home.kuai(&["plugin", "search", "todo"]);
    assert!(table.contains("已启用"), "{table}");

    // 仓库里别的插件变了：没有新版
    let outdated = |home: &Home| home.kuai(&["plugin", "outdated", "-q"]);
    change(&extra.join("ntfy/README.md"), "ntfy", "NTFY");
    publish(&store);
    assert_eq!(outdated(&home), "");
    // 加了一版：看得出，更新以后接着用
    change(&extra.join("todo/plugin.toml"), &now, "9.1.0");
    change(
        &extra.join("todo/CHANGELOG.md"),
        "## ",
        "## 9.1.0 · 2026-12-24\n\n- 新的\n\n## ",
    );
    change(&extra.join("todo/main.js"), "暂无待办", "没有待办了");
    publish(&store);
    assert_eq!(outdated(&home), "todo");
    assert_eq!(one(&home)["newer"], "9.1.0");
    assert!(
        home.kuai(&["plugin", "search", "todo"])
            .contains("有新版本")
    );
    let updated = home.kuai(&["plugin", "update", "todo"]);
    assert_eq!(updated, "已更新「todo」");
    assert_eq!(one(&home)["version"], "9.1.0");
    assert!((home.kuai(&["plugin", "view", "todo/todo"])).contains("没有待办了"));
    assert_eq!(outdated(&home), "");

    // 仓库访问不了：用上次的，写明原因；装的还是能装；更新不拿上次的充数
    std::fs::rename(&store, home.dir.join("moved")).unwrap();
    let (ok, out, err) = home.run(&["plugin", "search", "--refresh", "-q"]);
    assert!(ok && out.contains("ntfy"), "{out}\n{err}");
    assert!(err.contains("Kuai 官方：更新失败"), "{err}");
    assert!(home.run(&["plugin", "update", "todo"]).0.eq(&false));

    // 光一个名字是插件库里的，不拿当前目录里的顶替；提示怎么写
    std::fs::create_dir_all(home.dir.join("mine")).unwrap();
    let failed = home.fails(&["plugin", "add", "mine"]);
    assert!(failed.contains("./mine"), "{failed}");
}

#[test]
fn 官方插件自动更新_关着的_别处来的不动() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    hub(&store, &["todo"]);
    publish(&store);
    official(&mut home, &store);
    home.env.push(("FR_KUAID_SLEEP_FAST".into(), "1".into()));
    let other = home.dir.join("ntfy");
    copy(&extra("ntfy"), &other);
    home.kuai(&["plugin", "auto-update", "off"]);
    home.kuai(&["plugin", "add", "todo", &other.to_string_lossy()]);
    home.kuai(&["plugin", "enable", "todo", "ntfy", "--yes"]);

    let now = version(&store.join("plugins/todo"));
    change(&store.join("plugins/todo/plugin.toml"), &now, "9.1.0");
    publish(&store);
    change(&other.join("README.md"), "ntfy", "NTFY");
    let newer = home.kuai(&["plugin", "outdated", "-q"]);
    assert!(
        newer.lines().count() == 2 && newer.contains("ntfy"),
        "{newer}"
    );
    // 关着：看几遍都不动
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(mine(&home, "todo")["version"], now);

    home.kuai(&["plugin", "auto-update", "on"]);
    home.wait("自动更新", || {
        (mine(&home, "todo")["version"] == "9.1.0").then_some(())
    });
    let (todo, ntfy) = (mine(&home, "todo"), mine(&home, "ntfy"));
    assert_eq!(
        (&todo["state"], &todo["newer"]),
        (&json!("enabled"), &Value::Null)
    );
    assert!(ntfy["newer"].is_string(), "不是官方的，只提示：{ntfy}");
}

/// 一张 PNG 的开头：宽 `width`，高 800。
fn png(width: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(800u32.to_be_bytes());
    out
}

#[test]
fn 配图_随目录列出_内置的也有_加了图不算新版() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    // pi-agent 在这里是随 Kuai 提供的
    hub(&store, &["todo", "pi-agent"]);
    publish(&store);
    let at = official(&mut home, &store);
    home.kuai(&["plugin", "add", "todo"]);
    home.kuai(&["plugin", "enable", "todo", "--yes"]);
    for (name, width) in [("todo", 1280), ("pi-agent", 1000)] {
        let dir = store.join("shots").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("list.png"), png(width)).unwrap();
        let index = format!(
            "[[shot]]\nfile = \"list.png\"\ntext = \"列表\"\ntext_en = \"List\"\nsize = [{width}, 800]\n"
        );
        std::fs::write(dir.join("shots.toml"), index).unwrap();
    }
    let checked = home.kuai(&["plugin", "check", &at]);
    assert!(checked.contains("shots/todo：通过"), "{checked}");
    publish(&store);
    assert_eq!(home.kuai(&["plugin", "outdated", "-q"]), "");
    assert_eq!(mine(&home, "todo")["state"], "enabled");
    assert_eq!(mine(&home, "pi-agent")["builtin"], true);

    let listed = home.api("plugin.store.list", json!({ "refresh": true }));
    let out = home.dir.join("shot.png");
    for (name, width) in [("todo", 1280), ("pi-agent", 1000)] {
        let mut plugins = listed["plugins"].as_array().unwrap().iter();
        let one = plugins.find(|one| one["name"] == name).unwrap();
        let shot = &one["shots"][0];
        assert_eq!(
            (&shot["text"], &shot["width"]),
            (&json!("列表"), &json!(width))
        );
        let ask = json!({ "source": one["source"], "id": shot["id"] }).to_string();
        let _ = std::fs::remove_file(&out);
        let path = out.to_string_lossy();
        let got = home.kuai(&["api", "plugin.store.shot", &ask, "--output", &path]);
        let got: Value = serde_json::from_str(&got).unwrap();
        assert_eq!(
            got,
            json!({ "mime": "image/png", "width": width, "height": 800 })
        );
        assert_eq!(std::fs::read(&out).unwrap(), png(width));
    }
    let ask = json!({ "source": at, "id": "0".repeat(40) }).to_string();
    let failed = home.fails(&["api", "plugin.store.shot", &ask]);
    assert!(failed.contains("未找到该图片"), "{failed}");

    std::fs::write(store.join("shots/todo/list.png"), png(640)).unwrap();
    let (ok, checked, err) = home.run(&["plugin", "check", &at]);
    let line = "list.png：宽高应写为 size = [640, 800]";
    assert!(!ok && checked.contains(line), "{checked}");
    assert!(err.contains("1 个插件的配图未通过检查"), "{err}");
}

#[test]
fn 一次装几个_启用几个_没成的不挡别的() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    hub(&store, &[]);
    for name in ["one", "two", "three"] {
        write(&home, "store", name, "1.0.0", name);
    }
    write(&home, "", "four", "1.0.0", "four");
    publish(&store);
    official(&mut home, &store);
    let state = |home: &Home, name: &str| mine(home, name)["state"].clone();

    // 目录、名称能一起写；没成的写明是哪个
    let many = [
        "plugin",
        "add",
        "one",
        "nothing",
        "./plugins/four",
        "one",
        "two",
    ];
    let (ok, out, err) = home.run(&many);
    assert!(
        !ok && err.contains("nothing：插件库中没有「nothing」"),
        "{err}"
    );
    assert!(err.ends_with("1 个插件安装失败：nothing"), "{err}");
    for name in ["one", "two", "four"] {
        assert!(
            out.contains(&format!("已安装「{name}」，尚未启用")),
            "{out}"
        );
        assert_eq!(state(&home, name), "unconfirmed");
    }
    let (ok, out, _) = home.typed(&["plugin", "add", "-", "-q"], "three\n");
    assert!(ok && out == "three", "{out}");

    // 没确认的一个也不启用，各个会做什么都列出来
    let names = ["plugin", "enable", "one", "two", "nothing", "four"];
    let (ok, _, err) = home.run(&names);
    assert!(!ok && err.contains("请使用 --yes"), "{err}");
    for name in ["one", "two", "four"] {
        assert!(
            err.contains(&format!("启用后，插件「{name}」的代码")),
            "{err}"
        );
        assert_eq!(state(&home, name), "unconfirmed");
    }
    let (ok, out, err) = home.run(&[&names[..], &["--yes"]].concat());
    assert!(!ok && err.ends_with("1 个插件启用失败：nothing"), "{err}");
    assert_eq!(
        out,
        "已启用「one」\n已启用「two」\n已启用「four」"
            .replace('\n', if out.contains('\r') { "\r\n" } else { "\n" })
    );
    // 都成了才是 0
    let out = home.json(&["plugin", "enable", "one", "three", "--yes"]);
    let on = out["plugins"].as_array().unwrap().iter();
    assert_eq!(
        on.filter(|one| one["state"] == "enabled" && one["builtin"] == false)
            .count(),
        4
    );
}

/// 一个只有一条命令的插件：运行一次回 `said`。
fn write(home: &Home, hub: &str, name: &str, version: &str, said: &str) {
    let at = format!("{hub}/plugins/{name}");
    let at = at.trim_start_matches('/');
    home.write(
        &format!("{at}/plugin.toml"),
        &format!(
            "protocol = 4\nname = \"{name}\"\nversion = \"{version}\"\nabout = \"说一句\"\n\
             run = [\"node\", \"main.js\"]\n\n[[command]]\nid = \"say\"\nname = \"说一句\"\n\
             where = [\"file\"]\n"
        ),
    );
    home.write(
        &format!("{at}/main.js"),
        &format!(
            "require(\"./kuai.js\").serve({{ \"command.run\": () => ({{ copy: \"{said}\" }}) }});"
        ),
    );
    let sdk = home.dir.join(at).join("kuai.js");
    std::fs::copy(repo("plugins/sdk/kuai.js"), sdk).unwrap();
}

#[test]
fn 插件源_添加_同名的_更新_移除_重启还在() {
    let Some(mut home) = Home::new() else { return };
    let (store, acme) = (home.dir.join("store"), home.dir.join("acme"));
    hub(&store, &["ntfy"]);
    publish(&store);
    let at = official(&mut home, &store);
    // 官方的在前，公开目录在最后
    let open = "https://registry.modelcontextprotocol.io\nhttps://skills.sh";
    let sources = |home: &Home| {
        let all = home.kuai(&["source", "list", "-q"]);
        let mine = all.strip_suffix(open).unwrap_or_else(|| panic!("{all}"));
        mine.trim_end().to_string()
    };
    assert_eq!(sources(&home), at);
    let search =
        |home: &Home, more: &[&str]| home.kuai(&[&["plugin", "search", "-q"], more].concat());

    // 读不到插件的不加
    hub(&acme, &[]);
    home.write("acme/README.md", "还没有插件");
    publish(&acme);
    let failed = home.fails(&["plugin", "source", "add", "acme"]);
    assert!(failed.contains("未找到技能、MCP 服务或插件"), "{failed}");
    let failed = home.fails(&["plugin", "source", "add", "./nowhere"]);
    assert!(failed.contains("nowhere"), "{failed}");
    assert_eq!(sources(&home), at);

    // 写得不对的不列；这一版用不了的列着、装不了
    write(&home, "acme", "ntfy", "9.0.0", "第三方的 ntfy");
    write(&home, "acme", "hello", "1.0.0", "你好");
    write(&home, "acme", "later", "1.0.0", "以后的");
    write(&home, "acme", "wrong", "1.0.0", "写错了");
    change(
        &acme.join("plugins/later/plugin.toml"),
        "protocol = 4",
        "protocol = 5",
    );
    change(
        &acme.join("plugins/wrong/plugin.toml"),
        "name = \"wrong\"",
        "name = \"other\"",
    );
    publish(&acme);
    let (ok, checked, _) = home.run(&["plugin", "check", "acme"]);
    assert!(
        !ok && checked.contains("与目录名（wrong）不一致"),
        "{checked}"
    );
    let added = home.kuai(&["plugin", "source", "add", "acme"]);
    assert!(added.contains("3 个插件"), "{added}");
    let failed = home.fails(&["plugin", "source", "add", "acme"]);
    assert!(failed.contains("已添加过该来源"), "{failed}");
    let failed = home.fails(&["plugin", "source", "add", &at]);
    assert!(failed.contains("已添加过该来源"), "{failed}");
    let third = sources(&home).lines().nth(1).unwrap().to_string();
    assert!(third.ends_with("acme"), "{third}");
    // 官方的在前
    assert_eq!(search(&home, &[]), "ntfy\nhello\nlater\nntfy");
    assert_eq!(search(&home, &["--source", "Kuai 官方"]), "ntfy");
    assert_eq!(search(&home, &["hello", "--source", &third]), "hello");
    let failed = home.fails(&["plugin", "add", "later"]);
    assert!(failed.contains("需要新版 Kuai"), "{failed}");

    // 同名的：没说哪个源装官方的，一台主机只装一个
    let official = version(&store.join("plugins/ntfy"));
    assert_eq!(home.kuai(&["plugin", "add", "ntfy", "-q"]), "ntfy");
    assert_eq!(mine(&home, "ntfy")["version"], official);
    assert_eq!(mine(&home, "ntfy")["official"], true);
    let other = ["plugin", "add", "ntfy", "--source", &third];
    assert!(home.fails(&other).contains("已安装"));
    let table = home.kuai(&["plugin", "search", "--source", &third]);
    assert!(table.contains("已安装同名插件"), "{table}");
    home.kuai(&["plugin", "remove", "ntfy", "--yes"]);
    home.kuai(&other);
    assert_eq!(mine(&home, "ntfy")["version"], "9.0.0");

    // 第三方的写明；装上照样能用
    let shown = home.kuai(&["plugin", "show", "hello"]);
    assert!(
        shown.contains("来自第三方来源") && shown.contains("Kuai 未审查"),
        "{shown}"
    );
    home.kuai(&["plugin", "add", "hello"]);
    home.kuai(&["plugin", "enable", "hello", "--yes"]);
    home.write("a.txt", "x");
    let say = ["plugin", "run", "hello/say", "--file", "a.txt"];
    assert!(home.kuai(&say).contains("你好"));

    // 只有变了的那个有新版；添加过的重启以后还在
    let outdated = |home: &Home| home.kuai(&["plugin", "outdated", "-q"]);
    assert_eq!(outdated(&home), "");
    write(&home, "acme", "hello", "1.1.0", "你好呀");
    publish(&acme);
    assert_eq!(outdated(&home), "hello");
    home.kuai(&["daemon", "stop", "--yes"]);
    home.kuai(&["daemon", "start"]);
    assert_eq!(sources(&home).lines().count(), 2);
    home.kuai(&["plugin", "update", "hello"]);
    home.kuai(&["plugin", "enable", "hello", "--yes"]);
    assert!(home.kuai(&say).contains("你好呀"));

    // 新版要的程序这台没有：不换，现在的接着用
    write(&home, "acme", "hello", "1.2.0", "你好吗");
    change(
        &acme.join("plugins/hello/plugin.toml"),
        "\"node\"",
        "\"no-such-program\"",
    );
    publish(&acme);
    let failed = home.fails(&["plugin", "update", "hello"]);
    assert!(failed.contains("新版需要 no-such-program"), "{failed}");
    assert_eq!(mine(&home, "hello")["version"], "1.1.0");
    assert!(home.kuai(&say).contains("你好呀"));

    // 移除：先说清楚从它装的怎样；那些照常能用，没有新版
    let (ok, _, asked) = home.run(&["plugin", "source", "remove", &third]);
    assert!(
        !ok && asked.contains("hello") && asked.contains("不再检查更新"),
        "{asked}"
    );
    home.kuai(&["plugin", "source", "remove", &third, "--yes"]);
    assert_eq!(sources(&home), at);
    assert_eq!(search(&home, &[]), "ntfy");
    assert!(home.kuai(&say).contains("你好呀"));
    write(&home, "acme", "hello", "1.2.0", "又变了");
    publish(&acme);
    assert_eq!(outdated(&home), "");
    let failed = home.fails(&["plugin", "update", "hello"]);
    assert!(failed.contains("未添加来源"), "{failed}");
    let failed = home.fails(&["plugin", "source", "remove", "Kuai 官方", "--yes"]);
    assert!(failed.contains("内置的来源无法移除"), "{failed}");
}

/// 一个来源里的技能：列出、搜索、安装、更新；主机上的文件夹留在原处，新增的自动加入。
#[test]
fn 来源里的技能_安装_更新_文件夹里的留在原处() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    hub(&store, &["ntfy"]);
    publish(&store);
    official(&mut home, &store);
    let skill = |name: &str, more: &str| {
        format!("---\nname: {name}\ndescription: about {name}\n---\n{more}\n")
    };
    let kit = home.dir.join("kit");
    hub(&kit, &[]);
    home.write("kit/skills/pdf/SKILL.md", &skill("pdf", "one"));
    home.write(
        "kit/.mcp.json",
        r#"{"mcpServers":{"docs":{"type":"http","url":"https://mcp.example.com/"}}}"#,
    );
    publish(&kit);
    let added = home.kuai(&["source", "add", "kit"]);
    assert!(
        added.contains("1 个技能、1 个 MCP 服务") && !added.contains("插件"),
        "{added}"
    );
    // 公开目录要联网，关掉
    let off = |url: &str| {
        let ask = json!({ "url": url, "off": true }).to_string();
        home.kuai(&["api", "source.set", &ask]);
    };
    off("https://skills.sh");
    off("https://registry.modelcontextprotocol.io");
    assert_eq!(home.kuai(&["skill", "search", "PDF", "-q"]), "pdf");
    assert_eq!(home.kuai(&["skill", "search", "none", "-q"]), "");
    let found = home.kuai(&["mcp", "search", "docs"]);
    assert!(found.contains("https://mcp.example.com/"), "{found}");
    let library = home.kuai(&["plugin", "search", "-q"]);
    assert_eq!(library, "ntfy", "没有插件的来源不进插件库");

    let mine = home.dir.join("mine");
    home.write("mine/note/SKILL.md", &skill("note", "one"));
    home.kuai(&["skill", "add", &mine.to_string_lossy(), "--skill", "note"]);
    let shelf = |home: &Home| -> Value {
        serde_json::from_str(&home.kuai(&["skill", "list", "--json"])).unwrap()
    };
    let row = |home: &Home, name: &str| -> Value {
        let all = shelf(home);
        let list = all["skills"].as_array().unwrap();
        (list.iter().find(|row| row["skill"]["name"] == name))
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert!(row(&home, "note")["skill"]["from"].get("stay").is_some());
    home.write("mine/note/SKILL.md", &skill("note", "two"));
    assert!(home.kuai(&["skill", "show", "note"]).contains("two"));
    home.kuai(&["skill", "remove", "note", "--yes"]);
    assert!(mine.join("note/SKILL.md").is_file(), "只停止管理");

    home.kuai(&["source", "remove", "kit", "--yes"]);
    assert_eq!(home.kuai(&["skill", "search", "pdf", "-q"]), "");
}
