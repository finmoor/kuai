//! 插件做到一半要人填的（[`AskKind::Form`](fr_core::protocol::AskKind)）：在终端里一格一格问。命令行上先给了
//! 的（`--answer`）不问。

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
    // 上次给的不对：再给一样的没用，改成问
    let given_all = !form.fields.is_empty()
        && form.errors.is_empty()
        && (form.fields.iter()).all(|field| known(field) || !field.required);
    if given_all {
        return Ok(serde_json::to_string(&submit(&form.fields, given)?)?);
    }
    errln!(
        "{}",
        tf!(
            "插件「{name}」：{title}",
            name = form.plugin.as_str(),
            title = form.title.as_str()
        )
    );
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
        typed.insert(field.id.clone(), ask(field)?);
    }
    Ok(serde_json::to_string(&submit(&form.fields, &typed)?)?)
}

fn submit(fields: &[Field], typed: &BTreeMap<String, String>) -> Result<Values> {
    form::submit(fields, typed, &[]).map_err(anyhow::Error::msg)
}

/// 问一格，填得不对的重问。
fn ask(field: &Field) -> Result<String> {
    let one = std::slice::from_ref(field);
    let prompt = prompt(field);
    for _ in 0..TRIES {
        let text = match field.kind {
            Kind::Secret => tty::secret(&prompt)?,
            _ => tty::line(&prompt)?,
        };
        let text = match (field.kind, text.trim().to_ascii_lowercase().as_str()) {
            (Kind::Bool, "y" | "yes" | "true") => "true".to_string(),
            (Kind::Bool, _) => "false".to_string(),
            _ => text,
        };
        match submit(one, &[(field.id.clone(), text.clone())].into()) {
            Ok(_) => return Ok(text),
            Err(err) => errln!("{err}"),
        }
    }
    bail!(tr("已取消"))
}

fn prompt(field: &Field) -> String {
    let more = match field.kind {
        Kind::Bool => "[y/N]".to_string(),
        Kind::Choice => format!("[{}]", field.options.join("/")),
        _ => match &field.default {
            Some(serde_json::Value::String(text)) => format!("[{text}]"),
            Some(value) => format!("[{value}]"),
            None => String::new(),
        },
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
    }
}
