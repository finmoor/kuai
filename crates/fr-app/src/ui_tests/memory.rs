//! 「设置 › 记忆」：总开关（导入 Claude Code 已有的）、使用范围的名单，与其他项目共用；新建、编辑（没保存先问，别处改过
//! 的不盖），置顶、归档、删除，搜索；整理、看结果、撤销；会话右侧栏里开启、点开。
//!
//! 整理用的 AI 程序是替身（[`Fakes`]）；Claude Code 自己的记忆、聊过的会话在测试的主目录里（[`Ui::own_home`]）。

use fr_core::memory::{Act, Book, Change, Kind, Range, Save, Shelf, Switch, method};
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

fn shelf(ui: &Ui) -> Shelf {
    api(ui, method::LIST, json!({}))
}

/// 不经界面开启，写进去几条。
pub(super) fn filled(ui: &Ui, repo: &Path, notes: &[(&str, &str)]) {
    let dir = repo.to_string_lossy().into_owned();
    let on = Switch {
        on: Some(true),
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

/// 使用中的各条，照名称排。
fn items_of(book: &Book) -> Vec<&str> {
    let live = book.items.iter().filter(|one| !one.archived);
    let mut names: Vec<_> = live.map(|one| &*one.name).collect();
    names.sort_unstable();
    names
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

    // Claude Code 已经有了：开的时候默认一起导入
    let row = ("mem-row", 0usize);
    until(cx, handle, "只有总开关", |window, _| {
        ready(window, "mem-main") && !shown(window, "mem-names") && !shown(window, row)
    })
    .await;
    click(cx, handle, "mem-main");
    until(cx, handle, "开启的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        assert_eq!(
            label(window, "mem-take"),
            "导入 Claude Code 已有的记忆：1 个项目，共 1 条"
        );
    });
    assert!(!shelf(&ui).on, "还没答应");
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

    // 「⋯」里置顶；归档，在「已归档」里删除：先确认
    until(cx, handle, "框都收起来了", |window, cx| {
        closed(window, cx) && ready(window, "mem-note-more")
    })
    .await;
    click(cx, handle, "mem-note-more");
    until(cx, handle, "菜单", settled("mem-pin")).await;
    click(cx, handle, "mem-pin");
    until(cx, handle, "置顶了", |_, _| {
        let items = book(&ui, &repo).items;
        items
            .iter()
            .any(|item| item.pinned && item.about == "先跑 Linux")
    })
    .await;
    until(cx, handle, "菜单收了", |window, _| {
        window.find_all("mem-pin").is_empty()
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
async fn 整理_看进度_查看结果_撤销_搜索连归档的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let fakes = Fakes::new(&ui);
    let ops = json!([
        { "op": "edit", "name": "load", "type": "project", "description": "压测用 32 个协程",
          "text": "Text of load", "why": "数目变了" },
        { "op": "archive", "name": "old", "why": "已完成" },
    ])
    .to_string();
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
    let using = |ui: &Ui| shelf(ui).setup.model.map(|own| (own.program, own.model));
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

    // 没有新会话，只精简现有的，不用选范围。开始以后接着看进度，写完的一处已经列着
    let half = json!({ "part": ops[..ops.find("},").unwrap() + 4] });
    fakes.mode(half.clone());
    click(cx, handle, ("mem-tidy", 0usize));
    until(cx, handle, "整理的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, "mem-lead"), "精简现有的 2 条记忆");
        assert!(!shown(window, ("mem-scope", 0usize)));
    });
    click(cx, handle, "ok");
    until(cx, handle, "写出了一处", |window, _| {
        label(window, ("mem-part", 0usize)) == "2 条记忆"
            && label(window, ("mem-part-said", 0usize)).starts_with("正在写第 2 处 · 0:")
            && label(window, ("mem-op", 0usize)) == "修改 压测用 32 个协程"
            && label(window, "mem-run-about").contains(" · 已用 ")
    })
    .await;
    // 收起来照样在做，列表上写着；点「查看进度」又看到
    until(cx, handle, "「在后台继续」", settled("mem-run-hide")).await;
    click(cx, handle, "mem-run-hide");
    shut(cx, handle, "mem-run-hide").await;
    until(cx, handle, "列表上写着整理到哪了", |window, _| {
        label(window, ("mem-run", 0usize)) == "正在整理… 1/1"
            && ready(window, ("mem-progress", 0usize))
    })
    .await;
    assert_eq!(book(&ui, &repo).place.count, 2, "还没做完的不存");
    click(cx, handle, ("mem-progress", 0usize));
    until(cx, handle, "进度的框", settled("mem-run-hide")).await;

    // 做完了同一个框换成结果：逐条写着做了什么，点开看前后对比；撤销一条，再全部撤销
    fakes.mode(json!({ "answer": ops }));
    until(cx, handle, "结果的框", settled("mem-tidied-done")).await;
    assert_eq!(book(&ui, &repo).place.count, 1);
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

    // 取消的马上停，什么都没存下：框跟着关上
    fakes.mode(half);
    click(cx, handle, ("mem-tidy", 0usize));
    until(cx, handle, "又是整理的框", settled("ok")).await;
    click(cx, handle, "ok");
    until(cx, handle, "又写出了一处", |window, _| {
        shown(window, ("mem-op", 0usize))
    })
    .await;
    until(cx, handle, "「取消整理」", settled("mem-run-stop")).await;
    click(cx, handle, "mem-run-stop");
    shut(cx, handle, "mem-run-stop").await;
    until(cx, handle, "又能整理", |window, _| {
        ready(window, ("mem-tidy", 0usize))
            && !shown(window, ("mem-trouble", 0usize))
            && !shown(window, "mem-tidied-done")
    })
    .await;
    assert_eq!(items_of(&book(&ui, &repo)), ["load", "old"]);

    // 搜索连归档的一起
    let key = book(&ui, &repo).place.key;
    let change = Change {
        key,
        names: vec!["old".into()],
        act: Act::Archive,
        ..Change::default()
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

/// 在 `repo` 里聊过的一个长会话：一批只放得下两个。
fn long_talk(ui: &Ui, repo: &Path, nth: usize) {
    let id = format!("00000000-0000-4000-8000-00000000000{nth}");
    let (mut rows, mut parent) = (String::new(), Value::Null);
    for round in 0..14 {
        let text = format!("会话 {nth}，第 {round} 轮 {}", "word ".repeat(390));
        for (kind, text) in [("user", text), ("assistant", "ok".into())] {
            let uuid = format!("{kind}{round}");
            let message = json!({ "role": kind, "content": [{ "type": "text", "text": text }] });
            let row = json!({ "type": kind, "uuid": uuid, "parentUuid": parent, "cwd": repo,
                "version": "2.1.353", "sessionId": id, "message": message });
            rows += &format!("{row}\n");
            parent = uuid.into();
        }
    }
    let dir = super::side::project(&ui.dir.join("home").join(".claude"), repo);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.jsonl")), rows).unwrap();
}

#[gpui_kit::test]
async fn 整理到一半没成_做完的存着_接着整理剩下的(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let fakes = Fakes::new(&ui);
    let repo = changed_repo(&ui, "mochi");
    for nth in 1..=3 {
        long_talk(&ui, &repo, nth);
    }
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    open(cx, handle, &ws);
    until(cx, handle, "三个会话没整理", |window, _| {
        label(window, ("mem-talks", 0usize)) == "3 个会话未整理"
            && ready(window, ("mem-tidy", 0usize))
    })
    .await;

    // 两批会话，再通看一遍：头一批在做、开着，后面的等着、收着
    let ops = json!([{ "op": "add", "name": "pool", "type": "project",
        "description": "连接池上限 20", "text": "数据库只允许 25 个连接" }])
    .to_string();
    fakes.mode(json!({ "part": ops[..8] }));
    click(cx, handle, ("mem-tidy", 0usize));
    until(cx, handle, "整理的框", settled("ok")).await;
    click(cx, handle, "ok");
    until(cx, handle, "三批", |window, _| {
        label(window, ("mem-part-said", 0usize)).starts_with("正在写第 1 处 · ")
            && label(window, ("mem-part-said", 1usize)) == "等待中"
            && label(window, ("mem-part", 2usize)) == "1 条记忆"
    })
    .await;
    // 头一批做完存着，第二批没登录
    fakes.mode(json!({ "answer": ops, "login": true }));
    until(cx, handle, "停在半路", settled("mem-tidied-again")).await;
    let why = "第 2 批，Claude Code 未登录。已完成的 1 批已保存。";
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, "mem-tidied-trouble"), why);
        assert_eq!(label(window, ("mem-step-open", 0usize)), "连接池上限 20");
        assert_eq!(label(window, "mem-tidied-again"), "继续整理…");
    });
    assert_eq!(items_of(&book(&ui, &repo)), ["load", "pool"]);

    // 关上再点开这个项目：上面一条写着原因，接着整理的是剩下的一个
    click(cx, handle, "mem-tidied-done");
    shut(cx, handle, "mem-tidied-done").await;
    click(cx, handle, ("mem-row", 0usize));
    fakes.mode(json!({ "answer": "[]" }));
    until(cx, handle, "「继续整理…」", |window, _| {
        ready(window, "mem-pane-again") && label(window, "mem-pane-again") == "继续整理…"
    })
    .await;
    in_window(cx, handle, |window, _| {
        let why = format!("整理未完成：{why}");
        assert_eq!(label(window, "mem-pane-trouble"), why, "看过了也写着");
    });
    click(cx, handle, "mem-pane-again");
    until(cx, handle, "接着整理的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        let lead = label(window, "mem-lead");
        assert!(
            lead.starts_with("读取") && lead.ends_with("精简现有的 2 条记忆"),
            "{lead}"
        );
    });
    click(cx, handle, "ok");
    until(cx, handle, "这一次没有改动", |window, _| {
        label(window, "mem-tidied-line").starts_with("没有改动 · ")
            && ready(window, "mem-tidied-done")
    })
    .await;
    until(cx, handle, "「完成」", settled("mem-tidied-done")).await;
    click(cx, handle, "mem-tidied-done");
    until(cx, handle, "都整理过了", |window, _| {
        !shown(window, "mem-pane-trouble") && !shown(window, "mem-pane-run")
    })
    .await;
    let place = book(&ui, &repo).place;
    assert_eq!((place.talks, place.trouble), (0, String::new()));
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
    until(cx, handle, "开启的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "mem-take"), "没有能导入的");
    });
    assert!(!shelf(&ui).on);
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

/// 仓库里嵌着另一个仓库，AI 干活时 `cd` 了进去：那里是另一个项目，空的。写的记忆、记了几条、「恢复会话」列哪些，都还是
/// 会话启动时那个目录的。
#[gpui_kit::test]
async fn 进了嵌着的仓库_记忆和恢复会话还是原来的项目(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "outer");
    let docs = repo.join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    git(&docs, &["init", "-q"]);
    let config = super::side::prepare(&ui);
    super::side::old_talk(&config, &repo, "限流换令牌桶");
    filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    let (handle, ws) = open_changes(&ui, super::side::settings(), &repo, cx).await;
    let id = super::side::talk(&ui, handle, &ws, &repo, cx).await;

    // 它写进 Kuai 给它的那份目录，刚写完就点开
    let notes = PathBuf::from(book(&ui, &repo).files);
    let file = notes.with_file_name("claude").join("tag-first.md");
    let text = "---\nname: tag-first\ndescription: 发版先打标签\nmetadata:\n  type: project\n---\n\n先打标签。\n";
    std::fs::write(&file, text).unwrap();
    let said = format!("cd {} touch {}", docs.display(), file.display());
    ui.kuai(&["session", "send", &id, &said]);
    let card = "已写入记忆 tag-first";
    until(cx, handle, "写了记忆的那一行", move |window, _| {
        find_label(window, card).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, card, cx));
    until(cx, handle, "点开的就是那一条", |window, _| {
        let on = window.try_find(("mem-item", 0usize));
        items(window) == ["发版先打标签", "压测用 64 个协程"]
            && on.is_some_and(|item| item.selected() == Some(true))
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    shut(cx, handle, "mem-manage").await;
    until(cx, handle, "右侧栏写着几条", |window, _| {
        label(window, "details-memory") == "记忆 2"
    })
    .await;

    // 已经删掉的说一声，不打开别的
    let all = book(&ui, &repo);
    let gone = Change {
        key: all.place.key.clone(),
        names: vec!["tag-first".into()],
        act: Act::Remove,
        ..Change::default()
    };
    let _: Shelf = api(&ui, method::CHANGE, json!(gone));
    in_window(cx, handle, |window, cx| {
        assert!(window.try_find("notification").is_none());
        click_label(window, card, cx);
    });
    until(cx, handle, "说一声没有了", |window, _| {
        window.try_find("notification").is_some()
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "mem-manage"));
    });

    let hint = "输入消息 · @ 文件 · / 命令";
    until(cx, handle, "输入框", move |window, _| {
        find_label(window, hint).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, hint, cx);
        window.input("/resume", cx);
        window.press("escape", cx);
        window.press("enter", cx);
    });
    until(
        cx,
        handle,
        "列的是启动时那个目录的",
        super::side::past_ready("限流换令牌桶"),
    )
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
    until(cx, handle, "读到了，没开着不提", |window, _| {
        ready(window, "mem-main") && !shown(window, row)
    })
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

/// 一个仓库，登记在主机上。
fn known(ui: &Ui, name: &str) -> PathBuf {
    let repo = changed_repo(ui, name);
    ui.kuai(&["repo", "add", &repo.to_string_lossy()]);
    repo
}

#[gpui_kit::test]
async fn 总开关和名单_排除的留着内容_换成仅所选(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let nori = known(&ui, "nori");
    filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    open(cx, handle, &ws);
    let (first, name) = (("mem-line", 0usize), ("name", 0usize));
    until(
        cx,
        handle,
        "有内容的一行，别的只写几个",
        |window, _| {
            label(window, ("mem-row", 0usize)) == "mochi"
                && !shown(window, ("mem-row", 1usize))
                && label(window, "mem-idle") == "另有 1 个项目暂无记忆"
                && label(window, "names-empty") == "没有排除的项目"
        },
    )
    .await;

    // 排除一个：内容还在，右边是「使用」
    click(cx, handle, "mem-names");
    until(cx, handle, "列着两个", |window, _| {
        label(window, ("repo-row", 1usize)) == "nori"
    })
    .await;
    until(cx, handle, "开好了", settled("repo-done")).await;
    click(cx, handle, ("repo-row", 0usize));
    until(cx, handle, "勾了就存", |_, _| {
        shelf(&ui).skip.len() == 1
    })
    .await;
    click(cx, handle, "repo-done");
    until(cx, handle, "写着已排除", |window, _| {
        !shown(window, "repo-pick")
            && label(window, name) == "mochi"
            && label(window, first) == "已排除，内容保留"
            && ready(window, ("mem-use", 0usize))
    })
    .await;
    assert_eq!(book(&ui, &repo).place.count, 1);
    click(cx, handle, ("mem-use", 0usize));
    until(cx, handle, "又用上了", |window, _| {
        !shown(window, name) && label(window, first).starts_with("1 条记忆")
    })
    .await;

    // 仅所选项目：有内容的先选着；小牌点叉去掉的不再用
    click(cx, handle, ("mem-range", 1usize));
    until(cx, handle, "先选着有内容的", |window, _| {
        label(window, name) == "mochi" && label(window, "mem-names") == "选择项目…"
    })
    .await;
    click(cx, handle, ("name-drop", 0usize));
    until(cx, handle, "一个没选", |window, _| {
        label(window, "names-empty") == "未选择项目" && label(window, first) == "未选择，内容保留"
    })
    .await;
    click(cx, handle, "mem-names");
    until(cx, handle, "开好了", settled("repo-done")).await;
    click(cx, handle, ("repo-row", 1usize));
    until(cx, handle, "选了一个", |_, _| {
        shelf(&ui).picked.len() == 1
    })
    .await;
    click(cx, handle, "repo-done");
    until(cx, handle, "小牌", |window, _| {
        !shown(window, "repo-pick") && label(window, name) == "nori"
    })
    .await;
    assert!(book(&ui, &nori).place.on && !book(&ui, &repo).place.on);
    click(cx, handle, ("name-drop", 0usize));
    until(cx, handle, "去掉了", |window, _| {
        !shown(window, name) && shelf(&ui).picked.is_empty()
    })
    .await;
    assert_eq!(shelf(&ui).range, Range::Picked);

    // 关：先确认；内容留着，只剩总开关
    click(cx, handle, "mem-main");
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(shelf(&ui).on, "还没答应");
    click(cx, handle, "ok");
    until(cx, handle, "关了", |window, cx| {
        closed(window, cx) && !shown(window, "mem-names") && !shown(window, ("mem-row", 0usize))
    })
    .await;
    assert_eq!(book(&ui, &repo).place.count, 1);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 与其他项目共用_说清会怎样_存了合成一份(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let nori = known(&ui, "nori");
    filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    open(cx, handle, &ws);
    until(cx, handle, "「⋯」", |window, _| {
        ready(window, ("mem-row-more", 0usize))
    })
    .await;
    click(cx, handle, ("mem-row-more", 0usize));
    until(cx, handle, "菜单", settled("mem-share")).await;
    click(cx, handle, "mem-share");
    until(cx, handle, "共用的框", settled("ok")).await;
    in_window(cx, handle, |window, _| {
        assert!(!ready(window, "ok"), "没改不能存");
        assert_eq!(label(window, ("repo-row", 0usize)), "nori");
    });
    click(cx, handle, ("repo-row", 0usize));
    until(cx, handle, "说清会合并", |window, _| {
        label(window, "mem-sharing") == "与所选的 1 个项目合并，在各主机间同步。"
            && ready(window, "ok")
    })
    .await;
    assert_eq!(book(&ui, &nori).place.count, 0, "还没存");
    click(cx, handle, "ok");
    until(cx, handle, "那边也看得到了", |window, cx| {
        closed(window, cx) && book(&ui, &nori).place.count == 1
    })
    .await;
    ui.finish(cx);
}
