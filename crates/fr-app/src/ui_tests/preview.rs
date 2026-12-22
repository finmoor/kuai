//! 文件预览：文件页打开 Excel、Word，看到的是转出来的表格、文字；坏文件写明原因。

use std::io::Write as _;
use std::path::Path;

use gpui_kit::TestAppContext;
use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};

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
    // 表格的格子：组件库按「行:列」登记，第 0 列是行号
    cx.wait_for(handle, WAIT, |window, _| shown(window, "table-cell-1:1"))
        .await;
    in_window(cx, handle, |window, cx| window.click("table-cell-1:2", cx));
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
    in_window(cx, handle, |window, cx| window.click("table-cell-1:1", cx));
    // 右键「复制」
    in_window(cx, handle, |window, cx| {
        window.right_click("table-cell-0:1", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| dump(window).contains("复制"))
        .await;

    // 换工作表：第一张里的第二行没有了
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    in_window(cx, handle, |window, cx| {
        window.click(("sheet-tab", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "table-cell-0:1") && !shown(window, "table-cell-1:1")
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
