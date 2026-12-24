//! 文件页里主机上的插件：能当文字打开的有「源文件｜预览」两面，压缩包在树里当目录展开、里面只读，不止一个插件
//! 能打开的能换。用的是随仓库的 office（表格）和 archive（压缩包）。

use std::io::Write as _;
use std::path::Path;

use gpui_kit::test::{TestAppContextExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, TestAppContext, Window};

use super::{Ui, WAIT, click_label, dump, in_window, ready, shown};

const SOURCE: &str = "file-view-source";
const PREVIEW: &str = "file-view-preview";

/// 树里叫 `name` 的是第几行。
fn row(window: &Window, name: &str) -> Option<usize> {
    (0..40).find(|at| {
        let row = window.try_find(("tree-row", *at));
        row.is_some_and(|row| row.label().is_some_and(|label| label == name))
    })
}

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

/// 等树里有 `name` 再点它。
async fn click_row(name: &'static str, handle: AnyWindowHandle, cx: &mut TestAppContext) {
    cx.wait_for(handle, WAIT, |window, _| row(window, name).is_some())
        .await;
    in_window(cx, handle, |window, cx| {
        let at = row(window, name).unwrap();
        window.click(("tree-row", at), cx)
    });
}

/// 打开放着 `files` 的仓库的文件页。
async fn open_files(
    ui: &Ui,
    files: &[(&str, &[u8])],
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, std::path::PathBuf) {
    let repo = ui.git_repo("files", &[]);
    for (name, bytes) in files {
        std::fs::write(repo.join(name), bytes).unwrap();
    }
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
    (handle, repo)
}

#[gpui_kit::test]
async fn 能当文字打开的有两面_照后缀记着看哪一面_没保存的要先存(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let days = "日期,名称\n2027-01-01,元旦\n".as_bytes();
    let more = "编号,数量\n7,8\n".as_bytes();
    let files = [("days.csv", days), ("more.csv", more)];
    let (handle, repo) = open_files(&ui, &files, cx).await;

    // 先看源文件
    click_row("days.csv", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, PREVIEW))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "table-cell-0:1"
    )));
    // 预览：头一行是列名，画在列号下面，不算表格的行；单张没有名字的表，底下没有工作表
    in_window(cx, handle, |window, cx| window.click(PREVIEW, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("sheet-name-cell", 1usize)) && shown(window, "table-cell-0:1")
    })
    .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        ("sheet-tab", 0usize)
    )));
    in_window(cx, handle, |window, cx| {
        window.click(("sheet-name-cell", 1usize), cx)
    });
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("名称"));
    in_window(cx, handle, |window, cx| window.click("table-cell-0:1", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("2027-01-01"));

    // 这种后缀的下次先看预览
    click_row("more.csv", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "table-cell-0:2") && ready(window, SOURCE)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("table-cell-0:2", cx));
    in_window(cx, handle, |window, cx| window.press("ctrl-c", cx));
    assert_eq!(copied(cx).as_deref(), Some("8"));

    // 改了没保存：预览里说一句，点「保存」以后照新的
    in_window(cx, handle, |window, cx| window.click(SOURCE, cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, PREVIEW))
        .await;
    in_window(cx, handle, |window, cx| {
        window.press("ctrl-end", cx);
        window.input("9,10", cx);
    });
    in_window(cx, handle, |window, cx| window.click(PREVIEW, cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "file-preview-save"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "table-cell-1:2"
    )));
    in_window(cx, handle, |window, cx| {
        window.click("file-preview-save", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "table-cell-1:2") && !shown(window, "file-preview-save")
    })
    .await;
    let saved = std::fs::read_to_string(repo.join("more.csv")).unwrap();
    assert!(saved.contains("9,10"), "{saved}");
    ui.finish(cx);
}

fn archive(files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in files {
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[gpui_kit::test]
async fn 压缩包在树里展开_里面只读_读不了的写原因_开着时才装上插件也能展开(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let packed = archive(&[("docs/note.txt", "里面的字\n"), ("top.txt", "x\n")]);
    let files: [(&str, &[u8]); 3] = [
        ("broken.zip", b"PK\x03\x04 broken"),
        ("pack.zip", &packed),
        ("plain.txt", b"x\n"),
    ];
    let (handle, _repo) = open_files(&ui, &files, cx).await;

    // 没有插件时是卡片；装上以后卡片上能展开
    click_row("pack.zip", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "opaque-open"))
        .await;
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "opaque-expand"
    )));
    let plugin =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/official/plugins/archive");
    ui.kuai(&["plugin", "add", &plugin.to_string_lossy(), "-y"]);
    ui.kuai(&["plugin", "enable", "archive", "-y"]);
    cx.wait_for(handle, WAIT, |window, _| ready(window, "opaque-expand"))
        .await;
    in_window(cx, handle, |window, cx| window.click("opaque-expand", cx));
    click_row("docs", handle, cx).await;
    click_row("note.txt", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "file-wrap"))
        .await;

    // 里面的只读，写着原因：右键没有重命名、删除，F2 不弹框；新建落在压缩包旁边
    let why = |window: &Window| {
        let bar = window.try_find("file-readonly");
        bar.and_then(|bar| bar.label().map(|label| label.to_string()))
    };
    assert_eq!(
        in_window(cx, handle, |window, _| why(window)).as_deref(),
        Some("压缩包中的文件只读。")
    );
    in_window(cx, handle, |window, cx| {
        let at = row(window, "note.txt").unwrap();
        window.right_click(("tree-row", at), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        dump(window).contains("复制相对路径")
    })
    .await;
    let menu = in_window(cx, handle, |window, _| dump(window));
    assert!(menu.contains("下载…"), "{menu}");
    assert!(!menu.contains("重命名…"), "{menu}");
    in_window(cx, handle, |window, cx| {
        click_label(window, "复制相对路径", cx)
    });
    assert_eq!(copied(cx).as_deref(), Some("pack.zip/docs/note.txt"));
    in_window(cx, handle, |window, cx| window.press("f2", cx));
    assert!(!in_window(cx, handle, |window, _| shown(window, "ok")));

    // 收起；读不了的在它下面写原因
    click_row("pack.zip", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| row(window, "docs").is_none())
        .await;
    click_row("broken.zip", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("tree-note", 1usize))
    })
    .await;
    ui.finish(cx);
}

/// 认 `.csv`、`.md` 的插件：转成有名字的工作表；空文件说转不了，再试还是。
const PLAIN: (&str, &str) = (
    r#"
protocol = 4
name = "plain"
version = "1.0.0"
run = ["node", "main.js"]

[[preview]]
id = "lines"
name = "逐行"
extensions = ["csv", "md"]
first = true

[[command]]
id = "note"
name = "记下这个文件"
where = ["file"]
"#,
    r##"
const fs = require("node:fs/promises");
const { codes, fail, serve } = require("./kuai.js");
serve({
  "preview.open": async ({ path }) => {
    const text = await fs.readFile(path, "utf8");
    if (!text.trim()) throw fail("文件是空的", { code: codes.BROKEN });
    const rows = text.trimEnd().split("\n").map((line) => [line]);
    return { format: "sheets", sheets: [{ name: "逐行", rows }] };
  },
  "command.run": ({ target }) => ({ copy: target.path }),
});
"##,
);

#[gpui_kit::test]
async fn 换一个插件打开_markdown_用插件的预览_转不了的写原因_文件命令(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    super::plugins::install(&ui, "plain", PLAIN);
    let files: [(&str, &[u8]); 3] = [
        ("a.csv", "日期,名称\n2027-01-01,元旦\n".as_bytes()),
        ("b.md", "# 标题\n".as_bytes()),
        ("c.md", b"\n"),
    ];
    let (handle, _repo) = open_files(&ui, &files, cx).await;

    // 另装的先用，说了先看预览
    click_row("a.csv", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("sheet-tab", 0usize)) && ready(window, SOURCE)
    })
    .await;
    // 换回自带的：开着的跟着换
    in_window(cx, handle, |window, cx| {
        window.right_click(("tree-row", 0usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| dump(window).contains("打开方式"))
        .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    ui.kuai(&["plugin", "use", ".csv", "office-official/csv"]);
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("sheet-name-cell", 0usize))
    })
    .await;

    // Markdown 用插件的，不是自己画的
    click_row("b.md", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("sheet-tab", 0usize))
    })
    .await;
    // 转不了的写原因，能再试，能看源文件
    click_row("c.md", handle, cx).await;
    cx.wait_for(handle, WAIT, |window, _| ready(window, "file-retry"))
        .await;
    in_window(cx, handle, |window, cx| window.click(SOURCE, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "file-wrap"))
        .await;

    // 插件的命令：右键文件就有
    in_window(cx, handle, |window, cx| {
        window.right_click(("tree-row", 2usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "plugin-command-plain-note")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("plugin-command-plain-note", cx)
    });
    super::wait(cx, "插件记下", |cx| {
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        copied.is_some_and(|text| text.ends_with("c.md"))
    })
    .await;
    ui.finish(cx);
}
