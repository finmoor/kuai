//! 编进 kuaid 的压缩包、Jupyter 笔记本：没装 Node.js、没装插件，直接就能看。

use super::*;

#[test]
fn 随_kuai_提供的压缩包_不用装就能看() {
    let Some(home) = Home::shipped() else { return };
    let long = "一行字\n".repeat(600_000);
    home.write("pack/src/long.txt", &long);
    home.write("pack/src/a.txt", "one\n");
    let packed = (Command::new("tar").args(["-czf", "pack.tar.gz", "pack"]))
        .current_dir(&home.dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&packed.stderr);
    assert!(packed.status.success(), "{said}");
    let file = |name: &str| home.dir.join(name).to_string_lossy().into_owned();
    let inside = format!("{}/pack/src", file("pack.tar.gz"));
    let names = home.kuai(&["fs", "list", &inside, "-q"]);
    assert_eq!(names, "a.txt\nlong.txt");
    // 比一次读的（4 MB）大：一段段读，拼起来和原来的一样
    let read = home.kuai(&["fs", "read", &format!("{inside}/long.txt")]);
    assert!(read == long.trim(), "读出来 {} 个字节", read.len());
    let err = home.fails(&["fs", "stat", &format!("{inside}/没有")]);
    assert!(err.contains("未找到"), "{err}");

    // 里面的文件也能预览，换了一份的看到新的
    let table = zip(&[("docs/表.csv", "a,b\n1,2\n"), ("../evil.txt", "x")]);
    std::fs::write(home.dir.join("a.zip"), table).unwrap();
    assert_eq!(home.kuai(&["fs", "list", &file("a.zip"), "-q"]), "docs");
    let shown = format!("{}/docs/表.csv", file("a.zip"));
    let shown = home.json(&["fs", "preview", &shown]);
    assert_eq!(shown["sheets"][0]["rows"][1], json!(["1", "2"]), "{shown}");
    std::fs::write(home.dir.join("a.zip"), zip(&[("new.txt", "12345")])).unwrap();
    assert_eq!(home.kuai(&["fs", "list", &file("a.zip"), "-q"]), "new.txt");
    let bad = home.write("bad.zip", "not a zip");
    let err = home.fails(&["fs", "list", &bad]);
    assert!(err.contains("文件已损坏"), "{err}");

    // 在插件列表里，能停用；停用了只是一个文件
    let listed = home.json(&["plugin", "show", "archive"]);
    assert_eq!(listed["plugin"]["builtin"], true, "{listed}");
    let shown = home.kuai(&["plugin", "show", "github"]);
    assert!(
        shown.contains("随 Kuai 提供") && !shown.contains("作者"),
        "{shown}"
    );
    home.kuai(&["plugin", "disable", "archive"]);
    home.fails(&["fs", "list", &file("a.zip")]);
}

#[test]
fn 随_kuai_提供的笔记本预览_压缩包里的也行() {
    let Some(home) = Home::shipped() else { return };
    let book = |text: &str| {
        let shown = json!({ "image/png": "AAAA", "text/plain": "<Figure>" });
        let output = json!({ "output_type": "display_data", "data": shown });
        json!({
            "nbformat": 4,
            "metadata": { "language_info": { "name": "python" } },
            "cells": [
                { "cell_type": "markdown", "source": ["# 标题\n", text] },
                { "cell_type": "code", "execution_count": 2, "source": "plot()", "outputs": [output] },
            ],
        })
        .to_string()
    };
    let file = home.write("分析.ipynb", &book("说明"));
    let preview = home.json(&["fs", "preview", &file]);
    assert_eq!(preview["by"], "notebook/jupyter");
    let text = "# 标题\n说明\n\n`In [2]`\n\n```python\nplot()\n```\n\n*[图片]*";
    assert_eq!(preview["text"], text);
    assert_eq!(preview["plain"], true);

    let packed = zip(&[("docs/a.ipynb", &book("里面的"))]);
    std::fs::write(home.dir.join("a.zip"), packed).unwrap();
    let inside = home.dir.join("a.zip/docs/a.ipynb");
    let preview = home.json(&["fs", "preview", &inside.to_string_lossy()]);
    assert_eq!(preview["text"], text.replace("说明", "里面的"));

    let bad = home.write("坏的.ipynb", "not json");
    let err = home.fails(&["fs", "preview", &bad]);
    assert!(err.contains("文件已损坏"), "{err}");
    let old = home.write("旧的.ipynb", r#"{ "worksheets": [] }"#);
    home.fails(&["fs", "preview", &old]);
    let log = home.log();
    assert!(
        log.contains("Not a JSON file") && log.contains("An old notebook"),
        "{log}"
    );
}

#[test]
fn word_excel_画得了的照原样给_没说的和给_ai_读的只有字() {
    let Some(home) = Home::shipped() else { return };
    let doc = r#"<w:document xmlns:w="w"><w:body><w:p><w:pPr><w:outlineLvl w:val="0"/><w:jc w:val="center"/></w:pPr>
        <w:r><w:t>标题</w:t></w:r></w:p></w:body></w:document>"#;
    std::fs::write(home.dir.join("a.docx"), zip(&[("word/document.xml", doc)])).unwrap();
    let book = zip(&[
        (
            "xl/workbook.xml",
            r#"<workbook xmlns:r="r"><sheets><sheet name="表" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
        (
            "xl/styles.xml",
            r#"<styleSheet><cellXfs><xf numFmtId="0"/><xf numFmtId="9"/></cellXfs></styleSheet>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            r#"<worksheet><sheetData><row r="1"><c r="A1" s="1"><v>0.5</v></c></row></sheetData></worksheet>"#,
        ),
    ]);
    std::fs::write(home.dir.join("a.xlsx"), book).unwrap();
    let ask = |name: &str, more: Value| {
        let mut params = json!({ "repo": home.dir.to_string_lossy(), "path": name });
        let (into, more) = (params.as_object_mut().unwrap(), more.as_object().unwrap());
        into.extend(more.clone());
        home.json(&["api", "fs.preview", &params.to_string()])
    };
    let rich = json!({ "accept": ["html", "look", "3d"] });
    let shown = ask("a.docx", rich.clone());
    assert_eq!(shown["format"], "html", "{shown}");
    assert_eq!(shown["outline"][0]["text"], "标题");
    assert!(
        shown["text"]
            .as_str()
            .unwrap()
            .contains(r#" id="h-1">标题</h1>"#)
    );
    let shown = ask("a.xlsx", rich);
    assert_eq!(shown["sheets"][0]["rows"][0][0], "0.5", "{shown}");
    assert_eq!(shown["sheets"][0]["look"]["shown"][0][0], "50%");

    for more in [
        json!({}),
        json!({ "accept": ["html", "look"], "purpose": "agent" }),
    ] {
        let shown = ask("a.docx", more.clone());
        assert_eq!(
            (&shown["format"], &shown["text"]),
            (&json!("markdown"), &json!("# 标题"))
        );
        assert_eq!(ask("a.xlsx", more)["sheets"][0].get("look"), None);
    }
}

#[test]
fn 图片转方向存回去_压缩包里的不行() {
    let Some(home) = Home::shipped() else { return };
    let photo = b"\xFF\xD8\xFF\xDA\0\x02scan\xFF\xD9";
    let file = home.dir.join("照片.jpg");
    let path = file.to_string_lossy().into_owned();
    std::fs::write(&file, photo).unwrap();
    home.kuai(&["fs", "rotate", &path]);
    let once = std::fs::read(&file).unwrap();
    assert!(once.starts_with(b"\xFF\xD8\xFF\xE1") && once.ends_with(&photo[2..]));
    let done = home.json(&["fs", "rotate", &path, "270"]);
    assert_eq!(done["size"], once.len(), "{done}");
    assert_ne!(std::fs::read(&file).unwrap(), once);

    // 看过以后改了的不存
    let ask = json!({ "repo": home.dir.to_string_lossy(), "path": "照片.jpg", "turns": 1, "expect": { "mtime": 1, "size": 1 } });
    let done = home.json(&["api", "fs.rotate", &ask.to_string()]);
    assert_eq!(done["conflict"], true, "{done}");

    let gif = home.write("a.gif", "GIF89a");
    let err = home.fails(&["fs", "rotate", &gif]);
    assert!(err.contains("GIF 图片不支持旋转后保存"), "{err}");
    std::fs::write(home.dir.join("a.zip"), zip(&[("b.gif", "GIF89a")])).unwrap();
    let inside = home.dir.join("a.zip/b.gif");
    let err = home.fails(&["fs", "rotate", &inside.to_string_lossy()]);
    assert!(err.contains("为只读"), "{err}");
}
