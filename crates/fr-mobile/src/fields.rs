//! 填表单时要问主机的：选项由插件现给的格、密码写成引用时去哪个密钥来源挑哪一条。都要等主机答，在后台线程上调。

use std::collections::HashMap;

use fr_core::plugins::{OptionsAsk, SecretsAsk};
use fr_core::secrets::SecretRef;
use fr_front::form::{FormCell, FormSecret};
use fr_front::view::ViewTab;

use crate::app::{Core, CoreError};
use crate::ssh::runtime;

/// 选项由插件现给的格去问谁。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FieldFrom {
    pub plugin: String,
    /// 哪一样的字段：`种类/编号`，插件自己的设置是 `setting`
    pub of: String,
    /// 改的是存着的哪一份；新加的、不分份的是空的
    pub saved: String,
}

/// 能选的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct PickItem {
    /// 填进去的
    pub value: String,
    /// 给人看的
    pub text: String,
    pub detail: String,
}

impl PickItem {
    fn new(value: String, text: String, detail: String) -> PickItem {
        PickItem {
            text: match text.is_empty() {
                true => value.clone(),
                false => text,
            },
            value,
            detail,
        }
    }
}

/// 密码那一格写着的是引用时：取自哪个来源的哪一条。
#[uniffi::export]
pub fn secret_ref(text: String) -> Option<FormSecret> {
    SecretRef::read(&text).map(|one| FormSecret {
        from: one.from,
        name: one.name,
    })
}

/// 把密码写成引用时，那一格交的文字。
#[uniffi::export]
pub fn secret_text(from: String, name: String) -> String {
    fr_front::form::secret_text(&from, &name)
}

/// 密码那一格要清掉存着的时，交的文字。
#[uniffi::export]
pub fn form_cleared() -> String {
    fr_front::form::form_cleared()
}

#[uniffi::export]
impl Core {
    /// 字段 `field` 有哪些选项，照打的字 `query` 筛；`typed` 是各格里写着的，插件照别的格给（填了服务器才有项目）。
    pub fn field_options(
        &self,
        host: String,
        from: FieldFrom,
        field: String,
        cells: Vec<FormCell>,
        typed: HashMap<String, String>,
        query: String,
    ) -> Result<Vec<PickItem>, CoreError> {
        let ask = OptionsAsk {
            plugin: from.plugin,
            of: from.of,
            values: fr_front::form::filled(&cells, &typed.into_iter().collect(), &field),
            field,
            query,
            saved: from.saved,
        };
        let found = runtime().block_on(self.live(&host)?.plugin_field_options(&ask))?;
        Ok((found.options.into_iter())
            .map(|one| PickItem::new(one.value, one.text, one.detail))
            .collect())
    }

    /// 主机上能取密码的来源。
    pub fn secret_sources(&self, host: String) -> Vec<ViewTab> {
        let tabs = |machine: &str| fr_front::view::tabs(machine, "secret");
        (self.inner.read_board(&host, |board| tabs(board.machine()))).unwrap_or_default()
    }

    /// 来源 `from`（`插件/编号`）叫什么；插件不在了是编号。
    pub fn secret_source(&self, host: String, from: String) -> String {
        let name = |machine: &str| fr_front::form::source_name(machine, &from);
        (self.inner.read_board(&host, |board| name(board.machine()))).unwrap_or(from.clone())
    }

    /// 来源 `source` 里有哪些，照打的字 `query` 筛。
    pub fn secret_items(
        &self,
        host: String,
        source: String,
        query: String,
    ) -> Result<Vec<PickItem>, CoreError> {
        let ask = SecretsAsk {
            secret: source,
            query,
        };
        let found = runtime().block_on(self.live(&host)?.plugin_secrets(&ask))?;
        Ok((found.items.into_iter())
            .map(|one| PickItem::new(one.name, one.label, one.detail))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 没写名字的写值_引用认得出() {
        let one = PickItem::new("p1".into(), String::new(), "3 个".into());
        assert_eq!((one.value.as_str(), one.text.as_str()), ("p1", "p1"));
        let text = secret_text("pass/pass".into(), "git".into());
        assert_eq!(secret_ref(text).unwrap().name, "git");
        assert_eq!(secret_ref("普通的密码".into()), None);
        assert_eq!(secret_ref(form_cleared()), None);
    }
}
