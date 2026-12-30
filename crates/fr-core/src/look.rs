//! 电脑版的界面设置里各台电脑一致的部分：外观、终端、快捷键、时区。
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
    /// 选了哪个时区；跟随系统的各台跟各台的
    Zone,
}

impl Part {
    pub const ALL: [Part; 4] = [Part::Theme, Part::Terminal, Part::Keys, Part::Zone];

    /// 状态文件、账上的写法。
    pub fn id(self) -> &'static str {
        match self {
            Part::Theme => "theme",
            Part::Terminal => "terminal",
            Part::Keys => "keys",
            Part::Zone => "zone",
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
            Part::Zone => tr("时区"),
        }
    }
}
