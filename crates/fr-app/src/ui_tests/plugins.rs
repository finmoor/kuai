//! 插件的页面：标题栏的标签、各种块、做事、出错和停用。

use fr_core::plugins::Outcome;

use super::*;
use crate::testkit::until;

/// 一个有几个页面的插件：`demo` 有左栏、按钮、表单、表格；`setup` 没填地址打不开；另几个只有一句话，名字长。
const PAGES: (&str, &str) = (
    r#"protocol = 4
name = "demo"
version = "1.0.0"
run = ["node", "main.js"]

[[page]]
id = "main"
name = "服务一览"

[[page]]
id = "setup"
name = "要填设置"

[[panel]]
id = "mix"
name = "面板"
where = "session"

[[panel]]
id = "lost"
name = "读不到的"
where = "session"

[[setting]]
id = "place"
label = "地址"
"#,
    r##"
const { askUser, fail, pages, progress, serve, settings } = require("./kuai.js");
let count = 0;
const side = [
  { id: "web", text: "网页服务", status: "ok", children: [{ id: "web-1", text: "副本" }] },
  { id: "db", text: "数据库" },
];
const actions = {
  add: ({ values }) => values.name === "x"
    ? { errors: { name: "名称已存在" } }
    : { message: `已添加 ${values.name}`, copy: values.name },
  stop: ({ item }) => { count += 1; return { message: `已停止 ${item}` }; },
  crash: () => process.exit(3),
  // 问一次；验证码不对再问一次
  login: async ({ by }) => {
    let errors = {};
    // 先填好的只在第一次给：再问一遍时留着上次填的
    let values = { note: "常用" };
    for (;;) {
      const got = await askUser(by, { title: "登录到仓库", text: "此仓库需要登录。\n第二行", fields: [{ id: "user", label: "用户名", required: true }, { id: "code", label: "验证码", kind: "secret", required: true }, { id: "note", label: "备注" }], errors, values, confirm: "登录" });
      if (got.code === "123456") return { copy: `已登录：${got.user} ${got.note}` };
      errors = { code: "验证码不正确" };
      values = undefined;
    }
  },
  // 只等人确认：没确认的算一次「停了」
  sure: async ({ by }) => {
    const got = await askUser(by, { title: "信任这个证书？", fields: [] }).catch(() => undefined);
    count += 1;
    return { copy: got ? "信了" : "没信" };
  },
  // 问着的时候这件事做不下去了：问的那个框自己收起来
  later: async () => {
    await new Promise((done) => setTimeout(done, 1500));
    return { open: { page: "demo/setup" } };
  },
  leave: async ({ by }) => {
    askUser(by, { title: "没人等的", fields: [] }).catch(() => undefined);
    await new Promise((done) => setTimeout(done, 1500));
    return { copy: "走了" };
  },
  long: async ({ by }) => {
    for (let step = 1; step <= 600; step++) {
      progress(by, { text: `第 ${step} 步`, done: step, total: 600 });
      await new Promise((done) => setTimeout(done, 100));
    }
    return { copy: "做完了" };
  },
};
const board = pages({
  main: {
    show: (view) => ({
      title: view.item || "web", item: view.item || "web", side,
      buttons: [{ id: "crash", text: "退出" }, { id: "login", text: "登录" }, { id: "leave", text: "走开" }, { id: "sure", text: "确认" }, { id: "later", text: "过会儿打开" }, { id: "long", text: "做很久" }],
      blocks: [
        { kind: "pairs", pairs: [["停了几次", String(count)]] },
        { id: "form", kind: "form", fields: [{ id: "name", label: "名称", required: true }], submit: "添加" },
        { id: "table", kind: "table", columns: [{ name: "名称" }, { name: "状态" }], rows: [
          { id: "r1", cells: ["web-1", "运行中"], buttons: [{ id: "stop", text: "停止", confirm: { title: "停止 web-1？", text: "", button: "停止" } }] },
        ] },
        { id: "list", kind: "list", items: [{ id: `run-${count}`, text: "重新启动以后又是 0" }, { id: "file", text: "说明", path: require("node:path").join(__dirname, "main.js") }] },
        { id: "more", kind: "group", title: "更多", open: false, blocks: [{ id: "inside", kind: "list", items: [{ id: "deep", text: "里面的" }] }] },
      ],
    }),
    actions: { ...actions, form: actions.add },
  },
  mix: {
    show: ({ target }) => ({
      blocks: [
        { id: "about", kind: "list", items: [{ id: target.session, text: target.name }] },
        { id: "form", kind: "form", fields: [{ id: "name", label: "标题", required: true }], submit: "创建" },
      ],
      buttons: [{ id: "crash", text: "退出" }],
    }),
    actions: { ...actions, form: actions.add },
  },
  lost: { show: () => { throw fail("未登录"); } },
  setup: { show: () => {
    if (!settings.place) throw fail("未填写地址");
    return { blocks: [{ kind: "text", text: "好了" }, { id: "words", kind: "form", fields: [{ id: "text", label: "内容", multiline: true }], submit: "存" }] };
  }, actions: { words: ({ values }) => ({ copy: values.text }) } },
});
serve(board.methods, { on: board.on });
"##,
);

/// 装上、启用插件 `files`（清单、`main.js`），返回它的目录。
pub fn install(ui: &Ui, name: &str, files: (&str, &str)) -> PathBuf {
    let dir = ui.dir.join("plugin-src").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("plugin.toml"), files.0).unwrap();
    std::fs::write(dir.join("main.js"), files.1).unwrap();
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/sdk/kuai.js");
    std::fs::copy(kit, dir.join("kuai.js")).unwrap();
    ui.kuai(&["plugin", "add", &dir.to_string_lossy(), "-y"]);
    ui.kuai(&["plugin", "enable", name, "-y"]);
    dir
}

/// 页头写的（「插件的页面 / 标题」里的标题，没有标题是页面的名字）。
fn title(window: &gpui_kit::Window) -> String {
    (window.try_find("plugin-title"))
        .and_then(|title| title.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

fn tab(at: usize) -> (&'static str, usize) {
    ("page-plugin", at)
}

#[gpui_kit::test]
async fn 插件的页面_选左栏_填表单_做事_退出了自己回来(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 没有页面时整组不出现；启用以后窗口开着就出来
    assert!(!in_window(cx, handle, |window, _| shown(window, tab(0))));
    install(&ui, "demo", PAGES);
    cx.wait_for(handle, WAIT, |window, _| shown(window, tab(1)))
        .await;
    in_window(cx, handle, |window, cx| window.click(tab(0), cx));
    cx.wait_for(handle, WAIT, |window, _| title(window) == "web")
        .await;
    assert!(in_window(cx, handle, |window, _| {
        shown(window, "pv-form-form") && !shown(window, "pv-item-deep")
    }));

    // 展开一组
    in_window(cx, handle, |window, cx| window.click("pv-group-more", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "pv-item-deep"))
        .await;

    // 左栏：选第三行（数据库），后退回到第一项
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-side", 2usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| title(window) == "db")
        .await;
    in_window(cx, handle, |window, cx| window.click("nav-back", cx));
    // 主机还没答完的时候，下面的点不了
    cx.wait_for(handle, WAIT, |window, _| {
        title(window) == "web" && !shown(window, "plugin-stale")
    })
    .await;
    // 收起「网页服务」：副本没了，数据库成了第二行
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-side-fold", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, ("plugin-side", 2usize))
    })
    .await;

    // 表单：没填的不交；插件说哪格错就写在那一格下面；成了复制、清空
    in_window(cx, handle, |window, cx| window.click("pv-submit-form", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-field-error", 0usize)) || shown(window, "pv-bad-form")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input("x", cx);
        window.press("enter", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        dump(window).contains("名称已存在")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.press("end", cx);
        window.input("yz", cx);
        window.press("enter", cx);
    });
    wait(cx, "照插件说的复制", |cx| {
        let copied = cx.read_from_clipboard();
        copied.and_then(|item| item.text()).as_deref() == Some("xyz")
    })
    .await;

    // 表格里的按钮：先确认
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "pv-table-0-stop-r1")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("pv-table-0-stop-r1", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "ok") && ready(window, "pv-table-0-stop-r1")
    })
    .await;

    // 停在「数据库」时插件退出：自己重新启动（停了几次又从 0 数），还在这一项
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-side", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        title(window) == "db" && shown(window, "pv-item-run-1")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("pv-head-crash-", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "pv-item-run-0") && title(window) == "db"
    })
    .await;

    // 交着的时候接着打的字留着；写到一半换到别的页再回来：接着看这一项，字也在
    let field = ("plugin-field", 0usize);
    let typed = |window: &gpui_kit::Window| {
        let mut all = window.elements().into_iter();
        all.any(|one| one.value() == Some("头一条二"))
    };
    in_window(cx, handle, |window, cx| {
        window.click(field, cx);
        window.input("头一条", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.press("enter", cx);
        window.press("end", cx);
        window.input("二", cx);
    });
    wait(cx, "交的是头一条", |cx| {
        let copied = cx.read_from_clipboard();
        copied.and_then(|item| item.text()).as_deref() == Some("头一条")
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "plugin-stale") && ready(window, "pv-submit-form")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| typed(window)));
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "plugin-page"))
        .await;
    in_window(cx, handle, |window, cx| window.click(tab(0), cx));
    cx.wait_for(handle, WAIT, |window, _| {
        title(window) == "db" && typed(window)
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 插件的页面打不开_填了设置再试_停用了能在原处启用(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(&ui, "demo", PAGES);
    cx.wait_for(handle, WAIT, |window, _| shown(window, tab(1)))
        .await;
    in_window(cx, handle, |window, cx| window.click(tab(1), cx));

    // 插件说没填地址：写原因，给「插件设置…」；填了存好自己再开一次
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "plugin-page-settings") && ready(window, "plugin-retry")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "plugin-why"
    )));
    // 「查看日志」：起来时说的都在
    cx.wait_for(handle, WAIT, settled("plugin-page-log")).await;
    in_window(cx, handle, |window, cx| window.click("plugin-page-log", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-log-line", 0usize))
    })
    .await;
    cx.wait_for(handle, WAIT, settled("plugin-log-close")).await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-log-close", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "plugin-log"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-page-settings", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-field", 0usize))
    })
    .await;
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input("here", cx);
        window.click("ok", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-doc") && !shown(window, "plugin-why")
    })
    .await;
    cx.wait_for(handle, WAIT, closed).await;

    // 多行的框：回车换行，Ctrl+回车提交
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input("一", cx);
        window.press("enter", cx);
        window.input("二", cx);
        window.press("ctrl-enter", cx);
    });
    wait(cx, "多行框里 Ctrl+回车提交", |cx| {
        let copied = cx.read_from_clipboard();
        copied.and_then(|item| item.text()).as_deref() == Some("一\n二")
    })
    .await;

    // 右键停用：标签没了，页面留着，说已停用；启用以后接着看
    in_window(cx, handle, |window, cx| window.right_click(tab(1), cx));
    cx.wait_for(handle, WAIT, |window, _| dump(window).contains("停用插件"))
        .await;
    in_window(cx, handle, |window, cx| click_label(window, "停用插件", cx));
    // 它的页面正开着：先问一句
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, closed).await;
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, tab(0)) && ready(window, "plugin-page-enable")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-page-enable", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, tab(1)) && shown(window, "plugin-doc")
    })
    .await;

    // 不用去「管理此主机」：在页面上、标签的右键菜单里都能卸载，卸了标签就没了
    in_window(cx, handle, |window, cx| window.right_click(tab(1), cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-page-remove")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "plugin-page-remove")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-page-more", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-page-remove")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-page-remove", cx)
    });
    cx.wait_for(handle, WAIT, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, tab(0)))
        .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 页面多得放不下时收进更多页面(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let mut toml = PAGES.0.split("[[page]]").next().unwrap().to_string();
    toml = toml.replace("\"demo\"", "\"many\"");
    for at in 0..40 {
        toml.push_str(&format!(
            "[[page]]\nid = \"p{at}\"\nname = \"第 {at} 个页面\"\n"
        ));
    }
    let js = r#"
const { pages, serve } = require("./kuai.js");
const all = Object.fromEntries(Array.from({ length: 40 }, (_, at) => [`p${at}`, { show: () => ({ title: `p${at}`, blocks: [] }) }]));
const board = pages(all);
serve(board.methods, { on: board.on });
"#;
    install(&ui, "many", (&toml, js));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, tab(0)) && shown(window, "page-plugin-more")
    })
    .await;
    let before = in_window(cx, handle, |window, _| {
        (0..40).filter(|at| shown(window, tab(*at))).count()
    });
    assert!(before < 40, "{before}");

    // 从「更多页面」里打开最后一个：放得下的照旧，按钮替它亮着
    in_window(cx, handle, |window, cx| {
        window.click("page-plugin-more", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("page-more", 39usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("page-more", 39usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| title(window) == "p39")
        .await;
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "page-plugin-more"
    )));
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 插件说插进会话的字_显示着终端的插进终端(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "insert");
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let app = cx.read(|cx| cx.global::<fr_ui::hooks::Hooks>().app.clone());
    let cwd = repo.to_string_lossy().into_owned();
    let shell = if cfg!(windows) { "cmd" } else { "sh" };
    ui.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", shell]);
    let (id, _) = first_terminal(&ui, handle, cx).await;
    let done: Outcome = serde_json::from_value(serde_json::json!({
        "insert": { "session": id, "text": "echo from-plugin" }
    }))
    .unwrap();
    // 主机刚开的会话，窗口这边要等列表推过来
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).lists(&id, cx))
        .await;
    in_window(cx, handle, |window, cx| {
        fr_ui::plugin_work::settle(&app, LOCAL, "测试", &done, window, cx)
    });
    let mut screen = String::new();
    for _ in 0..100 {
        screen = ui.kuai(&["session", "capture", &id]);
        if screen.contains("echo from-plugin") {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    assert!(screen.contains("echo from-plugin"), "{screen}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 会话详情里的面板_跟着会话换_收起了不开(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "panels");
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.layout.details_shown = true;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    install(&ui, "demo", PAGES);
    let cwd = repo.to_string_lossy().into_owned();
    let shell = if cfg!(windows) { "cmd" } else { "sh" };
    ui.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", shell]);
    ui.kuai(&["session", "new", "--cwd", &cwd, "-q", "--", shell]);
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| term_rows(window).len() == 2)
        .await;
    // 哪个会话的面板：里面那一行的编号就是会话的
    let of = |window: &gpui_kit::Window| (1..9).find(|at| shown(window, format!("pv-item-t{at}")));
    let rows = in_window(cx, handle, |window, _| term_rows(window));
    in_window(cx, handle, |window, cx| {
        window.click(("hub-term", rows[0]), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| of(window).is_some())
        .await;
    let first = in_window(cx, handle, |window, _| of(window));
    in_window(cx, handle, |window, cx| {
        window.click(("hub-term", rows[1]), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        of(window).is_some() && of(window) != first
    })
    .await;
    // 读不到的写原因、能重试
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-panel-error", 1usize))
            && ready(window, ("plugin-panel-retry", 1usize))
    })
    .await;

    // 收起：不开着了；离开这一页再回来还是收着
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-panel", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| of(window).is_none())
        .await;
    in_window(cx, handle, |window, cx| window.click("page-ssh", cx));
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("plugin-panel-error", 1usize))
    })
    .await;
    assert!(in_window(cx, handle, |window, _| of(window).is_none()));
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-panel", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| of(window).is_some())
        .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 插件中途问人_填错了再问_那件事没了就收起来_做得久的有进度能取消(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(&ui, "demo", PAGES);
    cx.wait_for(handle, WAIT, |window, _| shown(window, tab(0)))
        .await;
    in_window(cx, handle, |window, cx| window.click(tab(0), cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "pv-head-login-"))
        .await;
    in_window(cx, handle, |window, cx| window.click("pv-head-login-", cx));
    let copied = |cx: &gpui_kit::App| cx.read_from_clipboard().and_then(|item| item.text());

    // 没填全的交不了；验证码不对的再问一次，用户名、先填好的备注留着。等着人填时不出进度的卡片
    cx.wait_for(handle, WAIT, settled("ok")).await;
    let stop =
        |window: &gpui_kit::Window| (0..50u64).find(|at| shown(window, ("plugin-work-stop", *at)));
    cx.executor().timer(Duration::from_millis(1200)).await;
    assert!(in_window(cx, handle, |window, _| stop(window).is_none()));
    // 打字和提交分两次：改了字要等这一轮更新完才算数
    in_window(cx, handle, |window, cx| window.input("finn", cx));
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "plugin-ask-bad"))
        .await;
    let code = |code: &'static str| {
        move |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            let field = find_in(window, "plugin-ask", ("plugin-field", 1usize)).unwrap();
            let at = field.bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
            window.input(code, cx);
        }
    };
    in_window(cx, handle, code("1"));
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        find_in(window, "plugin-ask", ("plugin-field-error", 1usize)).is_some()
    })
    .await;
    // 上一个框收完了、这一个停稳了再点
    let mut last = None;
    cx.wait_for(handle, WAIT, move |window, _| {
        let all = window.find_all("ok");
        let now = (all.len() == 1).then(|| all[0].bounds());
        now.is_some() && std::mem::replace(&mut last, now) == now
    })
    .await;
    in_window(cx, handle, code("123456"));
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    wait(cx, "登录成了", move |cx| {
        copied(cx).as_deref() == Some("已登录：finn 常用")
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "plugin-ask") && ready(window, "pv-head-leave-")
    })
    .await;

    // 那件事自己做完了：问的那个框收起来
    in_window(cx, handle, |window, cx| window.click("pv-head-leave-", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "plugin-ask"))
        .await;
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "plugin-ask"))
        .await;

    // 做得久的：右下角一张卡片，能取消
    cx.wait_for(handle, WAIT, |window, _| ready(window, "pv-head-long-"))
        .await;
    in_window(cx, handle, |window, cx| window.click("pv-head-long-", cx));
    cx.wait_for(handle, WAIT, |window, _| stop(window).is_some())
        .await;
    assert!(!in_window(cx, handle, |window, _| ready(
        window,
        "pv-head-long-"
    )));
    in_window(cx, handle, |window, cx| {
        let at = stop(window).unwrap();
        window.click(("plugin-work-stop", at), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        stop(window).is_none() && ready(window, "pv-head-long-")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 只等人确认的_回车不算_关了窗口当取消_开着时快捷键不做事(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(&ui, "demo", PAGES);
    let (other, _) = ui.window(cx);
    let sure = "pv-head-sure-";
    cx.wait_for(other, WAIT, |window, _| shown(window, tab(0)))
        .await;
    in_window(cx, other, |window, cx| {
        window.activate_window();
        window.click(tab(0), cx)
    });
    until(cx, other, "页面", |window, _| ready(window, sure)).await;
    in_window(cx, other, |window, cx| window.click(sure, cx));
    until(cx, other, "等着确认", settled("ok")).await;
    in_window(cx, other, |window, cx| window.press("enter", cx));
    cx.executor().timer(Duration::from_millis(500)).await;
    assert!(in_window(cx, other, |window, _| shown(
        window,
        "plugin-ask"
    )));
    // 快捷键、菜单里的那些：框挡着，不做
    in_window(cx, other, |window, _| window.activate_window());
    cx.update(|cx| {
        assert_eq!(crate::windows::front(cx).unwrap().handle, other);
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(String::new()));
        crate::windows::with_clear(cx, |_, _, cx| {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("做了".into()));
        })
    });
    cx.executor().timer(Duration::from_millis(200)).await;
    let copied = cx.read(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_ne!(copied.as_deref(), Some("做了"));

    // 没答就关了窗口：那件事接着往下走，别的窗口里再问得出来
    in_window(cx, other, |window, _| window.remove_window());
    in_window(cx, handle, |window, cx| window.click(tab(0), cx));
    until(cx, handle, "插件收到了取消", |window, cx| {
        if shown(window, "pv-item-run-0") {
            window.click("page-ssh", cx);
        } else if !shown(window, "plugin-page") {
            window.click(tab(0), cx);
        }
        shown(window, "pv-item-run-1")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(sure, cx));
    until(cx, handle, "又问得出来", settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    wait(cx, "确认了", |cx| {
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        copied.as_deref() == Some("信了")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 改插件时关了窗口_别的窗口照样能改_没成的在那里说(
    cx: &mut TestAppContext,
) {
    use fr_core::plugins::method;
    use fr_ui::plugin_host::{HostPlugins, named};
    let ui = Ui::new(cx);
    let (handle, _ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    install(&ui, "demo", PAGES);
    let host = cx.update(|cx| HostPlugins::of(&app, LOCAL, cx));
    wait(cx, "列出来了", |cx| host.read(cx).row("demo").is_some()).await;
    // 头一个做得成，第二个没有这个插件
    for (method, name) in [(method::DISABLE, "demo"), (method::ENABLE, "nothere")] {
        let (other, _) = ui.window(cx);
        in_window(cx, other, |window, cx| {
            host.update(cx, |host, cx| host.run(method, named(name, ""), window, cx));
            assert!(host.read(cx).busy());
            window.remove_window();
        });
        wait(cx, "做完了", |cx| !host.read(cx).busy()).await;
    }
    cx.wait_for(handle, WAIT, |window, _| {
        window.try_find("notification").is_some()
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 做完时窗口换了主机_不带回去_点前往才去(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let other = ui.idle_host();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&other, cx))
        .await;
    install(&ui, "demo", PAGES);
    cx.wait_for(handle, WAIT, |window, _| shown(window, tab(0)))
        .await;
    in_window(cx, handle, |window, cx| window.click(tab(0), cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "pv-head-later-"))
        .await;
    in_window(cx, handle, |window, cx| window.click("pv-head-later-", cx));
    in_window(cx, handle, |window, cx| {
        let to = other.clone();
        ws.update(cx, |ws, cx| ws.set_host(to, window, cx))
    });
    until(cx, handle, "提示带前往", settled("plugin-work-go")).await;
    assert_eq!(cx.read(|cx| ws.read(cx).host_id().to_string()), other);
    in_window(cx, handle, |window, cx| window.click("plugin-work-go", cx));
    until(cx, handle, "回去打开了那一页", |window, cx| {
        ws.read(cx).host_id() == LOCAL && title(window).contains("要填设置")
    })
    .await;
    ui.finish(cx);
}
