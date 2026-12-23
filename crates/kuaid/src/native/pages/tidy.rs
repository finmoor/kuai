//! 插件给的内容收拾一遍再发给各端：去掉控制字符，路径、网址不对的去掉，太长、太深的截掉。各端照着画
//! 就行，插件给了怪东西也画不坏。

use std::path::Path;

use fr_core::form::{self, Field};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::view::{Block, Button, Changed, Confirm, Item, Row, Shape};
use fr_plugin::proto::TerminalPlan;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// 一次给的字加起来最多这么多字节
const BYTES: usize = 2 << 20;
/// 一段字（正文、代码、对比）
const TEXT: usize = 512 << 10;
/// 一行字（名称、说明、按钮、格子）最多几个字
const LINE: usize = 500;
/// 一共几块，连同组里的
const BLOCKS: usize = 500;
/// 组套几层，左栏、列表的一项套几层
const DEPTH: usize = 5;
/// 左栏、一张列表一共几项
const ITEMS: usize = 1000;
/// 一张表几行、几列
const ROWS: usize = 1000;
const COLUMNS: usize = 30;
/// 名称和值几对
const PAIRS: usize = 500;
/// 一处几个按钮
const BUTTONS: usize = 20;
/// 一张表单几格
const FIELDS: usize = 50;
/// 网页在面板里最高多少像素
const HEIGHT: u32 = 2000;

/// 收拾好的：变了的几样、要运行的终端、写得不对的（给写插件的人看，写进日志）。
#[derive(Default)]
pub struct Tidied {
    pub changed: Changed,
    pub terminal: Option<TerminalPlan>,
    pub faults: Vec<String>,
}

/// 插件给的几样各读各的：一样写坏了不连累别的。
pub fn tidy(raw: Map<String, Value>) -> Tidied {
    let mut tidy = Tidy {
        left: BYTES,
        blocks: BLOCKS,
        faults: Vec::new(),
    };
    let mut out = Tidied::default();
    for (key, value) in raw {
        let faults = &mut tidy.faults;
        match key.as_str() {
            "title" => out.changed.title = read(&key, value, faults).map(|text| tidy.line(text)),
            "item" => out.changed.item = read(&key, value, faults).map(|text| tidy.line(text)),
            "side" => {
                out.changed.side = read(&key, value, faults).map(|items| tidy.items(items));
            }
            "buttons" => {
                out.changed.buttons = read(&key, value, faults).map(|all| tidy.buttons(all));
            }
            "blocks" => {
                faults.extend(fr_core::view::faults(&value));
                out.changed.blocks = read(&key, value, faults).map(|blocks| tidy.whole(blocks));
            }
            "web" => {
                let page = read(&key, value, faults);
                out.changed.web = page.and_then(|mut page: fr_core::plugins::WebPage| {
                    page.height = page.height.min(HEIGHT);
                    match page.check() {
                        Ok(()) => Some(page),
                        Err(said) => {
                            faults.push(format!("web：{said}"));
                            None
                        }
                    }
                });
            }
            "terminal" => out.terminal = read(&key, value, faults),
            _ => {}
        }
    }
    out.faults = tidy.faults;
    out
}

fn read<T: DeserializeOwned>(key: &str, value: Value, faults: &mut Vec<String>) -> Option<T> {
    // 写了 null 的当没写
    if value.is_null() {
        return None;
    }
    serde_json::from_value(value)
        .inspect_err(|err| faults.push(format!("{key}：{err}")))
        .ok()
}

struct Tidy {
    /// 还能给几个字节
    left: usize,
    /// 还能给几块
    blocks: usize,
    faults: Vec<String>,
}

/// 认得的种类写得不对：只写一句话。种类不留，留着的话各端读回来又当成那一种。
fn broken(text: String) -> Shape {
    Shape::Other {
        kind: String::new(),
        text,
    }
}

fn says(text: String) -> Block {
    Block {
        id: String::new(),
        what: Shape::Text { text },
    }
}

impl Tidy {
    /// 从还剩的里面扣掉；不够了返回 false。
    fn take(&mut self, bytes: usize) -> bool {
        let fits = bytes <= self.left;
        self.left = self.left.saturating_sub(bytes);
        fits
    }

    /// 一行字。
    fn line(&mut self, text: String) -> String {
        let text = crate::models::strip_ansi(&text);
        let first = text.trim().lines().next().unwrap_or_default();
        let mut out: String = first
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .take(LINE)
            .collect();
        if out.len() < first.len() && out.chars().count() == LINE {
            out.push('…');
        }
        match self.take(out.len()) {
            true => out,
            false => String::new(),
        }
    }

    /// 几行字：留着换行和制表符。
    fn text(&mut self, text: String) -> String {
        let text = crate::models::strip_ansi(&text);
        let mut out: String = (text.chars())
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        let most = TEXT.min(self.left);
        if out.len() > most {
            let end = (0..=most)
                .rev()
                .find(|at| out.is_char_boundary(*at))
                .unwrap_or(0);
            out.truncate(end);
            out.push('…');
        }
        self.take(out.len());
        out
    }

    /// 编号：原样，只去掉控制字符。
    fn id(&mut self, id: String) -> String {
        let id: String = id.chars().filter(|c| !c.is_control()).take(LINE).collect();
        self.take(id.len());
        id
    }

    /// 图标的名字：不认得的去掉。
    fn icon(&mut self, icon: String) -> String {
        if icon.is_empty() || fr_core::view::ICONS.contains(&icon.as_str()) {
            return icon;
        }
        let said = format!("没有名为 {} 的图标", self.id(icon));
        if !self.faults.contains(&said) {
            self.faults.push(said);
        }
        String::new()
    }

    fn items(&mut self, items: Vec<Item>) -> Vec<Item> {
        let mut left = ITEMS;
        self.items_in(items, &mut left, DEPTH)
    }

    fn items_in(&mut self, items: Vec<Item>, left: &mut usize, depth: usize) -> Vec<Item> {
        let mut out = Vec::new();
        for item in items {
            if *left == 0 || self.left == 0 {
                break;
            }
            *left -= 1;
            let text = self.line(item.text);
            if text.is_empty() {
                continue;
            }
            out.push(Item {
                id: self.id(item.id),
                text,
                detail: self.line(item.detail),
                status: item.status,
                icon: self.icon(item.icon),
                group: self.line(item.group),
                children: match depth {
                    0 | 1 => Vec::new(),
                    depth => self.items_in(item.children, left, depth - 1),
                },
                url: web(item.url),
                path: existing(item.path),
                session: self.id(item.session),
            });
        }
        out
    }

    fn buttons(&mut self, buttons: Vec<Button>) -> Vec<Button> {
        (buttons.into_iter())
            .map(|button| Button {
                id: self.id(button.id),
                text: self.line(button.text),
                style: button.style,
                confirm: button.confirm.map(|ask| Confirm {
                    title: self.line(ask.title),
                    text: self.text(ask.text),
                    button: self.line(ask.button),
                }),
            })
            .filter(|button| !button.id.is_empty() && !button.text.is_empty())
            .take(BUTTONS)
            .collect()
    }

    /// 整个 `blocks`：截掉了的在末尾写明。
    fn whole(&mut self, blocks: Vec<Block>) -> Vec<Block> {
        let mut out = self.inner(blocks, DEPTH);
        if self.left == 0 || self.blocks == 0 {
            out.push(says(tr("内容过长，仅显示前面的部分。").to_string()));
        }
        out
    }

    fn inner(&mut self, blocks: Vec<Block>, depth: usize) -> Vec<Block> {
        let mut out = Vec::new();
        for block in blocks {
            if self.left == 0 || self.blocks == 0 {
                break;
            }
            self.blocks -= 1;
            let id = self.id(block.id);
            let (what, more) = self.shape(block.what, depth);
            out.push(Block { id, what });
            out.extend(more.map(says));
        }
        out
    }

    /// 一块，和截掉了的话跟在它后面的一句。
    fn shape(&mut self, shape: Shape, depth: usize) -> (Shape, Option<String>) {
        let mut more = None;
        let shape = match shape {
            Shape::Text { text } => Shape::Text {
                text: self.text(text),
            },
            Shape::Code { text, lang } => Shape::Code {
                text: self.text(text),
                lang: self.line(lang),
            },
            Shape::Diff { text } => Shape::Diff {
                text: self.text(text),
            },
            Shape::Image { path, alt } => match Path::new(&path).is_file() {
                true if !existing(path.clone()).is_empty() => Shape::Image {
                    path,
                    alt: self.line(alt),
                },
                _ => {
                    self.faults
                        .push(format!("image.path 不是主机上文件的完整路径：{path}"));
                    let alt = self.line(alt);
                    broken(match alt.is_empty() {
                        true => tr("图片不存在").to_string(),
                        false => alt,
                    })
                }
            },
            Shape::Table { mut columns, rows } => {
                if rows.len() > ROWS {
                    more = Some(tf!(
                        "仅显示前 {n} 行，共 {all} 行。",
                        n = ROWS,
                        all = rows.len()
                    ));
                }
                columns.truncate(COLUMNS);
                for column in &mut columns {
                    column.name = self.line(std::mem::take(&mut column.name));
                }
                let mut kept = Vec::new();
                for row in rows.into_iter().take(ROWS) {
                    if self.left == 0 {
                        break;
                    }
                    let cells = row.cells.into_iter().take(COLUMNS);
                    kept.push(Row {
                        id: self.id(row.id),
                        cells: cells.map(|cell| self.line(cell)).collect(),
                        buttons: self.buttons(row.buttons),
                    });
                }
                Shape::Table {
                    columns,
                    rows: kept,
                }
            }
            Shape::Pairs { pairs } => Shape::Pairs {
                pairs: (pairs.into_iter().take(PAIRS))
                    .map(|(name, value)| (self.line(name), self.text(value)))
                    .collect(),
            },
            Shape::List { items } => {
                if items.len() > ITEMS {
                    let all = items.len();
                    more = Some(tf!("仅显示前 {n} 项，共 {all} 项。", n = ITEMS, all));
                }
                Shape::List {
                    items: self.items(items),
                }
            }
            Shape::Form {
                fields,
                values,
                set,
                submit,
            } => self.form(fields, values, set, submit),
            Shape::Buttons { buttons } => Shape::Buttons {
                buttons: self.buttons(buttons),
            },
            Shape::Progress { text, done, total } => {
                // 不是数的当不知道
                let sane = |n: f64| if n.is_finite() && n > 0.0 { n } else { 0.0 };
                let total = sane(total);
                Shape::Progress {
                    text: self.line(text),
                    done: match total > 0.0 {
                        true => sane(done).min(total),
                        false => sane(done),
                    },
                    total,
                }
            }
            Shape::Group {
                title,
                blocks,
                open,
            } => Shape::Group {
                title: self.line(title),
                blocks: match depth {
                    0 | 1 => Vec::new(),
                    depth => self.inner(blocks, depth - 1),
                },
                open,
            },
            Shape::Other { kind, text } => {
                let text = self.text(text);
                match kind.is_empty() {
                    // 认得的种类写坏了：没有自己的字也说一声，不悄悄少一块
                    true if text.is_empty() => broken(tr("无法显示此内容").to_string()),
                    _ => Shape::Other {
                        kind: self.line(kind),
                        text,
                    },
                }
            }
        };
        (shape, more)
    }

    /// 字段照清单里的规矩查。密码类的值不给各端，只说填了；选项不能现问插件（`source`）：这些字段不在
    /// 清单里，没处问。
    fn form(
        &mut self,
        mut fields: Vec<Field>,
        values: form::Values,
        set: Vec<String>,
        submit: String,
    ) -> Shape {
        fields.truncate(FIELDS);
        if let Err(said) = form::check_fields(&fields) {
            self.faults.push(format!("form：{said}"));
            return broken(tr("表单无效").to_string());
        }
        for field in &mut fields {
            field.source = false;
            for text in [
                &mut field.label,
                &mut field.label_en,
                &mut field.hint,
                &mut field.hint_en,
                &mut field.example,
            ] {
                *text = self.line(std::mem::take(text));
            }
        }
        let bytes = serde_json::to_string(&values).map_or(0, |text| text.len());
        let values = match self.take(bytes) {
            true => form::declared(&fields, &values),
            false => form::Values::new(),
        };
        let (values, mut filled) = form::public(&fields, &values);
        let secret = |id: &String| {
            (fields.iter()).any(|field| field.id == *id && field.kind == form::Kind::Secret)
        };
        for id in set {
            if secret(&id) && !filled.contains(&id) {
                filled.push(id);
            }
        }
        Shape::Form {
            fields,
            values,
            set: filled,
            submit: self.line(submit),
        }
    }
}

/// 只许网页的地址。
fn web(url: String) -> String {
    let fine = (url.starts_with("https://") || url.starts_with("http://"))
        && !url.chars().any(|c| c.is_control() || c.is_whitespace());
    if fine { url } else { String::new() }
}

/// 主机上有的完整路径。
fn existing(path: String) -> String {
    let there = !path.is_empty()
        && !path.chars().any(char::is_control)
        && Path::new(&path).is_absolute()
        && Path::new(&path).exists();
    if there { path } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn blocks(value: Value) -> (Vec<Block>, Vec<String>) {
        let Value::Object(raw) = json!({ "blocks": value }) else {
            unreachable!()
        };
        let done = tidy(raw);
        (done.changed.blocks.unwrap_or_default(), done.faults)
    }

    #[test]
    fn 一样写坏了不连累别的_没给的不算变了() {
        let Value::Object(raw) = json!({
            "title": "甲\u{1b}[31m\n乙", "side": "x", "item": null, "more": 1,
            "web": { "port": 80, "path": "/short/" },
            "buttons": [{ "id": "a", "text": "好" }, { "id": "", "text": "没编号" }, { "id": "b" }],
        }) else {
            unreachable!()
        };
        let done = tidy(raw);
        assert_eq!(done.changed.title.as_deref(), Some("甲"));
        assert!(done.changed.side.is_none() && done.changed.item.is_none());
        assert!(done.changed.blocks.is_none() && done.changed.web.is_none());
        assert_eq!(done.changed.buttons.unwrap().len(), 1);
        assert_eq!(done.faults.len(), 2, "{:?}", done.faults);
    }

    #[test]
    fn 路径要在主机上_网址只许网页的_密码不给各端() {
        let here = std::env::current_exe().unwrap();
        let (found, faults) = blocks(json!([
            { "kind": "image", "path": here, "alt": "x" },
            { "kind": "image", "path": "logo.png", "alt": "标志" },
            { "kind": "list", "items": [
                { "text": "好", "url": "https://a.example/x", "path": here },
                { "text": "坏", "url": "javascript:alert(1)", "path": "../x" },
                { "text": "", "url": "https://a.example" } ] },
            { "id": "f", "kind": "form", "fields": [
                { "id": "name", "source": true }, { "id": "token", "kind": "secret" },
                { "id": "key", "kind": "secret" } ],
              "values": { "name": "甲", "token": "秘密", "other": 1 }, "set": ["key", "name"] },
            { "kind": "form", "fields": [{ "id": "a" }, { "id": "a" }] },
        ]));
        assert!(matches!(&found[0].what, Shape::Image { .. }));
        assert_eq!(found[1].what, broken("标志".into()));
        let Shape::List { items } = &found[2].what else {
            panic!("{found:?}");
        };
        assert_eq!(items.len(), 2);
        assert!(!items[0].url.is_empty() && !items[0].path.is_empty());
        assert!(items[1].url.is_empty() && items[1].path.is_empty());
        let Shape::Form {
            fields,
            values,
            set,
            ..
        } = &found[3].what
        else {
            panic!("{found:?}");
        };
        assert!(!fields[0].source);
        assert_eq!(json!(values), json!({ "name": "甲" }));
        assert_eq!(set, &["token", "key"]);
        assert_eq!(found[4].what, broken("表单无效".into()));
        assert_eq!(faults.len(), 2, "{faults:?}");
    }

    #[test]
    fn 写错的说清是哪一格_各端读回来不会当成空的一块() {
        let (found, faults) = blocks(json!([
            { "id": "a", "kind": "form", "fields": [{ "id": "x" }, { "id": "y", "kind": "select" }] },
            { "kind": "table", "rows": [{ "cells": ["1"], "buttons": [{ "id": 3 }] }] },
            { "text": "没写种类" },
            { "kind": "code", "lang": "rust" },
            { "kind": "later" },
        ]));
        assert!(
            faults[0].starts_with(
                "blocks[0]（form）：fields[1]：unknown variant `select`, expected one of `text`"
            ),
            "{faults:?}"
        );
        assert!(faults[1].starts_with("blocks[1]（table）：rows[0]：invalid type: integer `3`"));
        assert_eq!(faults[2], "blocks[2]：没有写 kind");
        assert_eq!(faults[3], "blocks[3]（code）：没有写 text");
        assert_eq!(faults.len(), 4, "{faults:?}");
        let again: Vec<Block> = serde_json::from_value(json!(found)).unwrap();
        let said: Vec<Shape> = again.into_iter().map(|block| block.what).collect();
        let other = |kind: &str, text: &str| Shape::Other {
            kind: kind.into(),
            text: text.into(),
        };
        assert_eq!(
            said,
            [
                other("", "无法显示此内容"),
                other("", "无法显示此内容"),
                other("", "没写种类"),
                other("", "无法显示此内容"),
                other("later", ""),
            ]
        );
    }

    #[test]
    fn 太多_太深_太长的截掉_写明() {
        let row = json!({ "cells": ["x"] });
        let (found, _) = blocks(json!([
            { "kind": "table", "columns": [{ "name": "a" }], "rows": vec![row; ROWS + 5] }
        ]));
        let Shape::Table { rows, .. } = &found[0].what else {
            panic!();
        };
        assert_eq!((rows.len(), found.len()), (ROWS, 2));
        // 组套着组
        let mut deep = json!({ "kind": "text", "text": "底" });
        for _ in 0..50 {
            deep = json!({ "kind": "group", "title": "组", "blocks": [deep] });
        }
        let (found, _) = blocks(json!([deep]));
        let depth = |mut at: &Block| {
            let mut depth = 0;
            while let Shape::Group { blocks, .. } = &at.what {
                depth += 1;
                let Some(next) = blocks.first() else { break };
                at = next;
            }
            depth
        };
        assert_eq!(depth(&found[0]), DEPTH);
        // 一段太长、加起来太长、块太多
        let long = "字".repeat(TEXT);
        let (found, _) = blocks(json!(vec![json!({ "kind": "text", "text": long }); 20]));
        let bytes = serde_json::to_string(&found).unwrap().len();
        assert!(bytes < BYTES + 4096, "{bytes}");
        let last = json!(found.last().unwrap());
        assert!(last["text"].as_str().unwrap().starts_with("内容过长"));
        let (found, _) = blocks(json!(vec![json!({ "kind": "text", "text": "x" }); 2000]));
        assert_eq!(found.len(), BLOCKS + 1);
        // 不是数的进度
        let (found, _) = blocks(json!([{ "kind": "progress", "done": 9, "total": -1 },
                                       { "kind": "progress", "done": 9, "total": 3 }]));
        assert_eq!(json!(found[0])["total"], json!(0.0));
        assert_eq!(json!(found[1])["done"], json!(3.0));
    }
}
