//! 自动写提交说明（`repo.message`）：提交框里的按钮、说明框下面那一行、选程序和模型的弹层。写到哪了是
//! [`Writing`]，由画它的那一端按仓库存着；换了页、断线重连都还在。

use fr_core::agent::{Caps, Model};
use fr_core::i18n::tr;
use fr_core::oneshot::{Choice, Message, Setting, Why};
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use serde::{Deserialize, Serialize};

/// 一个仓库的说明写到哪了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "at")]
pub enum Writing {
    #[default]
    Idle,
    Busy,
    Failed {
        text: String,
        fix: WritingAct,
    },
    /// 写好了：`was` 是被换掉的说明，`made` 是写出来的，`cut` 是只看了一部分改动
    Done {
        was: String,
        made: String,
        cut: bool,
    },
}

/// 说明框下面那一行后面的链接。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum WritingAct {
    #[default]
    None,
    Cancel,
    Retry,
    /// 换回原来的说明（[`Writing::undone`]）
    Undo,
    /// 「管理此主机 › AI 程序」：去登录、安装
    Programs,
}

impl WritingAct {
    fn label(self) -> &'static str {
        match self {
            WritingAct::None => "",
            WritingAct::Cancel => tr("取消"),
            WritingAct::Retry => tr("重试"),
            WritingAct::Undo => tr("撤销"),
            WritingAct::Programs => tr("管理 AI 程序"),
        }
    }
}

/// 说明框下面那一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WritingLine {
    pub text: String,
    /// 出错的（红字）
    pub bad: bool,
    pub act: WritingAct,
    pub button: String,
}

/// 按钮和下面那一行怎么画。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WritingLook {
    /// 没有一家做得了：不画按钮
    pub shown: bool,
    pub tip: String,
    pub usable: bool,
    pub busy: bool,
    pub line: Option<WritingLine>,
}

/// 选程序的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct WriterProgram {
    pub id: String,
    pub name: String,
    pub logo: String,
    pub color: String,
    pub installed: bool,
    /// 有哪些模型照它问（`chat.caps`）
    pub command: String,
    pub on: bool,
    /// 选着的模型（选着的那家才有）；空的是默认
    pub model: String,
}

/// 选模型的一行；`id` 空的是「默认」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct WriterModel {
    pub id: String,
    pub name: String,
    pub detail: String,
}

fn name_of(program: &str) -> &str {
    Program::by_id(program).map_or(program, |one| one.name)
}

pub(crate) fn choice_text(choice: &Choice) -> String {
    let name = name_of(&choice.program);
    match choice.model.is_empty() {
        true => name.to_string(),
        false => format!("{name} · {}", choice.model),
    }
}

impl Writing {
    /// 写好了。`was`：说明框里原来的字。
    pub fn done(message: Message, was: &str) -> Writing {
        Writing::Done {
            was: was.trim_end().to_string(),
            made: message.text,
            cut: message.cut,
        }
    }

    /// 没写成；取消了的回到没写过。
    pub fn failed(err: &ApiError) -> Writing {
        if err.code == ErrorCode::Cancelled {
            return Writing::Idle;
        }
        let why: Option<Why> = serde_json::from_value(err.details["why"].clone()).ok();
        let fix = match why {
            Some(Why::Login | Why::Program) => WritingAct::Programs,
            Some(Why::Nothing) => WritingAct::None,
            _ => WritingAct::Retry,
        };
        Writing::Failed {
            text: tf!("生成失败：{reason}", reason = err.message),
            fix,
        }
    }

    /// 撤销以后说明框里该是什么。
    pub fn undone(&self) -> Option<&str> {
        match self {
            Writing::Done { was, .. } if !was.is_empty() => Some(was),
            _ => None,
        }
    }

    /// 现在说明框里的字是 `text`。写好以后又改过的，那一行就不写了。
    fn line(&self, text: &str) -> Option<WritingLine> {
        let line = |text: String, bad: bool, act: WritingAct| WritingLine {
            text,
            bad,
            act,
            button: act.label().to_string(),
        };
        match self {
            Writing::Idle => None,
            Writing::Busy => Some(line(tr("正在生成…").into(), false, WritingAct::Cancel)),
            Writing::Failed { text, fix } => Some(line(text.clone(), true, *fix)),
            Writing::Done { made, .. } if made != text => None,
            Writing::Done { was, cut, .. } => {
                let cut = cut.then(|| tr("改动过多，仅依据部分内容生成"));
                match (was.is_empty(), cut) {
                    (true, None) => None,
                    (true, Some(cut)) => Some(line(cut.into(), false, WritingAct::None)),
                    (false, None) => {
                        Some(line(tr("已替换原有说明").into(), false, WritingAct::Undo))
                    }
                    (false, Some(cut)) => {
                        let text = format!("{}{}{cut}", tr("已替换原有说明"), tr("；"));
                        Some(line(text, false, WritingAct::Undo))
                    }
                }
            }
        }
    }
}

/// `setting` 还没读到时按钮先画着。`ready`：有要提交的改动（已暂存的，或者在修改上次提交）。
pub fn look(setting: Option<&Setting>, writing: &Writing, text: &str, ready: bool) -> WritingLook {
    let busy = *writing == Writing::Busy;
    let using = setting.and_then(|setting| setting.using.as_ref());
    let tip = match (setting, using) {
        _ if busy => tr("正在生成提交说明").to_string(),
        _ if !ready => tr("没有已暂存的改动").to_string(),
        (None, _) => tr("生成提交说明").to_string(),
        (Some(_), Some(using)) => tf!("生成提交说明（{using}）", using = choice_text(using)),
        (Some(setting), None) => {
            let names: Vec<&str> = (setting.programs.iter())
                .map(|one| name_of(&one.program))
                .collect();
            tf!(
                "没有可用的程序。请安装以下任一程序：{programs}",
                programs = names.join(tr("、"))
            )
        }
    };
    WritingLook {
        shown: setting.is_none_or(|setting| !setting.programs.is_empty()),
        tip,
        usable: ready && !busy && (setting.is_none() || using.is_some()),
        busy,
        line: writing.line(text),
    }
}

/// 弹层左边：做得了的几家。
pub fn programs(setting: &Setting) -> Vec<WriterProgram> {
    let using = setting.using.as_ref();
    (setting.programs.iter())
        .map(|one| {
            let logo = Program::by_id(&one.program).and_then(|program| program.logo);
            let logo = logo.unwrap_or("bot");
            let using = using.filter(|using| using.program == one.program);
            WriterProgram {
                id: one.program.clone(),
                name: name_of(&one.program).to_string(),
                logo: logo.to_string(),
                color: crate::board::icon_color(logo, None),
                installed: one.installed,
                command: one.command.clone(),
                on: using.is_some(),
                model: using.map_or(String::new(), |using| using.model.clone()),
            }
        })
        .collect()
}

/// 弹层右边：默认的在头一个，写着它是哪个模型。`picked`：选着的，列表里没有的也列上。
pub fn models(caps: &Caps, picked: &str) -> Vec<WriterModel> {
    // 程序自己也报一个叫「默认」的（Claude Code）：和头一行是同一个
    let own = |model: &&Model| model.id == "default";
    let detail = match caps.models.iter().find(|model| model.default) {
        Some(model) if own(&model) => model.detail.clone(),
        Some(model) => model.label().to_string(),
        None => String::new(),
    };
    let mut rows = vec![WriterModel {
        id: String::new(),
        name: tr("默认").to_string(),
        detail,
    }];
    if !picked.is_empty() && caps.model(picked).is_none() {
        rows.push(WriterModel {
            id: picked.to_string(),
            name: picked.to_string(),
            detail: String::new(),
        });
    }
    rows.extend(
        (caps.models.iter())
            .filter(|model| !own(model))
            .map(|model| WriterModel {
                id: model.id.clone(),
                name: model.label().to_string(),
                detail: model.detail.clone(),
            }),
    );
    rows
}

#[cfg(test)]
mod tests {
    use fr_core::oneshot::Able;
    use serde_json::json;

    use super::*;

    fn setting() -> Setting {
        let able = |program: &str, installed: bool| Able {
            program: program.into(),
            installed,
            command: program.into(),
        };
        Setting {
            chosen: None,
            using: Some(Choice {
                program: "claude".into(),
                model: "haiku".into(),
            }),
            programs: vec![
                able("claude", true),
                able("codex", true),
                able("opencode", false),
            ],
        }
    }

    fn made(cut: bool) -> Message {
        Message {
            text: "修正合计的舍入".into(),
            cut,
            ..Message::default()
        }
    }

    #[test]
    fn 按钮什么时候能点_悬停写用哪家() {
        let one = setting();
        let look = |setting: Option<&Setting>, ready: bool| {
            let look = super::look(setting, &Writing::Idle, "", ready);
            (look.shown, look.usable, look.tip)
        };
        assert_eq!(
            look(Some(&one), true),
            (true, true, "生成提交说明（Claude Code · haiku）".into())
        );
        assert_eq!(
            look(Some(&one), false),
            (true, false, "没有已暂存的改动".into())
        );
        // 还没读到设置：先画着，能点
        assert_eq!(look(None, true), (true, true, "生成提交说明".into()));
        // 一家都没装
        let mut none = setting();
        none.using = None;
        let (shown, usable, tip) = look(Some(&none), true);
        assert!(shown && !usable);
        assert_eq!(
            tip,
            "没有可用的程序。请安装以下任一程序：Claude Code、Codex、OpenCode"
        );
        // 没有一家做得了（插件都停用了）：不画
        assert!(!look(Some(&Setting::default()), true).0);
    }

    #[test]
    fn 说明框下面那一行() {
        let one = setting();
        let line = |writing: &Writing, text: &str| {
            let line = look(Some(&one), writing, text, true).line;
            line.map(|line| (line.text, line.bad, line.button))
        };
        let row =
            |text: &str, bad: bool, button: &str| Some((text.to_string(), bad, button.to_string()));
        assert_eq!(line(&Writing::Idle, ""), None);
        assert_eq!(line(&Writing::Busy, ""), row("正在生成…", false, "取消"));
        assert!(!look(Some(&one), &Writing::Busy, "", true).usable);

        // 原来空着的，写好了什么也不说
        let blank = Writing::done(made(false), " \n");
        assert_eq!(line(&blank, "修正合计的舍入"), None);
        assert_eq!(blank.undone(), None);
        let cut = Writing::done(made(true), "");
        assert_eq!(
            line(&cut, "修正合计的舍入"),
            row("改动过多，仅依据部分内容生成", false, "")
        );
        // 换掉了原来的：能换回去；又改过就不写了
        let over = Writing::done(made(false), "改一下\n");
        assert_eq!(
            line(&over, "修正合计的舍入"),
            row("已替换原有说明", false, "撤销")
        );
        assert_eq!(over.undone(), Some("改一下"));
        assert_eq!(line(&over, "修正合计的舍入，"), None);
        let both = Writing::done(made(true), "改一下");
        assert_eq!(
            line(&both, "修正合计的舍入"),
            row(
                "已替换原有说明；改动过多，仅依据部分内容生成",
                false,
                "撤销"
            )
        );
    }

    #[test]
    fn 没写成的给去处() {
        let failed = |code: ErrorCode, message: &str, why: &str| {
            let err = ApiError::new(code, message).with_details(json!({ "why": why }));
            Writing::failed(&err)
        };
        let shown = |text: &str, fix: WritingAct| Writing::Failed {
            text: text.into(),
            fix,
        };
        assert_eq!(
            failed(ErrorCode::Failed, "Claude Code 未登录", "login"),
            shown("生成失败：Claude Code 未登录", WritingAct::Programs)
        );
        assert_eq!(
            failed(ErrorCode::NotFound, "Codex 未安装", "program"),
            shown("生成失败：Codex 未安装", WritingAct::Programs)
        );
        assert_eq!(
            failed(ErrorCode::Failed, "Codex 未响应", "timeout"),
            shown("生成失败：Codex 未响应", WritingAct::Retry)
        );
        assert_eq!(
            failed(ErrorCode::Conflict, "没有已暂存的改动", "nothing"),
            shown("生成失败：没有已暂存的改动", WritingAct::None)
        );
        // 没写原因的（连不上这些）也能重试；取消的不算失败
        assert_eq!(
            Writing::failed(&ApiError::new(ErrorCode::Failed, "连接已断开")),
            shown("生成失败：连接已断开", WritingAct::Retry)
        );
        assert_eq!(failed(ErrorCode::Cancelled, "已取消", ""), Writing::Idle);
    }

    #[test]
    fn 选程序和模型() {
        let rows = programs(&setting());
        let seen: Vec<(&str, bool, bool, &str)> = (rows.iter())
            .map(|row| (row.name.as_str(), row.installed, row.on, row.model.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("Claude Code", true, true, "haiku"),
                ("Codex", true, false, ""),
                ("OpenCode", false, false, ""),
            ]
        );
        assert!(!rows[0].color.is_empty());

        let caps: Caps = serde_json::from_value(json!({ "models": [
            { "id": "default", "name": "Default (recommended)", "detail": "Opus", "default": true },
            { "id": "haiku", "name": "Haiku" },
        ] }))
        .unwrap();
        let list = |caps: &Caps, picked: &str| -> Vec<(String, String, String)> {
            (models(caps, picked).into_iter())
                .map(|row| (row.id, row.name, row.detail))
                .collect()
        };
        let row = |id: &str, name: &str, detail: &str| (id.into(), name.into(), detail.into());
        assert_eq!(
            list(&caps, "haiku"),
            [row("", "默认", "Opus"), row("haiku", "Haiku", "")]
        );
        // 选着的已经不在列表里：照样列上
        assert_eq!(list(&caps, "old")[1], row("old", "old", ""));
        let caps: Caps = serde_json::from_value(json!({ "models": [
            { "id": "big", "name": "Big", "default": true },
        ] }))
        .unwrap();
        assert_eq!(
            list(&caps, ""),
            [row("", "默认", "Big"), row("big", "Big", "")]
        );
    }
}
