//! 插件做到一半要人填的（[`AskKind::Form`](fr_core::protocol::AskKind)）：在终端里一格一格问。命令行上先给了
//! 的（`--answer`）不问。先填上的（[`AskForm::values`]）写在方括号里，直接回车就用它。

use std::collections::BTreeMap;
use std::sync::OnceLock;

use anyhow::{Result, bail};
use fr_core::form::{self, Field, Kind, Values};
use fr_core::i18n::tr;
use fr_core::protocol::AskForm;
use fr_core::tf;

use super::{out, tty};

/// `--answer` 给的：字段的编号 → 文字
static GIVEN: OnceLock<BTreeMap<String, String>> = OnceLock::new();
/// 一格最多重问几次
const TRIES: usize = 3;

/// 记下 `--answer` 给的（`名称=值`）。
pub fn give(pairs: &[String]) -> Result<()> {
    let _ = GIVEN.set(typed(pairs)?);
    Ok(())
}

/// 命令行上写的一个个 `名称=值`。
pub fn typed(pairs: &[String]) -> Result<BTreeMap<String, String>> {
    (pairs.iter())
        .map(|pair| {
            let (id, text) = pair.split_once('=').ok_or_else(|| {
                out::usage(tf!("应写成「名称=值」：{text}", text = pair.as_str()))
            })?;
            Ok((id.to_string(), text.to_string()))
        })
        .collect()
}

/// 填好的，写成 JSON；取消了是 Err。
pub fn fill(form: &AskForm) -> Result<String> {
    let none = BTreeMap::new();
    let given = GIVEN.get().unwrap_or(&none);
    let known = |field: &Field| given.contains_key(&field.id);
    let before = |field: &Field| form.values.get(&field.id).map(form::plain);
    // 总得给了一样，才算有人答了：别的先填上了、可以不填的不用再给
    let answered = form.fields.iter().any(known);
    let enough =
        |field: &Field| known(field) || (answered && (!field.required || before(field).is_some()));
    // 上次给的不对：再给一样的没用，改成问
    if !form.fields.is_empty() && form.errors.is_empty() && form.fields.iter().all(enough) {
        let typed = (form.fields.iter())
            .filter_map(|field| {
                let text = given.get(&field.id).cloned().or_else(|| before(field))?;
                Some((field.id.clone(), text))
            })
            .collect();
        return Ok(serde_json::to_string(&submit(&form.fields, &typed)?)?);
    }
    match form.plugin.as_str() {
        "" => errln!("{}", form.title),
        name => errln!(
            "{}",
            tf!("插件「{name}」：{title}", name, title = form.title.as_str())
        ),
    }
    if !form.text.is_empty() {
        errln!("{}", form.text);
    }
    // 没人答得了：至少写明要的是什么
    if !out::can_ask() {
        for (field, error) in (form.fields.iter())
            .filter_map(|field| Some((field.shown(), form.errors.get(&field.id)?)))
        {
            errln!("{field}{}{error}", tr("："));
        }
        bail!(tr("已取消"));
    }
    if form.fields.is_empty() {
        let label = match form.confirm.as_str() {
            "" => tr("确定"),
            label => label,
        };
        let reply = tty::line(&format!("{label}？[y/N] "))?;
        return match reply.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => Ok("{}".to_string()),
            _ => bail!(tr("已取消")),
        };
    }
    let mut typed = BTreeMap::new();
    for field in &form.fields {
        if let Some(error) = form.errors.get(&field.id) {
            errln!("{}{}{error}", field.shown(), tr("："));
        } else if let Some(text) = given.get(&field.id) {
            typed.insert(field.id.clone(), text.clone());
            continue;
        }
        typed.insert(field.id.clone(), ask(field, before(field))?);
    }
    Ok(serde_json::to_string(&submit(&form.fields, &typed)?)?)
}

fn submit(fields: &[Field], typed: &BTreeMap<String, String>) -> Result<Values> {
    form::submit(fields, typed, &[]).map_err(anyhow::Error::msg)
}

/// 问一格，填得不对的重问。`before`：先填上的，直接回车就用它。
fn ask(field: &Field, before: Option<String>) -> Result<String> {
    let one = std::slice::from_ref(field);
    let prompt = prompt(field, before.as_deref());
    for _ in 0..TRIES {
        let text = match field.kind {
            Kind::Secret => tty::secret(&prompt)?,
            _ if field.multiline => lines(&prompt, tty::line)?,
            _ => tty::line(&prompt)?,
        };
        let text = match &before {
            Some(before) if text.trim().is_empty() => before.clone(),
            _ => text,
        };
        let text = match field.kind {
            Kind::Bool => yes(field, &text).to_string(),
            _ => text,
        };
        match submit(one, &[(field.id.clone(), text.clone())].into()) {
            Ok(_) => return Ok(text),
            Err(err) => errln!("{err}"),
        }
    }
    bail!(tr("已取消"))
}

/// 是非题答的：直接回车的照默认（提示里大写的那个）。
fn yes(field: &Field, text: &str) -> bool {
    match text.trim().to_ascii_lowercase().as_str() {
        "" => field
            .default
            .as_ref()
            .is_some_and(|one| form::plain(one) == "true"),
        text => matches!(text, "y" | "yes" | "true"),
    }
}

/// 读几行：单独一行 `.` 结束，第一行就是空的也结束（用先填上的）。`read` 读一行。
fn lines(prompt: &str, read: impl Fn(&str) -> Result<String>) -> Result<String> {
    let mut all = vec![read(prompt)?];
    if !all[0].trim().is_empty() {
        while all.last().is_some_and(|line| line != ".") {
            all.push(read("")?);
        }
        all.pop();
    }
    Ok(all.join("\n"))
}

fn prompt(field: &Field, before: Option<&str>) -> String {
    let start = (before.map(str::to_string)).or_else(|| field.default.as_ref().map(form::plain));
    if field.multiline {
        let start = start.map_or(String::new(), |text| format!("[{text}]\n"));
        return format!(
            "{}{}{start}",
            field.shown(),
            tr("（可写多行，以单独一行 . 结束）：")
        );
    }
    let more = match (field.kind, start) {
        (Kind::Bool, Some(on)) if on == "true" => "[Y/n]".to_string(),
        (Kind::Bool, _) => "[y/N]".to_string(),
        (Kind::Choice, Some(one)) => {
            let default = tf!("默认 {value}", value = one);
            format!("[{} · {default}]", field.options.join("/"))
        }
        (Kind::Choice, None) => format!("[{}]", field.options.join("/")),
        (_, Some(text)) => format!("[{text}]"),
        (_, None) => String::new(),
    };
    match more.is_empty() {
        true => format!("{}{}", field.shown(), tr("：")),
        false => format!("{} {more}{}", field.shown(), tr("：")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 命令行上给了的不问() {
        let field = |id: &str, required| Field {
            id: id.into(),
            required,
            ..Field::default()
        };
        let form = AskForm {
            fields: vec![field("code", true), field("note", false)],
            ..AskForm::default()
        };
        assert!(give(&["code".to_string()]).is_err());
        give(&["code=12=3".to_string()]).unwrap();
        assert_eq!(fill(&form).unwrap(), r#"{"code":"12=3"}"#);
        // 先填上的照用；给了的以给的为准
        let form = AskForm {
            fields: vec![
                field("code", true),
                field("name", true),
                field("note", false),
            ],
            values: serde_json::from_value(serde_json::json!({
                "code": "1", "name": "甲", "note": "乙",
            }))
            .unwrap(),
            ..AskForm::default()
        };
        assert_eq!(
            fill(&form).unwrap(),
            r#"{"code":"12=3","name":"甲","note":"乙"}"#
        );
        // 只有先填上的：没人答，不替他点头。都可以不填的也是
        for required in [true, false] {
            let form = AskForm {
                fields: vec![field("name", required)],
                values: form.values.clone(),
                ..AskForm::default()
            };
            assert!(fill(&form).is_err());
        }
    }

    #[test]
    fn 是非题直接回车照默认() {
        let field = |default: Option<bool>| Field {
            kind: Kind::Bool,
            default: default.map(Into::into),
            ..Field::default()
        };
        for (default, typed, expect) in [
            (Some(true), "", true),
            (Some(true), " n ", false),
            (Some(false), "", false),
            (None, "", false),
            (None, "Yes", true),
        ] {
            assert_eq!(yes(&field(default), typed), expect, "{default:?} {typed}");
        }
    }

    #[test]
    fn 多行的读到单独一行点() {
        let read = |typed: &[&str]| {
            let left = std::cell::RefCell::new(typed.iter().rev().copied().collect::<Vec<_>>());
            let text = lines("", |_| {
                left.borrow_mut()
                    .pop()
                    .map(String::from)
                    .ok_or_else(|| anyhow::anyhow!("读过头了"))
            });
            (text.unwrap(), left.into_inner().len())
        };
        assert_eq!(
            read(&["一", "", " 二.", ".", "别的"]),
            ("一\n\n 二.".into(), 1)
        );
        // 直接回车：用先填上的
        assert_eq!(read(&["", "别的"]), (String::new(), 1));
        assert_eq!(read(&[".", "别的"]), (String::new(), 1));
        let field = Field {
            id: "x".into(),
            multiline: true,
            ..Field::default()
        };
        let said = "x（可写多行，以单独一行 . 结束）：";
        assert_eq!(prompt(&field, None), said);
        assert_eq!(prompt(&field, Some("一\n二")), format!("{said}[一\n二]\n"));
    }

    #[test]
    fn 问的时候写明先填上的() {
        let field = |kind, default: serde_json::Value| Field {
            id: "x".into(),
            kind,
            options: vec!["a".into(), "b".into()],
            default: (!default.is_null()).then_some(default),
            ..Field::default()
        };
        let none = serde_json::Value::Null;
        for (field, before, said) in [
            (field(Kind::Text, none.clone()), Some("旧的"), "x [旧的]："),
            (field(Kind::Number, 8.into()), None, "x [8]："),
            (field(Kind::Bool, none.clone()), None, "x [y/N]："),
            (field(Kind::Bool, none.clone()), Some("true"), "x [Y/n]："),
            (field(Kind::Bool, true.into()), Some("false"), "x [y/N]："),
            (field(Kind::Choice, none.clone()), None, "x [a/b]："),
            (
                field(Kind::Choice, "b".into()),
                Some("a"),
                "x [a/b · 默认 a]：",
            ),
        ] {
            assert_eq!(prompt(&field, before), said);
        }
    }
}
