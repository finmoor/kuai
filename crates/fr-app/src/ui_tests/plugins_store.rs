//! 「插件」页：插件库、介绍、装上以后的更新和停用，配图，几个一起装、启用。插件库是测试目录里的一个仓库。

use fr_core::view::OpenAsk;
use fr_front::store::{LAYOUT_KEY, StoreLayout};
use gpui_kit::Window;

use super::*;
use crate::testkit::until;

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
    let row = plugin_row(&ui, "alpha");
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
    let version = |ui: &Ui| plugin_of(ui, "alpha").unwrap().version;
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
        let started = |at: usize| label(window, ("plugin-log-line", at)).contains("Started");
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
        plugin_at(window, row) != "alpha"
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

/// 一张 `width` × `height` 的图。
fn png(width: u32, height: u32) -> Vec<u8> {
    let image = image::RgbImage::from_pixel(width, height, image::Rgb([90, 70, 210]));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// 插件 `name` 的配图：各张的内容、宽、高。
fn pictures(store: &Path, name: &str, all: &[(Vec<u8>, u32, u32)]) {
    let dir = store.join("shots").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut index = String::new();
    for (at, (bytes, width, height)) in all.iter().enumerate() {
        std::fs::write(dir.join(format!("{at}.png")), bytes).unwrap();
        index += &format!(
            "[[shot]]\nfile = \"{at}.png\"\ntext = \"{name} 的图 {at}\"\nsize = [{width}, {height}]\n"
        );
    }
    std::fs::write(dir.join("shots.toml"), index).unwrap();
}

/// 只给要的那几个文件，别的要的时候再给，同网上的托管平台。
fn lazy(store: &Path) {
    git(store, &["config", "uploadpack.allowFilter", "true"]);
    git(store, &["config", "uploadpack.allowAnySHA1InWant", "true"]);
}

fn ticked(window: &Window, id: impl Into<gpui_kit::ElementId>) -> bool {
    (window.try_find(id)).is_some_and(|one| one.checked() == Some(true))
}

fn focused(window: &Window, id: impl Into<gpui_kit::ElementId>) -> bool {
    (window.try_find(id)).is_some_and(|one| one.focused() == Some(true))
}

/// 鼠标停到第 `at` 张卡片（那一行）上，点它的勾选框。
fn tick(window: &mut Window, at: usize, cx: &mut gpui_kit::App) {
    window.hover(("store-row", at), cx);
    window.render_frame(cx);
    window.click(("store-tick", at), cx);
}

/// 一直按 Tab，按到 `id`。
fn tab_to(window: &mut Window, id: impl Into<gpui_kit::ElementId>, cx: &mut gpui_kit::App) {
    let id = id.into();
    for _ in 0..200 {
        if focused(window, id.clone()) {
            return;
        }
        window.press("tab", cx);
        window.render_frame(cx);
    }
    panic!("按 Tab 走不到 {id:?}\n{}", dump(window));
}

#[gpui_kit::test]
async fn 插件库_卡片和列表随时切换_记住选的_没有图取不到的画图标(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    for name in ["alpha", "beta", "gamma", "omega"] {
        plugin(&store, name, "1.0.0", &format!("{name} 的介绍"));
    }
    pictures(&store, "alpha", &[(png(1280, 800), 1280, 800)]);
    // 不是图
    pictures(&store, "gamma", &[(b"nothing".to_vec(), 1280, 800)]);
    publish(&store);
    ui.plugin_store(&store);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open_store(&ws, handle, cx).await;

    // 头一次是卡片：一行三张；没有图、取不到的都是图标，不弹提示
    let drawn = |window: &Window| {
        let is = |id: &'static str| (0..4usize).map(|at| shown(window, (id, at))).collect();
        let (pictures, marks): (Vec<bool>, Vec<bool>) = (is("store-pic"), is("store-mark"));
        pictures == [true, false, false, false] && marks == [false, true, true, true]
    };
    until(cx, handle, "画出来了", move |window, _| drawn(window)).await;
    let at = |window: &Window, at: usize| window.find(("store-row", at)).bounds();
    in_window(cx, handle, |window, _| {
        assert!(window.find_all("notification").is_empty());
        let all = [0, 1, 2, 3].map(|one| at(window, one));
        assert_eq!((all[0].top(), all[0].size), (all[2].top(), all[2].size));
        assert!(all[2].left() > all[1].right() && all[3].top() > all[0].bottom());
        assert_eq!(all[3].left(), all[0].left());
        let picture = window.find(("store-pic", 0usize)).bounds().size;
        let ratio = picture.width.as_f32() / picture.height.as_f32();
        assert!((ratio - 1.6).abs() < 0.02, "{picture:?}");
    });

    // 窗口窄了少几列，再宽回来
    cx.simulate_window_resize(handle, size(px(720.), px(900.)));
    until(cx, handle, "窄了一列", |window, _| {
        at(window, 1).left() == at(window, 0).left()
    })
    .await;
    // 用键盘走到下面看不见的一张：滚过去
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, ("store-row", 3usize)));
        window.click("store-find", cx);
        tab_to(window, ("store-row", 3usize), cx);
    });
    until(cx, handle, "滚过去了", |window, _| {
        shown(window, ("store-about", 3usize)) && at(window, 3).bottom() < px(900.)
    })
    .await;
    cx.simulate_window_resize(handle, size(px(1400.), px(900.)));
    until(cx, handle, "又是三列", |window, _| {
        // 宽了都放得下，滚回了顶上
        at(window, 2).top() == at(window, 0).top()
    })
    .await;

    // 换成列表：一行一个，图还在
    in_window(cx, handle, |window, cx| {
        window.click(("store-layout", 1usize), cx)
    });
    let list = move |window: &mut Window, _: &mut gpui_kit::App| {
        drawn(window) && at(window, 1).left() == at(window, 0).left()
    };
    until(cx, handle, "换成列表", list).await;
    assert_eq!(
        app.read_with(cx, |app, _| app.settings.plugin_layout),
        StoreLayout::List
    );
    let kept = ui.dir.join("settings.json");
    let line = format!("\"{LAYOUT_KEY}\": \"list\"");
    wait(cx, "存下了", |_| {
        std::fs::read_to_string(&kept).is_ok_and(|text| text.contains(&line))
    })
    .await;

    // 另开一个窗口也是列表
    let (other, ws) = ui.window(cx);
    open_store(&ws, other, cx).await;
    until(cx, other, "也是列表", list).await;
    in_window(cx, other, |window, cx| {
        window.click(("store-layout", 0usize), cx)
    });
    until(cx, handle, "换回卡片", |window, _| {
        at(window, 1).top() == at(window, 0).top()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 介绍里的配图_点开看大图_左右换_没有的不留地方(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    plugin(&store, "alpha", "1.0.0", "有三张图");
    plugin(&store, "beta", "1.0.0", "没有图");
    let broken = (b"\x89PNG\r\n\x1a\nnothing".to_vec(), 800, 600);
    let tall = (png(300, 900), 300, 900);
    let all = [(png(1280, 640), 1280, 640), tall, broken];
    pictures(&store, "alpha", &all);
    publish(&store);
    ui.plugin_store(&store);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open_store(&ws, handle, cx).await;
    until(cx, handle, "列出来了", |window, _| {
        shown(window, ("store-row", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("store-row", 0usize), cx)
    });
    until(cx, handle, "三张", |window, _| {
        shown(window, ("intro-pic", 0usize))
            && shown(window, ("intro-pic", 1usize))
            && shown(window, ("intro-mark", 2usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        let [wide, tall] = [0usize, 1].map(|at| window.find(("intro-shot", at)).bounds());
        assert_eq!(label(window, ("intro-shot", 1usize)), "alpha 的图 1");
        assert!(tall.left() > wide.right() && tall.top() == wide.top());
        let ratio = |size: gpui_kit::Size<gpui_kit::Pixels>| {
            (size.width.as_f32() / size.height.as_f32() * 100.).round()
        };
        // 照各自的宽高；竖着的最高一方块
        assert_eq!((ratio(wide.size), ratio(tall.size)), (200., 100.));
        assert!(window.find_all("notification").is_empty());
    });

    // 点开，左右换；解不开的那张写一句。Esc 关掉，还在介绍里
    let arrows = |prev: bool, next: bool| {
        move |window: &mut Window, _: &mut gpui_kit::App| {
            shown(window, "zoom-close")
                && (shown(window, "zoom-prev"), shown(window, "zoom-next")) == (prev, next)
        }
    };
    in_window(cx, handle, |window, cx| {
        window.click(("intro-shot", 0usize), cx)
    });
    until(cx, handle, "第一张", arrows(false, true)).await;
    until(cx, handle, "大图", |window, _| {
        shown(window, "zoom-image")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("right", cx));
    until(cx, handle, "第二张", arrows(true, true)).await;
    in_window(cx, handle, |window, cx| window.click("zoom-next", cx));
    until(cx, handle, "第三张", arrows(true, false)).await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "zoom-image"));
        window.press("escape", cx)
    });
    until(cx, handle, "关了", |window, _| {
        !shown(window, "zoom-close")
    })
    .await;
    // 取不到的那张点了没有反应
    in_window(cx, handle, |window, cx| {
        window.click(("intro-shot", 2usize), cx);
        window.render_frame(cx);
        assert!(!shown(window, "zoom-close"));
        window.click("intro-back", cx)
    });

    until(cx, handle, "回到插件库", |window, _| {
        shown(window, ("store-row", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("store-row", 1usize), cx)
    });
    until(cx, handle, "没有图的介绍", |window, _| {
        label(window, "intro-name") == "beta" && change(window) == "1.0.0 改了 1.0.0"
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, ("intro-shot", 0usize)))
    });
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 一起安装并启用_一个确认框_没成的留着勾选写明原因(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    for name in ["alpha", "beta", "gamma", "omega"] {
        plugin(&store, name, "1.0.0", &format!("{name} 的介绍"));
    }
    publish(&store);
    lazy(&store);
    ui.plugin_store(&store);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // alpha 装好了没启用；omega 的说明取过，装它的内容还没取
    ui.kuai(&["plugin", "add", "alpha", "-q"]);
    open_store(&ws, handle, cx).await;
    until(cx, handle, "列出来了", |window, _| {
        ready(window, ("store-act", 3usize)) && label(window, ("store-act", 0usize)) == "启用"
    })
    .await;

    // 停在卡片上才有勾选框，勾了一个以后都有
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "batch-bar"));
        assert!(!shown(window, ("store-tick", 1usize)));
        tick(window, 1, cx);
    });
    let bar = |window: &Window| label(window, "batch-bar");
    until(cx, handle, "勾上了", |window, _| {
        ticked(window, ("store-tick", 1usize)) && bar(window) == "已选 1 个插件"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "intro-name"), "点勾选框不打开介绍");
        assert_eq!(label(window, "batch-main"), "安装并启用…");
        assert_eq!(label(window, "batch-all"), "全选 4");
        window.click("batch-all", cx);
    });
    until(cx, handle, "全勾上了", |window, _| {
        bar(window) == "已选 4 个插件" && !shown(window, "batch-all")
    })
    .await;

    // 先装 gamma、beta；omega 那时取不到，装不上
    in_window(cx, handle, |window, cx| window.click("batch-none", cx));
    until(cx, handle, "都取消了", |window, _| {
        !shown(window, "batch-bar") && !ticked(window, ("store-tick", 1usize))
    })
    .await;
    for at in [1usize, 2] {
        in_window(cx, handle, |window, cx| tick(window, at, cx));
    }
    until(cx, handle, "两个", |window, _| {
        bar(window) == "已选 2 个插件" && ready(window, "batch-only")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("batch-only", cx));
    until(cx, handle, "只装上，不问", |window, _| {
        !shown(window, "batch-bar") && label(window, ("store-act", 2usize)) == "启用"
    })
    .await;
    assert!(in_window(cx, handle, closed));
    let state = |ui: &Ui, name: &str| plugin_of(ui, name).map(|one| one.state);
    use fr_core::plugins::State;
    assert_eq!(state(&ui, "beta"), Some(State::Unconfirmed));

    let away = store.with_file_name("away");
    std::fs::rename(&store, &away).unwrap();
    // 换一种排法、搜索，勾着的都在
    in_window(cx, handle, |window, cx| {
        tick(window, 0, cx);
        window.click("batch-all", cx);
        window.click(("store-layout", 1usize), cx);
        window.click("store-find", cx);
        window.input("omega", cx);
    });
    until(cx, handle, "只列着一个", |window, _| {
        label(window, ("store-row", 0usize)) == "omega"
            && ticked(window, ("store-tick", 0usize))
            && bar(window) == "已选 4 个插件"
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "又都列出来", |window, _| {
        ready(window, "batch-main") && shown(window, ("store-row", 3usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("batch-main", cx));

    // 装不上的不影响别的：一个框里列着另外三个，回车不算
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        let names = [0usize, 1, 2].map(|at| label(window, ("batch-item", at)));
        assert_eq!(names, ["alpha", "beta", "gamma"]);
        assert!(!shown(window, ("batch-item", 3usize)));
        window.press("enter", cx);
    });
    assert_eq!(state(&ui, "alpha"), Some(State::Unconfirmed));
    assert_eq!(state(&ui, "omega"), None);
    // 开着确认框的时候 gamma 的内容变了：看到的不是那一份，不启用
    let dir = plugin_of(&ui, "gamma").unwrap().dir;
    std::fs::write(Path::new(&dir).join("more.js"), "// 又加了一点").unwrap();
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "做完了", |window, cx| {
        closed(window, cx) && shown(window, "batch-note") && bar(window) == "已选 2 个插件"
    })
    .await;
    assert_eq!(state(&ui, "alpha"), Some(State::Enabled));
    assert_eq!(state(&ui, "beta"), Some(State::Enabled));
    assert_ne!(state(&ui, "gamma"), Some(State::Enabled));
    in_window(cx, handle, |window, _| {
        let note = label(window, "batch-note");
        assert_eq!(
            note,
            "1 个插件安装失败：omega\n1 个插件在确认期间内容已更改，未启用：gamma"
        );
        let on = [0usize, 1, 2, 3].map(|at| ticked(window, ("store-tick", at)));
        assert_eq!(on, [false, false, true, true]);
        let why = |at: usize| label(window, ("store-about", at));
        assert_eq!(why(2), "确认期间内容已更改，未启用");
        assert!(why(3).starts_with("安装失败："), "{}", why(3));
        assert_eq!(why(0), "alpha 的介绍");
    });

    // 连得上了再来一次：关掉确认框的，装上了、不启用，照样勾着
    std::fs::rename(&away, &store).unwrap();
    in_window(cx, handle, |window, cx| window.click("batch-main", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(label(window, ("batch-item", 1usize)), "omega");
        window.press("escape", cx);
    });
    until(cx, handle, "关掉了", |window, cx| {
        closed(window, cx) && bar(window) == "已选 2 个插件" && !shown(window, "batch-note")
    })
    .await;
    assert_eq!(state(&ui, "omega"), Some(State::Unconfirmed));
    in_window(cx, handle, |window, cx| window.click("batch-main", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "都成了", |window, cx| {
        closed(window, cx) && !shown(window, "batch-bar") && !shown(window, "batch-note")
    })
    .await;
    for name in ["gamma", "omega"] {
        assert_eq!(state(&ui, name), Some(State::Enabled), "{name}");
    }
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 已安装里一起启用_用键盘勾选打开_缺设置的点过去填(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let store = ui.git_repo("store", &[]);
    for name in ["alpha", "beta", "gamma"] {
        plugin(&store, name, "1.0.0", &format!("{name} 的介绍"));
    }
    // beta 有一项必填的设置
    let manifest = store.join("plugins/beta/plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text + "required = true\n").unwrap();
    publish(&store);
    ui.plugin_store(&store);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    ui.kuai(&["plugin", "add", "alpha", "beta", "gamma", "-q"]);
    ui.kuai(&["plugin", "enable", "gamma", "-y"]);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    let rows = ["alpha", "beta", "gamma"].map(|name| plugin_row(&ui, name));
    let [alpha, beta, gamma] = rows;
    until(cx, handle, "列出来了", move |window, _| {
        ready(window, ("plugin-enable", alpha))
            && ready(window, ("plugin-enable", beta))
            && shown(window, ("plugin-disable", gamma))
    })
    .await;

    // Tab 走到第一行，空格勾上，Enter 打开介绍；返回以后还停在这一行，勾着的还在
    let bar = |window: &Window| label(window, "batch-bar");
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, ("plugin-tick", gamma)), "启用着的没有勾选框");
        window.click("store-find", cx);
        tab_to(window, ("plugin-row", alpha), cx);
        window.press("space", cx);
    });
    until(cx, handle, "勾上了", move |window, _| {
        ticked(window, ("plugin-tick", alpha)) && bar(window) == "已选 1 个插件"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(label(window, "batch-main"), "启用…");
        assert!(!shown(window, "batch-only"));
        window.press("enter", cx);
    });
    until(cx, handle, "介绍", |window, _| {
        label(window, "intro-name") == "alpha"
    })
    .await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "batch-bar"));
        window.press("tab", cx);
        window.render_frame(cx);
        window.press("enter", cx);
    });
    until(cx, handle, "回来了", move |window, _| {
        focused(window, ("plugin-row", alpha)) && bar(window) == "已选 1 个插件"
    })
    .await;
    // 在另一个窗口里问着，那个窗口关了：当没确认，这边照样能勾
    let (other, second) = ui.window(cx);
    in_window(cx, other, |window, cx| {
        second.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Plugins, window, cx)
        })
    });
    until(cx, other, "那边也勾着", |window, _| {
        bar(window) == "已选 1 个插件" && ready(window, "batch-main")
    })
    .await;
    in_window(cx, other, |window, cx| window.click("batch-main", cx));
    cx.wait_for(other, WAIT, settled("ok")).await;
    // 这边也问，答了取消：那边的框还开着，再点「启用」不算
    in_window(cx, handle, |window, cx| window.click("batch-main", cx));
    cx.wait_for(handle, WAIT, settled("cancel")).await;
    in_window(cx, handle, |window, cx| window.click("cancel", cx));
    in_window(cx, other, |window, cx| window.click("ok", cx));
    cx.wait_for(other, WAIT, closed).await;
    cx.wait_for(handle, WAIT, closed).await;
    assert_ne!(
        plugin_of(&ui, "alpha").unwrap().state,
        fr_core::plugins::State::Enabled
    );
    in_window(cx, other, |window, cx| window.click("batch-main", cx));
    cx.wait_for(other, WAIT, settled("ok")).await;
    in_window(cx, other, |window, _| window.remove_window());
    in_window(cx, handle, |window, cx| window.click("batch-all", cx));
    until(cx, handle, "两个", move |window, _| {
        ticked(window, ("plugin-tick", beta)) && bar(window) == "已选 2 个插件"
    })
    .await;

    in_window(cx, handle, |window, cx| window.click("batch-main", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        assert_eq!(label(window, ("batch-item", 0usize)), "alpha");
        assert_eq!(label(window, ("batch-item", 1usize)), "beta");
        window.click("ok", cx);
    });
    // 都启用了；beta 还缺设置
    until(cx, handle, "做完了", move |window, cx| {
        closed(window, cx)
            && label(window, "batch-note") == "beta"
            && !shown(window, "batch-bar")
            && !shown(window, ("plugin-enable", alpha))
            && !shown(window, ("plugin-enable", beta))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("batch-lacks", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, settled("cancel")).await;
    in_window(cx, handle, |window, cx| window.click("cancel", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "cancel"))
        .await;
    in_window(cx, handle, |window, cx| window.click("batch-shut", cx));
    until(cx, handle, "关掉那一条", |window, _| {
        !shown(window, "batch-note")
    })
    .await;
    ui.finish(cx);
}
