//! 表单：插件要人填的几样（插件的设置、通知渠道的地址和令牌、触发器的参数）。清单里声明字段，各端照
//! 着画，kuaid 存值、查值。密码类的值存下以后不再读出来，只说「已填」；写成引用的（[`SecretRef`]，要用时
//! 向密钥来源取）不保密，照样给出来。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use crate::i18n::tr;
use crate::secrets::SecretRef;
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
    /// 各选项给人看的名字，和 `options` 一一对应；没写就写选项本身
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub option_names_en: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    /// 没填时用的值：文字、数字写在空框里，开关、选项直接是它。交给插件时填好（[`filled`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// 数的范围，两头都算在内。只用在 `number` 上
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Number>,
    /// 空框里的示例
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub example: String,
    /// 框下面的一句说明；`hint_en` 是英文的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint_en: String,
    /// 不常用的：收进「高级选项」
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
    /// 选项由插件给（`plugin.field.options`），也能手填。只用在 `text` 上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source: bool,
    /// 能写几行（提示词、说明）。只用在 `text` 上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    /// 决定连到哪（服务器、网址）：改了它，存着的密码类不再作数，要重填。不然改个地址就能把存着的密码
    /// 发到别处
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub endpoint: bool,
    /// 只对填它的这台主机作数（路径、会运行的命令）：不同步到其他主机。只用在插件的设置上
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub local: bool,
    /// 这一格填的是哪台主机的：[`Self::local`] 的一台一格，kuaid 写上，同一项的几格挨着。清单里不写
    #[serde(default, rename = "@host", skip_serializing_if = "String::is_empty")]
    pub host: String,
}

impl Field {
    /// 照现在的语言写的名字。
    pub fn shown(&self) -> &str {
        crate::i18n::either(&self.label, &self.label_en, &self.id)
    }

    /// 照现在的语言写的说明。
    fn shown_hint(&self) -> &str {
        match (crate::i18n::lang(), self.hint_en.is_empty()) {
            (language, false) if !language.is_chinese() => &self.hint_en,
            _ => &self.hint,
        }
    }

    /// 选项 `value` 给人看的名字。
    pub fn option_name<'a>(&'a self, value: &'a str) -> &'a str {
        let names = match (crate::i18n::lang(), self.option_names_en.is_empty()) {
            (language, false) if !language.is_chinese() => &self.option_names_en,
            _ => &self.option_names,
        };
        (self.options.iter().position(|one| one == value))
            .and_then(|at| names.get(at))
            .map_or(value, String::as_str)
    }

    /// 这个值的类型对得上：选择类的在选项里。
    fn fits(&self, value: &Value) -> bool {
        match (self.kind, value) {
            (Kind::Text | Kind::Secret, Value::String(_)) => true,
            (Kind::Secret, value) => SecretRef::of(value).is_some(),
            (Kind::Bool, Value::Bool(_)) => true,
            (Kind::Number, Value::Number(_)) => true,
            (Kind::Choice, Value::String(picked)) => self.options.contains(picked),
            _ => false,
        }
    }

    /// 数不在范围里的，说应是多少。
    fn ranged(&self, value: &Value) -> Result<(), String> {
        let Some(given) = value.as_f64() else {
            return Ok(());
        };
        let end = |end: &Option<Number>| end.as_ref().and_then(Number::as_f64);
        let low = end(&self.min).is_some_and(|min| given < min);
        let high = end(&self.max).is_some_and(|max| given > max);
        if !low && !high {
            return Ok(());
        }
        let said = |end: &Number| plain(&Value::Number(end.clone()));
        let name = self.shown();
        Err(match (&self.min, &self.max) {
            (Some(min), Some(max)) => tf!(
                "「{name}」应为 {min}～{max}",
                name = name,
                min = said(min).as_str(),
                max = said(max).as_str()
            ),
            (Some(min), None) => {
                tf!(
                    "「{name}」不能小于 {min}",
                    name = name,
                    min = said(min).as_str()
                )
            }
            (None, max) => {
                let max = max.as_ref().map(said).unwrap_or_default();
                tf!("「{name}」不能大于 {max}", name = name, max = max.as_str())
            }
        })
    }
}

/// 表单上的一格：各端照着画。写着的、选着的都用文字（开关是 `true`、`false`），交回来时由 [`submit`] 收。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Cell {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub required: bool,
    /// 选择类的
    pub options: Vec<Opt>,
    /// 现在的值；密码类的一律空着
    pub text: String,
    /// 密码类的写成引用时是哪一条；要改成引用，`text` 交它的 JSON 文字
    pub from: Option<SecretRef>,
    /// 密码类的存着值：空着是不改，要清掉交 [`CLEARED`]
    pub stored: bool,
    /// 空框里的字
    pub placeholder: String,
    /// 框下面的一句说明
    pub hint: String,
    /// 收进「高级选项」
    pub advanced: bool,
    /// 选项问插件要，也能手填
    pub source: bool,
    /// 能写几行
    pub multiline: bool,
    /// 各台分别填写的（[`Field::local`]）：开着同步的，名字后面写「仅此主机」
    pub local: bool,
    /// 填的是哪台主机的（[`Field::host`]），写在框的左边
    pub host: String,
    /// 和上一格是同一项，换了一台主机：名字不再写
    pub again: bool,
}

/// 编号里的格子：各台各填的几格，后面接着机器标识。
fn base(id: &str) -> &str {
    id.split('@').next().unwrap_or(id)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Opt {
    pub value: String,
    pub label: String,
}

/// 密码类那一格交这个：清掉存着的。
pub const CLEARED: &str = "\0";

/// 照字段和存着的值（`set`：已经填了的密码类，见 [`public`]）列出表单上的各格。
pub fn cells(fields: &[Field], values: &Values, set: &[String]) -> Vec<Cell> {
    (fields.iter().enumerate())
        .map(|(at, field)| {
            let before = at.checked_sub(1).map(|at| &fields[at]);
            let kept = values.get(&field.id).filter(|value| field.fits(value));
            let default = field.default.as_ref();
            let picks = matches!(field.kind, Kind::Bool | Kind::Choice);
            let from = kept.and_then(SecretRef::of);
            let text = match (field.kind, kept.or(default.filter(|_| picks))) {
                (Kind::Secret, _) => String::new(),
                (Kind::Bool, None) => "false".to_string(),
                (_, None) => String::new(),
                (_, Some(value)) => plain(value),
            };
            // 可以不选的多一项「未选择」
            let none =
                (field.kind == Kind::Choice && !field.required && default.is_none()).then(|| Opt {
                    value: String::new(),
                    label: tr("未选择").to_string(),
                });
            let options = none
                .into_iter()
                .chain(field.options.iter().map(|value| Opt {
                    value: value.clone(),
                    label: field.option_name(value).to_string(),
                }));
            let placeholder = match (field.kind, default) {
                (Kind::Secret, _) if from.is_some() => String::new(),
                (Kind::Secret, _) if set.contains(&field.id) => {
                    tr("已填，留空则不修改").to_string()
                }
                (Kind::Choice, _) => tr("请选择").to_string(),
                (Kind::Bool, _) => String::new(),
                (_, Some(value)) => tf!("默认 {value}", value = plain(value)),
                (_, None) if !field.example.is_empty() => {
                    tf!("例如 {example}", example = field.example.as_str())
                }
                _ => String::new(),
            };
            Cell {
                id: field.id.clone(),
                label: field.shown().to_string(),
                kind: field.kind,
                required: field.required,
                options: options.collect(),
                text,
                stored: field.kind == Kind::Secret && (from.is_some() || set.contains(&field.id)),
                from,
                placeholder,
                hint: field.shown_hint().to_string(),
                advanced: field.advanced,
                source: field.source,
                multiline: field.multiline,
                // 写着是哪台的就不用再说
                local: field.local && field.host.is_empty(),
                host: field.host.clone(),
                again: !field.host.is_empty()
                    && before.is_some_and(|one| base(&one.id) == base(&field.id)),
            }
        })
        .collect()
}

/// 各格里写着的（编号 → 文字）收成值，查一遍。空着的不带（[`merge`] 时密码类的照存着的）；`set` 里的
/// 密码类空着不算没填，写着 [`CLEARED`] 的带空的。
pub fn submit(
    fields: &[Field],
    typed: &BTreeMap<String, String>,
    set: &[String],
) -> Result<Values, String> {
    let mut values = Values::new();
    for field in fields {
        let text = typed.get(&field.id).map_or("", |text| text.trim());
        let cleared = field.kind == Kind::Secret && text == CLEARED;
        if text.is_empty() || cleared {
            if field.required && (cleared || !set.contains(&field.id)) {
                return Err(tf!("请填写「{name}」", name = field.shown()));
            }
            // 别的主机的那几格空着也带上：不带的是没列出来
            if cleared || !field.host.is_empty() {
                values.insert(field.id.clone(), "".into());
            }
            continue;
        }
        let value = match field.kind {
            Kind::Bool => Value::Bool(text == "true"),
            Kind::Number => match (text.parse::<i64>(), text.parse::<f64>()) {
                (Ok(whole), _) => Value::from(whole),
                (_, Ok(number)) if number.is_finite() => Value::from(number),
                _ => return Err(tf!("「{name}」须为数字", name = field.shown())),
            },
            Kind::Secret => SecretRef::read(text).map_or(Value::from(text), |one| one.value()),
            _ => Value::from(text),
        };
        if !field.fits(&value) {
            return Err(tf!("「{name}」的值无效", name = field.shown()));
        }
        field.ranged(&value)?;
        values.insert(field.id.clone(), value);
    }
    Ok(values)
}

/// 清单里的字段声明对不对：编号不空、不重复，选择类的有选项。
pub fn check_fields(fields: &[Field]) -> Result<(), String> {
    let mut seen: Vec<&str> = Vec::new();
    for field in fields {
        let named = !field.id.is_empty()
            && (field.id.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !named {
            return Err(tf!(
                "字段的编号只能包含字母、数字、-、_：{id}",
                id = field.id
            ));
        }
        if seen.contains(&field.id.as_str()) {
            return Err(tf!("字段重复：{id}", id = field.id));
        }
        seen.push(&field.id);
        if field.kind == Kind::Choice && field.options.is_empty() {
            return Err(tf!("字段未写选项（options）：{id}", id = field.id));
        }
        if field.source && field.kind != Kind::Text {
            return Err(tf!("source 只能用于 text 字段：{id}", id = field.id));
        }
        if field.multiline && (field.kind != Kind::Text || field.source) {
            return Err(tf!(
                "multiline 只能用于没有写 source 的 text 字段：{id}",
                id = field.id
            ));
        }
        if field.endpoint && field.kind == Kind::Secret {
            return Err(tf!("endpoint 不能用于 secret 字段：{id}", id = field.id));
        }
        // 密码只发给存它时填的地址：地址各台不一样，同步过去的密码就用不了
        if field.endpoint && field.local {
            return Err(tf!("endpoint 不能与 local 同时使用：{id}", id = field.id));
        }
        let ends = [&field.min, &field.max].map(|end| end.as_ref().and_then(Number::as_f64));
        if field.kind != Kind::Number && (field.min.is_some() || field.max.is_some()) {
            return Err(tf!("min、max 只能用于 number 字段：{id}", id = field.id));
        }
        if matches!(ends, [Some(min), Some(max)] if min > max) {
            return Err(tf!("字段的 min 大于 max：{id}", id = field.id));
        }
        for names in [&field.option_names, &field.option_names_en] {
            if !names.is_empty() && names.len() != field.options.len() {
                return Err(tf!("字段的选项与选项名称数量不一致：{id}", id = field.id));
            }
        }
        let allowed = match &field.default {
            None => true,
            Some(value) => {
                field.kind != Kind::Secret && field.fits(value) && field.ranged(value).is_ok()
            }
        };
        if !allowed {
            return Err(tf!("字段的默认值无效：{id}", id = field.id));
        }
    }
    Ok(())
}

/// 值是空的（没填）。
pub fn blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        _ => false,
    }
}

/// 填了的那几样：只留声明过的字段，空着的去掉。
pub fn given(fields: &[Field], values: &Values) -> Values {
    let mut out = declared(fields, values);
    out.retain(|_, value| !blank(Some(value)));
    out
}

/// 连到哪（[`Field::endpoint`] 的那几格现在的值，没填的照默认）；没有这种字段的是空的。
pub fn endpoint(fields: &[Field], values: &Values) -> Vec<Value> {
    (fields.iter().filter(|field| field.endpoint))
        .map(|field| {
            let value = values.get(&field.id).filter(|value| !blank(Some(value)));
            (value.or(field.default.as_ref())).map_or(Value::Null, |value| match value {
                Value::String(text) => text.trim().into(),
                // `80` 和 `80.0` 是一样的
                Value::Number(number) => number.as_f64().into(),
                other => other.clone(),
            })
        })
        .collect()
}

/// 把新填的并进存着的：只留声明过的字段。空着的去掉；密码类的没带来是没改，照存着的，带来空的是清掉。
///
/// 连到哪变了，存着的密码类就不能照用：没带来的报出来，请他重填（引用再选一次同一条也算）。
pub fn merge(fields: &[Field], kept: &Values, filled: &Values) -> Result<Values, String> {
    let mut out = given(fields, filled);
    let secret = |field: &&Field| field.kind == Kind::Secret && !filled.contains_key(&field.id);
    let moved = (fields.iter()).find(|field| {
        let one = std::slice::from_ref(*field);
        field.endpoint && endpoint(one, kept) != endpoint(one, filled)
    });
    for field in fields.iter().filter(secret) {
        match (kept.get(&field.id), moved) {
            (None, _) => {}
            (Some(_), Some(moved)) => {
                return Err(tf!(
                    "「{moved}」已更改，请重新填写「{secret}」",
                    moved = moved.shown(),
                    secret = field.shown()
                ));
            }
            (Some(value), None) => drop(out.insert(field.id.clone(), value.clone())),
        }
    }
    Ok(out)
}

/// 存着的值里声明过的那几样（清单改了以后多出来的不带）。
pub fn declared(fields: &[Field], values: &Values) -> Values {
    (fields.iter())
        .filter_map(|field| Some((field.id.clone(), values.get(&field.id)?.clone())))
        .collect()
}

/// 交给插件的那一份：没填的写上清单里的默认值，插件不用再写一遍。
pub fn filled(fields: &[Field], values: &Values) -> Values {
    let mut out = declared(fields, values);
    for field in fields {
        if let Some(default) = &field.default
            && blank(out.get(&field.id))
        {
            out.insert(field.id.clone(), default.clone());
        }
    }
    out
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
        let Some(value) = value.filter(|value| field.fits(value)) else {
            return Err(tf!("「{name}」的值无效", name = field.shown()));
        };
        field.ranged(value)?;
    }
    Ok(())
}

/// 写成引用的那几样：字段和引用。
pub fn refs<'a>(
    fields: &'a [Field],
    values: &'a Values,
) -> impl Iterator<Item = (&'a Field, SecretRef)> {
    (fields.iter().filter(|field| field.kind == Kind::Secret))
        .filter_map(|field| Some((field, SecretRef::of(values.get(&field.id)?)?)))
}

/// 给各端看的值：密码类的拿掉（引用留着），另报哪几个已经填了。
pub fn public(fields: &[Field], values: &Values) -> (Values, Vec<String>) {
    let secret =
        |id: &str| (fields.iter()).any(|field| field.id == id && field.kind == Kind::Secret);
    let shown = (values.iter())
        .filter(|(id, value)| !secret(id) || SecretRef::of(value).is_some())
        .map(|(id, value)| (id.clone(), value.clone()))
        .collect();
    let set = (values.keys()).filter(|id| secret(id)).cloned().collect();
    (shown, set)
}

/// 一个字段的值写成一句（命令行列出来用）：密码类的写「已填」，引用写从哪来。
pub fn value_text(field: &Field, value: Option<&Value>) -> String {
    match (field.kind, value) {
        (_, None | Some(Value::Null)) => String::new(),
        (Kind::Secret, Some(value)) => match SecretRef::of(value) {
            Some(one) => from_text(&one),
            None => tr("已填").to_string(),
        },
        (_, Some(Value::String(text))) => field.option_name(text).to_string(),
        (_, Some(other)) => plain(other),
    }
}

/// 引用写成一句。
pub fn from_text(one: &SecretRef) -> String {
    tf!(
        "取自 {from}：{name}",
        from = one.from.as_str(),
        name = one.name.as_str()
    )
}

/// 值写成文字。整数不带小数点：网页交来的 `80` 存成了 `80.0`。
pub fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => match number.as_f64() {
            Some(whole) if whole.fract() == 0.0 && whole.abs() < 1e15 => (whole as i64).to_string(),
            _ => number.to_string(),
        },
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::scoped;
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
            ("other".to_string(), json!(1)),
        ]
        .into();
        let merged = merge(&fields, &kept, &filled).unwrap();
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
    fn 填的时候就查数的范围() {
        let _lang = scoped(Some(crate::i18n::Lang::Zh));
        let fields = [Field {
            id: "limit".into(),
            label: "时限".into(),
            kind: Kind::Number,
            min: Some(1.into()),
            max: Some(600.into()),
            ..Field::default()
        }];
        let typed = |text: &str| BTreeMap::from([("limit".to_string(), text.to_string())]);
        assert!(submit(&fields, &typed("600"), &[]).is_ok());
        assert_eq!(
            submit(&fields, &typed("-3"), &[]).unwrap_err(),
            "「时限」应为 1～600"
        );
    }

    #[test]
    fn 数的范围_两头都算在内() {
        let port = |min: Option<i64>, max: Option<i64>| Field {
            id: "port".into(),
            label: "端口".into(),
            kind: Kind::Number,
            min: min.map(Number::from),
            max: max.map(Number::from),
            ..Field::default()
        };
        let given = |field: &Field, value: Value| {
            check(
                std::slice::from_ref(field),
                &[("port".to_string(), value)].into(),
            )
        };
        let both = port(Some(1), Some(65535));
        for fine in [json!(1), json!(65535.0), json!(80.5)] {
            assert_eq!(given(&both, fine), Ok(()));
        }
        for wrong in [json!(0), json!(-1), json!(70000), json!(65535.5)] {
            assert_eq!(
                given(&both, wrong),
                Err("「端口」应为 1～65535".to_string())
            );
        }
        assert!(
            given(&port(Some(1), None), json!(0))
                .unwrap_err()
                .ends_with("不能小于 1")
        );
        assert!(
            given(&port(None, Some(9)), json!(10))
                .unwrap_err()
                .ends_with("不能大于 9")
        );
        // 清单里写错的
        assert!(check_fields(&[port(Some(2), Some(1))]).is_err());
        let text = Field {
            kind: Kind::Text,
            ..port(Some(1), None)
        };
        assert!(check_fields(&[text]).is_err());
        let default = Field {
            default: Some(json!(0)),
            ..both
        };
        assert!(check_fields(&[default]).is_err());
    }

    #[test]
    fn 带来空的是清掉_连到哪变了要重填密码() {
        let mut fields = fields();
        let values = |pairs: &[(&str, Value)]| -> Values {
            (pairs.iter())
                .map(|(id, value)| (id.to_string(), value.clone()))
                .collect()
        };
        let kept = values(&[("url", json!("http://a")), ("token", json!("s3"))]);
        let moved = values(&[("url", json!("http://b"))]);
        // 没标哪一格是地址的：照存着的
        assert_eq!(merge(&fields, &kept, &moved).unwrap()["token"], "s3");
        fields[0].endpoint = true;
        assert!(check_fields(&fields).is_ok());
        let said = merge(&fields, &kept, &moved).unwrap_err();
        assert!(said.contains("url") && said.contains("token"), "{said}");
        // 重填了、说了不要：都行。本来就没存的不用管
        for token in ["new", " "] {
            let mut moved = moved.clone();
            moved.insert("token".into(), json!(token));
            let merged = merge(&fields, &kept, &moved).unwrap();
            assert_eq!(
                merged.get("token"),
                (token == "new").then(|| json!("new")).as_ref()
            );
        }
        assert_eq!(merge(&fields, &Values::new(), &moved).unwrap(), moved);
        // 地址没变的（多了空白也是没变）
        let same = values(&[("url", json!(" http://a "))]);
        assert_eq!(merge(&fields, &kept, &same).unwrap()["token"], "s3");
        fields[1].endpoint = true;
        assert!(check_fields(&fields).is_err());
    }

    #[test]
    fn 说了清除的带空的_必填的不让清() {
        let mut fields = fields();
        let set = ["token".to_string()];
        let typed: BTreeMap<String, String> = [
            ("url".to_string(), "http://a".to_string()),
            ("token".to_string(), CLEARED.to_string()),
        ]
        .into();
        fields[1].required = false;
        assert!(cells(&fields, &Values::new(), &set)[1].stored);
        assert!(!cells(&fields, &Values::new(), &[])[1].stored);
        let values = submit(&fields, &typed, &set).unwrap();
        assert_eq!(values["token"], "");
        let kept: Values = [
            ("url".to_string(), json!("http://a")),
            ("token".to_string(), json!("s3")),
        ]
        .into();
        assert!(
            !merge(&fields, &kept, &values)
                .unwrap()
                .contains_key("token")
        );
        fields[1].required = true;
        assert!(submit(&fields, &typed, &set).unwrap_err().contains("token"));
    }

    #[test]
    fn 密码写成引用_给各端看_交回来_地址改了要重填() {
        let mut fields = fields();
        let one = json!({ "from": "onepassword/op", "name": "op://a/b/c" });
        let values = |url: &str| -> Values {
            [
                ("url".to_string(), json!(url)),
                ("token".to_string(), one.clone()),
            ]
            .into()
        };
        let kept = values("http://a");
        assert!(check(&fields, &kept).is_ok());
        let (shown, set) = public(&fields, &kept);
        assert_eq!(
            (shown.get("token"), set.as_slice()),
            (Some(&one), &["token".to_string()][..])
        );
        assert_eq!(refs(&fields, &kept).count(), 1);
        let cell = &cells(&fields, &shown, &set)[1];
        assert_eq!((cell.text.as_str(), cell.placeholder.as_str()), ("", ""));
        let from = cell.from.clone().unwrap();
        assert_eq!(
            value_text(&fields[1], shown.get("token")),
            "取自 onepassword/op：op://a/b/c"
        );
        // 交回来的是它的文字
        let typed = [("url", "http://a".to_string()), ("token", from.text())];
        let typed = typed.map(|(id, text)| (id.to_string(), text)).into();
        assert_eq!(submit(&fields, &typed, &[]).unwrap(), kept);
        // 不是密码类的、写得不对的不认
        assert!(check(&fields, &[("url".to_string(), one.clone())].into()).is_err());
        let wrong = [
            ("url".to_string(), json!("x")),
            ("token".to_string(), json!({ "from": "a" })),
        ];
        assert!(check(&fields, &wrong.into()).is_err());
        // 改了地址：没带来的要重填，又选了一次的作数，哪怕是同一条
        fields[0].endpoint = true;
        let url = |url: &str| -> Values { [("url".to_string(), json!(url))].into() };
        assert!(merge(&fields, &kept, &url("http://b")).is_err());
        for filled in [values("http://b"), url(" http://a ")] {
            assert_eq!(merge(&fields, &kept, &filled).unwrap()["token"], one);
        }
        assert_eq!(
            merge(&fields, &Values::new(), &values("http://b")).unwrap()["token"],
            one
        );
    }

    #[test]
    fn 交给插件的_没填的写上默认值() {
        let mut fields = fields();
        fields[2].default = Some(json!("b"));
        let values = |mode: &str| -> Values {
            [
                ("url".to_string(), json!("http://a")),
                ("mode".to_string(), json!(mode)),
                ("gone".to_string(), json!(1)),
            ]
            .into()
        };
        assert_eq!(filled(&fields, &values(""))["mode"], json!("b"));
        let picked = filled(&fields, &values("a"));
        assert_eq!(picked["mode"], json!("a"));
        // 没默认值的不出现，清单里没有的不带
        assert_eq!(picked.keys().collect::<Vec<_>>(), ["mode", "url"]);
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

    #[test]
    fn 画出来的各格_交回来的收成值() {
        let mut fields = fields();
        fields[0].example = "https://example.com".into();
        fields[2].default = Some(json!("b"));
        fields[2].option_names = vec!["甲".into(), "乙".into()];
        fields.push(Field {
            id: "every".into(),
            kind: Kind::Number,
            default: Some(json!(5)),
            ..Field::default()
        });
        assert!(check_fields(&fields).is_ok());
        let kept: Values = [("url".to_string(), json!("http://a"))].into();
        let set = ["token".to_string()];
        let shown = cells(&fields, &kept, &set);
        let texts: Vec<&str> = shown.iter().map(|cell| cell.text.as_str()).collect();
        assert_eq!(texts, ["http://a", "", "b", "false", ""]);
        assert_eq!(shown[0].placeholder, "例如 https://example.com");
        assert_eq!(shown[1].placeholder, "已填，留空则不修改");
        assert_eq!(shown[2].options[1].label, "乙");
        assert_eq!(shown[2].options.len(), 2);
        assert_eq!(shown[4].placeholder, "默认 5");
        // 没有默认、不是必填的选择：多一项「未选择」
        fields[2].default = None;
        assert_eq!(cells(&fields, &kept, &set)[2].options.len(), 3);

        let typed = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            (pairs.iter())
                .map(|(id, text)| (id.to_string(), text.to_string()))
                .collect()
        };
        let good = typed(&[("url", " http://b "), ("quiet", "true"), ("every", "7")]);
        let values = submit(&fields, &good, &set).unwrap();
        assert_eq!(values.get("url"), Some(&json!("http://b")));
        assert_eq!(values.get("quiet"), Some(&json!(true)));
        assert_eq!(values.get("every"), Some(&json!(7)));
        assert!(!values.contains_key("token"));
        // 密码没填过就要填；数字写错了
        assert!(submit(&fields, &good, &[]).is_err());
        let wrong = typed(&[("url", "x"), ("every", "abc")]);
        assert!(submit(&fields, &wrong, &set).is_err());
    }

    #[test]
    fn 声明里的默认值_选项的名字要对得上() {
        let mut one = fields().remove(2);
        one.default = Some(json!("c"));
        assert!(check_fields(&[one.clone()]).is_err());
        one.default = Some(json!("a"));
        assert!(check_fields(&[one.clone()]).is_ok());
        one.option_names = vec!["甲".into()];
        assert!(check_fields(&[one]).is_err());
    }

    #[test]
    fn 各台各填一格的_名字只写一次_空着也交() {
        let one = |id: &str, host: &str| Field {
            id: id.into(),
            label: "目录".into(),
            local: true,
            host: host.into(),
            ..Field::default()
        };
        let fields = [
            one("dir", "desk"),
            one("dir@m2", "study"),
            one("log", "desk"),
            one("only", ""),
        ];
        let values = Values::from([("dir@m2".to_string(), json!("/srv"))]);
        let cells = cells(&fields, &values, &[]);
        let seen: Vec<_> = (cells.iter())
            .map(|cell| {
                (
                    cell.host.as_str(),
                    cell.again,
                    cell.local,
                    cell.text.as_str(),
                )
            })
            .collect();
        let wanted = [
            ("desk", false, false, ""),
            ("study", true, false, "/srv"),
            ("desk", false, false, ""),
            ("", false, true, ""),
        ];
        assert_eq!(seen, wanted);
        let typed = BTreeMap::from([("log".to_string(), "x".to_string())]);
        let filled = submit(&fields, &typed, &[]).unwrap();
        assert_eq!(
            json!(filled),
            json!({ "dir": "", "dir@m2": "", "log": "x" })
        );
    }
}
