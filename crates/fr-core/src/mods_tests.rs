use serde_json::json;

use super::*;

fn text(text: &str) -> Span {
    Span {
        text: text.to_string(),
        ..Span::default()
    }
}

#[test]
fn 读出一行几块() {
    let tree = json!({ "type": "Box", "props": { "gap": "md", "alignItems": "center" }, "children": [
        { "type": "Box", "props": { "width": 9, "flexShrink": 0 }, "children": [
            { "type": "Text", "props": { "dimColor": true }, "children": ["Context"] }] },
        { "type": "Box", "props": { "width": "40%", "backgroundColor": "promptBorder", "height": 1 }, "children": [] },
        { "type": "Text", "props": { "wrap": "truncate" }, "children": ["157k / ", 200, null, false] },
    ] });
    let Some(Node::Box { style, kids }) = read(&tree) else {
        panic!()
    };
    assert_eq!(
        (style.column, style.gap, style.align),
        (false, 2, Place::Center)
    );
    assert_eq!(kids.len(), 3);
    let Node::Box { style, .. } = &kids[0] else {
        panic!()
    };
    assert_eq!((style.width, style.firm), (Some(9), true));
    let Node::Box { style, .. } = &kids[1] else {
        panic!()
    };
    assert_eq!((style.share, style.width), (Some(40), None));
    assert_eq!(style.back, "border");
    assert_eq!(
        kids[2],
        Node::Text {
            spans: vec![text("157k / 200")],
            cut: true
        }
    );
}

#[test]
fn 套着的字各有各的样子() {
    let tree = json!({ "type": "Text", "props": { "color": "warning", "bold": true }, "children": [
        "7d ",
        { "type": "Text", "props": { "color": "#D03B3B" }, "children": ["78%"] },
        { "type": "Text", "props": { "bold": false, "dimColor": true }, "children": "\u{1b}[31m resets\u{1b}[0m" },
        { "type": "Link", "props": { "url": "https://example.com", "label": " 看" } },
    ] });
    let Some(Node::Text { spans, cut }) = read(&tree) else {
        panic!()
    };
    assert!(!cut);
    let shown: Vec<_> = (spans.iter())
        .map(|span| (span.text.as_str(), span.color.as_str(), span.bold, span.dim))
        .collect();
    assert_eq!(
        shown,
        [
            ("7d ", "warn", true, false),
            ("78%", "#d03b3b", true, false),
            (" resets", "warn", false, true),
            (" 看", "warn", true, false),
        ]
    );
}

#[test]
fn 一格一格的图解成一截截() {
    let cell = |glyph: char, fore: u32, back: u32| {
        [glyph as u32, fore, back]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect::<Vec<u8>>()
    };
    const PLAIN: u32 = 0x0100_0000;
    let cells: Vec<u8> = [
        cell(' ', PLAIN, PLAIN),
        cell('█', 0x3987e5, PLAIN),
        cell('█', 0x3987e5, PLAIN),
        cell('▄', 0xd95926, 0x101010),
        cell(' ', PLAIN, PLAIN),
        cell(' ', PLAIN, PLAIN),
    ]
    .concat();
    let props = json!({ "columns": 3, "rows": 2, "cells": crate::b64::encode(&cells) });
    let tree = json!({ "type": "Raster", "props": props, "raster": { "plugin": "x" } });
    let Some(Node::Raster { columns, rows }) = read(&tree) else {
        panic!()
    };
    assert_eq!(columns, 3);
    let blue = |text: &str| Span {
        color: "#3987e5".into(),
        ..self::text(text)
    };
    assert_eq!(rows[0], [text(" "), blue("██")]);
    assert_eq!(
        (rows[1][0].color.as_str(), rows[1][0].back.as_str()),
        ("#d95926", "#101010")
    );
    assert_eq!(rows[1][1], text("  "));
    // 少了几格的不画
    let short =
        json!({ "type": "Raster", "props": { "columns": 9, "rows": 2, "cells": props["cells"] } });
    assert_eq!(read(&short), None);
}

#[test]
fn 进度条和不认识的() {
    let bar = json!({ "type": "Progress", "props": { "label": "Index", "value": 30, "max": 60, "color": "claude" } });
    assert_eq!(
        read(&bar),
        Some(Node::Bar {
            label: "Index".into(),
            note: String::new(),
            fill: Some(50),
            color: "claude".into()
        })
    );
    let button = json!({ "type": "Button", "props": { "key": "go", "label": "Go" } });
    assert!(matches!(read(&button), Some(Node::Text { .. })));
    assert_eq!(read(&json!({ "type": "Client", "props": {} })), None);
    assert_eq!(
        read(&json!({ "type": "Box", "props": { "display": "none" } })),
        None
    );
    // 太深的不往下读，也不会把栈用完
    let mut deep = json!("里面");
    for _ in 0..200 {
        deep = json!({ "type": "Box", "props": {}, "children": [deep] });
    }
    assert!(read(&deep).is_some());
}

#[test]
fn 颜色归成几种() {
    for (name, want) in [
        ("#ABC", "#aabbcc"),
        ("#3987e5ff", "#3987e5"),
        ("rgb(1, 2, 255)", "#0102ff"),
        ("purple_FOR_SUBAGENTS_ONLY", "purple"),
        ("ansi:redBright", "red"),
        ("suggestion", "accent"),
        ("text", ""),
        ("#nothex", ""),
        ("说不清", ""),
    ] {
        assert_eq!(tone(name), want, "{name}");
    }
}

#[test]
fn 上下文的明细() {
    let file = json!({
        "used": 30000, "max": 200000,
        "parts": [
            { "id": "free_space", "name": "Free space", "tokens": 170000, "kind": "free" },
            { "id": "system_tools", "name": "System tools", "tokens": 14000, "kind": "used" },
            { "id": "mcp_tools_deferred", "name": "MCP tools (deferred)", "tokens": 900, "kind": "deferred" },
            { "id": "mcp_tools", "name": "MCP tools", "tokens": 16000, "kind": "used" },
            { "id": "agents_of_tomorrow", "name": "Later", "tokens": 5, "kind": "used" },
            { "id": "messages", "name": "Messages", "tokens": 0, "kind": "used" },
        ],
        "tools": [
            { "name": "mcp__a__x", "server": "a", "tokens": 1000, "loaded": true },
            { "name": "mcp__b__x", "server": "b", "tokens": 7000, "loaded": true },
            { "name": "mcp__a__y", "server": "a", "tokens": 8000, "loaded": true },
            { "name": "mcp__c__y", "server": "c", "tokens": 8000, "loaded": false },
        ],
    });
    let usage = Usage::read(&file).unwrap();
    let names: Vec<_> = usage.parts.iter().map(|part| part.id.as_str()).collect();
    assert_eq!(
        names,
        [
            "mcp_tools",
            "system_tools",
            "agents_of_tomorrow",
            "free_space",
            "mcp_tools_deferred"
        ]
    );
    let more: Vec<_> = (usage.parts[0].more.iter())
        .map(|one| (one.name.as_str(), one.tokens))
        .collect();
    assert_eq!(more, [("a", 9000), ("b", 7000)]);
    assert_eq!(usage.parts[2].label(), "Later");
    assert_eq!(Usage::read(&json!({})), None);
}
