//! 插件库：仓库是本机的一个，里面的插件是 `plugins/extra` 里的几个。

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

fn change(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{}：{text}", path.display());
    std::fs::write(path, text.replacen(from, to, 1)).unwrap();
}

/// 清单里写的版本号。
fn version(plugin: &Path) -> String {
    let text = std::fs::read_to_string(plugin.join("plugin.toml")).unwrap();
    let line = text.lines().find(|line| line.starts_with("version"));
    line.unwrap().split('"').nth(1).unwrap().to_string()
}

#[test]
fn 插件库_搜索_介绍_安装_更新_离线() {
    let Some(mut home) = Home::new() else { return };
    let store = home.dir.join("store");
    for name in ["todo", "ntfy", "wsl-reach", "docker-shell"] {
        let from = repo("plugins/extra").join(name);
        copy(&from, &store.join("plugins/extra").join(name));
    }
    git(&store, &["init", "--quiet", "--initial-branch=main"]);
    // 生成目录和提交照同一个换行规矩：前者还会读到这台电脑上的配置
    git(&store, &["config", "core.autocrlf", "input"]);
    // 生成目录、提交
    let publish = |home: &Home| {
        home.kuai(&["plugin", "index", &store.to_string_lossy()]);
        git(&store, &["add", "--all"]);
        git(&store, &["commit", "--quiet", "-m", "x"]);
    };
    publish(&home);
    let at = ("KUAI_PLUGIN_INDEX", store.to_string_lossy().into_owned());
    home.env.push((at.0.to_string(), at.1.clone()));

    // 搜索：名字、说明、种类
    let names = |query: &[&str]| home.kuai(&[&["plugin", "search", "-q"], query].concat());
    assert_eq!(names(&[]), "docker-shell\nntfy\ntodo\nwsl-reach");
    assert_eq!(names(&["待办"]), "todo");
    assert_eq!(names(&["通知渠道"]), "ntfy");
    assert_eq!(names(&["没有的东西"]), "");
    let table = home.kuai(&["plugin", "search"]);
    let row = |name: &str| table.lines().find(|line| line.starts_with(name)).unwrap();
    let now = version(&store.join("plugins/extra/todo"));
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
    assert_eq!(shown["source"], at.1);
    assert!(
        home.fails(&["plugin", "show", "nothing"])
            .contains("nothing")
    );

    // 装上是未确认的，启用以后用一遍
    let failed = home.fails(&["plugin", "add", "nothing"]);
    assert!(failed.contains("插件库中没有「nothing」"), "{failed}");
    assert_eq!(home.kuai(&["plugin", "add", "todo", "-q"]), "todo");
    let one = |home: &Home| {
        let listed = home.json(&["plugin", "list"]);
        let mut plugins = listed["plugins"].as_array().unwrap().iter();
        (plugins.find(|one| one["name"] == "todo").unwrap()).clone()
    };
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
    let extra = store.join("plugins/extra");
    change(&extra.join("ntfy/README.md"), "ntfy", "NTFY");
    publish(&home);
    assert_eq!(outdated(&home), "");
    // 加了一版：看得出，更新以后要重新确认
    change(&extra.join("todo/plugin.toml"), &now, "9.1.0");
    change(
        &extra.join("todo/CHANGELOG.md"),
        "## ",
        "## 9.1.0 · 2026-12-24\n\n- 新的\n\n## ",
    );
    change(&extra.join("todo/main.js"), "暂无待办", "没有待办了");
    publish(&home);
    assert_eq!(outdated(&home), "todo");
    assert_eq!(one(&home)["newer"], "9.1.0");
    assert!(
        home.kuai(&["plugin", "search", "todo"])
            .contains("有新版本")
    );
    let updated = home.kuai(&["plugin", "update", "todo"]);
    assert!(updated.contains("重新确认"), "{updated}");
    assert_eq!(one(&home)["version"], "9.1.0");
    home.kuai(&["plugin", "enable", "todo", "--yes"]);
    assert!((home.kuai(&["plugin", "view", "todo/todo"])).contains("没有待办了"));
    assert_eq!(outdated(&home), "");

    // 仓库访问不了：用上次的，写明原因；装的还是能装；更新不拿上次的充数
    std::fs::rename(&store, home.dir.join("moved")).unwrap();
    let (ok, out, err) = home.run(&["plugin", "search", "--refresh", "-q"]);
    assert!(ok && out.contains("ntfy"), "{out}\n{err}");
    assert!(err.contains("插件库更新失败"), "{err}");
    assert!(home.run(&["plugin", "update", "todo"]).0.eq(&false));

    // 光一个名字是插件库里的，不拿当前目录里的顶替；提示怎么写
    std::fs::create_dir_all(home.dir.join("mine")).unwrap();
    let failed = home.fails(&["plugin", "add", "mine"]);
    assert!(failed.contains("./mine"), "{failed}");
}
