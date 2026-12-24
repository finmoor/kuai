//! 「插件」页：插件库、介绍、装上以后的更新和停用。插件库是测试目录里的一个仓库。

use fr_core::view::OpenAsk;

use super::*;

/// 一个有页面的插件 `name`。
fn plugin(store: &Path, name: &str, version: &str, about: &str) {
    let dir = store.join("plugins").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        r#"protocol = 4
name = "{name}"
version = "{version}"
about = "{about}"
run = ["node", "main.js"]

[[page]]
id = "main"
name = "{name} 的页面"

[[setting]]
id = "place"
label = "地址"
"#
    );
    std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
    std::fs::write(
        dir.join("README.md"),
        format!("# {name}\n\n怎么用 {name}。\n"),
    )
    .unwrap();
    let changes = format!("# 更新记录\n\n## {version} · 2026-12-24\n\n- 改了 {version}\n");
    std::fs::write(dir.join("CHANGELOG.md"), changes).unwrap();
    let main = r#"
const { pages, serve } = require("./kuai.js");
const board = pages({ main: { show: () => ({ title: "开着", blocks: [] }) } });
serve(board.methods, { on: board.on });
"#;
    std::fs::write(dir.join("main.js"), main).unwrap();
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/sdk/kuai.js");
    std::fs::copy(kit, dir.join("kuai.js")).unwrap();
}

/// 里面现在的样子提交上去。
fn publish(store: &Path) {
    git(store, &["add", "--all"]);
    git(store, &["commit", "--quiet", "-m", "x"]);
}

fn label(window: &gpui_kit::Window, id: impl Into<gpui_kit::ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 介绍里最近的一条更新记录。
fn change(window: &gpui_kit::Window) -> String {
    label(window, ("intro-change", 0usize))
}

/// 到「管理此主机 → 插件 → 插件库」。
async fn open_store(ws: &Entity<Workspace>, handle: AnyWindowHandle, cx: &mut TestAppContext) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "plugins-store"))
        .await;
    in_window(cx, handle, |window, cx| window.click("plugins-store", cx));
}

#[gpui_kit::test]
async fn 插件库_搜索_看介绍_装上_启用_更新和停用前说关掉哪些(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    plugin(&store, "alpha", "1.0.0", "第一个");
    plugin(&store, "beta", "1.0.0", "第二个");
    ui.plugin_store(&store);
    publish(&store);

    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open_store(&ws, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("store-row", 1usize)) == "beta"
    })
    .await;

    // 搜索；看完介绍回来还在
    in_window(cx, handle, |window, cx| {
        window.click("store-find", cx);
        window.input("第一", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("store-row", 0usize)) == "alpha" && !shown(window, ("store-row", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("store-row", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "intro-name") == "alpha" && change(window) == "1.0.0 改了 1.0.0"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("intro-back", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("store-row", 0usize)) && !shown(window, ("store-row", 1usize))
    })
    .await;

    // 装上：不弹确认，按钮变成「启用」；点了先确认
    in_window(cx, handle, |window, cx| {
        window.click(("store-act", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("store-act", 0usize)) == "启用" && ready(window, ("store-act", 0usize))
    })
    .await;
    assert!(in_window(cx, handle, |window, cx| closed(window, cx)));
    in_window(cx, handle, |window, cx| {
        window.click(("store-act", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    // 启用以后：标题栏有它的页面，开着它
    let tab = ("page-plugin", 0usize);
    cx.wait_for(handle, WAIT, |window, _| shown(window, tab))
        .await;
    cx.wait_for(handle, WAIT, closed).await;
    in_window(cx, handle, |window, cx| window.click(tab, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "plugin-title"))
        .await;

    // 出了新版：「已安装」里检查更新，更新前写明关掉哪些；更新以后要重新确认
    plugin(&store, "alpha", "1.1.0", "第一个");
    publish(&store);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "plugins-check"))
        .await;
    in_window(cx, handle, |window, cx| window.click("plugins-check", cx));
    let row = {
        let list: serde_json::Value =
            serde_json::from_str(&ui.kuai(&["plugin", "list", "--json"])).unwrap();
        let mut plugins = list["plugins"].as_array().unwrap().iter();
        plugins
            .position(|plugin| plugin["name"] == "alpha")
            .unwrap()
    };
    cx.wait_for(handle, WAIT, move |window, _| {
        ready(window, ("plugin-update", row))
    })
    .await;
    // 它的页面在别处开着
    let page = app.update(cx, |app, _| {
        app.live_conn("").unwrap().plugin_view(&OpenAsk {
            page: "alpha/main".to_string(),
            ..OpenAsk::default()
        })
    });
    let version = |ui: &Ui| -> String {
        let list: serde_json::Value =
            serde_json::from_str(&ui.kuai(&["plugin", "list", "--json"])).unwrap();
        (list["plugins"][row]["version"].as_str().unwrap()).to_string()
    };
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-update", row), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    assert_eq!(version(&ui), "1.0.0", "还没点「更新」");
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
    cx.wait_for(handle, WAIT, move |window, _| {
        ready(window, ("plugin-enable", row))
    })
    .await;
    assert_eq!(version(&ui), "1.1.0");
    drop(page);

    // 日志里有它刚才收发的
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-more", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "plugin-menu-log"))
        .await;
    in_window(cx, handle, |window, cx| window.click("plugin-menu-log", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        let started = |at: usize| label(window, ("plugin-log-line", at)).contains(" · 已启动");
        (0..9).any(started) && ready(window, "plugin-log-copy")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-log-copy", cx);
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        let copied = copied.unwrap_or_default();
        assert!(copied.contains("view.open"), "{copied}");
        window.click("plugin-log-close", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "plugin-log"))
        .await;

    // 没有在用的：停用不问
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-enable", row), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
    cx.wait_for(handle, WAIT, move |window, _| {
        !shown(window, ("plugin-enable", row)) && ready(window, ("plugin-more", row))
    })
    .await;
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-more", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-menu-disable")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-menu-disable", cx)
    });
    cx.wait_for(handle, WAIT, move |window, _| {
        ready(window, ("plugin-enable", row))
    })
    .await;
    assert!(in_window(cx, handle, |window, cx| closed(window, cx)));

    // 别处（命令行、另一端）启用、停用的，这一页跟着变；刚在这里停用、别处马上又启用的也跟得上
    ui.kuai(&["plugin", "enable", "alpha", "-y"]);
    cx.wait_for(handle, WAIT, move |window, _| {
        !shown(window, ("plugin-enable", row)) && shown(window, ("plugin-more", row))
    })
    .await;
    ui.kuai(&["plugin", "disable", "alpha", "-y"]);
    cx.wait_for(handle, WAIT, move |window, _| {
        ready(window, ("plugin-enable", row))
    })
    .await;

    // 名字能点进介绍，返回的是「已安装」；菜单里卸载
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-name", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        change(window) == "1.1.0 改了 1.1.0"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("intro-back", cx));
    cx.wait_for(handle, WAIT, move |window, _| {
        ready(window, ("plugin-more", row))
    })
    .await;
    in_window(cx, handle, move |window, cx| {
        window.click(("plugin-more", row), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-menu-remove")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-menu-remove", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, move |window, _| {
        !shown(window, ("plugin-name", row))
    })
    .await;
    ui.finish(cx);
}

/// 在「插件源」对话框的地址框里换成 `text`。
fn type_source(window: &mut gpui_kit::Window, text: &str, cx: &mut gpui_kit::App) {
    window.click("source-url", cx);
    window.press("ctrl-a", cx);
    window.input(text, cx);
}

#[gpui_kit::test]
async fn 插件源_添加_按来源筛选_读不到的点过去看_移除前先问(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    plugin(&store, "alpha", "1.0.0", "官方的");
    publish(&store);
    ui.plugin_store(&store);
    let more = ui.git_repo("more", &[]);
    plugin(&more, "alpha", "2.0.0", "同名的");
    plugin(&more, "beta", "1.0.0", "第三方的");
    publish(&more);

    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open_store(&ws, handle, cx).await;
    // 只有官方的：没有小牌、下拉
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("store-row", 0usize)) == "alpha" && ready(window, "store-sources")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "store-source") && !shown(window, ("store-from", 0usize)));
        window.click("store-sources", cx);
    });
    cx.wait_for(handle, WAIT, settled("source-add")).await;
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, ("source-row", 0usize)), "Kuai 官方");
        assert!(!shown(window, ("source-remove", 0usize)), "内置的不能移除");
        assert!(!ready(window, "source-add"), "还没填地址");
    });

    // 读不到的写原因；关掉再打开，填着的还在
    let nowhere = more.with_file_name("nowhere").display().to_string();
    in_window(cx, handle, |window, cx| type_source(window, &nowhere, cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "source-add"))
        .await;
    in_window(cx, handle, |window, cx| window.click("source-add", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "source-tip").starts_with("找不到目录")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("sources-close", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "source-add"))
        .await;
    in_window(cx, handle, |window, cx| window.click("store-sources", cx));
    cx.wait_for(handle, WAIT, settled("source-add")).await;
    in_window(cx, handle, |window, _| {
        assert!(ready(window, "source-add"));
        assert!(label(window, "source-tip").contains("不审查"));
    });

    // 添加；再加一次说重复
    let url = more.display().to_string();
    in_window(cx, handle, |window, cx| {
        type_source(window, &url, cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("source-note", 1usize)).starts_with("2 个插件")
            && !ready(window, "source-add")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        type_source(window, &url, cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "source-tip") == "已添加过该插件源"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("sources-close", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "source-add"))
        .await;

    // 各写各的来源，同名的都在；只看一个源里的
    let from = |window: &gpui_kit::Window, at: usize| label(window, ("store-from", at));
    let second = in_window(cx, handle, |window, _| {
        let names: Vec<String> = (0..4usize)
            .map(|at| label(window, ("store-row", at)))
            .collect();
        assert_eq!(names, ["alpha", "alpha", "beta", ""]);
        assert_eq!(from(window, 0), "");
        assert_eq!(from(window, 1), from(window, 2));
        from(window, 1)
    });
    assert!(second.ends_with("/more"), "{second}");
    in_window(cx, handle, |window, cx| window.click("store-source", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("store-source-pick", 2usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(label(window, ("store-source-pick", 2usize)), second);
        window.click(("store-source-pick", 2usize), cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        from(window, 0) == second && !shown(window, ("store-row", 2usize))
    })
    .await;

    // 介绍里也写着
    in_window(cx, handle, |window, cx| {
        window.click(("store-row", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "intro-name") == "beta" && from(window, usize::MAX) == second
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("intro-back", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("store-act", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("store-act", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("store-act", 1usize)) == "启用" && ready(window, ("store-act", 1usize))
    })
    .await;

    // 看全部来源时有一个读不到：提示条点过去是「插件源」
    in_window(cx, handle, |window, cx| window.click("store-source", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("store-source-pick", 2usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("store-source-pick", 0usize), cx)
    });
    let away = more.with_file_name("away");
    std::fs::rename(&more, &away).unwrap();
    in_window(cx, handle, |window, cx| window.click("store-refresh", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "store-stale").contains(&second) && ready(window, "store-look")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("store-look", cx));
    cx.wait_for(handle, WAIT, settled("source-add")).await;
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, ("source-retry", 1usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(label(window, ("source-note", 1usize)).starts_with("更新失败"));
        assert!(!shown(window, ("source-retry", 0usize)));
    });
    std::fs::rename(&away, &more).unwrap();
    in_window(cx, handle, |window, cx| {
        window.click(("source-retry", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, ("source-note", 1usize)).starts_with("2 个插件")
            && !shown(window, "store-stale")
    })
    .await;

    // 有从它装的：移除前先问，问完还是这个对话框
    in_window(cx, handle, |window, cx| {
        window.click(("source-remove", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        assert!(shown(window, ("source-row", 1usize)), "还没点「移除」");
        window.click("ok", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, ("source-row", 1usize)) && ready(window, "sources-close")
    })
    .await;
    cx.wait_for(handle, WAIT, closed).await;
    in_window(cx, handle, |window, cx| window.click("sources-close", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "source-add")
            && !shown(window, "store-source")
            && !shown(window, ("store-row", 1usize))
    })
    .await;
    // 装着的留着
    assert!(ui.kuai(&["plugin", "list"]).contains("beta"));
    ui.finish(cx);
}
