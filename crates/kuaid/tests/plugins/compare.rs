//! 看改动时两版的预览比一比（`kuai fs preview --diff`）。

use super::*;

/// 转一种假的表格：一行一行、逗号隔开，`#` 开头的不给出来；写着「锁」的转不了。每转一次在旁边记一笔。
const BOOK: &str = r#"const fs = require("node:fs");
const path = require("node:path");
const { serve, fail, codes } = require("./kuai.js");
serve({
  "preview.open": (ask) => {
    fs.appendFileSync(path.join(process.env.KUAI_PLUGIN_DATA, "asked"), "x");
    const text = fs.readFileSync(ask.path, "utf8");
    if (text.startsWith("锁")) throw fail("加了密", { code: codes.LOCKED });
    if (text.startsWith("页")) return { format: "html", text: `<p>${text}</p>`, ...(ask.purpose === "agent" ? { format: "text", text } : {}) };
    return { format: "sheets", sheets: [{ name: "表", head: true, rows: text.trim().split(/\r?\n/).filter((line) => !line.startsWith('#')).map((line) => line.split(",")) }] };
  },
});"#;

#[test]
fn 改动对比() {
    let Some(home) = Home::new() else { return };
    home.write(
        "book/plugin.toml",
        "protocol = 4\nname = \"book\"\nversion = \"1.0.0\"\nrun = [\"node\", \"main.js\"]\n[[preview]]\nid = \"book\"\nname = \"book\"\nextensions = [\"book\"]\n",
    );
    home.write("book/main.js", BOOK);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("book/kuai.js")).unwrap();
    home.kuai(&["plugin", "add", "./book", "-q"]);
    home.kuai(&["plugin", "enable", "book", "--yes"]);
    home.add("notebook");
    let asked = || {
        let file = home.dir.join(".kuai/plugin-data/book/asked");
        std::fs::read(file).map_or(0, |bytes| bytes.len())
    };

    // 提交了一版，暂存一版，工作区又一版
    let root = home.dir.join("app");
    let book = home.write("app/资料/价格.book", "编号,单价\nP-1,128\nP-2,19\n");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "first"]);
    home.write("app/资料/价格.book", "编号,单价\nP-1,149\nP-2,19\n");
    git(&root, &["add", "."]);
    home.write("app/资料/价格.book", "编号,单价,库存\nP-1,149,5\nP-3,7,\n");
    let diff = |args: &[&str]| home.json(&[&["fs", "preview", &book, "--diff"], args].concat());
    let got = diff(&["--staged"]);
    assert_eq!(got["old"]["by"], "book/book");
    assert_eq!(
        got["sheets"],
        json!([{
            "name": "表", "state": "changed", "head": true,
            "cols": [{"old": 1, "new": 1}, {"old": 2, "new": 2}],
            "rows": [
                {"old": 1, "new": 1, "cells": ["编号", "单价"]},
                {"state": "changed", "old": 2, "new": 2, "cells": ["P-1", ["128", "149"]]},
                {"old": 3, "new": 3, "cells": ["P-2", "19"]},
            ],
            "cells": 1, "rows_added": 0, "rows_removed": 0, "cols_added": 0, "cols_removed": 0,
        }])
    );
    let shown = home.kuai(&["fs", "preview", &book, "--diff"]);
    assert_eq!(
        shown,
        "# 表  新增 1 行 · 删除 1 行 · 新增 1 列\n  1\t编号\t单价\t[ → 库存]\n- 3\tP-2\t19\n+ 3\tP-3\t7"
    );
    // 三份各转一次，来回看不用重转
    assert_eq!(asked(), 3);
    diff(&["--staged"]);
    diff(&[]);
    assert_eq!(asked(), 3);

    // 头一个提交是新增的：给那一版原样
    let got = diff(&["--commit", "HEAD"]);
    assert_eq!(
        (&got["old"]["state"], &got["new"]["state"]),
        (&json!("missing"), &json!("shown"))
    );
    assert_eq!(got["only"]["sheets"][0]["rows"][1], json!(["P-1", "128"]));
    // 只有样式变了一样的意思：转出来没有差别
    home.write("app/资料/价格.book", "编号,单价\nP-1,149\nP-2,19\n\n");
    let got = diff(&[]);
    assert_eq!((&got["same"], &got["sheets"]), (&json!(true), &Value::Null));
    // 一版转不了：另一版照给，写明原因
    home.write("app/资料/价格.book", "锁");
    let got = diff(&[]);
    assert_eq!(got["new"]["state"], "failed");
    assert_eq!(got["new"]["why"], "文件已加密，无法预览");
    assert_eq!(got["only"]["sheets"][0]["rows"][1], json!(["P-1", "149"]));
    let (ok, _, err) = home.run(&["fs", "preview", &book, "--diff"]);
    assert!(ok && err.contains("新版：文件已加密"), "{err}");
    // 删了
    std::fs::remove_file(&book).unwrap();
    assert_eq!(diff(&[])["new"]["state"], "missing");
    let kept = home.dir.join(".kuai/run/compare");
    assert_eq!(std::fs::read_dir(kept).map_or(0, |dir| dir.count()), 0);

    // 文字类的是一份补丁；网页比的是给 AI 程序读的那份文字
    let cell = |text: &str| {
        let cells = json!([{ "cell_type": "markdown", "metadata": {}, "source": [text] }]);
        json!({ "cells": cells, "metadata": {}, "nbformat": 4, "nbformat_minor": 5 }).to_string()
    };
    let note = home.write("app/a.ipynb", &cell("# 标题\n旧的一行"));
    let page = home.write("app/b.book", "页\n旧");
    git(&root, &["add", "."]);
    home.write("app/a.ipynb", &cell("# 标题\n新的一行"));
    home.write("app/b.book", "页\n新");
    let patch = home.kuai(&["fs", "preview", &note, "--diff"]);
    assert!(patch.contains("-旧的一行\n+新的一行"), "{patch}");
    let patch = home.kuai(&["fs", "preview", &page, "--diff"]);
    assert!(
        patch.contains(" 页\n-旧\n+新") && !patch.contains("<p>"),
        "{patch}"
    );

    // 自带的：CSV 照列名对列
    let csv = home.write("app/c.csv", "日期,名称,放假\n1-1,元旦,是\n4-5,清明,否\n");
    git(&root, &["add", "."]);
    home.write("app/c.csv", "名称,日期,放假\n元旦,1-1,是\n清明,4-5,是\n");
    let got = home.json(&["fs", "preview", &csv, "--diff"]);
    assert_eq!(got["sheets"][0]["cells"], 1);
    let rows = &got["sheets"][0]["rows"];
    assert_eq!(rows[2]["cells"], json!(["清明", "4-5", ["否", "是"]]));

    // 没有插件认的；只写了一半的
    let plain = home.write("app/x.none", "x");
    assert!(
        home.fails(&["fs", "preview", &plain, "--diff"])
            .contains("没有可预览")
    );
    assert!(
        home.run(&["fs", "preview", &csv, "--staged"])
            .2
            .contains("--diff")
    );
}

#[test]
fn 显示的一样文件不一样_说出来() {
    let Some(home) = Home::new() else { return };
    home.write(
        "book/plugin.toml",
        "protocol = 4\nname = \"book\"\nversion = \"1.0.0\"\nrun = [\"node\", \"main.js\"]\n[[preview]]\nid = \"book\"\nname = \"book\"\nextensions = [\"book\"]\n",
    );
    home.write("book/main.js", BOOK);
    std::fs::copy(repo("plugins/sdk/kuai.js"), home.dir.join("book/kuai.js")).unwrap();
    home.kuai(&["plugin", "add", "./book", "-q"]);
    home.kuai(&["plugin", "enable", "book", "--yes"]);
    let root = home.dir.join("app");
    let book = home.write("app/a.book", "总价,6\n#=B2*C2\n");
    git(&root, &["init", "-q", "-b", "main"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "first"]);
    let diff = || home.json(&["fs", "preview", &book, "--diff"]);
    // 公式换了，算出来的一样
    home.write("app/a.book", "总价,6\n#=B2*E2\n");
    let got = diff();
    assert_eq!(got["same"], true, "{got}");
    let said = got["said"].as_str().unwrap();
    assert!(said.contains("文件已更改"), "{got}");
    // 只差换行符的不算
    home.write("app/a.book", "总价,6\r\n#=B2*C2\r\n");
    let got = diff();
    assert_eq!((&got["same"], &got["said"]), (&json!(true), &Value::Null));
}
