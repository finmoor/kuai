//! 设置里各台主机共用的部分，一页一部分。
//!
//! 存在 kuaid 的状态文件里（[`crate::store::Store::look`]），只写和默认不一样的，照 [`crate::ledger`] 同步。窗口大小、
//! 分栏宽度、上次停在哪这类只归这台电脑的不在里面。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// [`Part::Terminal`] 里的一项：Windows 主机上的终端用哪个 shell（[`crate::shells`] 里的编号）；没写是自动。
pub const SHELL: &str = "shell";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// 语言、启动和关闭、Git 和代码的选项、外部工具、更新
    General,
    Theme,
    Terminal,
    Chat,
    Keys,
    Notify,
    /// 额度和休眠：常驻进程自己用的，跟着 [`crate::store::Store`] 里的那几项走
    Power,
    /// 选了哪个时区；跟随系统的各台跟各台的
    Zone,
}

impl Part {
    pub const ALL: [Part; 8] = [
        Part::General,
        Part::Theme,
        Part::Terminal,
        Part::Chat,
        Part::Keys,
        Part::Notify,
        Part::Power,
        Part::Zone,
    ];

    /// 状态文件、账上的写法。
    pub fn id(self) -> &'static str {
        match self {
            Part::General => "general",
            Part::Theme => "theme",
            Part::Terminal => "terminal",
            Part::Chat => "chat",
            Part::Keys => "keys",
            Part::Notify => "notify",
            Part::Power => "power",
            Part::Zone => "zone",
        }
    }

    pub fn find(id: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|part| part.id() == id)
    }

    pub fn title(self) -> &'static str {
        match self {
            Part::General => tr("常规"),
            Part::Theme => tr("外观"),
            Part::Terminal => tr("终端"),
            Part::Chat => tr("对话"),
            Part::Keys => tr("快捷键"),
            Part::Notify => tr("通知"),
            Part::Power => tr("额度和休眠"),
            Part::Zone => tr("时区"),
        }
    }
}
