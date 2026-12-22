//! 插件的页面、面板里是什么（`plugin.view.*`）：插件给一份声明，各端照自己的样子画，不运行它的代码。
//!
//! 内容三选一：几块（[`Block`]）、一个网页、一个终端。插件给的先由 kuaid 查一遍再发给各端，各端不用防怪
//! 东西；不认得的、写坏的块读成 [`Shape::Other`]，画它的 `text`。

use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::form::{Field, Values};
use crate::plugins::{Target, WebPage};

/// `plugin.view.open`：打开一个页面或面板，一直不结束。每一块是一个 [`Chunk`]，取消、断开就是关。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenAsk {
    /// 页面：`插件/编号`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub page: String,
    /// 面板：`插件/编号`
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub panel: String,
    /// 面板对着的会话；名字、目录、程序由 kuaid 填
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
    /// 左栏先选着哪一项：断线重连以后接着看原来那一项
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// 是终端的话先开多大；没写是 80×24，接上时再照那一端的改
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cols: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rows: u16,
}

fn is_zero(value: &u16) -> bool {
    *value == 0
}

/// `plugin.view.select`：点了左栏的 `item`。换了的从 [`OpenAsk`] 那个请求里来，在这个回答之前。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectAsk {
    /// [`Chunk::view`]
    pub view: String,
    pub item: String,
}

/// `plugin.view.action`：点了按钮、提交了表单。回 [`crate::plugins::Outcome`]。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionAsk {
    pub view: String,
    /// 按钮的编号；表单是那一块的编号
    pub action: String,
    /// 表格里的按钮：那一行的编号。别的不写，是左栏选着的那一项
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// 表单里填的（[`crate::form::submit`]）
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
}

/// [`OpenAsk`] 回的一块。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Chunk {
    /// 开着的这一个：选、点、要网页的票（[`crate::plugins::TicketAsk`]）都带着它
    pub view: String,
    pub state: State,
    /// 正在第几次重新启动插件
    #[serde(default, skip_serializing_if = "is_none")]
    pub attempt: u32,
    /// 整份：头一块、插件重新启动以后、换成了另一种内容。画着的都换掉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
    /// 变了的几样，各样整份换
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<Changed>,
}

fn is_none(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Up,
    /// 插件退出了，正在重新启动：上一份留着，点不了
    Restarting,
}

/// 现在画着的：各端收到一块就 [`Shown::take`]。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    pub view: String,
    pub state: State,
    pub attempt: u32,
    pub content: Content,
}

impl Shown {
    pub fn take(&mut self, chunk: Chunk) {
        self.view = chunk.view;
        self.state = chunk.state;
        self.attempt = chunk.attempt;
        if let Some(content) = chunk.content {
            self.content = content;
        }
        if let Some(changed) = chunk.changed {
            self.content.take(changed);
        }
    }
}

/// 一份内容。`web`、`terminal` 都没有的是几块。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Content {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// 左栏里选着哪一项
    #[serde(skip_serializing_if = "String::is_empty")]
    pub item: String,
    /// 左栏；空的不画
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub side: Vec<Item>,
    /// 标题右边的按钮
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Button>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<Block>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<WebPage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<Terminal>,
}

/// 页面里的终端：`term.attach` 接上，关了页面就结束。不在会话列表里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    /// 终端的编号
    pub term: String,
}

/// 变了的几样；没有的没变。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<Vec<Item>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buttons: Option<Vec<Button>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Vec<Block>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<WebPage>,
}

impl Changed {
    pub fn is_empty(&self) -> bool {
        *self == Changed::default()
    }

    /// 后来的 `next` 并进来。
    pub fn then(&mut self, next: Changed) {
        fn put<T>(old: &mut Option<T>, new: Option<T>) {
            if new.is_some() {
                *old = new;
            }
        }
        put(&mut self.title, next.title);
        put(&mut self.item, next.item);
        put(&mut self.side, next.side);
        put(&mut self.buttons, next.buttons);
        put(&mut self.blocks, next.blocks);
        put(&mut self.web, next.web);
    }
}

impl Content {
    /// 给了哪样换哪样。几块和网页只有一样：给了一样，另一样就没了。
    pub fn take(&mut self, changed: Changed) {
        if changed.web.is_some() {
            self.blocks.clear();
        } else if changed.blocks.is_some() {
            self.web = None;
        }
        fn put<T>(old: &mut T, new: Option<T>) {
            if let Some(new) = new {
                *old = new;
            }
        }
        put(&mut self.title, changed.title);
        put(&mut self.item, changed.item);
        put(&mut self.side, changed.side);
        put(&mut self.buttons, changed.buttons);
        put(&mut self.blocks, changed.blocks);
        if changed.web.is_some() {
            self.web = changed.web;
        }
    }

    /// 编号是 `id` 的表单。
    pub fn form(&self, id: &str) -> Option<&Block> {
        fn find<'a>(blocks: &'a [Block], id: &str) -> Option<&'a Block> {
            blocks.iter().find_map(|block| match &block.what {
                Shape::Form { .. } if block.id == id => Some(block),
                Shape::Group { blocks, .. } => find(blocks, id),
                _ => None,
            })
        }
        find(&self.blocks, id)
    }
}

/// 左栏的一项，列表里的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub text: String,
    /// 右边的小字
    #[serde(skip_serializing_if = "String::is_empty")]
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub status: Option<Status>,
    /// Kuai 自带的图标的名字（`tag`、`fileText`）；不认得的不画
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// 分段：写在这一段头一项上面
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Item>,
    /// 点了去哪，只在列表里：网址、主机上的文件、会话
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub session: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Busy,
    Warn,
    Error,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Button {
    pub id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub style: Option<Style>,
    /// 点了先问
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<Confirm>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    Primary,
    Danger,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Confirm {
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// 确定的那个按钮上的字；没写就是点的那个按钮的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub button: String,
}

/// 一块。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Block {
    /// 内容换了以后，同一个编号的表单留着没提交的字、组留着开合
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(flatten)]
    pub what: Shape,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Shape {
    /// Markdown
    Text { text: String },
    Code {
        text: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        lang: String,
    },
    /// 统一格式的对比
    Diff { text: String },
    Image {
        /// 主机上的完整路径
        path: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        alt: String,
    },
    Table {
        #[serde(default)]
        columns: Vec<Column>,
        #[serde(default)]
        rows: Vec<Row>,
    },
    /// 名称和值
    Pairs {
        #[serde(default, deserialize_with = "pairs")]
        pairs: Vec<(String, String)>,
    },
    List {
        #[serde(default)]
        items: Vec<Item>,
    },
    Form {
        #[serde(default)]
        fields: Vec<Field>,
        /// 现在的值，不带密码类的
        #[serde(default, skip_serializing_if = "Values::is_empty")]
        values: Values,
        /// 密码类里已经填了的
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        set: Vec<String>,
        /// 提交按钮上的字；没写是「提交」
        #[serde(default, skip_serializing_if = "String::is_empty")]
        submit: String,
    },
    Buttons {
        #[serde(default)]
        buttons: Vec<Button>,
    },
    Progress {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        text: String,
        #[serde(default)]
        done: f64,
        /// 不知道一共多少的是 0
        #[serde(default)]
        total: f64,
    },
    Group {
        #[serde(default)]
        title: String,
        #[serde(default)]
        blocks: Vec<Block>,
        /// 一开始展开着
        #[serde(default = "yes")]
        open: bool,
    },
    /// 不认得的、写坏的：显示 `text`，没有就不画
    #[serde(untagged, skip_deserializing)]
    Other {
        kind: String,
        #[serde(skip_serializing_if = "String::is_empty")]
        text: String,
    },
}

impl Default for Shape {
    fn default() -> Shape {
        Shape::Other {
            kind: String::new(),
            text: String::new(),
        }
    }
}

impl Shape {
    /// 认得的几种。
    pub const KINDS: [&str; 11] = [
        "text", "code", "diff", "image", "table", "pairs", "list", "form", "buttons", "progress",
        "group",
    ];
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Column {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "known")]
    pub align: Option<Align>,
}

/// 没写的靠左。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(deserialize_with = "words")]
    pub cells: Vec<String>,
    /// 这一行自己的按钮
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Button>,
}

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Block, D::Error> {
        let value = Value::deserialize(from)?;
        let word = |key: &str| value[key].as_str().unwrap_or_default().to_string();
        Ok(Block {
            id: word("id"),
            what: Shape::deserialize(&value).unwrap_or_else(|_| Shape::Other {
                kind: word("kind"),
                text: word("text"),
            }),
        })
    }
}

/// `blocks` 里认得的种类、写得不对的几块：在哪、哪里不对。写进日志，给写插件的人看。
pub fn faults(blocks: &Value) -> Vec<String> {
    fn walk(blocks: &Value, at: &str, found: &mut Vec<String>) {
        for (index, block) in blocks.as_array().into_iter().flatten().enumerate() {
            let at = format!("{at}[{index}]");
            let kind = block["kind"].as_str().unwrap_or_default();
            if let Err(err) = Shape::deserialize(block)
                && Shape::KINDS.contains(&kind)
            {
                found.push(format!("{at}（{kind}）：{err}"));
            }
            walk(&block["blocks"], &format!("{at}.blocks"), found);
        }
    }
    let mut found = Vec::new();
    walk(blocks, "blocks", &mut found);
    found
}

/// 认不得的值当没写：后来的版本多出一种颜色，不能让整块画不出来。
fn known<'de, D: Deserializer<'de>, T: for<'a> Deserialize<'a>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(from)?).ok())
}

/// 格子里的字：数字、是否照样写出来，空的是空。
fn word(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn words<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    Ok((Vec::<Value>::deserialize(from)?.into_iter())
        .map(word)
        .collect())
}

fn pairs<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<(String, String)>, D::Error> {
    Ok((Vec::<(Value, Value)>::deserialize(from)?.into_iter())
        .map(|(name, value)| (word(name), word(value)))
        .collect())
}

fn yes() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn 各种块读得进写得出_不认得的_写坏的留着种类和字() {
        let blocks = json!([
            { "kind": "text", "text": "**好**" },
            { "id": "t", "kind": "table",
              "columns": [{ "name": "文件" }, { "name": "行", "align": "right" }],
              "rows": [{ "id": "a", "cells": ["a.rs", 3], "buttons": [{ "id": "go", "text": "看" }] }] },
            { "kind": "pairs", "pairs": [["端口", 8080], ["开着", true]] },
            { "kind": "list", "items": [{ "text": "x", "status": "purple" }] },
            { "id": "g", "kind": "group", "title": "组", "blocks": [
                { "kind": "later", "text": "新的", "more": 1 },
                { "kind": "code", "lang": "rust" } ] },
        ]);
        let read: Vec<Block> = serde_json::from_value(blocks.clone()).unwrap();
        let Shape::Table { rows, .. } = &read[1].what else {
            panic!("{read:?}");
        };
        assert_eq!((rows[0].cells[1].as_str(), read[1].id.as_str()), ("3", "t"));
        assert_eq!(
            read[2].what,
            Shape::Pairs {
                pairs: vec![
                    ("端口".into(), "8080".into()),
                    ("开着".into(), "true".into())
                ]
            }
        );
        let Shape::List { items } = &read[3].what else {
            panic!("{read:?}");
        };
        assert_eq!(items[0].status, None);
        let Shape::Group {
            blocks: inner,
            open,
            ..
        } = &read[4].what
        else {
            panic!("{read:?}");
        };
        assert!(*open);
        let other = |kind: &str, text: &str| Shape::Other {
            kind: kind.into(),
            text: text.into(),
        };
        assert_eq!(inner[0].what, other("later", "新的"));
        // 认得的种类，少了要紧的
        assert_eq!(inner[1].what, other("code", ""));
        let faults = faults(&blocks);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert!(faults[0].starts_with("blocks[4].blocks[1]（code）"));
        // 各端读回来是同一份
        let again: Vec<Block> = serde_json::from_value(json!(read)).unwrap();
        assert_eq!(again, read);
        assert_eq!(
            json!(read)[4]["blocks"][0],
            json!({ "kind": "later", "text": "新的" })
        );
    }

    #[test]
    fn 收到一块就换_给了哪样换哪样() {
        let mut shown = Shown::default();
        let chunk = |value: Value| serde_json::from_value::<Chunk>(value).unwrap();
        shown.take(chunk(json!({
            "view": "k1", "state": "up",
            "content": { "title": "甲", "side": [{ "id": "a", "text": "a" }],
                         "blocks": [{ "kind": "text", "text": "1" }] }
        })));
        shown.take(chunk(json!({
            "view": "k1", "state": "up", "changed": { "item": "a", "blocks": [] }
        })));
        assert_eq!(shown.content.title, "甲");
        assert_eq!(shown.content.item, "a");
        assert_eq!(
            (shown.content.side.len(), shown.content.blocks.len()),
            (1, 0)
        );
        shown.take(chunk(
            json!({ "view": "k1", "state": "restarting", "attempt": 2 }),
        ));
        assert_eq!((shown.state, shown.attempt), (State::Restarting, 2));
        assert_eq!(shown.content.title, "甲");
        // 换成网页：整份都换
        shown.take(chunk(json!({
            "view": "k1", "state": "up",
            "content": { "web": { "port": 5000, "path": "/0123456789abcdef/" } }
        })));
        assert_eq!((shown.content.title.as_str(), shown.attempt), ("", 0));
        assert!(shown.content.web.is_some());
        let mut first = Changed {
            title: Some("乙".into()),
            ..Changed::default()
        };
        first.then(Changed {
            title: Some("丙".into()),
            item: Some("b".into()),
            ..Changed::default()
        });
        assert_eq!(
            (first.title.as_deref(), first.item.as_deref()),
            (Some("丙"), Some("b"))
        );
        assert!(!first.is_empty() && Changed::default().is_empty());
    }
}
