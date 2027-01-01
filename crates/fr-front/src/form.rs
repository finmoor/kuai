//! 插件要人填的几样（[`fr_core::form`]）给界面画的各格。填的一律是「编号 → 文字」，收成值用
//! [`fr_core::form::submit`]。

use std::collections::BTreeMap;

use fr_core::form::{self, Cell, Kind, Values};
use fr_core::i18n::tr;
use fr_core::offers;
use fr_core::plugins::SecretItem;
use fr_core::secrets::SecretRef;
use fr_core::tf;

/// 提问框标题下面的一行：为哪台主机、是哪个插件在问。随 Kuai 提供的（`plugin` 是空的）不写插件。
pub fn who(host: Option<String>, plugin: &str) -> String {
    let plugin = (!plugin.is_empty()).then(|| tf!("插件 {name}", name = plugin));
    let parts: Vec<String> = host.into_iter().chain(plugin).collect();
    parts.join(" · ")
}

/// 表单上的一格。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FormCell {
    pub id: String,
    pub label: String,
    /// `text`、`secret`、`bool`、`choice`、`number`
    pub kind: String,
    pub required: bool,
    pub options: Vec<FormOption>,
    /// 现在的值；密码类的一律空着，开关是 `true`、`false`
    pub text: String,
    /// 密码类的写成了引用：向哪个来源取哪一条。改成引用时 `text` 交 [`secret_text`]
    pub from: Option<FormSecret>,
    /// 密码类的存着值：空着是不改，要清掉交 [`form_cleared`]
    pub stored: bool,
    /// 空框里的字
    pub placeholder: String,
    /// 框下面的一句说明
    pub hint: String,
    /// 不常用的，收进「高级选项」
    pub advanced: bool,
    /// 选项问插件要（`plugin.field.options`），也能手填
    pub source: bool,
    /// 能写几行
    pub multiline: bool,
    /// 各台分别填写的：开着同步的，名字后面写「仅此主机」
    pub local: bool,
    /// 填的是哪台主机的，写在框的左边；空的是不分主机
    pub host: String,
    /// 和上一格是同一项，换了一台主机：名字不再写
    pub again: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FormOption {
    pub value: String,
    pub label: String,
}

/// 一个引用：密钥来源（`插件/编号`）里的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct FormSecret {
    pub from: String,
    pub name: String,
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
            from: cell.from.map(|one| FormSecret {
                from: one.from,
                name: one.name,
            }),
            stored: cell.stored,
            placeholder: cell.placeholder,
            hint: cell.hint,
            advanced: cell.advanced,
            source: cell.source,
            multiline: cell.multiline,
            local: cell.local,
            host: cell.host,
            again: cell.again,
        }
    }
}

/// 密码类那一格要清掉存着的时，交的文字。
pub fn form_cleared() -> String {
    form::CLEARED.to_string()
}

/// 把密码写成引用时，那一格交的文字。
pub fn secret_text(from: &str, name: &str) -> String {
    let one = SecretRef {
        from: from.into(),
        name: name.into(),
    };
    one.text()
}

/// 主机 `machine` 上的密钥来源 `from`（`插件/编号`）叫什么；插件不在了是编号。
pub fn source_name(machine: &str, from: &str) -> String {
    (offers::of(machine, "secret").iter())
        .find(|one| one.key() == from)
        .map_or(from.to_string(), |one| one.shown().to_string())
}

/// 从密钥来源挑的框里的一行。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SecretRow {
    /// 选了它写进引用的
    pub name: String,
    pub label: String,
    pub detail: String,
}

/// 从密钥来源挑的框现在的样子。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct SecretList {
    pub rows: Vec<SecretRow>,
    /// 选着哪一行（[`SecretRow::name`]）：「使用」、回车用它；空的是没选
    pub picked: String,
}

/// 照 `query` 列出来的 `items`，没有正好叫这个的能照名字用。`picked` 是点过的，`chosen` 是打开时写着的；列出来的
/// 里没有选着的，搜的时候选着头一行。
pub fn secret_list(items: &[SecretItem], query: &str, picked: &str, chosen: &str) -> SecretList {
    let query = query.trim();
    let own = !query.is_empty() && !items.iter().any(|one| one.name == query);
    let own = own.then(|| SecretRow {
        name: query.into(),
        label: query.into(),
        detail: tr("按名称使用").into(),
    });
    let each = items.iter().map(|one| SecretRow {
        name: one.name.clone(),
        label: match one.label.is_empty() {
            true => one.name.clone(),
            false => one.label.clone(),
        },
        detail: one.detail.clone(),
    });
    let rows: Vec<SecretRow> = each.chain(own).collect();
    let picked = match rows.iter().any(|row| row.name == picked) {
        true => picked,
        // 没在搜：来源没全列出来，还是写着的那条
        false if query.is_empty() => chosen,
        false => rows.first().map_or("", |row| &row.name),
    };
    SecretList {
        picked: picked.into(),
        rows,
    }
}

/// 给字段 `but` 问选项（`plugin.field.options`）时带上的：别的格现在填着的，空着的、要清掉的不带。
pub fn filled(cells: &[FormCell], typed: &BTreeMap<String, String>, but: &str) -> Values {
    (cells.iter())
        .filter(|cell| cell.id != but)
        .filter_map(|cell| {
            let text = typed.get(&cell.id)?.trim();
            if text.is_empty() || text == form::CLEARED {
                return None;
            }
            let value = match cell.kind.as_str() {
                "bool" => (text == "true").into(),
                "number" => match text.parse::<i64>() {
                    Ok(whole) => whole.into(),
                    Err(_) => text.parse::<f64>().ok()?.into(),
                },
                "secret" => SecretRef::read(text).map_or(text.into(), |one| one.value()),
                _ => text.into(),
            };
            Some((cell.id.clone(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::form::{Field, cells, submit};
    use serde_json::json;

    #[test]
    fn 挑密钥_搜到别的就选着头一条_没在搜的还是原来那条() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let items = |names: &[&str]| -> Vec<SecretItem> {
            let one = |name: &&str| SecretItem {
                name: name.to_string(),
                ..SecretItem::default()
            };
            names.iter().map(one).collect()
        };
        let picked = |items: &[SecretItem], query: &str, picked: &str| {
            secret_list(items, query, picked, "db/admin").picked
        };
        let all = items(&["db/admin", "web/root"]);
        assert_eq!(picked(&all, "", "db/admin"), "db/admin");
        assert_eq!(picked(&all, "", "web/root"), "web/root");
        // 搜到的里没有它
        assert_eq!(picked(&items(&["web/root"]), "web", "db/admin"), "web/root");
        assert_eq!(picked(&items(&[]), "new", "db/admin"), "new");
        // 点过的不在没搜时列的那些里：不留着看不见的
        assert_eq!(picked(&items(&["db/admin"]), "", "old/one"), "db/admin");
        assert_eq!(picked(&items(&["a"]), "", "db/admin"), "db/admin");
        let list = secret_list(&all, " web ", "", "");
        let names: Vec<&str> = list.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["db/admin", "web/root", "web"]);
        assert_eq!(list.rows[2].detail, "按名称使用");
        assert_eq!(secret_list(&all, "web/root", "", "").rows.len(), 2);
    }

    #[test]
    fn 提问框写明是谁在问() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let host = || Some("web-1".to_string());
        assert_eq!(who(host(), "vault"), "web-1 · 插件 vault");
        assert_eq!(who(None, "vault"), "插件 vault");
        assert_eq!(who(host(), ""), "web-1");
        assert_eq!(who(None, ""), "");
    }

    #[test]
    fn 写成引用的密码认得出_交回去还是它() {
        let fields = vec![Field {
            id: "token".into(),
            kind: Kind::Secret,
            ..Field::default()
        }];
        let kept: Values = serde_json::from_value(json!({
            "token": { "from": "keepassxc/keepassxc", "name": "Git/GitHub" }
        }))
        .unwrap();
        let cell: FormCell = cells(&fields, &kept, &[]).remove(0).into();
        let from = cell.from.unwrap();
        assert_eq!((cell.text.as_str(), cell.kind.as_str()), ("", "secret"));
        assert_eq!(from.name, "Git/GitHub");
        let typed = [("token".to_string(), secret_text(&from.from, &from.name))];
        assert_eq!(submit(&fields, &typed.into(), &[]).unwrap(), kept);
        assert_eq!(source_name("没有这台", &from.from), "keepassxc/keepassxc");
    }

    #[test]
    fn 问选项时带上别的格填着的() {
        let cell = |id: &str, kind: &str| FormCell {
            id: id.into(),
            kind: kind.into(),
            ..FormCell::default()
        };
        let cells = [
            cell("server", "text"),
            cell("token", "secret"),
            cell("old", "secret"),
            cell("count", "number"),
            cell("deep", "bool"),
            cell("empty", "text"),
            cell("project", "text"),
        ];
        let secret = secret_text("pass/pass", "git");
        let typed = [
            ("server", " https://git.example.com "),
            ("token", secret.as_str()),
            ("old", form::CLEARED),
            ("count", "3"),
            ("deep", "true"),
            ("empty", " "),
            ("project", "打了一半"),
        ];
        let typed = typed.map(|(id, text)| (id.to_string(), text.to_string()));
        assert_eq!(
            json!(filled(&cells, &typed.into(), "project")),
            json!({
                "server": "https://git.example.com",
                "token": { "from": "pass/pass", "name": "git" },
                "count": 3,
                "deep": true,
            })
        );
    }
}
