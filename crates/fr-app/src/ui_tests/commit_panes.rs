//! 所有提交：提交在上、详情在下。三个标签、清单和改动互相跟着、拖动分高、放大收起、几千个文件。

use gpui_kit::{ElementId, Window, point};

use super::*;
use crate::testkit::until;

/// 一共几行、改了哪几行的文件。
fn text(lines: usize, changed: &[usize]) -> String {
    let line = |at: usize| match changed.contains(&at) {
        true => format!("改过的第 {at} 行\n"),
        false => format!("第 {at} 行\n"),
    };
    (1..=lines).map(line).collect()
}

/// 两个提交：第二个改两个长文件、一个短的，删掉一个目录。
fn prepare(ui: &Ui) -> PathBuf {
    let repo = ui.git_repo("panes", &[]);
    let write = |path: &str, text: String| {
        let path = repo.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("src/first.rs", text(300, &[]));
    write("src/second.rs", text(300, &[]));
    write("old/one.rs", text(4, &[]));
    write("old/two.rs", text(3, &[]));
    write("zoo.md", text(3, &[]));
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "头一个"]);
    write("src/first.rs", text(300, &[5, 60, 120, 180, 240]));
    write("src/second.rs", text(300, &[100, 200]));
    write("zoo.md", text(3, &[2]));
    std::fs::remove_dir_all(repo.join("old")).unwrap();
    git(&repo, &["add", "-A"]);
    let message = [
        "commit",
        "-q",
        "-m",
        "改几处",
        "-m",
        "正文第一行\n正文第二行",
    ];
    git(&repo, &message);
    repo
}

/// 打开仓库的所有提交，选中说明是 `subject` 的那个，等它的改动读好。
async fn open(
    ui: &Ui,
    repo: &Path,
    subject: &str,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<fr_ui::app_state::AppState>) {
    let mut settings = Ui::settings();
    settings.file_tree = true;
    let (handle, ws, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    until(cx, handle, "左栏的「所有提交」", |window, _| {
        crate::testkit::find_label(window, "所有提交").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "所有提交", cx));
    until(cx, handle, "提交列表", |window, _| {
        crate::testkit::find_label(window, subject).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, subject, cx));
    until(cx, handle, "改动读好了", |window, _| {
        shown(window, ("changed-dir", 0usize)) && shown(window, "diff-next-change")
    })
    .await;
    (handle, app)
}

/// 清单里点亮的那一行（目录或文件）的路径。
fn picked(window: &Window) -> String {
    let rows = window.elements().into_iter();
    rows.filter(|one| one.visible() && one.selected() == Some(true))
        .filter(|one| matches!(one.path().last(), Some(ElementId::NamedInteger(name, _)) if name.starts_with("changed-")))
        .filter_map(|one| one.label().map(str::to_string))
        .collect::<Vec<_>>()
        .join("、")
}

/// 清单里写着 `path` 的那一行。
fn row(window: &Window, path: &str) -> Option<gpui_kit::Point<gpui_kit::Pixels>> {
    let rows = window.elements().into_iter();
    rows.filter(|one| one.visible() && one.label() == Some(path))
        .find(|one| matches!(one.path().last(), Some(ElementId::NamedInteger(name, _)) if name.starts_with("changed-")))
        .map(|one| one.bounds().center())
}

fn click_row(window: &mut Window, path: &str, cx: &mut gpui_kit::App) {
    let at = row(window, path).unwrap_or_else(|| panic!("清单里没有 {path}"));
    crate::testkit::press(window, at, gpui_kit::MouseButton::Left, cx);
}

#[gpui_kit::test]
async fn 提交详情_清单和改动互相跟着_提交页点文件跳过去(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = prepare(&ui);
    let (handle, _) = open(&ui, &repo, "改几处", cx).await;
    // 一开始看着第一个文件；目录里全是删除的写出来
    in_window(cx, handle, |window, _| {
        assert_eq!(picked(window), "old/one.rs");
        assert!(row(window, "old").is_some() && row(window, "src").is_some());
    });
    // 点一个文件，选中它；下一处改动走到后面的文件，选中跟着换
    in_window(cx, handle, |window, cx| {
        click_row(window, "src/first.rs", cx)
    });
    let now = |path: &'static str| {
        move |window: &mut Window, _: &mut gpui_kit::App| picked(window) == path
    };
    until(cx, handle, "选中第一个", now("src/first.rs")).await;
    for _ in 0..5 {
        in_window(cx, handle, |window, cx| {
            window.click("diff-next-change", cx)
        });
        assert_eq!(
            in_window(cx, handle, |window, _| picked(window)),
            "src/first.rs"
        );
    }
    in_window(cx, handle, |window, cx| {
        window.click("diff-next-change", cx)
    });
    until(cx, handle, "走到第二个", now("src/second.rs")).await;
    in_window(cx, handle, |window, cx| {
        window.click("diff-prev-change", cx)
    });
    until(cx, handle, "走回第一个", now("src/first.rs")).await;
    // 最后一个文件后面不够一屏，滚不到顶上：选中的还是它
    in_window(cx, handle, |window, cx| click_row(window, "zoo.md", cx));
    for _ in 0..4 {
        in_window(cx, handle, |window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }
    assert_eq!(in_window(cx, handle, |window, _| picked(window)), "zoo.md");
    // 收着的目录里有看着的文件：点亮目录
    in_window(cx, handle, |window, cx| {
        click_row(window, "src/second.rs", cx)
    });
    until(cx, handle, "选中第二个", now("src/second.rs")).await;
    in_window(cx, handle, |window, cx| click_row(window, "src", cx));
    until(cx, handle, "点亮目录", now("src")).await;

    // 「提交」：说明、清单；点文件回到「改动」
    in_window(cx, handle, |window, cx| window.click("details-said", cx));
    until(cx, handle, "提交页", |window, _| {
        !shown(window, "diff-next-change")
            && shown(window, "commit-branch")
            && row(window, "zoo.md").is_some()
    })
    .await;
    assert_eq!(in_window(cx, handle, |window, _| picked(window)), "");
    in_window(cx, handle, |window, cx| click_row(window, "zoo.md", cx));
    until(cx, handle, "回到改动", |window, _| {
        shown(window, "diff-next-change") && picked(window) == "zoo.md"
    })
    .await;

    // 「全部文件」：点开一个，右边是内容，树还在，没有返回
    in_window(cx, handle, |window, cx| {
        window.click("details-files-all", cx)
    });
    until(cx, handle, "全部文件", |window, _| {
        shown(window, ("tree-file", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("tree-file", 1usize), cx)
    });
    until(cx, handle, "文件内容", |window, _| {
        shown(window, "tree-preview-save")
            && !shown(window, "tree-preview-close")
            && shown(window, ("tree-file", 1usize))
    })
    .await;
    // 打开目录里的一个，再把目录收起：点亮目录
    let dir = ("tree-dir", 0usize);
    let on = |window: &Window, id: (&'static str, usize)| {
        (window.elements().iter()).any(|one| {
            one.path().last() == Some(&ElementId::from(id)) && one.selected() == Some(true)
        })
    };
    in_window(cx, handle, |window, cx| window.click(dir, cx));
    until(cx, handle, "打开目录", |window, _| {
        shown(window, ("tree-file", 1usize)) && !on(window, ("tree-file", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("tree-file", 1usize), cx)
    });
    until(cx, handle, "点亮文件", |window, _| {
        on(window, ("tree-file", 1usize)) && !on(window, dir)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(dir, cx));
    until(cx, handle, "目录收起后点亮", |window, _| {
        on(window, dir)
    })
    .await;
    // 换一个提交，标签照旧
    in_window(cx, handle, |window, cx| click_label(window, "头一个", cx));
    until(cx, handle, "换了提交", |window, _| {
        !shown(window, "tree-preview-save") && shown(window, ("tree-file", 2usize))
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 提交列表和详情_拖动分高_放大收起_键盘换提交(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = prepare(&ui);
    let (handle, app) = open(&ui, &repo, "改几处", cx).await;
    let area = in_window(cx, handle, |window, _| {
        window.find("history-panes").bounds()
    });
    let bar = |window: &Window| window.find("details-bar").bounds().center();
    // 一开始各占一半
    in_window(cx, handle, |window, _| {
        assert!(
            (f32::from(bar(window).y - area.center().y)).abs() < 2.,
            "{:?} {area:?}",
            bar(window)
        );
    });
    // 往上拖一截，记下来
    in_window(cx, handle, |window, cx| {
        let from = bar(window);
        window.drag(from, from - point(px(0.), px(120.)), cx);
        window.render_frame(cx);
        assert!((f32::from(area.center().y - bar(window).y) - 120.).abs() < 2.);
    });
    let share =
        |cx: &mut TestAppContext| cx.update(|cx| app.read(cx).settings.layout.details_share);
    let was = share(cx).expect("拖过要记着");
    assert!(was > 0.6);
    // 拖到顶上：详情占满，上面剩一条；比例不变
    in_window(cx, handle, |window, cx| {
        let from = bar(window);
        window.drag(from, point(from.x, area.top() + px(20.)), cx);
        window.render_frame(cx);
        assert!(shown(window, "commit-strip") && !shown(window, "details-bar"));
        assert!(shown(window, "diff-next-change"));
    });
    assert_eq!(share(cx), Some(was));
    // 键盘换到下一个提交；点那一条回到上下两半，还是拖过的大小
    in_window(cx, handle, |window, cx| window.press("down", cx));
    until(cx, handle, "换到头一个提交", |window, _| {
        row(window, "zoo.md").is_some()
            && picked(window) == "old/one.rs"
            && crate::testkit::find_label(window, "头一个").is_none()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("strip-prev", cx);
        window.render_frame(cx);
        assert!(shown(window, "commit-strip"), "点箭头不该还原");
        window.click("commit-strip", cx);
        window.render_frame(cx);
        assert!(!shown(window, "commit-strip"));
        assert!((f32::from(area.center().y - bar(window).y) - 120.).abs() < 2.);
    });
    // 拖到底下：列表占满，点那一条打开
    in_window(cx, handle, |window, cx| {
        let from = bar(window);
        window.drag(from, point(from.x, area.bottom() - px(20.)), cx);
        window.render_frame(cx);
        assert!(shown(window, "details-strip") && !shown(window, "details-said"));
        window.click("details-strip", cx);
        window.render_frame(cx);
        assert!(shown(window, "details-said") && !shown(window, "details-strip"));
    });
    // 按钮：放大、恢复、收起
    in_window(cx, handle, |window, cx| {
        window.click("details-zoom", cx);
        window.render_frame(cx);
        assert!(shown(window, "commit-strip"));
        window.click("details-zoom", cx);
        window.render_frame(cx);
        assert!(shown(window, "details-bar"));
        window.click("details-shut", cx);
        window.render_frame(cx);
        assert!(shown(window, "details-strip"));
        window.click("details-open", cx);
        window.render_frame(cx);
        assert!(shown(window, "details-bar"));
        // 双击横条：各占一半
        window.double_click("details-bar", cx);
        window.render_frame(cx);
        assert!((f32::from(bar(window).y - area.center().y)).abs() < 2.);
    });
    assert_eq!(share(cx), None);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 改了几千个文件的提交_目录先收着_只画看得见的(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("many", &[]);
    // 头一个提交里有 2000 个文件，第二个全删掉：都不落到磁盘上
    let mut feed = String::from("blob\nmark :1\ndata 9\n一行字\n");
    let who = "committer Test <test@example.com> 1700000000 +0000\n";
    feed += &format!("commit refs/heads/main\nmark :2\n{who}data 3\n多\n");
    for at in 0..2000 {
        feed += &format!("M 100644 :1 plugins/p{}/f{at:04}.rs\n", at % 20);
    }
    feed += &format!("\ncommit refs/heads/main\n{who}data 6\n删了\nfrom :2\nD plugins\n");
    // 内容和删掉的不一样，不然算改名
    feed += "M 100644 inline README.md\ndata 13\n一份说明\n\n";
    let from = ui.dir.join("feed.txt");
    std::fs::write(&from, feed).unwrap();
    let done = std::process::Command::new("git")
        .args(["fast-import", "--quiet", "--force"])
        .stdin(std::fs::File::open(&from).unwrap())
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(done.success());
    git(&repo, &["reset", "-q", "--hard"]);
    let (handle, _) = open(&ui, &repo, "删了", cx).await;
    let rows = |window: &Window| {
        let all = window.elements().into_iter();
        all.filter(|one| matches!(one.path().last(), Some(ElementId::NamedInteger(name, _)) if name.starts_with("changed-")))
            .count()
    };
    // 目录收着：一行目录，一行 README
    in_window(cx, handle, |window, _| assert_eq!(rows(window), 2));
    // 展开目录：20 个子目录还收着；再展开一个，只画看得见的
    in_window(cx, handle, |window, cx| click_row(window, "plugins", cx));
    until(cx, handle, "展开了", |window, _| {
        row(window, "plugins/p0").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_row(window, "plugins/p0", cx));
    until(cx, handle, "展开了子目录", |window, _| {
        row(window, "plugins/p0/f0000.rs").is_some()
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(rows(window) < 60, "{}", rows(window))
    });
    // 过滤到一个，点它
    in_window(cx, handle, |window, cx| {
        click_label(window, "过滤文件…", cx)
    });
    in_window(cx, handle, |window, cx| window.input("f1999", cx));
    until(cx, handle, "过滤出来", |window, _| {
        row(window, "plugins/p19/f1999.rs").is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_row(window, "plugins/p19/f1999.rs", cx)
    });
    until(cx, handle, "选中它", |window, _| {
        picked(window) == "plugins/p19/f1999.rs"
    })
    .await;
    ui.finish(cx);
}
