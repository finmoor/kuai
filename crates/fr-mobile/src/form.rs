//! 插件要人填的几样（[`fr_core::form`]）转成手机画的各格：通知渠道、插件的设置共用。填好的由 Kotlin 交回
//! 「编号 → 文字」，收成值用 [`fr_core::form::submit`]。

use fr_core::form::{Cell, Kind};

/// 表单上的一格。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FormCell {
    pub id: String,
    pub label: String,
    /// `text`、`secret`、`bool`、`choice`、`number`
    pub kind: String,
    pub required: bool,
    pub options: Vec<FormOption>,
    /// 现在的值；密码类的一律空着，开关是 `true`、`false`
    pub text: String,
    /// 空框里的字
    pub placeholder: String,
    /// 框下面的一句说明
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FormOption {
    pub value: String,
    pub label: String,
}

impl From<Cell> for FormCell {
    fn from(cell: Cell) -> FormCell {
        FormCell {
            id: cell.id,
            label: cell.label,
            kind: match cell.kind {
                Kind::Text => "text",
                Kind::Secret => "secret",
                Kind::Bool => "bool",
                Kind::Choice => "choice",
                Kind::Number => "number",
            }
            .to_string(),
            required: cell.required,
            options: (cell.options.into_iter())
                .map(|one| FormOption {
                    value: one.value,
                    label: one.label,
                })
                .collect(),
            text: cell.text,
            placeholder: cell.placeholder,
            hint: cell.hint,
        }
    }
}
