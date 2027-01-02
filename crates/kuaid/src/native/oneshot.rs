//! 一次性问答：问 AI 程序一句、答一句，不留下会话（插件会话组的 `oneshot`）。这台主机上用哪家、哪个模型
//! 存在 [`FILE`]，不同步到别的主机。形状见 [`fr_core::oneshot`]。

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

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
pub fn installed(command: &str, path: Option<&str>) -> bool {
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
        Program::all().filter(|program| self.does(*program, Group::Session, "oneshot"))
    }

    fn does(&self, program: Program, group: Group, feature: &str) -> bool {
        (self.0.plugins.pick(program.id, group, None))
            .is_some_and(|manifest| manifest.does(group, feature, None, Os::here()) != By::None)
    }

    /// `oneshot.get`。`presets` 照先后（默认的在头一个）。
    pub fn oneshot_setting(&self, presets: &[Preset]) -> Setting {
        let path = running::search_path();
        let row = |program: Program, preset: Option<&Preset>| {
            let command = preset.map_or(program.bin().to_string(), Preset::run);
            // 有这家的插件、只是它不支持的才列出来写明；没有插件的（认不出、停用了）不列
            let known = (self.0.plugins).pick(program.id, Group::Session, None);
            known.map(|_| Able {
                program: program.id.into(),
                preset: preset.map_or(String::new(), |one| one.id.clone()),
                name: preset.map_or(program.name.to_string(), |one| one.name.clone()),
                icon: preset.map_or(String::new(), |one| one.icon.clone()),
                hue: preset.and_then(|one| one.hue),
                why: match self.does(program, Group::Session, "oneshot") {
                    true => String::new(),
                    false => tf!("{program} 不支持一次性问答", program = program.name),
                },
                tiers: self.does(program, Group::Screen, "option:tier"),
                installed: installed(&command, path.as_deref()),
                command,
            })
        };
        // 在运行环境里运行的不列：一次性问答在主机上起程序
        let own = |preset: &&Preset| preset.shown && preset.runner.is_none();
        let mut programs: Vec<Able> = (presets.iter().filter(own))
            .filter_map(|preset| row(preset.program()?, Some(preset)))
            .collect();
        for program in self.oneshot_programs() {
            if !programs.iter().any(|one| one.program == program.id) {
                let hidden = presets.iter().find(|one| one.program() == Some(program));
                programs.extend(row(program, hidden.filter(|one| one.runner.is_none())));
            }
        }
        let mut setting = Setting {
            programs,
            ..Setting::default()
        };
        // 预设改过、删了的，换成现在的那一个
        let chosen = self.0.oneshots.chosen.locked().get().clone();
        setting.chosen = chosen.map(|choice| Choice {
            preset: (setting.seat(&choice)).map_or(String::new(), |one| one.preset.clone()),
            ..choice
        });
        let first = || {
            let ready = setting.programs.iter().find(|one| one.ready())?;
            Some(Choice {
                program: ready.program.clone(),
                preset: ready.preset.clone(),
                ..Choice::default()
            })
        };
        setting.using = setting.chosen.clone().or_else(first);
        setting
    }

    /// `oneshot.set`：程序空着是不指定了。
    pub fn oneshot_set(&self, choice: Choice) -> Result<()> {
        let trim = |text: String| text.trim().to_string();
        let choice = Choice {
            program: trim(choice.program),
            preset: trim(choice.preset),
            model: trim(choice.model),
            effort: trim(choice.effort),
            tier: trim(choice.tier),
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
        self.oneshot_heard(prompt, using, presets, |_| ())
    }

    /// 同 [`Self::oneshot`]，答案边写边给 `heard`，一次一段；想完才一次写出来的程序，中间没有。
    pub fn oneshot_heard(
        &self,
        prompt: &str,
        using: Option<Choice>,
        presets: &[Preset],
        heard: impl Fn(&str),
    ) -> Result<(String, Choice)> {
        let setting = self.oneshot_setting(presets);
        let using = match using.or_else(|| setting.using.clone()) {
            Some(using) => using,
            None => {
                let names: Vec<&str> = self.oneshot_programs().map(|one| one.name).collect();
                let text = match names.is_empty() {
                    true => tr("没有可用的程序").to_string(),
                    false => tf!(
                        "没有可用的程序。请安装以下任一程序：{programs}",
                        programs = names.join(tr("、"))
                    ),
                };
                return Err(failed(Why::Program, text));
            }
        };
        let program = self.oneshot_program(&using.program)?;
        let name = program.name;
        let seat = setting.seat(&using).filter(|one| one.installed);
        let seat =
            seat.ok_or_else(|| failed(Why::Program, tf!("{program} 未安装", program = name)))?;
        // 在一个空目录里问：项目的说明、配置都读不到
        let cwd = crate::dirs::kuai_root().join("run").join("ask");
        std::fs::create_dir_all(&cwd)?;
        let mut ctx = probe_ctx(program, &seat.command);
        ctx.cwd = cwd.to_string_lossy().into_owned();
        for (var, dir) in super::search::inherited(program) {
            ctx.env.entry(var).or_insert(dir);
        }
        let ask = OneshotAsk {
            ctx,
            prompt: prompt.into(),
            model: using.model.clone(),
            effort: using.effort.clone(),
            tier: match seat.tiers {
                true => using.tier.clone(),
                false => String::new(),
            },
            key: fr_core::askpass::random_token(),
        };
        let running = self.session_plugin(program.id)?;
        // 它报过几次、写出来还没交出去的
        let said: Arc<(AtomicU64, Mutex<String>)> = Arc::default();
        let put = said.clone();
        let listen = move |text: &str| {
            put.1.locked().push_str(text);
            put.0.fetch_add(1, Ordering::Relaxed);
        };
        running.listen(&ask.key, Some(Arc::new(listen)));
        let answer = running.call_moving::<Oneshot>("oneshot", &ask, || {
            let text = std::mem::take(&mut *said.1.locked());
            if !text.is_empty() {
                heard(&text);
            }
            Ok(said.0.load(Ordering::Relaxed))
        });
        running.listen(&ask.key, None);
        let answer = answer.map_err(|err| explain(name, &err))?;
        let using = Choice {
            preset: seat.preset.clone(),
            ..using
        };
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
        RpcError::TIMEOUT => (Why::Timeout, tf!("{program} 响应超时", program)),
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
            zh("Claude Code 响应超时", "timeout")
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
