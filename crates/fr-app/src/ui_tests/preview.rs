//! 文件预览：文件页打开 Excel、Word，看到的是转出来的表格、文字；坏文件写明原因；表格里拖着选几格出求和。

use std::io::Write as _;
use std::path::Path;

use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};
use gpui_kit::{Modifiers, TestAppContext, Window};

use super::{Ui, WAIT, dump, in_window, shown};

/// 把几个文件打成一个 zip（Office 文件就是 zip 包着的 XML）。
fn pack(path: &Path, files: &[(&str, &str)]) {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn workbook(path: &Path) {
    let sheet = |rows: &str| format!("<worksheet><sheetData>{rows}</sheetData></worksheet>");
    let text =
        |at: &str, text: &str| format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#);
    let first = sheet(&format!(
        r#"<row r="1">{}{}</row><row r="2">{}<c r="B2"><v>300</v></c></row><row r="2500">{}</row>"#,
        text("A1", "名称"),
        text("B1", "数量"),
        text("A2", "螺丝"),
        text("A2500", "末尾")
    ));
    let second = sheet(&format!(r#"<row r="1">{}</row>"#, text("A1", "备注")));
    pack(
        path,
        &[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="订单" r:id="rId1"/><sheet name="说明" r:id="rId2"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Target="worksheets/sheet2.xml"/></Relationships>"#,
            ),
            ("xl/worksheets/sheet1.xml", &first),
            ("xl/worksheets/sheet2.xml", &second),
        ],
    );
}

#[gpui_kit::test]
async fn 文件页打开表格_切工作表_复制_查找_坏文件写原因(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("office", &[]);
    workbook(&repo.join("orders.xlsx"));
    pack(
        &repo.join("report.docx"),
        &[(
            "word/document.xml",
            r#"<w:document xmlns:w="w"><w:body><w:p><w:r><w:t>季度总结</w:t></w:r></w:p></w:body></w:document>"#,
        )],
    );
    std::fs::write(repo.join("broken.docx"), b"not a zip").unwrap();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    // 目录树按名称排：broken.docx、orders.xlsx、report.docx
    const BROKEN: (&str, usize) = ("tree-row", 0);
    const ORDERS: (&str, usize) = ("tree-row", 1);
    const REPORT: (&str, usize) = ("tree-row", 2);
    cx.wait_for(handle, WAIT, |window, _| shown(window, "changes-view"))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(true, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, REPORT))
        .await;

    in_window(cx, handle, |window, cx| window.click(ORDERS, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "cell-A2"))
        .await;
    in_window(cx, handle, |window, cx| window.click("cell-B2", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    let copied = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };
    assert_eq!(copied(cx).as_deref(), Some("300"));
    // 方向键移到左边那格
    in_window(cx, handle, |window, cx| window.press("left", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("螺丝"));
    // 翻到底：停在最后一行，不选到表尾「后面 n 行未显示」上
    in_window(cx, handle, |window, cx| {
        window.press("right", cx);
        for _ in 0..5 {
            window.press("down", cx);
        }
    });
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("300"));
    in_window(cx, handle, |window, cx| window.click("cell-A2", cx));
    // 右键「复制」
    in_window(cx, handle, |window, cx| window.right_click("cell-A1", cx));
    cx.wait_for(handle, WAIT, |window, _| dump(window).contains("复制"))
        .await;

    // 换工作表：第一张里的第二行没有了
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    in_window(cx, handle, |window, cx| {
        window.click(("sheet-tab", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "cell-A1") && !shown(window, "cell-A2")
    })
    .await;

    // 查找：停在有字的格子上
    in_window(cx, handle, |window, cx| {
        window.click(("sheet-tab", 0usize), cx)
    });
    // 刚换过来，没选中格子：方向键先选头一格
    in_window(cx, handle, |window, cx| window.press("down", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("名称"));
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.find_commit(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "preview-find-next"))
        .await;
    in_window(cx, handle, |window, cx| window.input("螺", cx));
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("螺丝"));

    // Word：没有卡片，有「用默认程序打开」
    in_window(cx, handle, |window, cx| window.click(REPORT, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "preview-open") && !shown(window, ("sheet-tab", 0usize))
    })
    .await;
    // 坏文件：卡片
    in_window(cx, handle, |window, cx| window.click(BROKEN, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "opaque-open"))
        .await;
    ui.finish(cx);
}

/// 有样子的一张：头一行固定，A4:B4 合并，C 列藏着，最后是一段放不下的长文字。
fn styled(path: &Path) {
    let text =
        |at: &str, text: &str| format!(r#"<c r="{at}" t="inlineStr"><is><t>{text}</t></is></c>"#);
    let rows = [
        format!("{}{}", text("A1", "名称"), text("B1", "数量")),
        format!(
            r#"{}<c r="B2" s="1"><v>1200</v></c><c r="C2"><v>7</v></c><c r="D2"><v>5</v></c>"#,
            text("A2", "螺丝")
        ),
        format!(
            r#"{}<c r="B3"><v>300</v></c><c r="C3"><v>7</v></c>"#,
            text("A3", "垫片")
        ),
        text("A4", "合计"),
        text(
            "A5",
            "这一行的说明很长，格子里放不下，要往右边的空格子里伸过去才看得全",
        ),
    ];
    let rows: String = (rows.iter().zip(1..))
        .map(|(cells, at)| format!(r#"<row r="{at}">{cells}</row>"#))
        .collect();
    let sheet = format!(
        r#"<worksheet><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" state="frozen"/></sheetView></sheetViews><cols><col min="1" max="2" width="12" customWidth="1"/><col min="3" max="3" hidden="1" width="0" customWidth="1"/></cols><sheetData>{rows}</sheetData><mergeCells><mergeCell ref="A4:B4"/></mergeCells></worksheet>"#
    );
    pack(
        path,
        &[
            (
                "xl/workbook.xml",
                r#"<workbook xmlns:r="r"><sheets><sheet name="库存" r:id="rId1"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            ),
            (
                "xl/styles.xml",
                r##"<styleSheet><fills count="1"><fill><patternFill patternType="none"/></fill></fills><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="3" applyNumberFormat="1"/></cellXfs></styleSheet>"##,
            ),
            ("xl/worksheets/sheet1.xml", &sheet),
        ],
    );
}

#[gpui_kit::test]
async fn 表格里拖着选几格_状态条出求和_复制用制表符分隔(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = ui.git_repo("stock", &[]);
    styled(&repo.join("stock.xlsx"));
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "changes-view"))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.show_side(true, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("tree-row", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("tree-row", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "cell-B2"))
        .await;

    let note = |window: &mut Window| {
        let note = window.find("preview-note");
        note.label()
            .map(|label| label.to_string())
            .unwrap_or_default()
    };
    let copied = |cx: &mut TestAppContext| {
        cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };
    in_window(cx, handle, |window, _| {
        // 照文件里的数字格式显示；藏着的列、被合并盖住的格子不画
        let label = |id: &'static str| window.find(id).label().map(|it| it.to_string());
        assert_eq!(label("cell-B2").as_deref(), Some("1,200"));
        assert!(!shown(window, "cell-C2") && shown(window, "cell-D2"));
        let (merged, above) = (window.find("cell-A4"), window.find("cell-B3"));
        assert_eq!(merged.bounds().right(), above.bounds().right());
        assert!(!note(window).contains("求和"), "{}", note(window));
    });
    // 从 A2 拖到 D3：藏着的那一列不算
    in_window(cx, handle, |window, cx| {
        let (from, to) = (window.find("cell-A2"), window.find("cell-D2"));
        let down = window.find("cell-B3").bounds().center().y;
        let to = gpui_kit::point(to.bounds().center().x, down);
        window.drag(from.bounds().center(), to, cx);
    });
    in_window(cx, handle, |window, _| {
        assert!(note(window).contains("求和 1,505"), "{}", note(window));
    });
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("螺丝\t1,200\t5\n垫片\t300\t"));

    // 点一格再按着 Shift 点：碰到合并的格子整块算进来
    in_window(cx, handle, |window, cx| {
        window.click("cell-B3", cx);
        assert!(!note(window).contains("求和"));
        window.click_with_modifiers("cell-A4", Modifiers::shift(), cx);
    });
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("垫片\t300\n合计\t"));

    // 点列号选整列，Ctrl+A 全选，Esc 取消
    in_window(cx, handle, |window, cx| {
        let cell = window.find("cell-B1").bounds();
        let head = gpui_kit::point(cell.center().x, cell.top() - gpui_kit::px(5.));
        window.drag(head, head, cx);
    });
    in_window(cx, handle, |window, _| {
        assert!(note(window).contains("求和 1,500"), "{}", note(window));
    });
    in_window(cx, handle, |window, cx| window.press("ctrl-a", cx));
    in_window(cx, handle, |window, _| {
        assert!(note(window).contains("求和 1,505"), "{}", note(window));
    });
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    in_window(cx, handle, |window, _| {
        assert!(!note(window).contains("求和"), "{}", note(window));
    });
    ui.finish(cx);
}
