//! `kuai plugin view`：打开插件的页面、面板，把里面的几块写成文字；可以选左栏的一项、点一个按钮、接着
//! 看变化。

use anyhow::Result;
use fr_core::form;
use fr_core::i18n::tr;
use fr_core::plugins::{Outcome, Target, method as m};
use fr_core::protocol::{Response, method};
use fr_core::tf;
use fr_core::view::{
    ActionAsk, Align, Block, Button, Chunk, Content, Item, OpenAsk, Row, SelectAsk, Shape, Shown,
    State, Status,
};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr as _;

use super::client::Client;
use super::out::{self, Ctx, Table};

/// `kuai plugin view` 的参数。
pub struct View {
    /// 写成「插件名/编号」
    pub key: String,
    pub session: Option<String>,
    pub select: Option<String>,
    pub action: Option<String>,
    pub item: Option<String>,
    pub values: Vec<String>,
    pub watch: bool,
}

/// 开着的一个：同一条连接上，内容从 `id` 那个请求里来，选、点另发请求。
struct Looking<'a> {
    client: &'a mut Client,
    id: u64,
    shown: Shown,
}

impl Looking<'_> {
    /// 收一条：是内容的收下、返回那一块；请求 `wait` 的回答也返回。
    fn next(&mut self, wait: Option<u64>) -> Result<Came> {
        loop {
            let (response, _): (Response, _) = self.client.next()?;
            if response.id != self.id && Some(response.id) != wait {
                continue;
            }
            if let Some(err) = response.error {
                return Err(err.into());
            }
            let value = response.result.unwrap_or(Value::Null);
            if response.id != self.id {
                if response.chunk {
                    continue;
                }
                return Ok(Came::Answer(value));
            }
            if !response.chunk {
                return Ok(Came::Closed);
            }
            if value.get("view").is_none() {
                continue;
            }
            self.shown
                .take(serde_json::from_value::<Chunk>(value.clone())?);
            return Ok(Came::Chunk(value));
        }
    }

    /// 调一个，等它的回答；其间来的变化照收。
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.client.send(method, params, &[])?;
        loop {
            match self.next(Some(id))? {
                Came::Answer(value) => return Ok(value),
                Came::Chunk(_) => {}
                Came::Closed => anyhow::bail!(tr("页面已关闭")),
            }
        }
    }
}

enum Came {
    Chunk(Value),
    Answer(Value),
    Closed,
}

pub fn view(ctx: &Ctx, client: &mut Client, ask: View) -> Result<()> {
    let offer = ["page", "panel"].into_iter().find_map(|kind| {
        (fr_core::offers::of(&client.hello.machine, kind).into_iter())
            .find(|offer| offer.key() == ask.key)
    });
    let Some(offer) = offer else {
        return Err(match ask.key.contains('/') {
            true => out::not_found(tr("页面"), &ask.key),
            false => out::usage(tr("应写成「插件名/编号」（见 kuai plugin show）")),
        });
    };
    let panel = offer.what.kind() == "panel";
    let (cols, rows) = super::tty::size().unwrap_or_default();
    let mut open = OpenAsk {
        cols,
        rows,
        ..OpenAsk::default()
    };
    match (panel, &ask.session) {
        (true, None) => return Err(out::usage(tr("请用 --session 指定会话"))),
        (false, Some(_)) => return Err(out::usage(tr("--session 仅用于面板"))),
        (true, Some(session)) => {
            open.panel = ask.key.clone();
            open.target = Some(Target {
                kind: "session".into(),
                session: super::session::named(client, session)?.term,
                ..Target::default()
            });
        }
        (false, None) => open.page = ask.key.clone(),
    }
    let id = client.send(m::VIEW_OPEN, json!(open), &[])?;
    let mut now = Looking {
        client,
        id,
        shown: Shown::default(),
    };
    if !matches!(now.next(None)?, Came::Chunk(_)) {
        anyhow::bail!(tr("页面已关闭"));
    }
    if let Some(terminal) = now.shown.content.terminal.clone()
        && !ctx.json
        && out::stdin_tty()
        && out::stdout_tty()
    {
        // 接上它的终端：关了连接就是关了页面
        return super::session::attach_view(now.client, &terminal.term);
    }
    let view = now.shown.view.clone();
    if let Some(item) = ask.select {
        let ask = SelectAsk {
            view: view.clone(),
            item,
        };
        now.call(m::VIEW_SELECT, json!(ask))?;
    }
    let mut done = None;
    if let Some(action) = &ask.action {
        let block = now.shown.content.form(action);
        let values = match block.map(|block| &block.what) {
            Some(Shape::Form { fields, values, .. }) => {
                // 没提到的照表单里现在的
                let mut merged = values.clone();
                merged.extend(super::notify::parse(fields, &ask.values)?);
                merged
            }
            _ if !ask.values.is_empty() => {
                return Err(out::usage(tr("--value 仅用于表单")));
            }
            _ => form::Values::new(),
        };
        let asks = button(&now.shown.content, action, ask.item.as_deref())
            .and_then(|button| button.confirm.clone());
        if let Some(asks) = asks {
            let text = Some(asks.text).filter(|text| !text.is_empty());
            out::confirm(ctx, &Vec::from_iter(text), &asks.title)?;
        }
        let act = ActionAsk {
            view,
            action: action.clone(),
            item: ask.item.clone().unwrap_or_default(),
            values,
        };
        let mut outcome: Outcome = serde_json::from_value(now.call(m::VIEW_ACTION, json!(act))?)?;
        super::plugin::insert(&mut outcome, &mut |method, params| now.call(method, params))?;
        done = Some(outcome);
    } else if !ask.values.is_empty() {
        return Err(out::usage(tr("请用 --action 指定要提交的表单")));
    }
    let failed = (done.as_ref()).is_some_and(|done| !done.errors.is_empty());
    match (&done, ctx.json) {
        (Some(done), true) => {
            out::json(&json!({ "outcome": done, "content": now.shown.content }))?;
        }
        (None, true) if ask.watch => out::json_line(&now.shown.content)?,
        (None, true) => out::json(&now.shown.content)?,
        (done, false) => {
            if let Some(done) = done {
                super::plugin::outcome(ctx, done.clone())?;
            }
            if ctx.quiet {
                out::ids(ids(&now.shown.content).iter().map(String::as_str))?;
            } else {
                print(&now.shown)?;
            }
        }
    }
    if failed {
        // 原因已经写在标准错误里
        return Err(out::failed(tr("操作未完成")));
    }
    if !ask.watch {
        if now.shown.content.web.is_some() && !ctx.json {
            errln!(
                "{}",
                tr("页面将随此命令结束而关闭。使用 --watch 保持打开。")
            );
        }
        (now.client.writer).send(0, method::CANCEL, json!({ "id": id }), &[])?;
        // 等它真的关了：接着更新、停用插件时不算开着
        while !matches!(now.next(None)?, Came::Closed) {}
        return Ok(());
    }
    loop {
        let chunk = match now.next(None)? {
            Came::Chunk(chunk) => chunk,
            Came::Closed => return Ok(()),
            Came::Answer(_) => continue,
        };
        if ctx.json {
            out::json_line(&chunk)?;
        } else if ctx.quiet {
            out::ids(ids(&now.shown.content).iter().map(String::as_str))?;
        } else {
            if out::stdout_tty() {
                out!("\x1b[H\x1b[2J\x1b[3J");
            } else {
                outln!();
            }
            print(&now.shown)?;
        }
    }
}

/// 编号是 `id` 的按钮；表格里的按 `row` 找那一行的。
fn button<'a>(content: &'a Content, id: &str, row: Option<&str>) -> Option<&'a Button> {
    fn find<'a>(blocks: &'a [Block], id: &str, row: Option<&str>) -> Option<&'a Button> {
        let named = |all: &'a [Button]| all.iter().find(|button| button.id == id);
        blocks.iter().find_map(|block| match &block.what {
            Shape::Buttons { buttons } => named(buttons),
            Shape::Table { rows, .. } => (rows.iter())
                .filter(|one| row.is_none_or(|row| one.id == row))
                .find_map(|one| named(&one.buttons)),
            Shape::Group { blocks, .. } => find(blocks, id, row),
            _ => None,
        })
    }
    (content.buttons.iter().find(|button| button.id == id))
        .or_else(|| find(&content.blocks, id, row))
}

/// 能选、能点的几项的编号：左栏、表格的行、列表。
fn ids(content: &Content) -> Vec<String> {
    fn items(all: &[Item], out: &mut Vec<String>) {
        for item in all {
            out.push(item.id.clone());
            items(&item.children, out);
        }
    }
    fn blocks(all: &[Block], out: &mut Vec<String>) {
        for block in all {
            match &block.what {
                Shape::Table { rows, .. } => out.extend(rows.iter().map(|row| row.id.clone())),
                Shape::List { items: all } => items(all, out),
                Shape::Group { blocks: all, .. } => blocks(all, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    items(&content.side, &mut out);
    blocks(&content.blocks, &mut out);
    out.retain(|id| !id.is_empty());
    out
}

fn print(shown: &Shown) -> Result<()> {
    if shown.state == State::Restarting {
        let n = shown.attempt;
        errln!("{}", tf!("插件已退出，正在重新启动…（第 {n} 次）", n));
    }
    for line in lines(&shown.content) {
        outln!("{line}");
    }
    Ok(())
}

/// 一份内容写成几行：标题、左栏、按钮、几块，中间空一行。
fn lines(content: &Content) -> Vec<String> {
    let mut parts: Vec<Vec<String>> = Vec::new();
    if !content.title.is_empty() {
        parts.push(vec![content.title.clone()]);
    }
    if !content.side.is_empty() {
        let mut table = Table::new(&["", tr("左栏"), tr("说明"), tr("编号")]);
        side(&content.side, &content.item, 0, &mut table);
        parts.push(table.lines());
    }
    parts.extend(buttons(&content.buttons));
    if let Some(web) = &content.web {
        parts.push(vec![format!("http://127.0.0.1:{}{}", web.port, web.path)]);
    }
    if let Some(terminal) = &content.terminal {
        parts.push(vec![tf!("终端 {term}", term = terminal.term.as_str())]);
    }
    parts.extend(content.blocks.iter().map(block));
    parts.retain(|part| !part.is_empty());
    parts.join(&String::new())
}

fn side(items: &[Item], now: &str, depth: usize, table: &mut Table) {
    let mut group = "";
    for item in items {
        if item.group != group {
            group = &item.group;
            table.row(vec![String::new(), group.to_string()]);
        }
        table.row(vec![
            if item.id == now { "*" } else { "" }.to_string(),
            format!("{}{}{}", "  ".repeat(depth), mark(item.status), item.text),
            item.detail.clone(),
            item.id.clone(),
        ]);
        side(&item.children, now, depth + 1, table);
    }
}

fn mark(status: Option<Status>) -> &'static str {
    match status {
        None => "",
        Some(Status::Ok) => "✓ ",
        Some(Status::Busy) => "… ",
        Some(Status::Warn) => "! ",
        Some(Status::Error) => "✗ ",
    }
}

fn buttons(all: &[Button]) -> Option<Vec<String>> {
    (!all.is_empty()).then(|| {
        let each: Vec<String> = all.iter().map(pressed).collect();
        vec![each.join("  ")]
    })
}

/// 一个按钮：字，后面是给 `--action` 用的编号。
fn pressed(button: &Button) -> String {
    format!("[{}] {}", button.text, button.id)
}

fn indented(lines: Vec<String>) -> Vec<String> {
    (lines.into_iter())
        .map(|line| match line.is_empty() {
            true => line,
            false => format!("  {line}"),
        })
        .collect()
}

fn block(block: &Block) -> Vec<String> {
    let whole = |text: &str| -> Vec<String> { text.lines().map(str::to_string).collect() };
    match &block.what {
        Shape::Text { text } | Shape::Code { text, .. } | Shape::Diff { text } => whole(text),
        Shape::Other { text, .. } => whole(text),
        Shape::Image { path, alt } => match alt.is_empty() {
            true => vec![path.clone()],
            false => vec![format!("{alt}  {path}")],
        },
        Shape::Table { columns, rows } => {
            // 能点的那些行：写上编号和按钮
            let acts = rows.iter().any(|row| !row.buttons.is_empty());
            let named = acts || rows.iter().any(|row| !row.id.is_empty());
            let mut heads: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
            let wide = heads.len();
            heads.extend(named.then(|| tr("编号")));
            heads.extend(acts.then(|| tr("操作")));
            let mut table = Table::new(&heads);
            for (at, column) in columns.iter().enumerate() {
                if column.align == Some(Align::Right) {
                    table = table.right(at);
                }
            }
            for Row { id, cells, buttons } in rows {
                let mut line: Vec<String> = cells.iter().take(wide).cloned().collect();
                line.resize(wide, String::new());
                line.extend(named.then(|| id.clone()));
                if acts {
                    let each: Vec<String> = buttons.iter().map(pressed).collect();
                    line.push(each.join("  "));
                }
                table.row(line);
            }
            table.lines()
        }
        Shape::Pairs { pairs } => {
            let width = pairs
                .iter()
                .map(|(name, _)| name.width())
                .max()
                .unwrap_or(0);
            let mut out = Vec::new();
            for (name, value) in pairs {
                let pad = " ".repeat(width - name.width());
                let mut value = value.lines();
                let first = value.next().unwrap_or_default();
                out.push(format!("{name}{pad}  {first}"));
                out.extend(value.map(|line| format!("{}  {line}", " ".repeat(width))));
            }
            out
        }
        Shape::List { items } => list(items),
        Shape::Form {
            fields,
            values,
            set,
            submit,
        } => {
            let mut table = Table::new(&[tr("名称"), tr("说明"), tr("值")]);
            for field in fields {
                let value = match set.contains(&field.id) {
                    true => tr("已填").to_string(),
                    false => form::value_text(field, values.get(&field.id)),
                };
                table.row(vec![field.id.clone(), field.shown().to_string(), value]);
            }
            let submit = match submit.is_empty() {
                true => tr("提交"),
                false => submit,
            };
            let mut out = table.lines();
            out.push(format!("[{submit}] {}", block.id));
            out
        }
        Shape::Buttons { buttons: all } => buttons(all).unwrap_or_default(),
        Shape::Progress { text, done, total } => {
            const WIDE: f64 = 20.0;
            let mut line = text.clone();
            if *total > 0.0 {
                let part = done / total;
                let full = (part * WIDE).round() as usize;
                let bar = format!("{}{}", "#".repeat(full), "-".repeat(WIDE as usize - full));
                let gap = if line.is_empty() { "" } else { "  " };
                line = format!("{line}{gap}[{bar}] {:.0}%", part * 100.0);
            }
            vec![line]
        }
        Shape::Group { title, blocks, .. } => {
            let inner: Vec<Vec<String>> = (blocks.iter().map(self::block))
                .filter(|part| !part.is_empty())
                .collect();
            let mut out = vec![title.clone()];
            out.extend(indented(inner.join(&String::new())));
            out
        }
    }
}

fn list(items: &[Item]) -> Vec<String> {
    let (mut out, mut group) = (Vec::new(), "");
    for item in items {
        if item.group != group {
            group = &item.group;
            out.push(group.to_string());
        }
        let mut line = format!("- {}{}", mark(item.status), item.text);
        for more in [&item.detail, &item.url, &item.path, &item.session] {
            if !more.is_empty() {
                line.push_str("  ");
                line.push_str(more);
            }
        }
        out.push(line);
        out.extend(indented(list(&item.children)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 几块写成文字() {
        let content: Content = serde_json::from_value(json!({
            "title": "待办", "item": "all",
            "side": [{ "id": "all", "text": "全部", "detail": "2" }, { "id": "a", "text": "甲" }],
            "buttons": [{ "id": "clear", "text": "清空" }],
            "blocks": [
                { "kind": "text", "text": "一\n二" },
                { "id": "add", "kind": "form", "submit": "添加",
                  "fields": [{ "id": "text", "label": "事项" }] },
                { "kind": "group", "title": "未完成", "blocks": [
                    { "kind": "table",
                      "columns": [{ "name": "事项" }, { "name": "数", "align": "right" }],
                      "rows": [
                        { "id": "1", "cells": ["写文档", 3], "buttons": [{ "id": "done", "text": "完成" }] },
                        { "id": "2", "cells": ["x", 100] } ] } ] },
                { "kind": "pairs", "pairs": [["名称", "甲"], ["a", "1\n2"]] },
                { "kind": "progress", "text": "下载", "done": 1, "total": 4 },
                { "kind": "list", "items": [
                    { "text": "主", "status": "ok", "children": [{ "text": "子", "detail": "细" }] } ] },
                { "kind": "map", "text": "地图" },
                { "kind": "map" }
            ]
        }))
        .unwrap();
        let text = lines(&content).join("\n");
        let want = "\
待办

   左栏  说明  编号
*  全部  2     all
   甲          a

[清空] clear

一
二

名称  说明  值
text  事项
[添加] add

未完成
  事项     数  编号  操作
  写文档    3  1     [完成] done
  x       100  2

名称  甲
a     1
      2

下载  [#####---------------] 25%

- ✓ 主
  - 子  细

地图";
        assert_eq!(text, want, "\n{text}");
        assert_eq!(ids(&content), ["all", "a", "1", "2"]);
        assert!(button(&content, "done", Some("1")).is_some());
        assert!(button(&content, "done", Some("2")).is_none());
        assert!(button(&content, "clear", None).is_some());
    }
}
