//! ACP 的 `elicitation/create`：程序干活中途向人要东西。
//!
//! - 表单（`mode: form`）：`requestedSchema` 里每一栏成一个问题（[`AskKind::Question`]），桌面端和手机端
//!   都会答。有固定选项的（`enum`、`oneOf`）列成选项，多选（`array`）能选几个，是否（`boolean`）列「是」
//!   「否」，文字、数字自己写。不是必填的多一个「不填」（界面上每道题都要答）。答了照栏的类型转回去
//!   （[`content`]），跳过是 `decline`。
//! - 链接（`mode: url`）：程序要人去网页上做一步（登录、授权）。kuaid 不在人跟前，开不了浏览器，所以
//!   列成批准卡片，把链接写在卡片上，人自己打开；点「完成」回 `accept`，「取消」回 `decline`。
//! - 别的（以后的）模式：回 `decline`。

use anyhow::{Result, bail};
use fr_core::agent::{Choice, ChoiceKind, Question, QuestionOption};
use fr_core::i18n::tr;
use serde_json::{Map, Value, json};

/// 表单里的一栏怎么转回去。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Field {
    pub key: String,
    pub kind: FieldKind,
    pub required: bool,
    /// 选项：(显示的, 回给程序的)
    pub options: Vec<(String, String)>,
    /// 给人看的名字（报错用）
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FieldKind {
    Text,
    Number,
    Integer,
    Bool,
    /// 选一个
    One,
    /// 选几个
    Many,
}

/// 「不填」那个选项
fn skip_label() -> String {
    tr("留空").to_string()
}

fn yes_label() -> String {
    tr("是").to_string()
}

fn no_label() -> String {
    tr("否").to_string()
}

/// 选项：`enum`（显示的就是值）或 `oneOf` / `anyOf`（`const` + `title`）。
fn options_of(schema: &Value) -> Vec<(String, String)> {
    if let Some(values) = schema["enum"].as_array() {
        return (values.iter())
            .filter_map(|value| value.as_str())
            .map(|value| (value.to_string(), value.to_string()))
            .collect();
    }
    let titled = schema["oneOf"].as_array().or(schema["anyOf"].as_array());
    (titled.into_iter().flatten())
        .filter_map(|option| {
            let value = option["const"].as_str()?;
            let label = (option["title"].as_str())
                .filter(|title| !title.trim().is_empty())
                .unwrap_or(value);
            Some((label.to_string(), value.to_string()))
        })
        .collect()
}

/// 表单 → 问题和怎么转回去。`message` 写在第一个问题前面。
pub(super) fn form(params: &Value) -> (Vec<Question>, Vec<Field>) {
    let schema = &params["requestedSchema"];
    let required: Vec<&str> = (schema["required"].as_array().into_iter().flatten())
        .filter_map(|key| key.as_str())
        .collect();
    let mut questions = Vec::new();
    let mut fields = Vec::new();
    let properties = schema["properties"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    // 程序写的顺序（serde_json 开了 preserve_order 才保得住；没开按名字排，也行）
    for (key, property) in &properties {
        let required = required.contains(&key.as_str());
        let (kind, mut options) = match property["type"].as_str() {
            Some("boolean") => (
                FieldKind::Bool,
                vec![
                    (yes_label(), "true".to_string()),
                    (no_label(), "false".to_string()),
                ],
            ),
            Some("number") => (FieldKind::Number, Vec::new()),
            Some("integer") => (FieldKind::Integer, Vec::new()),
            Some("array") => (FieldKind::Many, options_of(&property["items"])),
            _ => match options_of(property) {
                options if options.is_empty() => (FieldKind::Text, options),
                options => (FieldKind::One, options),
            },
        };
        // 不必填的都多一个「不填」：桌面端、手机端每道题都要答了才能提交
        if !required {
            options.push((skip_label(), String::new()));
        }
        let title = (property["title"].as_str())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(key)
            .to_string();
        let mut text = (property["description"].as_str())
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(&title)
            .to_string();
        let hint = hint(property, kind);
        if !hint.is_empty() {
            text = format!("{text}（{hint}）");
        }
        questions.push(Question {
            id: key.clone(),
            header: title.clone(),
            text,
            multi: kind == FieldKind::Many,
            other: matches!(
                kind,
                FieldKind::Text | FieldKind::Number | FieldKind::Integer
            ),
            options: (options.iter())
                .map(|(label, _)| QuestionOption {
                    label: label.clone(),
                    detail: String::new(),
                })
                .collect(),
        });
        fields.push(Field {
            key: key.clone(),
            kind,
            required,
            options,
            title,
        });
    }
    let message = params["message"].as_str().unwrap_or_default().trim();
    if !message.is_empty() {
        match questions.first_mut() {
            Some(first) => first.text = format!("{message}\n\n{}", first.text),
            // 什么都不要填，只是说一声：一个「确定」
            None => {
                questions.push(Question {
                    id: String::new(),
                    header: String::new(),
                    text: message.to_string(),
                    options: vec![QuestionOption {
                        label: tr("确定").to_string(),
                        detail: String::new(),
                    }],
                    multi: false,
                    other: false,
                });
            }
        }
    }
    (questions, fields)
}

/// 写在问题后面的：默认值、范围、选几个、能不能不填。
fn hint(property: &Value, kind: FieldKind) -> String {
    let mut parts = Vec::new();
    match kind {
        FieldKind::Number | FieldKind::Integer => {
            if kind == FieldKind::Integer {
                parts.push(tr("整数").to_string());
            } else {
                parts.push(tr("数字").to_string());
            }
            match (property["minimum"].as_f64(), property["maximum"].as_f64()) {
                (Some(min), Some(max)) => parts.push(format!("{min}–{max}")),
                (Some(min), None) => parts.push(format!("≥ {min}")),
                (None, Some(max)) => parts.push(format!("≤ {max}")),
                (None, None) => {}
            }
        }
        FieldKind::Many => match (property["minItems"].as_u64(), property["maxItems"].as_u64()) {
            (Some(min), Some(max)) => parts.push(fr_core::tf!("选择 {min}～{max} 项", min, max)),
            (Some(min), None) if min > 0 => parts.push(fr_core::tf!("至少选择 {min} 项", min)),
            (_, Some(max)) => parts.push(fr_core::tf!("最多选择 {max} 项", max)),
            _ => {}
        },
        _ => {}
    }
    if let Some(default) = property.get("default").filter(|value| !value.is_null()) {
        let shown = match default {
            Value::String(text) => text.clone(),
            Value::Array(items) => (items.iter())
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join("、"),
            other => other.to_string(),
        };
        if !shown.is_empty() {
            parts.push(fr_core::tf!("默认 {shown}", shown));
        }
    }
    parts.join("，")
}

/// 回答 → `accept` 的 `content`。填得不对（数字填了字、必填的没填）报错，卡片还能再答。
pub(super) fn content(fields: &[Field], answers: &[Vec<String>]) -> Result<Value> {
    let mut content = Map::new();
    for (index, field) in fields.iter().enumerate() {
        let picked: Vec<&str> = (answers.get(index).into_iter().flatten())
            .map(|answer| answer.trim())
            .filter(|answer| !answer.is_empty())
            .collect();
        // 选项按显示的找回给程序的；自己写的原样
        let value_of = |answer: &str| -> String {
            (field.options.iter())
                .find(|(label, _)| label == answer)
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| answer.to_string())
        };
        let values: Vec<String> = picked.iter().map(|answer| value_of(answer)).collect();
        let values: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
        if values.is_empty() {
            if field.required && field.kind != FieldKind::Many {
                bail!(fr_core::tf!(
                    "请填写「{title}」",
                    title = field.title.clone()
                ));
            }
            if field.kind == FieldKind::Many && field.required {
                content.insert(field.key.clone(), json!([]));
            }
            continue;
        }
        let value = match field.kind {
            FieldKind::Text | FieldKind::One => json!(values.join(", ")),
            FieldKind::Many => json!(values),
            FieldKind::Bool => {
                let first = values[0].as_str();
                json!(first == "true" || first == "是" || first.eq_ignore_ascii_case("yes"))
            }
            FieldKind::Number => match values[0].parse::<f64>() {
                Ok(number) if number.is_finite() => json!(number),
                _ => bail!(fr_core::tf!(
                    "「{title}」须为数字",
                    title = field.title.clone()
                )),
            },
            FieldKind::Integer => match values[0].parse::<i64>() {
                Ok(number) => json!(number),
                _ => bail!(fr_core::tf!(
                    "「{title}」须为整数",
                    title = field.title.clone()
                )),
            },
        };
        content.insert(field.key.clone(), value);
    }
    Ok(Value::Object(content))
}

/// 链接的卡片：`message` 当标题，链接写在下面。
pub(super) fn url_choices() -> Vec<Choice> {
    vec![
        Choice {
            id: "accept".into(),
            kind: ChoiceKind::Allow,
            label: tr("完成").to_string(),
        },
        Choice {
            id: "decline".into(),
            kind: ChoiceKind::Deny,
            label: tr("取消").to_string(),
        },
    ]
}

pub(super) fn url_detail(params: &Value) -> String {
    let url = params["url"].as_str().unwrap_or_default();
    fr_core::tf!("请在浏览器中打开此链接：\n{url}", url)
}
