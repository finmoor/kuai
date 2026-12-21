//! 表单：插件要人填的几样（插件的设置、通知渠道的地址和令牌、触发器的参数）。清单里声明字段，各端照
//! 着画，kuaid 存值、查值。密码类的值存下以后不再读出来，只说「已填」。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::{Lang, tr};
use crate::tf;

/// 字段的编号 → 值。
pub type Values = BTreeMap<String, Value>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Text,
    /// 密码、令牌：存下后不再读出来
    Secret,
    Bool,
    /// 从 `options` 里选一个
    Choice,
    Number,
}

/// 一个字段。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    /// 给人看的名字；`label_en` 是英文的（没写用 `label`）
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label_en: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// 框里的示例、下面的一句说明
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
}

impl Field {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        match (
            crate::i18n::lang(),
            self.label_en.is_empty(),
            self.label.is_empty(),
        ) {
            (Lang::En, false, _) => &self.label_en,
            (_, _, false) => &self.label,
            _ => &self.id,
        }
    }
}

/// 清单里的字段声明对不对：编号不空、不重复，选择类的有选项。
pub fn check_fields(fields: &[Field]) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for field in fields {
        let named = !field.id.is_empty()
            && (field.id.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !named {
            return Err(format!("字段的编号只能是字母、数字、- 和 _：{}", field.id));
        }
        if seen.contains(&field.id.as_str()) {
            return Err(format!("字段 {} 写了两次", field.id));
        }
        seen.push(&field.id);
        if field.kind == Kind::Choice && field.options.is_empty() {
            return Err(format!("字段 {} 没写选项", field.id));
        }
    }
    Ok(())
}

/// 值是空的（没填）。
fn blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        _ => false,
    }
}

/// 把新填的并进存着的：只留声明过的字段；密码类的没填（空的）照存着的，别的没填就去掉。
pub fn merge(fields: &[Field], kept: &Values, filled: &Values) -> Values {
    let mut out = Values::new();
    for field in fields {
        let new = filled.get(&field.id);
        let value = match (blank(new), field.kind) {
            (true, Kind::Secret) => kept.get(&field.id).cloned(),
            (true, _) => None,
            (false, _) => new.cloned(),
        };
        if let Some(value) = value {
            out.insert(field.id.clone(), value);
        }
    }
    out
}

/// 存着的值里声明过的那几样（清单改了以后多出来的不带）。
pub fn declared(fields: &[Field], values: &Values) -> Values {
    (fields.iter())
        .filter_map(|field| Some((field.id.clone(), values.get(&field.id)?.clone())))
        .collect()
}

/// 值对不对：必填的填了，类型对得上，选择类的在选项里。
pub fn check(fields: &[Field], values: &Values) -> Result<(), String> {
    for field in fields {
        let value = values.get(&field.id);
        if blank(value) {
            if field.required {
                return Err(tf!("请填写「{name}」", name = field.shown()));
            }
            continue;
        }
        let fits = match (field.kind, value) {
            (Kind::Text | Kind::Secret, Some(Value::String(_))) => true,
            (Kind::Bool, Some(Value::Bool(_))) => true,
            (Kind::Number, Some(Value::Number(_))) => true,
            (Kind::Choice, Some(Value::String(picked))) => field.options.contains(picked),
            _ => false,
        };
        if !fits {
            return Err(tf!("「{name}」的值无效", name = field.shown()));
        }
    }
    Ok(())
}

/// 给各端看的值：密码类的拿掉，另报哪几个已经填了。
pub fn public(fields: &[Field], values: &Values) -> (Values, Vec<String>) {
    let secret =
        |id: &str| (fields.iter()).any(|field| field.id == id && field.kind == Kind::Secret);
    let shown = (values.iter())
        .filter(|(id, _)| !secret(id))
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect();
    let set = (values.keys()).filter(|id| secret(id)).cloned().collect();
    (shown, set)
}

/// 一个字段的值写成一句（命令行列出来用）：密码类的写「已填」。
pub fn value_text(field: &Field, value: Option<&Value>) -> String {
    match (field.kind, value) {
        (_, None | Some(Value::Null)) => String::new(),
        (Kind::Secret, _) => tr("已填").to_string(),
        (_, Some(Value::String(text))) => text.clone(),
        (_, Some(other)) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields() -> Vec<Field> {
        let field = |id: &str, kind: Kind, required: bool| Field {
            id: id.into(),
            label: id.into(),
            kind,
            required,
            options: match kind {
                Kind::Choice => vec!["a".into(), "b".into()],
                _ => Vec::new(),
            },
            ..Field::default()
        };
        vec![
            field("url", Kind::Text, true),
            field("token", Kind::Secret, true),
            field("mode", Kind::Choice, false),
            field("quiet", Kind::Bool, false),
        ]
    }

    #[test]
    fn 密码类的没填照存着的_别的没填就去掉_没声明的不留() {
        let fields = fields();
        let kept: Values = [
            ("url".to_string(), json!("http://a")),
            ("token".to_string(), json!("s3")),
            ("mode".to_string(), json!("a")),
        ]
        .into();
        let filled: Values = [
            ("url".to_string(), json!("http://b")),
            ("token".to_string(), json!("")),
            ("other".to_string(), json!(1)),
        ]
        .into();
        let merged = merge(&fields, &kept, &filled);
        assert_eq!(merged.get("url"), Some(&json!("http://b")));
        assert_eq!(merged.get("token"), Some(&json!("s3")));
        assert!(!merged.contains_key("mode") && !merged.contains_key("other"));
        assert!(check(&fields, &merged).is_ok());
        // 给各端看的不带密码，只说填了
        let (shown, set) = public(&fields, &merged);
        assert!(!shown.contains_key("token"));
        assert_eq!(set, ["token"]);
    }

    #[test]
    fn 必填的没填_类型不对_不在选项里的都不行() {
        let fields = fields();
        let values = |pairs: &[(&str, Value)]| -> Values {
            pairs
                .iter()
                .map(|(id, value)| (id.to_string(), value.clone()))
                .collect()
        };
        assert!(check(&fields, &values(&[("url", json!("x"))])).is_err());
        let ok = [("url", json!("x")), ("token", json!("t"))];
        assert!(check(&fields, &values(&ok)).is_ok());
        let wrong = [("url", json!(1)), ("token", json!("t"))];
        assert!(check(&fields, &values(&wrong)).is_err());
        let other = [
            ("url", json!("x")),
            ("token", json!("t")),
            ("mode", json!("c")),
        ];
        assert!(check(&fields, &values(&other)).is_err());
        // 清单里的声明
        assert!(check_fields(&fields).is_ok());
        let twice = vec![fields[0].clone(), fields[0].clone()];
        assert!(check_fields(&twice).is_err());
    }
}
