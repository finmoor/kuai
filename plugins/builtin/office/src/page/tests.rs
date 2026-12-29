use super::*;
use crate::pack::tests::pack_bytes;

const STYLES: &str = r#"<w:styles xmlns:w="w"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="21"/></w:rPr></w:rPrDefault></w:docDefaults>
    <w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/><w:pPr><w:jc w:val="both"/></w:pPr></w:style>
    <w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/><w:basedOn w:val="a"/>
        <w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr><w:rPr><w:b/><w:color w:val="2F5496"/><w:sz w:val="32"/></w:rPr></w:style>
    <w:style w:type="paragraph" w:styleId="2"><w:name w:val="heading 2"/><w:basedOn w:val="1"/>
        <w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:rPr><w:b w:val="0"/><w:sz w:val="28"/></w:rPr></w:style>
    <w:style w:type="character" w:styleId="em"><w:name w:val="重点"/><w:rPr><w:color w:val="C00000"/></w:rPr></w:style>
    <w:style w:type="table" w:styleId="t"><w:name w:val="Grid"/>
        <w:tblPr><w:tblBorders><w:top w:val="single"/></w:tblBorders></w:tblPr>
        <w:tblStylePr w:type="firstRow"><w:rPr><w:b/><w:color w:val="FFFFFF"/></w:rPr><w:tcPr><w:shd w:val="clear" w:fill="4472C4"/></w:tcPr></w:tblStylePr>
        <w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:fill="D9E2F3"/></w:tcPr></w:tblStylePr></w:style></w:styles>"#;

const NUMBERING: &str = r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="0">
        <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="chineseCounting"/><w:lvlText w:val="%1、"/></w:lvl>
        <w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1.%2"/><w:isLgl/></w:lvl></w:abstractNum>
    <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="&#xF0B7;"/></w:lvl></w:abstractNum>
    <w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#;

const RELS: &str = r#"<Relationships>
    <Relationship Id="rId1" Target="media/a.png"/><Relationship Id="rId2" Target="media/b.emf"/>
    <Relationship Id="rId3" Target="https://a.b/?x=1&amp;y=&quot;2" TargetMode="External"/>
    <Relationship Id="rId4" Target="javascript:alert(1)" TargetMode="External"/>
    <Relationship Id="rId5" Target="media/gone.png"/></Relationships>"#;

/// 一张 1×1 的图，后面垫到 `len` 字节。
fn png(len: usize) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(len.max(8), 0);
    bytes
}

fn want(limit: usize, images: usize) -> Want {
    Want {
        limit,
        html: Some(images),
        look: false,
        chinese: true,
    }
}

fn convert_with(body: &str, more: &[(&str, &[u8])], want: &Want) -> Fallible<Preview> {
    let document = format!(
        r#"<w:document xmlns:w="w" xmlns:r="r" xmlns:a="a" xmlns:wp="wp" xmlns:pic="pic" xmlns:mc="mc" xmlns:m="m" xmlns:v="v"><w:body>{body}</w:body></w:document>"#
    );
    let small = png(60);
    let mut files: Vec<(&str, &[u8])> = vec![
        ("word/styles.xml", STYLES.as_bytes()),
        ("word/numbering.xml", NUMBERING.as_bytes()),
        ("word/_rels/document.xml.rels", RELS.as_bytes()),
        ("word/document.xml", document.as_bytes()),
        ("word/media/a.png", &small),
        ("word/media/b.emf", b"\x01\0\0\0emf"),
    ];
    for one in more {
        files.retain(|known| known.0 != one.0);
        files.push(*one);
    }
    let path = pack_bytes("p.docx", &files);
    let done = crate::convert_as(&path, want);
    let _ = std::fs::remove_file(&path);
    done
}

fn shown(body: &str) -> Preview {
    convert_with(body, &[], &want(1 << 20, 1 << 20)).unwrap()
}

/// `<main>` 里的，类名换回样式好核对。
fn inside(preview: &Preview) -> String {
    let text = &preview.text;
    let css = &text[text.find("font-size:10.5pt}").unwrap() + 17..text.find("</style>").unwrap()];
    let from = text.find("<main class=\"page\">").unwrap() + 19;
    let mut html = text[from..text.find("</main>").unwrap()].to_string();
    // 从后往前换：`.c12` 先于 `.c1`
    let rules: Vec<(&str, &str)> =
        (css.split('}').filter_map(|rule| rule.split_once('{'))).collect();
    for (name, rule) in rules.iter().rev() {
        html = html.replace(
            &format!("class=\"{}\"", &name[1..]),
            &format!("[{}]", rule.trim_end_matches(';')),
        );
        html = html.replace(
            &format!(" {}\"", &name[1..]),
            &format!("\"[{}]", rule.trim_end_matches(';')),
        );
    }
    html
}

fn paragraph(props: &str, text: &str) -> String {
    format!("<w:p><w:pPr>{props}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>")
}

#[test]
fn 标题_编号_大纲() {
    let body = [
        paragraph(r#"<w:pStyle w:val="1"/>"#, "范围"),
        paragraph(r#"<w:pStyle w:val="2"/>"#, "测试 &lt;b&gt;"),
        paragraph(r#"<w:pStyle w:val="1"/>"#, ""),
        paragraph(r#"<w:pStyle w:val="1"/>"#, "结论"),
        paragraph(r#"<w:numPr><w:numId w:val="2"/></w:numPr>"#, "一项"),
    ]
    .concat();
    let preview = shown(&body);
    let rows: Vec<_> = (preview.outline.iter())
        .map(|one| (one.level, one.text.as_str(), one.nth, one.id.as_str()))
        .collect();
    // 没有字的带着编号也列
    assert_eq!(
        rows,
        [
            (1, "一、 范围", 0, "h-1"),
            (2, "1.1 测试 <b>", 1, "h-2"),
            (1, "三、 结论", 3, "h-4"),
        ]
    );
    let html = inside(&preview);
    assert!(
        html.starts_with(
            "<h1 [text-align:justify;font-weight:bold;color:#2f5496;font-size:16pt] id=\"h-1\">\
             <span class=\"n\">一、</span>范围</h1>"
        ),
        "{html}"
    );
    assert!(
        html.contains("font-size:14pt;font-weight:normal] id=\"h-2\""),
        "{html}"
    );
    assert!(html.contains("测试 &lt;b&gt;</h2>"), "{html}");
    assert!(
        html.ends_with(
            "<p [text-align:justify;margin-left:21pt;text-indent:-21pt]><span class=\"n\">•</span>一项</p>"
        ),
        "{html}"
    );
    assert!(!preview.cut && !preview.plain && !preview.body_only);
    assert_eq!(preview.format, Format::Html);
}

#[test]
fn 字的样子_连着的并成一截() {
    let run =
        |props: &str, text: &str| format!("<w:r><w:rPr>{props}</w:rPr><w:t>{text}</w:t></w:r>");
    let body = format!(
        "<w:p>{}{}{}{}{}{}{}</w:p>",
        run("", "普通"),
        run(r#"<w:b/><w:color w:val="FF0000"/>"#, "红"),
        run(r#"<w:b w:val="1"/><w:color w:val="ff0000"/>"#, "字"),
        run(r#"<w:rStyle w:val="em"/>"#, "重点"),
        run(
            r#"<w:highlight w:val="yellow"/><w:u w:val="single"/><w:strike/>"#,
            "亮"
        ),
        run("<w:vanish/>", "藏"),
        run(r#"<w:vertAlign w:val="superscript"/>"#, "2"),
    );
    assert_eq!(
        inside(&shown(&body)),
        "<p [text-align:justify]>普通<span [font-weight:bold;color:#ff0000]>红字</span>\
         <span [color:#c00000]>重点</span>\
         <span [text-decoration:underline line-through;background:#ffff00]>亮</span>\
         <span [vertical-align:super;font-size:.7em;line-height:1]>2</span></p>"
    );
    // 颜色、字号里写别的不会漏进样式
    let sly = run(
        r#"<w:color w:val="red;}body{display:none"/><w:sz w:val="1e9"/><w:highlight w:val="x}y"/>"#,
        "字",
    );
    let html = shown(&format!("<w:p>{sly}</w:p>")).text;
    assert!(
        !html.contains("display:none") && !html.contains("x}y") && !html.contains("1e9"),
        "{html}"
    );
}

#[test]
fn 对齐_缩进_空行_换行_公式_修订() {
    let body = format!(
        "{}{}<w:p/>{}",
        paragraph(r#"<w:jc w:val="center"/><w:shd w:fill="EEEEEE"/>"#, "中"),
        paragraph(
            r#"<w:ind w:firstLineChars="200" w:firstLine="1"/><w:jc w:val="left"/>"#,
            "缩"
        ),
        r#"<w:p><w:r><w:t xml:space="preserve">a  b</w:t><w:br/><w:t>c</w:t><w:br w:type="page"/><w:tab/></w:r>
            <w:ins><w:r><w:t>加</w:t></w:r></w:ins><w:del><w:r><w:t>删</w:t></w:r></w:del>
            <m:oMath><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:r><m:t>2</m:t></m:r></m:den></m:f>
                <m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>3</m:t></m:r></m:sup></m:sSup></m:oMath></w:p>"#,
    );
    let html = inside(&shown(&body));
    assert_eq!(
        html,
        "<p [text-align:center;background:#eeeeee]>中</p><p [text-indent:21pt]>缩</p>\
         <p [text-align:justify]><br></p>\
         <p [text-align:justify]>a  b<br>c\t加1/2x<span [vertical-align:super;font-size:.7em;line-height:1]>3</span></p>"
    );
}

fn picture(id: &str, more: &str, crop: &str) -> String {
    format!(
        r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="1905000" cy="952500"/><wp:docPr id="1" descr="图 &quot;一&quot;"/>
            <a:graphic><pic:pic><pic:blipFill><a:blip r:embed="{id}"/>{crop}</pic:blipFill>
            <pic:spPr><a:xfrm {more}><a:ext cx="1905000" cy="952500"/></a:xfrm></pic:spPr></pic:pic></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
    )
}

#[test]
fn 图片_内联_裁剪_转过的_显示不了的写明() {
    let data = b64::encode(&png(60));
    let html = inside(&shown(&picture("rId1", "", "")));
    assert_eq!(
        html,
        format!(
            "<p [text-align:justify]><img src=\"data:image/png;base64,{data}\" alt=\"图 &quot;一&quot;\" \
             style=\"width:200px;aspect-ratio:200/100\"></p>"
        )
    );
    let html = inside(&shown(&picture("rId1", r#"rot="5400000""#, "")));
    assert!(
        html.contains("class=\"r\" style=\"width:100px;height:200px\""),
        "{html}"
    );
    assert!(html.contains("rotate(90.0deg)"), "{html}");
    let html = inside(&shown(&picture(
        "rId1",
        "",
        r#"<a:srcRect l="25000" r="25000" t="50000"/>"#,
    )));
    assert!(
        html.contains("width:200.00%;height:200.00%;left:-50.00%;top:-100.00%"),
        "{html}"
    );
    // 只有图也算有内容
    assert!(!shown(&picture("rId1", "", "")).is_blank());

    let framed =
        |text: &str| format!("<span class=\"x\" style=\"width:200px;height:100px\">{text}</span>");
    for (id, text) in [
        ("rId2", "图片未显示 · EMF"),
        ("rId5", "图片未显示"),
        ("rId9", "图片未显示"),
    ] {
        let html = inside(&shown(&picture(id, "", "")));
        assert!(html.contains(&framed(text)), "{html}");
    }
    // 合起来有上限：第二张放不下
    let two = picture("rId1", "", "").repeat(2);
    let preview = convert_with(&two, &[], &want(1 << 20, 100)).unwrap();
    let html = inside(&preview);
    assert_eq!(html.matches("<img ").count(), 1);
    assert!(
        html.contains(&framed("图片未显示 · 60 B")) && !preview.cut,
        "{html}"
    );
    // 图片不占字的上限
    let big = png(100_000);
    let preview = convert_with(
        &picture("rId1", "", ""),
        &[("word/media/a.png", &big)],
        &want(20_000, 1 << 20),
    );
    assert!(preview.unwrap().text.len() > 130_000);
    // 压缩炸弹：不解开
    let bomb = png(80 << 20);
    let preview = convert_with(
        &picture("rId1", "", ""),
        &[("word/media/a.png", &bomb)],
        &want(1 << 20, 8 << 20),
    );
    assert!(inside(&preview.unwrap()).contains("图片未显示 · 80 MB"));
}

#[test]
fn 链接只留网址_文本框放在段落后面() {
    let link = |id: &str| {
        format!(
            r#"<w:hyperlink r:id="{id}"><w:r><w:rPr><w:b/></w:rPr><w:t>点</w:t></w:r></w:hyperlink>"#
        )
    };
    let body = format!(
        "<w:p>{}{}<w:r><w:t>后</w:t></w:r></w:p>",
        link("rId3"),
        link("rId4")
    );
    let bold = "<span [font-weight:bold]>点</span>";
    assert_eq!(
        inside(&shown(&body)),
        format!(
            "<p [text-align:justify]><a href=\"https://a.b/?x=1&amp;y=&quot;2\" target=\"_blank\" \
             rel=\"noopener noreferrer\">{bold}</a>{bold}后</p>"
        )
    );
    let boxed = format!(
        r#"<w:p><w:r><mc:AlternateContent><mc:Choice><w:drawing><w:txbxContent>{}{}</w:txbxContent></w:drawing></mc:Choice>
            <mc:Fallback><w:pict><w:txbxContent>{}</w:txbxContent></w:pict></mc:Fallback></mc:AlternateContent><w:t>前</w:t></w:r></w:p>"#,
        paragraph("", "框"),
        picture("rId1", "", ""),
        paragraph("", "框")
    );
    let html = inside(&shown(&boxed));
    assert!(
        html.starts_with(
            "<p [text-align:justify]>前</p><div class=\"b\"><p [text-align:justify]>框</p><p"
        ),
        "{html}"
    );
    assert_eq!(
        (html.matches('框').count(), html.matches("<img").count()),
        (1, 1)
    );
}

#[test]
fn 表格_合并_底色_头一行的样式() {
    let cell = |props: &str, text: &str| {
        format!(
            "<w:tc><w:tcPr>{props}</w:tcPr>{}</w:tc>",
            paragraph(r#"<w:jc w:val="left"/>"#, text)
        )
    };
    let body = format!(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="t"/><w:tblW w:w="5000" w:type="pct"/><w:tblLook w:val="0620"/></w:tblPr>
            <w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="1000"/><w:gridCol w:w="2000"/></w:tblGrid>
            <w:tr>{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr></w:tbl>"#,
        cell(r#"<w:vMerge w:val="restart"/>"#, "甲"),
        cell(r#"<w:gridSpan w:val="2"/>"#, "乙"),
        cell("<w:vMerge/>", ""),
        cell(r#"<w:shd w:fill="FBE3E1"/><w:vAlign w:val="center"/>"#, "1"),
        cell("", "2"),
        cell("<w:vMerge/>", ""),
        cell("", "3"),
        cell(r#"<w:vMerge/>"#, "4"),
    );
    let head = "[font-weight:bold;color:#ffffff;background:#4472c4]";
    assert_eq!(
        inside(&shown(&body)),
        format!(
            "<table class=\"g\"[width:100%]><colgroup><col style=\"width:25.00%\"><col style=\"width:25.00%\">\
             <col style=\"width:50.00%\"></colgroup><tbody>\
             <tr><td {head} rowspan=\"3\"><p>甲</p></td><td {head} colspan=\"2\"><p>乙</p></td></tr>\
             <tr><td [background:#fbe3e1;vertical-align:middle]><p>1</p></td><td><p>2</p></td></tr>\
             <tr><td><p>3</p></td><td><p>4</p></td></tr></tbody></table>"
        )
    );
    // 没有边框的（拿来排版的）不画线；隔行的底色
    let plain = format!("<w:tbl><w:tr>{}</w:tr></w:tbl>", cell("", "x"));
    assert!(inside(&shown(&plain)).starts_with("<table><tbody>"));
    let banded = body.replace("0620", "0420");
    let html = inside(&shown(&banded));
    assert!(
        html.contains("<td [background:#d9e2f3]><p>2</p></td></tr><tr><td><p>3</p>"),
        "{html}"
    );
}

#[test]
fn 太长的截在一块的末尾_标签都收好() {
    let long = "字".repeat(100);
    let heading = paragraph(r#"<w:pStyle w:val="1"/>"#, &long);
    let preview = convert_with(&heading.repeat(20), &[], &want(3000, 0)).unwrap();
    let html = inside(&preview);
    assert!(preview.cut && html.ends_with("</h1>"), "{html}");
    let count = html.matches("<h1").count();
    assert!((1..20).contains(&count) && preview.outline.len() == count);
    // 表格截在一行的末尾
    let row = format!("<w:tr><w:tc>{}</w:tc></w:tr>", paragraph("", &long));
    let table = format!("<w:tbl>{}</w:tbl>{}", row.repeat(20), paragraph("", "后面"));
    let preview = convert_with(&table, &[], &want(3000, 0)).unwrap();
    let html = inside(&preview);
    assert!(
        preview.cut && html.ends_with("</tr></tbody></table>"),
        "{html}"
    );
    assert!((1..20).contains(&html.matches("<tr>").count()));
}

#[test]
fn 页眉页脚批注写明没带_空的文件说没有字() {
    let header = |text: &str| format!(r#"<w:hdr xmlns:w="w">{}</w:hdr>"#, paragraph("", text));
    let body = paragraph("", "正文");
    let more = |text: &str| {
        let part = header(text);
        let files: [(&str, &[u8]); 1] = [("word/header1.xml", part.as_bytes())];
        convert_with(&body, &files, &want(1 << 20, 0))
            .unwrap()
            .body_only
    };
    assert!(more("公司") && !more("  "));
    assert!(shown("<w:p/><w:p/>").is_blank());
    // 纸照文件的大小
    let section = r#"<w:sectPr><w:pgSz w:w="16838" w:h="11906"/><w:pgMar w:left="720" w:right="1e99" w:top="x"/></w:sectPr>"#;
    let html = shown(&format!("{body}{section}")).text;
    assert!(
        html.contains(".page{max-width:841.9pt;padding:72pt 2000pt 72pt 36pt;font-size:10.5pt}"),
        "{html}"
    );
}

#[test]
fn 写坏的_套得很深的不崩() {
    let deep = |tag: &str, count: usize| {
        format!(
            "{}{}{}",
            format!("<w:{tag}>").repeat(count),
            paragraph("", "底"),
            format!("</w:{tag}>").repeat(count)
        )
    };
    for body in [
        deep("ins", 3000),
        deep("customXml", 3000),
        format!("<w:p>{}</w:p>", deep("smartTag", 3000)),
        format!("<w:p><w:r>{}</w:r></w:p>", deep("AlternateContent", 3000)),
        "<w:tbl><w:tr><w:tc>".repeat(500) + "<w:p/>" + &"</w:tc></w:tr></w:tbl>".repeat(500),
        "<w:tbl/>".into(),
        "<w:tbl><w:tr/><w:tr><w:tc/></w:tr><w:tr><w:tc><w:tcPr><w:vMerge/><w:gridSpan w:val=\"99999999\"/></w:tcPr></w:tc></w:tr></w:tbl>".into(),
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="99"/><w:numId w:val="1"/></w:numPr><w:ind w:left="1e300"/></w:pPr></w:p>"#.into(),
    ] {
        let _ = convert_with(&body, &[], &want(1 << 20, 0));
    }
    // 样式绕成圈、缺文件
    let loops = r#"<w:styles xmlns:w="w"><w:style w:styleId="a"><w:basedOn w:val="b"/></w:style><w:style w:styleId="b"><w:basedOn w:val="a"/></w:style></w:styles>"#;
    let body = paragraph(r#"<w:pStyle w:val="a"/>"#, "字");
    for styles in [loops.as_bytes(), b"<", b""] {
        let got = convert_with(&body, &[("word/styles.xml", styles)], &want(1 << 20, 0)).unwrap();
        assert!(got.text.contains('字'));
    }
}
