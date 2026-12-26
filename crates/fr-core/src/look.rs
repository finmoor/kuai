//! 电脑版的界面设置里各台电脑一致的部分：外观、终端、快捷键。
//!
//! 存在本机 kuaid 的状态文件里（[`crate::store::Store::look`]），只写和默认不一样的，照 [`crate::ledger`] 同步。
//! 窗口大小、分栏宽度、本机终端用哪个程序这类只归这台电脑的不在里面。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Theme,
    Terminal,
    Keys,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Theme, Part::Terminal, Part::Keys];

    /// 状态文件、账上的写法。
    pub fn id(self) -> &'static str {
        match self {
            Part::Theme => "theme",
            Part::Terminal => "terminal",
            Part::Keys => "keys",
        }
    }

    pub fn find(id: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Part::Theme => tr("外观"),
            Part::Terminal => tr("终端"),
            Part::Keys => tr("快捷键"),
        }
    }
}
