//! 「管理此主机 › 记忆」：开启时导入 Claude Code 已有的，新建、编辑（没保存先问，别处改过的不盖），置顶、归档、删除，搜索；
//! 整理、看结果、撤销；会话右侧栏里开启、点开。
//!
//! 整理用的 AI 程序是替身（[`Fakes`]）；Claude Code 自己的记忆在测试的主目录里（[`Ui::own_home`]）。

use fr_core::memory::{Act, Book, Change, Kind, Save, Shelf, Switch, Take, method};
use gpui_kit::Window;
use serde_json::{Value, json};

use super::mcp::{click, label, with_claude, with_programs};
use super::picks::tap;
use super::writer::Fakes;
use super::*;
use crate::manager::Section;
use crate::testkit::{click_top, find_label, until};

fn api<T: serde::de::DeserializeOwned>(ui: &Ui, method: &str, params: Value) -> T {
    serde_json::from_str(&ui.kuai(&["api", method, &params.to_string()])).unwrap()
}

fn book(ui: &Ui, repo: &Path) -> Book {
    api(ui, method::BOOK, json!({ "dir": repo }))
}

/// 不经界面开启，写进去几条。
fn filled(ui: &Ui, repo: &Path, notes: &[(&str, &str)]) {
    let dir = repo.to_string_lossy().into_owned();
    let on = Switch {
        dir: dir.clone(),
        on: true,
        take: Take::None,
        ..Switch::default()
    };
    let _: Shelf = api(ui, method::SWITCH, json!(on));
    for (name, about) in notes {
        let save = Save {
            dir: dir.clone(),
            name: name.to_string(),
            about: about.to_string(),
            kind: Kind::Project,
            text: format!("Text of {name}"),
            ..Save::default()
        };
        let _: Value = api(ui, method::SAVE, json!(save));
    }
}

fn open(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(Section::Memory, window, cx)
        })
    });
}

/// 列表里各条的说明，从上到下。
fn items(window: &Window) -> Vec<String> {
    (0..20usize)
        .map(|at| label(window, ("mem-item", at)))
        .take_while(|label| !label.is_empty())
        .collect()
}

/// 点开的对话框都收起来了。
async fn shut(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    until(cx, handle, "框关了", |window, _| {
        window.find_all(id).is_empty()
    })
    .await;
}

/// 换掉一个框里的字。
fn retype(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str, text: &str) {
    click(cx, handle, id);
    in_window(cx, handle, |window, cx| {
        window.press("secondary-a", cx);
        window.input(text, cx);
    });
}

#[gpui_kit::test]
async fn 开启并导入_新建编辑_没保存先问_归档删除(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let repo = changed_repo(&ui, "mochi");
    let theirs = fr_core::claude_code::project_dir(&repo.to_string_lossy());
    let theirs = ui
        .dir
        .join("home/.claude/projects")
        .join(theirs)
        .join("memory");
    std::fs::create_dir_all(&theirs).unwrap();
    let note =
        "---\nname: load\ndescription: 压测用 64 个协程\nmetadata:\n  type: project\n---\n\n正文\n";
    std::fs::write(theirs.join("load.md"), note).unwrap();
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    open(cx, handle, &ws);

    // Claude Code 已经有了：开以前先问怎么处理
    let row = ("mem-row", 0usize);
    until(cx, handle, "列着这个项目", |window, _| {
        label(window, row) == "mochi"
            && label(window, ("mem-line", 0usize)) == "未开启 · Claude Code 已有 1 条"
    })
    .await;
    click(cx, handle, ("mem-on", 0usize));
    until(cx, handle, "三选一", settled("ok")).await;
    assert!(!book(&ui, &repo).place.on, "还没选");
    click(cx, handle, ("mem-take", 1usize));
    click(cx, handle, "ok");
    until(cx, handle, "开了，导入了一条", |window, cx| {
        closed(window, cx) && label(window, ("mem-line", 0usize)).starts_with("1 条记忆 · 索引 ")
    })
    .await;
    assert!(theirs.join("load.md").is_file(), "原文件不动");

    // 点开：看着头一条
    click(cx, handle, row);
    until(
        cx,
        handle,
        "列着导入的，看得到能编辑",
        |window, _| items(window) == ["压测用 64 个协程"] && ready(window, "mem-edit"),
    )
    .await;

    // 新建：写了一半要走，先问；不走接着写
    click(cx, handle, "mem-new");
    until(cx, handle, "新建的框", settled("mem-text")).await;
    until(cx, handle, "没写不能保存", |window, _| {
        shown(window, "ok") && !ready(window, "ok")
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("先跑 Linux", cx));
    click(cx, handle, "mem-text");
    in_window(cx, handle, |window, cx| window.input("推标签以前。", cx));
    until(cx, handle, "能保存", |window, _| ready(window, "ok")).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "问放弃不放弃", |window, _| {
        find_label(window, "放弃修改").is_some()
    })
    .await;
    cx.executor().timer(Duration::from_millis(300)).await;
    in_window(cx, handle, |window, cx| click_top(window, "cancel", cx));
    until(cx, handle, "框还在，写着的也在", |window, _| {
        find_label(window, "放弃修改").is_none() && ready(window, "ok")
    })
    .await;
    in_window(cx, handle, |window, cx| click_top(window, "ok", cx));
    until(cx, handle, "存好了，看着它", |window, cx| {
        closed(window, cx)
            && items(window) == ["先跑 Linux", "压测用 64 个协程"]
            && (window.try_find(("mem-item", 0usize)))
                .is_some_and(|item| item.selected() == Some(true))
    })
    .await;

    // 编辑着的时候别处改过了：不盖，说一声；「覆盖保存」才盖
    click(cx, handle, "mem-edit");
    until(cx, handle, "编辑的框", settled("mem-text")).await;
    let whole = book(&ui, &repo);
    let one = whole.items.iter().find(|item| item.about == "先跑 Linux");
    let one = one.unwrap();
    let theirs = Save {
        key: whole.place.key.clone(),
        name: one.name.clone(),
        rev: one.rev.clone(),
        about: "别处改的".into(),
        text: "别处".into(),
        ..Save::default()
    };
    let _: Value = api(&ui, method::SAVE, json!(theirs));
    retype(cx, handle, "mem-text", "这里改的");
    until(cx, handle, "能保存", |window, _| ready(window, "ok")).await;
    click(cx, handle, "ok");
    until(cx, handle, "没存成，说变过了", |window, _| {
        label(window, "mem-bad") == "内容已变化，请重新查看" && shown(window, "mem-over")
    })
    .await;
    click(cx, handle, "mem-over");
    shut(cx, handle, "mem-over").await;
    until(cx, handle, "盖上去了", |window, _| {
        items(window).first().map(String::as_str) == Some("先跑 Linux")
    })
    .await;

    // 置顶、归档，在「已归档」里删除：先确认
    until(cx, handle, "框都收起来了", |window, cx| {
        closed(window, cx) && ready(window, "mem-pin")
    })
    .await;
    click(cx, handle, "mem-pin");
    until(cx, handle, "置顶了", |window, _| {
        label(window, "mem-pin") == "取消置顶"
    })
    .await;
    click(cx, handle, "mem-archive");
    until(cx, handle, "归档了，不在这里列", |window, _| {
        items(window) == ["压测用 64 个协程"] && label(window, "mem-tab-kept") == "已归档 1"
    })
    .await;
    click(cx, handle, "mem-tab-kept");
    until(cx, handle, "在已归档里", |window, _| {
        items(window) == ["先跑 Linux"] && label(window, "mem-archive") == "取消归档"
    })
    .await;
    click(cx, handle, "mem-remove");
    until(cx, handle, "先确认", settled("ok")).await;
    click(cx, handle, "ok");
    until(cx, handle, "删了", |window, cx| {
        closed(window, cx) && label(window, "mem-none") == "暂无归档"
    })
    .await;
    assert_eq!(book(&ui, &repo).items.len(), 1);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 整理_查看结果_撤销_搜索连归档的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let fakes = Fakes::new(&ui);
    let ops = json!([
        { "op": "edit", "name": "load", "type": "project", "description": "压测用 32 个协程",
          "text": "Text of load", "why": "数目变了" },
        { "op": "archive", "name": "old", "why": "已完成" },
    ]);
    fakes.mode(json!({ "answer": ops.to_string() }));
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    filled(
        &ui,
        &repo,
        &[("load", "压测用 64 个协程"), ("old", "2.0 的迁移")],
    );
    open(cx, handle, &ws);
    until(cx, handle, "两条，能整理", |window, _| {
        label(window, ("mem-line", 0usize)).starts_with("2 条记忆")
            && ready(window, ("mem-tidy", 0usize))
    })
    .await;

    // 用的模型：先沿用一次性问答的；另选一家、一个模型，再换回沿用
    let using = |ui: &Ui| {
        let shelf: Shelf = api(ui, method::LIST, json!({}));
        shelf.setup.model.map(|own| (own.program, own.model))
    };
    until(cx, handle, "读到用什么写", |window, _| {
        ready(window, "mem-model")
    })
    .await;
    click(cx, handle, "mem-model");
    until(cx, handle, "沿用着", |window, _| {
        (window.try_find("ai-follow")).is_some_and(|one| one.selected() == Some(true))
    })
    .await;
    tap(cx, handle, "ai-seat", "codex").await;
    tap(cx, handle, "ai-model", "M 3").await;
    until(cx, handle, "另选的存在主机上", |window, _| {
        label(window, "mem-model").contains("m-3")
            && using(&ui) == Some(("codex".into(), "m-3".into()))
    })
    .await;
    click(cx, handle, "ai-follow");
    until(cx, handle, "又沿用了", |_, _| using(&ui).is_none()).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "弹层关上了", |window, _| {
        !shown(window, "ai-pick")
    })
    .await;

    // 没有新会话：只有「仅现有记忆」
    click(cx, handle, ("mem-tidy", 0usize));
    until(cx, handle, "整理的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        assert!(shown(window, ("mem-scope", 0usize)) && !shown(window, ("mem-scope", 1usize)));
    });
    click(cx, handle, "ok");
    until(
        cx,
        handle,
        "整理完，给「查看结果」",
        |window, cx| closed(window, cx) && ready(window, ("mem-news", 0usize)),
    )
    .await;
    assert_eq!(book(&ui, &repo).place.count, 1);

    // 逐条写着做了什么，点开看前后对比；撤销一条，再全部撤销
    click(cx, handle, ("mem-news", 0usize));
    until(cx, handle, "结果的框", settled("mem-tidied-done")).await;
    until(cx, handle, "改了两处", |window, _| {
        label(window, "mem-tidied-line").starts_with("修改 1 · 归档 1 · 索引 ")
            && label(window, ("mem-step-open", 0usize)) == "压测用 32 个协程"
    })
    .await;
    click(cx, handle, ("mem-step-open", 0usize));
    until(cx, handle, "前后对比", |window, _| {
        label(window, ("mem-step-diff", 0usize)) == "+1 −1"
    })
    .await;
    click(cx, handle, ("mem-undo", 1usize));
    until(cx, handle, "撤销了归档", |window, _| {
        label(window, ("mem-step-state", 1usize)) == "已撤销"
    })
    .await;
    assert_eq!(book(&ui, &repo).place.count, 2);
    click(cx, handle, "mem-undo-all");
    until(cx, handle, "都撤销了", |window, _| {
        label(window, ("mem-step-state", 0usize)) == "已撤销" && !ready(window, "mem-undo-all")
    })
    .await;
    click(cx, handle, "mem-tidied-done");
    shut(cx, handle, "mem-tidied-done").await;
    until(
        cx,
        handle,
        "看过了，不再给「查看结果」",
        |window, _| !shown(window, ("mem-news", 0usize)),
    )
    .await;

    // 搜索连归档的一起
    let key = book(&ui, &repo).place.key;
    let change = Change {
        key,
        names: vec!["old".into()],
        act: Act::Archive,
    };
    let _: Shelf = api(&ui, method::CHANGE, json!(change));
    click(cx, handle, ("mem-row", 0usize));
    until(cx, handle, "只列使用中的", |window, _| {
        items(window) == ["压测用 64 个协程"]
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "搜索", cx);
        window.input("迁移", cx);
    });
    until(cx, handle, "搜到归档的，写着", |window, _| {
        items(window) == ["2.0 的迁移"] && label(window, ("mem-item-mark", 0usize)) == "已归档"
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 右侧栏_没开的先确认再开_开了点开看(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "seat");
    super::side::prepare(&ui);
    let (handle, ws) = open_changes(&ui, super::side::settings(), &repo, cx).await;
    let id = super::side::talk(&ui, handle, &ws, &repo, cx).await;
    until(cx, handle, "写着没开启", |window, _| {
        label(window, "details-memory") == "记忆 未开启"
    })
    .await;
    click(cx, handle, "details-memory");
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(!book(&ui, &repo).place.on);
    click(cx, handle, "ok");
    until(cx, handle, "开了", |window, cx| {
        closed(window, cx) && label(window, "details-memory") == "记忆 0"
    })
    .await;
    filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    until(cx, handle, "别处写了，个数跟着变", |window, _| {
        label(window, "details-memory") == "记忆 1"
    })
    .await;
    click(cx, handle, "details-memory");
    until(cx, handle, "点开的框", settled("mem-manage")).await;
    until(cx, handle, "看得到这一条", |window, _| {
        items(window) == ["压测用 64 个协程"]
            && shown(window, "mem-edit")
            && ready(window, "mem-dialog-tidy")
    })
    .await;
    // 从会话里点开的，整理时能只看它
    click(cx, handle, "mem-dialog-tidy");
    until(cx, handle, "整理的框", |window, _| {
        shown(window, ("mem-scope", 1usize)) && find_label(window, "此会话").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    shut(cx, handle, "ok").await;
    // 到管理页，停在这个项目
    in_window(cx, handle, |window, cx| click_top(window, "mem-manage", cx));
    shut(cx, handle, "mem-manage").await;
    until(cx, handle, "管理页", |window, _| {
        shown(window, "mem-new") && items(window).len() == 1
    })
    .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 要先同意写配置文件的程序_允许以后不再提(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    ui.var("FR_TEST_NO_BUILTIN", "*,!antigravity-agent");
    with_programs(&mut ui, &["agy"]);
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    open(cx, handle, &ws);
    let row = ("mem-pending", 0usize);
    until(
        cx,
        handle,
        "读到了，没有项目开着不提",
        |window, _| shown(window, ("mem-row", 0usize)) && !shown(window, row),
    )
    .await;
    filled(&ui, &repo, &[]);
    until(cx, handle, "写着哪家、哪个文件", |window, _| {
        label(window, row)
            == "Antigravity 尚不能使用记忆：需要写入 ~/.gemini/config/mcp_config.json"
    })
    .await;
    let file = ui.dir.join("home/.gemini/config/mcp_config.json");
    click(cx, handle, ("mem-allow", 0usize));
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(!file.exists(), "还没同意");
    click(cx, handle, "ok");
    until(cx, handle, "不再提了", |window, cx| {
        closed(window, cx) && !shown(window, row) && file.is_file()
    })
    .await;
    ui.finish(cx);
}
