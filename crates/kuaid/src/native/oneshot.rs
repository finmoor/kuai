//! 一次性问答：问 AI 程序一句、答一句，不留下会话（插件会话组的 `oneshot`）。这台主机上用哪家、哪个模型
//! 存在 [`FILE`]，不同步到别的主机。形状见 [`fr_core::oneshot`]。

use std::path::Path;
use std::sync::Mutex;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::oneshot::{Able, Choice, Setting, Why};
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_plugin::manifest::{By, Group, Os};
use fr_plugin::proto::{Oneshot, OneshotAsk};
use fr_plugin::rpc::RpcError;

use super::{Native, probe_ctx, running};
use crate::private::Stored;
use crate::sync::LockExt as _;

const FILE: &str = "oneshot.json";

#[derive(Default)]
pub struct Oneshots {
    chosen: Mutex<Stored<Option<Choice>>>,
}

impl Oneshots {
    pub fn load(&self, root: &Path) {
        *self.chosen.locked() = Stored::open(root.join(FILE));
    }
}

/// 没成：原因的种类写在 `details.why`。
pub fn failed(why: Why, message: impl Into<String>) -> anyhow::Error {
    let code = match why {
        Why::Nothing => ErrorCode::Conflict,
        Why::Program => ErrorCode::NotFound,
        _ => ErrorCode::Failed,
    };
    (ApiError::new(code, message).with_details(serde_json::json!({ "why": why }))).into()
}

/// 没有要提交的改动。
pub fn nothing(amend: bool) -> anyhow::Error {
    let text = match amend {
        true => tr("没有要提交的改动"),
        false => tr("没有已暂存的改动"),
    };
    failed(Why::Nothing, text)
}

/// 起这家程序的命令：用得着的预设里排在最前面的（默认预设在头一个），没有预设的就是程序的名字。
pub(super) fn command_of(program: Program, presets: &[Preset]) -> String {
    let of = |preset: &&Preset| preset.program() == Some(program);
    (presets.iter().filter(of))
        .find(|preset| preset.shown)
        .or_else(|| presets.iter().find(of))
        .map_or(program.bin().to_string(), Preset::run)
}

/// 命令里的程序在这台主机上。
pub(super) fn installed(command: &str, path: Option<&str>) -> bool {
    let Some(word) = fr_core::task::program_word(command) else {
        return false;
    };
    let word = word.trim_matches(['"', '\'']);
    match crate::launch_env::expand_home(word) {
        Some(file) if Path::new(&file).is_absolute() => Path::new(&file).is_file(),
        _ => path.is_some_and(|path| running::find_in(path, word).is_some()),
    }
}

impl Native {
    /// 做得了一次性问答的插件带的程序，先后照程序表。
    fn oneshot_programs(&self) -> impl Iterator<Item = Program> {
        Program::all().filter(|program| {
            (self.0.plugins.pick(program.id, Group::Session, None)).is_some_and(|manifest| {
                manifest.does(Group::Session, "oneshot", None, Os::here()) == By::Plugin
            })
        })
    }

    /// `oneshot.get`。
    pub fn oneshot_setting(&self, presets: &[Preset]) -> Setting {
        let path = running::search_path();
        let programs: Vec<(Program, String, bool)> = (self.oneshot_programs())
            .map(|program| {
                let command = command_of(program, presets);
                let there = installed(&command, path.as_deref());
                (program, command, there)
            })
            .collect();
        let ready = |program: Program| programs.iter().any(|one| one.0 == program && one.2);
        let chosen = self.0.oneshots.chosen.locked().get().clone();
        let first = || {
            (presets.iter().filter(|preset| preset.shown))
                .filter_map(Preset::program)
                .find(|program| ready(*program))
                .or_else(|| programs.iter().find(|one| one.2).map(|one| one.0))
                .map(|program| Choice {
                    program: program.id.into(),
                    ..Choice::default()
                })
        };
        Setting {
            using: chosen.clone().or_else(first),
            chosen,
            programs: (programs.into_iter())
                .map(|(program, command, installed)| Able {
                    program: program.id.into(),
                    installed,
                    command,
                })
                .collect(),
        }
    }

    /// `oneshot.set`：程序空着是不指定了。
    pub fn oneshot_set(&self, choice: Choice) -> Result<()> {
        let choice = Choice {
            program: choice.program.trim().into(),
            model: choice.model.trim().into(),
        };
        if !choice.program.is_empty() {
            self.oneshot_program(&choice.program)?;
        }
        let chosen = Some(choice).filter(|choice| !choice.program.is_empty());
        (self.0.oneshots.chosen.locked()).change(|kept| *kept = chosen)
    }

    /// 编号 → 做得了一次性问答的那家。
    fn oneshot_program(&self, id: &str) -> Result<Program> {
        self.oneshot_programs()
            .find(|program| program.id == id)
            .ok_or_else(|| {
                let name = Program::by_id(id).map_or(id, |program| program.name);
                failed(
                    Why::Program,
                    tf!("{program} 不支持一次性问答", program = name),
                )
            })
    }

    /// 问一句。`using`：只这一次用它；None 照设置。回答的，和是谁答的。
    pub fn oneshot(
        &self,
        prompt: &str,
        using: Option<Choice>,
        presets: &[Preset],
    ) -> Result<(String, Choice)> {
        let using = match using {
            Some(using) => using,
            None => (self.oneshot_setting(presets).using).ok_or_else(|| {
                let names: Vec<&str> = self.oneshot_programs().map(|one| one.name).collect();
                let text = match names.is_empty() {
                    true => tr("没有可用的程序").to_string(),
                    false => tf!(
                        "没有可用的程序。请安装以下任一程序：{programs}",
                        programs = names.join(tr("、"))
                    ),
                };
                failed(Why::Program, text)
            })?,
        };
        let program = self.oneshot_program(&using.program)?;
        let name = program.name;
        let command = command_of(program, presets);
        if !installed(&command, running::search_path().as_deref()) {
            return Err(failed(
                Why::Program,
                tf!("{program} 未安装", program = name),
            ));
        }
        // 在一个空目录里问：项目的说明、配置都读不到
        let cwd = crate::dirs::kuai_root().join("run").join("ask");
        std::fs::create_dir_all(&cwd)?;
        let mut ctx = probe_ctx(program, &command);
        ctx.cwd = cwd.to_string_lossy().into_owned();
        for (var, dir) in super::search::inherited(program) {
            ctx.env.entry(var).or_insert(dir);
        }
        let ask = OneshotAsk {
            ctx,
            prompt: prompt.into(),
            model: using.model.clone(),
        };
        let answer: Oneshot = (self.session_plugin(program.id)?)
            .call("oneshot", &ask)
            .map_err(|err| explain(name, &err))?;
        Ok((answer.text, using))
    }
}

/// 出的错写成给人看的一句。
fn explain(program: &str, err: &RpcError) -> anyhow::Error {
    let said = err.said();
    let said = said.trim();
    if err.is(RpcError::CANCELLED) {
        return ApiError::new(ErrorCode::Cancelled, tr("已取消")).into();
    }
    crate::daemon::log(&format!(
        "{program} could not answer: {} {}",
        err.code,
        err.log_message()
    ));
    let (why, text) = match err.code {
        RpcError::LOGIN => (Why::Login, tf!("{program} 未登录", program)),
        RpcError::LIMIT if said.is_empty() => {
            (Why::Limit, tf!("{program} 已达到用量上限", program))
        }
        RpcError::LIMIT => (
            Why::Limit,
            tf!("{program} 已达到用量上限：{said}", program, said),
        ),
        RpcError::TIMEOUT => (Why::Timeout, tf!("{program} 未响应", program)),
        _ if said.is_empty() => (Why::Failed, tf!("{program} 未返回结果", program)),
        _ => (Why::Failed, tf!("{program} 出错：{said}", program, said)),
    };
    failed(why, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 出错的说法() {
        let said = |code: i64, message: &str| {
            let err = explain("Claude Code", &RpcError::new(code, message));
            let err = err.downcast::<ApiError>().unwrap();
            (err.message, err.details["why"].clone())
        };
        let zh = |text: &str, why: &str| (text.to_string(), serde_json::json!(why));
        assert_eq!(
            said(RpcError::LOGIN, "Not logged in"),
            zh("Claude Code 未登录", "login")
        );
        assert_eq!(
            said(RpcError::LIMIT, "resets 3pm"),
            zh("Claude Code 已达到用量上限：resets 3pm", "limit")
        );
        assert_eq!(
            said(RpcError::TIMEOUT, ""),
            zh("Claude Code 未响应", "timeout")
        );
        assert_eq!(
            said(RpcError::OTHER, "model not found"),
            zh("Claude Code 出错：model not found", "failed")
        );
        let cancelled = explain("x", &RpcError::cancelled());
        assert_eq!(
            cancelled.downcast::<ApiError>().unwrap().code,
            ErrorCode::Cancelled
        );
    }
}
