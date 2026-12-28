//! 看改动时插件能预览的文件比两版的预览：本地修改、提交详情、比较三处。表格比格子，别的比转出来的文字，
//! 本来就是文字的和普通的改动来回切。用的是随仓库的 office。

use std::io::Write as _;
use std::path::Path;

use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext, Window};

use super::{
    FIRST_FILE, Ui, WAIT, click_label, dump, find_in, git, in_window, open_changes, ready, shown,
};

const PREVIEW: &str = "preview-side";
const SOURCE: &str = "source-side";

fn label(window: &Window, id: impl Into<ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 并排的第 `half` 张表里的一格。
fn cell(window: &Window, half: usize, id: &'static str) -> Option<String> {
    let table = ElementId::from(("diff-table", half));
    let cells = window.find_all(id).into_iter();
    (cells.filter(|cell| cell.path().contains(&table)))
        .find_map(|cell| cell.label().map(|label| label.to_string()))
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) {
    in_window(cx, handle, |window, cx| window.click(id, cx));
}

/// 选中的那一格：在哪，旧值，新值。
fn picked(cx: &mut TestAppContext, handle: AnyWindowHandle) -> [String; 3] {
    in_window(cx, handle, |window, _| {
        ["diff-values", "diff-value-old", "diff-value-new"].map(|id| label(window, id))
    })
}

fn pack(path: &Path, files: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// 一个表格文件：每张表的名字，和一行行的字。
fn workbook(path: &Path, sheets: &[(&str, &[&[&str]])]) {
    let (mut names, mut links, mut parts) = (String::new(), String::new(), Vec::new());
    for (at, (name, rows)) in sheets.iter().enumerate() {
        let n = at + 1;
        names.push_str(&format!(r#"<sheet name="{name}" r:id="rId{n}"/>"#));
        links.push_str(&format!(
            r#"<Relationship Id="rId{n}" Target="worksheets/sheet{n}.xml"/>"#
        ));
        let rows = rows.iter().enumerate().map(|(row, cells)| {
            let cells = cells.iter().enumerate().map(|(col, text)| {
                let at = format!("{}{}", (b'A' + col as u8) as char, row + 1);
                match text.parse::<f64>() {
                    Ok(_) => format!(r#"<c r="{at}"><v>{text}</v></c>"#),
                    Err(_) => {
                        format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#)
                    }
                }
            });
            format!(
                r#"<row r="{}">{}</row>"#,
                row + 1,
                cells.collect::<String>()
            )
        });
        let rows: String = rows.collect();
        let sheet = format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
        parts.push((format!("xl/worksheets/sheet{n}.xml"), sheet));
    }
    parts.push((
        "xl/workbook.xml".into(),
        format!(r#"<workbook xmlns:r="r"><sheets>{names}</sheets></workbook>"#),
    ));
    parts.push((
        "xl/_rels/workbook.xml.rels".into(),
        format!("<Relationships>{links}</Relationships>"),
    ));
    let parts: Vec<(&str, &str)> = parts
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    pack(path, &parts);
}

fn document(path: &Path, lines: &[&str]) {
    let lines = lines
        .iter()
        .map(|line| format!("<w:p><w:r><w:t>{line}</w:t></w:r></w:p>"));
    let body: String = lines.collect();
    let text = format!(r#"<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>"#);
    pack(path, &[("word/document.xml", &text)]);
}

/// 三列、三十行的 csv；`change` 改其中的行。
fn csv(change: impl Fn(usize) -> Option<String>) -> String {
    let mut text = "编号,名称,数量\n".to_string();
    for at in 1..=30 {
        text.push_str(&change(at).unwrap_or_else(|| format!("{at},项目{at},{}\n", at * 10)));
    }
    text
}

/// 一个提交过又改了的仓库：`days.csv`（第 15 行改了数量，末尾加了一行）、`list.xlsx`、`note.docx`。
fn changed(ui: &Ui, name: &str) -> std::path::PathBuf {
    let repo = ui.git_repo(name, &[]);
    std::fs::write(repo.join("days.csv"), csv(|_| None)).unwrap();
    workbook(
        &repo.join("list.xlsx"),
        &[
            ("说明", &[&["名称", "备注"], &["甲", "一"]]),
            ("价格", &[&["名称", "单价"], &["甲", "3"], &["乙", "4"]]),
        ],
    );
    document(&repo.join("note.docx"), &["第一段", "第二段"]);
    git(&repo, &["add", "--all"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let mut days = csv(|at| (at == 15).then(|| "15,项目15,155\n".into()));
    days.push_str("31,新项目,310\n");
    std::fs::write(repo.join("days.csv"), days).unwrap();
    workbook(
        &repo.join("list.xlsx"),
        &[
            ("说明", &[&["名称", "备注"], &["甲", "一"]]),
            ("价格", &[&["名称", "单价"], &["甲", "3"], &["乙", "5"]]),
            ("新表", &[&["名称"], &["丙"]]),
        ],
    );
    document(&repo.join("note.docx"), &["第一段", "改过的第二段"]);
    repo
}

#[gpui_kit::test]
async fn 本地修改里比表格_仅改动_跳到下一处_并排_查找_复制_切到文字(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = changed(&ui, "sheets");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").click(FIRST_FILE, cx)
    });
    // 没切过的先看表格；头一行是列名，不算表格的行
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, SOURCE) && cell(window, 0, "table-cell-14:4").is_some()
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert_eq!(cell(window, 0, "table-cell-14:4").unwrap(), "150 → 155");
        let said = label(window, "preview-diff-said");
        assert!(said.contains('1'), "{said}");
        // 单张没有名字的表，底下没有工作表
        assert!(!shown(window, ("sheet-tab", 0usize)));
        assert!(!shown(window, "diff-whole-file"));
    });

    // 仅改动：头上的一段折起来，点开只展开那一段
    click(cx, handle, "diff-rows-only");
    cx.wait_for(handle, WAIT, |window, _| dump(window).contains("diff-fold"))
        .await;
    let folds = |window: &Window| -> Vec<usize> {
        let folds = (0..40usize).filter(|at| shown(window, ("diff-fold", *at)));
        folds.collect()
    };
    let before = in_window(cx, handle, |window, _| folds(window));
    assert_eq!(before.len(), 2, "{before:?}");
    click(cx, handle, ("diff-fold", before[1]));
    cx.wait_for(handle, WAIT, |window, _| folds(window).len() == 1)
        .await;

    // 下一处：先是改了的那一格，再是新增的那一行，再绕回来
    click(cx, handle, "preview-diff-next");
    assert_eq!(picked(cx, handle), ["C16", "150", "155"]);
    click(cx, handle, "preview-diff-next");
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, "diff-values"), "A32");
        assert_eq!(label(window, "diff-value"), "31");
    });
    click(cx, handle, "preview-diff-next");
    assert_eq!(picked(cx, handle), ["C16", "150", "155"]);
    click(cx, handle, "preview-diff-prev");
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, "diff-values"), "A32")
    });
    click(cx, handle, "preview-diff-next");

    // 右键复制旧值、新值；按键走一格，Ctrl+C 复制新值
    for (item, text) in [("复制旧值", "150"), ("复制新值", "155")] {
        in_window(cx, handle, |window, cx| {
            let at = (0..60).map(|row| format!("table-cell-{row}:4"));
            let at = at.into_iter().find(|id| {
                (window.try_find(ElementId::from(id.clone())))
                    .is_some_and(|cell| cell.label() == Some("150 → 155"))
            });
            window.right_click(ElementId::from(at.unwrap()), cx)
        });
        cx.wait_for(handle, WAIT, |window, _| dump(window).contains("复制旧值"))
            .await;
        in_window(cx, handle, |window, cx| click_label(window, item, cx));
        assert_eq!(copied(cx).as_deref(), Some(text));
    }
    click(cx, handle, "preview-diff-next");
    click(cx, handle, "preview-diff-prev");
    assert_eq!(picked(cx, handle)[0], "C16");

    // 并排：两边各一张，一起滚；选中的那格还在眼前
    click(cx, handle, "preview-diff-split");
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("diff-table", 1usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        let find = |half: usize, text: &str| {
            let table = ElementId::from(("diff-table", half));
            window.elements().iter().any(|one| {
                one.path().contains(&table) && one.label() == Some(text) && one.visible()
            })
        };
        assert!(find(0, "150") && !find(0, "155"), "{}", dump(window));
        assert!(find(1, "155") && !find(1, "150"), "{}", dump(window));
    });
    click(cx, handle, "preview-diff-split");

    // 查找：旧值、新值都算，折起来的展开
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.find_commit(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "preview-diff-find-close")
    })
    .await;
    in_window(cx, handle, |window, cx| window.input("项目3", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "diff-values") == "B4"
    })
    .await;
    click(cx, handle, "preview-diff-find-next");
    in_window(cx, handle, |window, _| {
        assert_eq!(label(window, "diff-values"), "B31")
    });
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "preview-diff-find-close"
    )));

    // 切到文字：普通的改动，能按行暂存；下次还是它
    click(cx, handle, SOURCE);
    cx.wait_for(handle, WAIT, |window, _| ready(window, "diff-whole-file"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "preview-diff"
    )));
    let settings = std::fs::read_to_string(ui.dir.join("settings.json")).unwrap_or_default();
    assert!(settings.contains("diff_sides"), "{settings}");
    click(cx, handle, PREVIEW);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("diff-table", 0usize))
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 读着时断线_连回来自己接着读(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = changed(&ui, "again");
    std::fs::write(repo.join("zz.png"), b"not a picture").unwrap();
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    let app = cx.update(|cx| cx.global::<crate::windows::Shared>().app.clone());
    in_window(cx, handle, |window, cx| {
        crate::testkit::cut(&app, cx);
        window.within("unstaged").click(FIRST_FILE, cx)
    });
    crate::testkit::until(cx, handle, "连回来以后的表格", |window, _| {
        ready(window, SOURCE) && cell(window, 0, "table-cell-14:4").is_some()
    })
    .await;
    ui.finish(cx);
}

/// 点未暂存里的第 `at` 个文件。
async fn click_file(at: usize, handle: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.wait_for(handle, WAIT, move |window, _| {
        find_in(window, "unstaged", ("change-file", at)).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.within("unstaged").click(("change-file", at), cx)
    });
}

#[gpui_kit::test]
async fn 二进制的只有预览_先看有改动的工作表_比文字的照普通改动_转不了的能重试(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = changed(&ui, "binary");
    workbook(&repo.join("zz.xlsx"), &[("新的", &[&["名称"], &["甲"]])]);
    let (handle, _) = open_changes(&ui, Ui::settings(), &repo, cx).await;

    // 工作表：先看头一张有改动的；整张新增的照原样画，只有一版，工具栏上写清
    click_file(1, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("sheet-tab", 2usize))
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, SOURCE) && !shown(window, "diff-whole-file"));
        assert_eq!(cell(window, 0, "table-cell-1:3").unwrap(), "4 → 5");
    });
    click(cx, handle, "preview-diff-next");
    assert_eq!(picked(cx, handle), ["B3", "4", "5"]);
    // 走完这一张接着下一张；整张新增的算一处，不选哪一格
    click(cx, handle, "preview-diff-next");
    cx.wait_for(handle, WAIT, |window, _| {
        !shown(window, "diff-rows-only") && !shown(window, "diff-values")
    })
    .await;
    click(cx, handle, "preview-diff-next");
    cx.wait_for(handle, WAIT, |window, _| shown(window, "diff-rows-only"))
        .await;
    assert_eq!(picked(cx, handle), ["B3", "4", "5"]);

    // 转出来是文字的：搜索、并排在标题栏上
    click_file(2, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, "preview-text-find"))
        .await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "preview-text-prev") && !shown(window, SOURCE))
    });

    // 新增的文件只有一版
    click_file(3, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "preview-only-said") == "新增的表格"
    })
    .await;

    // 新版坏了：写原因，改好以后重新比
    std::fs::write(repo.join("list.xlsx"), "坏的").unwrap();
    click_file(1, handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        label(window, "preview-only-said").starts_with("新版无法转换")
            && ready(window, "preview-diff-retry")
    })
    .await;
    workbook(
        &repo.join("list.xlsx"),
        &[("价格", &[&["名称", "单价"], &["甲", "9"]])],
    );
    click(cx, handle, "preview-diff-retry");
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("diff-table", 0usize))
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 提交详情里单看一个文件_文件头上有预览_返回全部改动_比较页也比预览(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = changed(&ui, "commit");
    git(&repo, &["commit", "-q", "-am", "second"]);
    std::fs::write(repo.join("days.csv"), csv(|_| None)).unwrap();
    // SAFETY: 界面测试拿着锁一个一个跑（见 `Ui`）
    unsafe { std::env::set_var("FR_M0_SELECT", "second") };
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    // 有没提交的改动，打开时停在本地修改
    cx.wait_for(handle, WAIT, |window, _| {
        find_in(window, "unstaged", FIRST_FILE).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "所有提交", cx));
    let csv_open = ElementId::Name("commit-preview:days.csv".into());
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "details-files-changed")
    })
    .await;
    click(cx, handle, "details-files-changed");

    // 全部改动里，能预览的文件头上有「表格」：点了单看它
    let head = csv_open.clone();
    cx.wait_for(handle, WAIT, move |window, _| ready(window, head.clone()))
        .await;
    unsafe { std::env::remove_var("FR_M0_SELECT") };
    click(cx, handle, csv_open.clone());
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("diff-table", 0usize))
    })
    .await;
    click(cx, handle, "preview-diff-next");
    assert_eq!(picked(cx, handle), ["C16", "150", "155"]);
    // 切到文字：只有这一个文件的，搜索也只在它里面
    click(cx, handle, SOURCE);
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, "history-whole-file")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "commit-file-title"
    )));
    click(cx, handle, "history-whole-file");
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "commit-file-title") && shown(window, ("changed-file", 0usize))
    })
    .await;
    // 返回全部改动。记住了看文字：左边点它是滚过去，点表格文件直接单看
    click(cx, handle, "commit-file-back");
    let head = csv_open.clone();
    cx.wait_for(handle, WAIT, move |window, _| ready(window, head.clone()))
        .await;
    click(cx, handle, ("changed-file", 0usize));
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "commit-file-title"
    )));
    click(cx, handle, ("changed-file", 1usize));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "commit-file-title") && shown(window, ("sheet-tab", 2usize))
    })
    .await;

    // 比较 HEAD 和本地修改：记着看的是文字，切到表格
    in_window(cx, handle, |window, cx| click_label(window, "比较", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("compare-file", 0usize))
    })
    .await;
    click(cx, handle, ("compare-file", 0usize));
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, PREVIEW) && ready(window, "compare-whole-file")
    })
    .await;
    click(cx, handle, PREVIEW);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("diff-table", 0usize)) && !shown(window, "compare-whole-file")
    })
    .await;
    click(cx, handle, "preview-diff-next");
    assert_eq!(picked(cx, handle), ["C16", "155", "150"]);
    ui.finish(cx);
}
