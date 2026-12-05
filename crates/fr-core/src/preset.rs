//! 新建终端的预设：开一个终端替人输入的一条命令（Claude Code、Codex，或者自己加的 `npm run dev`）。
//!
//! 协议 26 起存在主机上（[`crate::store::Store::presets`]）：命令是在主机上运行的，装没装、怎么写都
//! 随主机；连着这台主机的电脑、手机看到、改的是同一份。内置的那几个和界面在客户端（fr-app 的
//! `presets.rs`）；主机上没改过时不存列表，各客户端用自己内置的。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 一个预设。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    /// 认它用的：内置的是 `claude` 这些，自己加的是 `custom-` 开头的。复制到别的主机时不变：
    /// 给它设的快捷键、记住的模型在两台主机上都认
    pub id: String,
    pub name: String,
    /// 在 shell 里输入的命令
    pub command: String,
    /// 「继续上次的对话」输入的命令；空着是没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume: String,
    /// 图标的名字（客户端认）
    #[serde(default)]
    pub icon: String,
    /// 颜色：工作区那一组里的第几种；None 是默认的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 在新建终端的菜单里列出来
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub shown: bool,
    /// 还出现在哪些右键菜单里（提交、分支、文件）：命令里可以用 `$sha`、`$branch`、`$file`、`$repo`、
    /// `$remote`，点的时候换成点的那个对象
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// 从右键菜单运行时不开终端，在后台运行、输出显示在底部的「输出」里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// 一条命令还出现在哪种对象的右键菜单里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    #[serde(rename = "commit")]
    Commit,
    #[serde(rename = "branch")]
    Branch,
    #[serde(rename = "file")]
    File,
}

impl Place {
    pub const ALL: [Place; 3] = [Place::Commit, Place::Branch, Place::File];

    pub fn label(self) -> &'static str {
        match self {
            Place::Commit => tr("提交"),
            Place::Branch => tr("分支"),
            Place::File => tr("文件"),
        }
    }
}

/// 自己加的预设的 id 的开头。
pub const CUSTOM: &str = "custom-";

/// `list` 里还没用过的 `custom-N`。
pub fn free_id(list: &[Preset]) -> String {
    (1..)
        .map(|n| format!("{CUSTOM}{n}"))
        .find(|id| !list.iter().any(|preset| preset.id == *id))
        .unwrap_or_default()
}

/// 把 `incoming`（一台电脑旧设置里的预设）并进 `list`：名称和命令都一样的算同一个，不重复加；id 被
/// 别的预设占了的，自己加的换一个 id 加进来，内置的（两边各改了一样）留着 `list` 里的。
pub fn merge(list: &mut Vec<Preset>, incoming: &[Preset]) {
    for preset in incoming {
        if list
            .iter()
            .any(|have| have.name == preset.name && have.command == preset.command)
        {
            continue;
        }
        let mut preset = preset.clone();
        if list.iter().any(|have| have.id == preset.id) {
            if !preset.id.starts_with(CUSTOM) {
                continue;
            }
            preset.id = free_id(list);
        }
        list.push(preset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(id: &str, name: &str, command: &str) -> Preset {
        Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
        }
    }

    #[test]
    fn 并进来的预设不重复_撞了_id_的换一个() {
        let mut list = vec![
            preset("claude", "Claude Code", "claude"),
            preset("custom-1", "开发服务器", "npm run dev"),
        ];
        merge(
            &mut list,
            &[
                // 一样的：不加
                preset("custom-3", "开发服务器", "npm run dev"),
                // 内置的两边改得不一样：留着原来的
                preset("claude", "Claude Code", "claude --verbose"),
                // 自己加的撞了 id：换一个
                preset("custom-1", "单元测试", "cargo test"),
                preset("custom-9", "格式化", "cargo fmt"),
            ],
        );
        let got: Vec<(&str, &str)> = list
            .iter()
            .map(|preset| (preset.id.as_str(), preset.command.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("claude", "claude"),
                ("custom-1", "npm run dev"),
                ("custom-2", "cargo test"),
                ("custom-9", "cargo fmt"),
            ]
        );
    }

    #[test]
    fn 存下的写法和原来设置里的一样() {
        let text = r#"{"id":"custom-1","name":"评审","command":"claude $sha","icon":"play","shown":false,"places":["commit"]}"#;
        let preset: Preset = serde_json::from_str(text).unwrap();
        assert_eq!(preset.places, vec![Place::Commit]);
        assert!(!preset.shown && !preset.background);
        assert_eq!(serde_json::to_string(&preset).unwrap(), text);
    }
}
