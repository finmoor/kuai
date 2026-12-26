//! 照外挂那份的测试搬来，另加几处边界。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::json;

use super::*;

/// 写成文件再转。
fn open(text: &str, limit: usize, english: bool) -> Reply<Preview> {
    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("kuai-notebook-{}-{next}.ipynb", std::process::id());
    let file = Temp(std::env::temp_dir().join(name));
    std::fs::write(&file.0, text).unwrap();
    convert(&file.0, limit, english)
}

/// 打开一本，`cells` 是各格。
fn page(cells: Value, limit: usize) -> Preview {
    let metadata = json!({ "language_info": { "name": "python" } });
    let book = json!({ "nbformat": 4, "metadata": metadata, "cells": cells });
    open(&book.to_string(), limit, false).unwrap()
}

fn code(source: impl Into<Value>, outputs: Value) -> Value {
    let source = source.into();
    json!({ "cell_type": "code", "execution_count": 1, "source": source, "outputs": outputs })
}

fn markdown(source: impl Into<Value>) -> Value {
    json!({ "cell_type": "markdown", "source": source.into() })
}

fn stream(text: impl Into<Value>) -> Value {
    json!({ "output_type": "stream", "name": "stdout", "text": text.into() })
}

fn shown(data: Value) -> Value {
    json!({ "output_type": "display_data", "data": data })
}

const ALL: usize = 2 << 20;

/// 只看一份输出写成什么。
fn one(output: Value) -> String {
    page(json!([code("", json!([output]))]), ALL).text
}

#[test]
fn 说明_代码_输出各是一段_原始格子写成代码块() {
    let got = page(
        json!([
            markdown(json!(["# 销量\n", "按月汇总。"])),
            code(
                json!(["df.sum()\n"]),
                json!([stream(json!(["1 320\n", "2 415\n"]))])
            ),
            { "cell_type": "raw", "source": "照原样" },
            { "cell_type": "code", "source": "没跑过", "outputs": [] },
        ]),
        ALL,
    );
    let text = "# 销量\n按月汇总。\n\n`In [1]`\n\n```python\ndf.sum()\n```\n\n```\n1 320\n2 415\n```\n\n```\n照原样\n```\n\n`In [ ]`\n\n```python\n没跑过\n```";
    let want = Preview {
        format: Format::Markdown,
        text: text.to_string(),
        ..Default::default()
    };
    assert_eq!(got, want);
}

#[test]
fn 终端里打印的_颜色_链接去掉_进度条只留最后写的() {
    let colored = "\x1b[1;31m红\x1b[0m \x1b]8;;http://a\x07链接\x1b]8;;\x07\n";
    assert_eq!(one(stream(colored)), "```\n红 链接\n```");
    let bar = "10%\r50%\r100%\n完成\r\n";
    assert_eq!(one(stream(bar)), "```\n100%\n完成\n```");
    // 以回到行首收尾的
    assert_eq!(one(stream("10%\r100%\r")), "```\n100%\n```");
    assert_eq!(one(stream("\r\n\r\r\n")), "");
    // 只有一半的留着
    assert_eq!(uncolored("a\x1b[3"), "a\x1b[3");
    assert_eq!(uncolored("\x1b]0;x\x1b\\b\x1b]y\x1bz"), "b\x1b]y\x1bz");
}

#[test]
fn 很长的一行_很长的一串换行_很多反引号_都不拖住() {
    let since = std::time::Instant::now();
    page(
        json!([
            code(
                "",
                json!([
                    stream("x".repeat(3 << 20)),
                    stream(format!("{}尾", "\n".repeat(1 << 20)))
                ])
            ),
            code(
                "",
                json!([stream("` ".repeat(300_000)), stream("\r".repeat(1 << 20))])
            ),
            markdown("![".repeat(20_000)),
            markdown("![](data:".repeat(300_000)),
            markdown("<img src ".repeat(20_000) + ">"),
            markdown("<".repeat(1 << 20) + ">"),
            code(
                "",
                json!([shown(json!({ "text/html": "<style>".repeat(100_000) }))])
            ),
        ]),
        ALL,
    );
    assert!(since.elapsed().as_secs() < 5, "{:?}", since.elapsed());
}

#[test]
fn 出错的_写着堆栈就给堆栈_没写的给那一句() {
    let error = |traceback: Value| {
        one(
            json!({ "output_type": "error", "ename": "ValueError", "evalue": "不行", "traceback": traceback }),
        )
    };
    assert_eq!(
        error(json!(["\x1b[31m第 1 行\x1b[0m", "ValueError: 不行"])),
        "```\n第 1 行\nValueError: 不行\n```"
    );
    assert_eq!(error(json!([])), "```\nValueError: 不行\n```");
}

#[test]
fn 图写成一句_输出的_附件_整张写在网址里的() {
    let text = "前 ![图](attachment:a.png) ![](data:image/png;base64,AAAA) <img alt='x' src=\"data:image/png;base64,BBBB\"> 后 ![网上的](https://a/b.png)";
    let got = page(
        json!([
            code(
                "",
                json!([
                    shown(json!({ "image/png": "AAAA", "text/plain": "<Figure>" })),
                    shown(
                        json!({ "application/vnd.plotly.v1+json": {}, "text/plain": "Figure()" })
                    ),
                ])
            ),
            markdown(text),
            code(
                "",
                json!([shown(
                    json!({ "text/markdown": "**好** ![](data:image/gif;base64,CCCC)" })
                )])
            ),
        ]),
        ALL,
    );
    assert_eq!(
        got.text,
        "*[图片]*\n\n*[图片]*\n\n前 *[图片]* *[图片]* *[图片]* 后 ![网上的](https://a/b.png)\n\n**好** *[图片]*"
    );
    assert!(got.plain);
    let cells = json!([code("", json!([shown(json!({ "image/png": "AAAA" }))]))]);
    let book = json!({ "cells": cells }).to_string();
    assert_eq!(open(&book, ALL, true).unwrap().text, "*[Image]*");
    let left = |text: &str| page(json!([markdown(text)]), ALL).plain;
    for text in [
        "<img src=https://a/b.png>",
        "<img xsrc='data:x'>",
        "<imgs src='data:x'>",
        "<img src='data:x'",
        "![a](x data:b)",
        "![a](data:b",
    ] {
        assert!(!left(text), "{text}");
    }
    for text in [
        "<IMG\nSRC = attachment:a >",
        "<img <img src=\"data:x\">",
        "![a]( <DATA:x>)",
    ] {
        assert!(left(text), "{text}");
    }
    // 写着空的 Markdown 的照样写出图
    let empty = json!({ "text/markdown": [""], "image/png": "AAAA" });
    assert_eq!(one(shown(empty)), "*[图片]*");
}

#[test]
fn 网页的输出_有写成字的用它_没有的取网页里的字_控件写一句() {
    let table = json!({ "text/html": "<table>…</table>", "text/plain": "   a\n0  1" });
    assert_eq!(one(shown(table)), "```\n   a\n0  1\n```");
    let html = "<style>p { color: red }</style><h1>合计</h1><table><tr><td>a</td><td>1 &lt; 2</td></tr></table>尾&#33;&nbsp;&hello;";
    let want = "```\n合计\na  1 < 2\n尾! &hello;\n```";
    let named = json!({ "text/html": html, "text/plain": "<IPython.core.display.HTML object>" });
    assert_eq!(one(shown(named)), want);
    assert_eq!(one(shown(json!({ "text/html": [html] }))), want);
    let widget = json!({ "application/vnd.jupyter.widget-view+json": {}, "text/plain": "HBox(…)" });
    assert_eq!(one(shown(widget)), "*[交互控件]*");
    let script = json!({ "application/javascript": "alert(1)" });
    assert_eq!(one(shown(script)), "");
    // 没有结尾的、大小写不一的、写错的、脚本里写着别的开头的
    assert_eq!(told("a<SCRIPT>x</Script >b<style>c"), "abc");
    assert_eq!(told("<script>'<style>'</script>a<p>b</style>"), "ab");
    let odd = "1<br/>2</P>3 < 4 &#x4F60;&#55357;&#99999999;&AMP;&x;";
    assert_eq!(told(odd), "1\n2\n3 < 4 你\u{fffd}&#99999999;&&x;");
}

#[test]
fn 放不下_长的几段截短_后面的照给_代码块补上围栏_不截断字() {
    let cells = json!([
        markdown("开头"),
        code("print()", json!([stream("长".repeat(100_000))])),
        markdown("结尾"),
    ]);
    let got = page(cells.clone(), 40_000);
    assert!(got.cut);
    assert!(
        (39_001..=40_000).contains(&got.text.len()),
        "{}",
        got.text.len()
    );
    let long = (got.text)
        .strip_prefix("开头\n\n`In [1]`\n\n```python\nprint()\n```\n\n```\n")
        .and_then(|rest| rest.strip_suffix("\n```\n\n结尾"));
    assert!(long.unwrap().chars().all(|ch| ch == '长'));
    // 自己的代码块写到一半截断的说明也补上
    let block = format!("~~~~js\n```\n{}\n~~~~", "a".repeat(50_000));
    let long = page(json!([markdown(block), markdown("结尾")]), 20_000);
    let middle = (long.text)
        .strip_prefix("~~~~js\n```\n")
        .and_then(|rest| rest.strip_suffix("\n~~~~\n\n结尾"));
    assert!(middle.unwrap().chars().all(|ch| ch == 'a'));
    // 格子太多：前面的给全，后面的丢
    let many: Vec<Value> = (0..500)
        .map(|at| markdown(format!("{at} {}", "b".repeat(1000))))
        .collect();
    let many = page(json!(many), 100_000);
    assert!(many.cut && many.text.starts_with("0 b") && !many.text.contains("499 b"));
    assert!(many.text.len() > 95_000);
    // 正好放得下的不截
    assert!(!page(cells, 301_000).cut);
}

/// Jupyter 里一格一格分开画，忘了收尾的看不出来：转出来接在一起，不收住后面全乱。
#[test]
fn 代码块没收尾的补上_不连累后面的格子() {
    let after = |text: &str| page(json!([markdown(text), markdown("后面")]), ALL).text;
    let kept = |text: &str| assert_eq!(after(text), format!("{text}\n\n后面"));
    let added = |text: &str, end: &str| {
        assert_eq!(after(text), format!("{text}\n{end}\n\n后面"));
    };
    added("```bash\nls", "```");
    // 写着语言的不是收尾；短的也收不住
    added("````\n```\n```js\n", "````");
    // 写在列表里的照它缩进：顶格的收不住它，反倒另开一段
    added("1. 先\n   ~~~\n   ls", "   ~~~");
    kept("```bash\nls\n```  ");
    // 一行里的、缩进四格的不是围栏
    kept("```a```");
    kept("    ```");
    // 输出里写的 Markdown 一样
    let output = json!([shown(json!({ "text/markdown": "```\nx" }))]);
    let text = page(json!([code("", output), markdown("后面")]), ALL).text;
    assert_eq!(text, "```\nx\n```\n\n后面");
}

#[test]
fn 开头带_bom_的读得进去_不是笔记本_旧格式_读不了的各说各的() {
    let book = json!({ "cells": [markdown("好")] });
    let got = open(&format!("\u{feff}{book}"), 1000, false).unwrap();
    assert_eq!(got.text, "好");
    let why = |text: &str| {
        let err = open(text, 1000, false).unwrap_err();
        (err.code, err.message)
    };
    let broken = |message: &str| (RpcError::BROKEN, message.to_string());
    assert_eq!(why("不是"), broken("不是 JSON"));
    assert_eq!(why("null"), broken("不是 Jupyter 笔记本"));
    assert!(why(r#"{"worksheets": []}"#).1.starts_with("旧格式"));
    // 怪的格子不当出错
    let odd = json!([null, {}, 5, { "cell_type": "code", "source": null, "outputs": [{ "output_type": "display_data" }, {}, null] }]);
    assert_eq!(page(odd, 1000).text, "");
    // 半个表情也读得出
    let half = r#"{"cells":[{"cell_type":"raw","source":"a\ud83d"}]}"#;
    assert_eq!(open(half, 1000, false).unwrap().text, "```\na\u{fffd}\n```");
    let none = convert(Path::new("/没有/a.ipynb"), 1000, false).unwrap_err();
    assert_eq!(none.code, RpcError::OTHER);
}

#[cfg(windows)]
#[test]
fn 被别的程序占着的说明白() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let path = std::env::temp_dir().join(format!("kuai-notebook-busy-{}", std::process::id()));
    std::fs::write(&path, "{}").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let err = convert(&path, 1000, false).unwrap_err();
    drop(held);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(err.code, RpcError::BUSY);
}
