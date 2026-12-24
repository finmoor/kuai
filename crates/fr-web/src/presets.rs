//! 「管理此主机 → 预设」（同电脑版 `fr-ui/src/presets.rs`、`preset_form.rs`）：主机上的预设列表、默认运行、
//! 显示开关、拖动排序、删除、添加示例、添加和编辑的表单、从其他主机复制。改了整份写回（`SetPresets`）；
//! 排序、复制、表单里的纯计算在 [`fr_core::preset_edit`]，电脑版也用它。

use anyhow::{Result, anyhow, bail};
use fr_core::dir::tilde;
use fr_core::i18n::tr;
use fr_core::preset::{self, Place, Preset};
use fr_core::preset_edit::{
    self, Compared, HomeState, compare, copy_into, drop_index, duplicate, home_state, icon_for,
    lift_home, same_login,
};
use fr_core::program::Program;
use fr_core::programs::{Home, Login};
use fr_core::protocol::SessionStart;
use fr_core::skill::{SkillList, SkillState};
use fr_core::store::Op;
use fr_core::task::PROGRAM_NONE;
use fr_core::tf;
use fr_front::runner::{self, RunnerLook, RunnerMark, Runners, Runs, Spot};
use fr_front::task_edit::Filling;
use serde::{Deserialize, Serialize};

use crate::board::Board;

/// 预设的图标怎么画：`logo` 是程序的标志（实心），不然是线条图标。`color`：`#rrggbb`（标志的颜色）、
/// `hue<n>`（自己挑的第几种颜色）、`fg`（黑白的标志用文字的颜色）、空的（线条图标用次要文字的颜色）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IconView {
    pub name: String,
    pub logo: bool,
    pub color: String,
}

pub fn icon_view(icon: &str, hue: Option<usize>) -> IconView {
    let program = Program::all().find(|program| program.logo == Some(icon));
    let logo = program.is_some();
    let color = match (hue, program.and_then(|program| program.hue)) {
        (Some(hue), _) => format!("hue{}", hue % 6),
        (None, Some(hex)) => format!("#{hex:06x}"),
        (None, None) if logo => "fg".to_string(),
        (None, None) => String::new(),
    };
    IconView {
        name: icon.to_string(),
        logo,
        color,
    }
}

/// 列表的一行。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetRow {
    pub id: String,
    pub name: String,
    pub builtin: bool,
    pub icon: IconView,
    /// 名称下面写的运行的程序：指定了程序或配置目录时写「程序」或「程序 · 目录」
    pub runs: Option<String>,
    /// 「右键菜单：提交、文件」
    pub places: Option<String>,
    pub command: String,
    /// 自己填的「继续上次的对话」
    pub resume: String,
    /// 没填、照程序表得出的（「自动」，悬停看它）
    pub resume_auto: Option<String>,
    pub shown: bool,
    /// 选了的运行环境；在主机上运行的没有
    pub runner: Option<RunnerMark>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PresetsPage {
    pub rows: Vec<PresetRow>,
    /// 「默认运行」的预设；只开 shell 是空的
    pub default: String,
    /// 「添加示例」的两项（名称）
    pub examples: Vec<String>,
}

/// 表单要的：程序的选项。`id` 空的是「按命令识别」，`none` 是「无 · 仅运行命令」。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProgramChoice {
    pub id: String,
    pub name: String,
    pub icon: Option<IconView>,
}

/// 表单里填着的一个预设；运行环境填着的是文字，存的时候才收。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PresetDraft {
    #[serde(flatten)]
    pub preset: Preset,
    /// 选了哪种运行环境、填到哪了；没有是在主机上运行
    #[serde(default)]
    pub runner: Option<Filling>,
}

impl From<Preset> for PresetDraft {
    fn from(mut preset: Preset) -> PresetDraft {
        PresetDraft {
            runner: preset.runner.take().as_ref().map(Filling::from),
            preset,
        }
    }
}

/// 表单现在填的这些算出来的：程序、各栏的占位、显示哪些栏、配置目录的情况。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FormView {
    /// 按现在填的认出的程序（显示在程序按钮上）；认不出是 None
    pub program: Option<String>,
    pub program_name: String,
    pub program_icon: Option<IconView>,
    /// 程序下面那一句
    pub program_hint: String,
    /// 配置目录的变量（`CLAUDE_CONFIG_DIR`）；这家程序没有配置目录是 None（不显示那一栏）
    pub config_var: Option<String>,
    pub home_placeholder: String,
    /// 配置目录的情况：`bad`、`checking`、`missing`、`out`、`in`、空的（不知道，不写）
    pub home_kind: String,
    pub home_text: String,
    pub resume_placeholder: String,
    /// 没挑过图标时用的
    pub auto_icon: String,
    /// 各图标、颜色的候选
    pub icons: Vec<IconView>,
    pub programs: Vec<ProgramChoice>,
    pub places: Vec<(Place, String)>,
    pub runner: RunnerLook,
}

/// 「从其他主机复制」里的一行：那边的一个自己的预设和这台比。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CopyRow {
    pub preset: Preset,
    pub icon: IconView,
    /// `same`（这台有一样的，不能勾）、`replace`（这台有同一个、内容不一样，默认不勾）、`new`（默认勾）
    pub state: &'static str,
}

fn runs_of(preset: &Preset) -> Option<String> {
    preset
        .program()
        .filter(|_| !preset.program.trim().is_empty() || preset.home_env().is_some())
        .map(|program| match preset.home_env() {
            Some((_, home)) => format!("{} · {home}", program.name),
            None => program.name.to_string(),
        })
}

fn program_choice(program: Program) -> ProgramChoice {
    ProgramChoice {
        id: program.id.to_string(),
        name: program.name.to_string(),
        icon: program.logo.map(|logo| icon_view(logo, None)),
    }
}

/// 读到的配置目录的情况写成一句（同电脑版表单）。
fn home_line(state: HomeState, same: Option<String>) -> (&'static str, String) {
    match state {
        HomeState::Bad => ("bad", tr("配置目录须为绝对路径，或以 ~ 开头。").to_string()),
        HomeState::Checking => ("checking", tr("正在检查…").to_string()),
        HomeState::Missing => ("missing", tr("目录不存在，首次运行时创建。").to_string()),
        HomeState::LoggedOut => ("out", tr("未登录").to_string()),
        HomeState::LoggedIn { account, plan } => {
            let mut parts = vec![tr("已登录").to_string()];
            parts.extend([account, plan].into_iter().filter(|part| !part.is_empty()));
            let mut text = parts.join(" · ").replacen(" · ", " ", 1);
            if let Some(name) = same {
                text.push_str(" · ");
                text.push_str(&tf!("与「{name}」同一登录", name = name));
            }
            ("in", text)
        }
        HomeState::Unknown => ("", String::new()),
    }
}

/// 配置目录下拉里的一项：`路径 · 默认 · 账号或状态`；选了填的值（默认的留空）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HomeChoice {
    pub text: String,
    pub value: String,
    pub on: bool,
}

pub fn home_choices(homes: &[Home], typed: &str) -> Vec<HomeChoice> {
    let current = preset_edit::dir_key(typed);
    (homes.iter())
        .map(|home| {
            let who = match (home.exists, home.login) {
                (false, _) => tr("目录不存在").to_string(),
                (true, Login::Yes) if !home.account.is_empty() => home.account.clone(),
                (true, Login::Yes) => tr("已登录").to_string(),
                (true, Login::No) => tr("未登录").to_string(),
                (true, Login::Unknown) => String::new(),
            };
            let mut parts = vec![home.dir.clone()];
            if home.default {
                parts.push(tr("默认").to_string());
            }
            parts.extend((!who.is_empty()).then_some(who));
            let key = preset_edit::dir_key(&home.dir);
            HomeChoice {
                text: parts.join(" · "),
                value: match home.default {
                    true => String::new(),
                    false => home.dir.clone(),
                },
                on: match home.default {
                    true => current.is_empty() || current == key,
                    false => current == key,
                },
            }
        })
        .collect()
}

/// 表单里的预设：这家程序没有配置目录的变量就不存目录（同电脑版 `draft`）。
fn cleaned(mut preset: Preset) -> Preset {
    for text in [
        &mut preset.name,
        &mut preset.command,
        &mut preset.resume,
        &mut preset.home,
    ] {
        *text = text.trim().to_string();
    }
    if (preset.program()).and_then(|p| p.config_env).is_none() {
        preset.home.clear();
    }
    preset
}

impl Board {
    pub fn presets_page(&self) -> PresetsPage {
        let store = self.store();
        let list = self.presets();
        let runners = Runners::of(self.machine());
        let rows = (list.iter())
            .map(|preset| {
                let places: Vec<&str> = preset.places.iter().map(|place| place.label()).collect();
                let resume_auto = match preset.resume.is_empty() {
                    true => preset.resume_command(self.machine()),
                    false => None,
                };
                PresetRow {
                    id: preset.id.clone(),
                    name: preset.name.clone(),
                    builtin: preset.builtin(),
                    icon: icon_view(&preset.icon, preset.hue),
                    runs: runs_of(preset),
                    places: (!places.is_empty())
                        .then(|| tf!("右键菜单：{places}", places = places.join(tr("、")))),
                    command: preset.command.clone(),
                    resume: preset.resume.clone(),
                    resume_auto,
                    shown: preset.shown,
                    runner: runners.mark(preset.runner.as_ref()),
                }
            })
            .collect();
        let default = match list.iter().any(|preset| preset.id == store.preset_default) {
            true => store.preset_default.clone(),
            false => String::new(),
        };
        PresetsPage {
            rows,
            default,
            examples: preset_edit::examples()
                .into_iter()
                .map(|example| example.name)
                .collect(),
        }
    }

    /// 「默认运行」改成 `id`（空的是只开 shell）。
    pub fn preset_set_default(&self, id: &str) -> Vec<Op> {
        let id = id.to_string();
        self.presets_edit(move |_, default| *default = id)
    }

    /// 「显示」开关。
    pub fn preset_set_shown(&self, id: &str, on: bool) -> Vec<Op> {
        let id = id.to_string();
        self.presets_edit(move |list, _| {
            if let Some(preset) = list.iter_mut().find(|preset| preset.id == id) {
                preset.shown = on;
            }
        })
    }

    /// 第 `from` 个放到第 `index` 个前面（`index` 是列表长度时排到最后）。
    pub fn preset_move(&self, from: usize, index: usize) -> Vec<Op> {
        if from == index {
            return Vec::new();
        }
        self.presets_edit(move |list, _| {
            if from < list.len() {
                let preset = list.remove(from);
                let to = drop_index(from, index).min(list.len());
                list.insert(to, preset);
            }
        })
    }

    /// 删除（只有自己加的能删；默认运行指着它的改回只开 shell）。
    pub fn preset_delete(&self, id: &str) -> Vec<Op> {
        let id = id.to_string();
        self.presets_edit(move |list, _| list.retain(|preset| preset.id != id))
    }

    /// 「添加示例」的第 `index` 项。
    pub fn preset_add_example(&self, index: usize) -> Vec<Op> {
        let Some(mut example) = preset_edit::examples().into_iter().nth(index) else {
            return Vec::new();
        };
        self.presets_edit(move |list, _| {
            example.id = preset::new_id(list);
            list.push(example);
        })
    }

    /// 表单一开始填的：`id` 空的是新加的；`copy` 是「复制为新预设」（照它起一个没有 id 的）。
    pub fn preset_draft(&self, id: &str, copy: bool) -> PresetDraft {
        let found = (self.presets().into_iter()).find(|preset| preset.id == id);
        let preset = match (found, copy) {
            (Some(preset), true) => duplicate(&preset, self.machine()),
            (Some(preset), false) => preset,
            (None, _) => Preset {
                id: String::new(),
                name: String::new(),
                command: String::new(),
                resume: String::new(),
                icon: "play".to_string(),
                hue: None,
                shown: true,
                places: Vec::new(),
                background: false,
                program: String::new(),
                home: String::new(),
                runner: None,
            },
        };
        preset.into()
    }

    /// 表单现在填的 `draft` 算出来的。`homes`：主机上这家程序的配置目录（还没问到是 None）；`asking`：
    /// 正在问。
    pub fn preset_form(
        &self,
        draft: PresetDraft,
        homes: Option<Vec<Home>>,
        asking: bool,
    ) -> FormView {
        let PresetDraft { preset, runner } = draft;
        let draft = cleaned(preset);
        let program = draft.program();
        let resume = draft.run_resume(self.machine()).unwrap_or_default();
        let line = draft.run();
        let runs = match draft.background {
            true => Runs::Background,
            // 还没写命令：先不说写得对不对
            false if draft.command.is_empty() => Runs::Any,
            false => Runs::Command {
                line: &line,
                resume: &resume,
            },
        };
        let (home, windows) = (self.home(), self.windows());
        let reach = runner::reach(Spot::Any, program, &draft.home, home, windows);
        let runner =
            Runners::of(self.machine()).look(runner.as_ref(), None, &runs, &reach, windows);
        let derived = Preset {
            resume: String::new(),
            ..draft.clone()
        }
        .resume_command(self.machine());
        let config_var = program.and_then(|program| program.config_env);
        let (home_kind, home_text) = match (program, config_var) {
            (Some(program), Some(_)) => {
                let same = homes.as_deref().and_then(|homes| {
                    let others = self.presets();
                    same_login(&others, &draft.id, program, &draft.home, homes)
                });
                home_line(home_state(homes.as_deref(), &draft.home, asking), same)
            }
            _ => ("", String::new()),
        };
        let mut icons: Vec<&'static str> = Vec::new();
        for choice in Program::all_on(self.machine())
            .filter_map(|program| program.logo)
            .chain(preset_edit::GLYPHS)
        {
            if !icons.contains(&choice) {
                icons.push(choice);
            }
        }
        let mut programs = vec![ProgramChoice {
            id: String::new(),
            name: tr("按命令识别").to_string(),
            icon: None,
        }];
        programs.extend(
            Program::all_on(self.machine())
                .filter(|program| program.preset.is_some())
                .map(program_choice),
        );
        programs.push(ProgramChoice {
            id: PROGRAM_NONE.to_string(),
            name: tr("无 · 仅运行命令").to_string(),
            icon: None,
        });
        FormView {
            program: program.map(|program| program.id.to_string()),
            program_name: program.map_or_else(|| tr("无").to_string(), |p| p.name.to_string()),
            program_icon: program
                .and_then(|p| p.logo)
                .map(|logo| icon_view(logo, None)),
            program_hint: match (draft.program.is_empty(), program.is_some()) {
                (true, _) => tr("按命令识别"),
                (false, true) => tr("用于对话、模型和额度"),
                (false, false) => tr("仅运行命令"),
            }
            .to_string(),
            config_var: config_var.map(str::to_string),
            home_placeholder: (program.and_then(|program| program.config_dir))
                .map(|dir| tf!("留空使用 {dir}", dir = format!("~/{dir}")))
                .unwrap_or_default(),
            home_kind: home_kind.to_string(),
            home_text,
            resume_placeholder: match derived {
                Some(command) => tf!("留空使用 {command}", command = command),
                None => tr("例如 claude -c").to_string(),
            },
            auto_icon: icon_for(program),
            icons: icons
                .into_iter()
                .map(|icon| icon_view(icon, None))
                .collect(),
            programs,
            places: (Place::ALL.into_iter())
                .map(|place| (place, place.label().to_string()))
                .collect(),
            runner,
        }
    }

    /// 保存表单：查过了交出写回主机的；`id` 空的是新加的（排到最后），不然原位换掉。
    pub fn preset_save(&self, draft: PresetDraft) -> Result<Vec<Op>> {
        let PresetDraft { preset, runner } = draft;
        let mut draft = cleaned(preset);
        if draft.name.is_empty() {
            bail!(tr("请填写名称").to_string());
        }
        if draft.command.is_empty() {
            bail!(tr("请填写命令").to_string());
        }
        if !preset::home_ok(&draft.home) {
            bail!(tr("配置目录须为绝对路径，或以 ~ 开头。").to_string());
        }
        let picked = Runners::of(self.machine()).pick(runner.as_ref(), None);
        draft.runner = picked.map_err(|err| anyhow!(err))?;
        preset::check_runner(&draft, self.machine(), self.windows()).map_err(|err| anyhow!(err))?;
        Ok(self.presets_edit(move |list, _| {
            let mut draft = draft;
            match list
                .iter()
                .position(|preset| preset.id == draft.id && !draft.id.is_empty())
            {
                Some(at) => list[at] = draft,
                None => {
                    draft.id = preset::new_id(list);
                    list.push(draft);
                }
            }
        }))
    }

    /// 别的主机上的预设（那边的 `Store.presets` 展开后的）和这台比：只列那边自己加的。
    pub fn presets_compare(&self, theirs: Vec<Preset>) -> Vec<CopyRow> {
        let mine = self.presets();
        (theirs.into_iter())
            .filter(|preset| !preset.builtin())
            .map(|preset| CopyRow {
                icon: icon_view(&preset.icon, preset.hue),
                state: match compare(&mine, &preset) {
                    Compared::Same => "same",
                    Compared::Replace => "replace",
                    Compared::New => "new",
                },
                preset,
            })
            .collect()
    }

    /// 复制勾选的进来：这台有同一个的换成那边的（默认运行指着它的跟着改），没有的加在最后。
    pub fn presets_copy(&self, picks: Vec<Preset>) -> Vec<Op> {
        self.presets_edit(move |list, default| {
            for preset in picks {
                if let Some((old, new)) = copy_into(list, preset)
                    && *default == old
                {
                    *default = new;
                }
            }
        })
    }

    /// 改预设：`f` 改列表和「默认运行」，算出写回主机的那一步。默认运行指着的预设没了就改回只开 shell
    /// （[`preset::settle_default`]）。
    pub(crate) fn presets_edit(&self, f: impl FnOnce(&mut Vec<Preset>, &mut String)) -> Vec<Op> {
        let store = self.store();
        let mut list = self.presets();
        let mut default = store.preset_default.clone();
        let before = list.clone();
        f(&mut list, &mut default);
        preset::settle_default(&before, &list, &store.preset_default, &mut default);
        vec![Op::SetPresets {
            presets: preset::stored(self.machine(), &list, &[]),
            default,
        }]
    }

    /// 「运行命令…」勾了「同时存为预设」：把这条命令存成一个自己的预设（名字、图标同运行时的会话）。
    pub fn preset_add_command(&self, command: &str) -> Vec<Op> {
        let start = SessionStart::command(command.trim());
        let preset = Preset {
            id: String::new(),
            name: start.name.clone(),
            command: command.trim().to_string(),
            resume: String::new(),
            icon: start.icon.clone(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
            program: String::new(),
            home: String::new(),
            runner: None,
        };
        self.presets_edit(move |list, _| {
            let mut preset = preset;
            preset.id = preset::new_id(list);
            list.push(preset);
        })
    }
}

/// 命令前面写了这家程序的配置目录变量：挪进「配置目录」。返回改好的命令、变量、目录；没写是 None。
pub fn preset_lift(command: &str) -> Option<(String, &'static str, String)> {
    lift_home(command)
}

/// 包装脚本读出来的提示（同电脑版表单）：`program` 是读出的程序，它有配置目录变量、`home` 不空时写上设的
/// 目录。认不出程序是 None。
pub fn preset_suggest(file: &str, program: &str, home: &str) -> Option<String> {
    let program = Program::by_id(program)?;
    Some(match (program.config_env, home.is_empty()) {
        (Some(var), false) => tf!(
            "{file} 运行 {program}，设置 {var}={home}",
            file = file,
            program = program.name,
            var = var,
            home = home
        ),
        _ => tf!("{file} 运行 {program}", file = file, program = program.name),
    })
}

/// 「kuai 技能」卡片的一行（同电脑版 `fr-app/src/skill.rs`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SkillRow {
    /// 技能目录（装、卸用）；推不出来是空的
    pub dir: String,
    /// 显示的：主目录下的写成 `~` 开头；推不出来是「无法确定目录」
    pub shown: String,
    /// 推不出目录的原因（悬停看）
    pub error: String,
    /// 读这个目录的预设，或「手动添加」
    pub who: String,
    /// `installed`、`outdated`、`foreign`、`absent`；推不出目录是空的
    pub state: &'static str,
    /// 已安装的版本，或「已改动」「旧版 x」
    pub note: String,
}

/// `skill.list` 读来的写成各行。`home`：那台的主目录；`windows`：那台是 Windows。
pub fn skill_rows(list: &SkillList, home: &str, windows: bool) -> Vec<SkillRow> {
    (list.items.iter())
        .map(|item| {
            let (state, note) = match item.state {
                _ if !item.error.is_empty() => ("", String::new()),
                SkillState::Installed => ("installed", item.version.clone()),
                // 同一版、内容不一样：文件被改过
                SkillState::Outdated if item.version == list.version => {
                    ("outdated", tr("已改动").to_string())
                }
                SkillState::Outdated => (
                    "outdated",
                    tf!("旧版 {version}", version = item.version.as_str()),
                ),
                SkillState::Foreign => ("foreign", tr("已有其他 kuai 技能").to_string()),
                SkillState::Absent | SkillState::Other => ("absent", String::new()),
            };
            SkillRow {
                dir: item.dir.clone(),
                shown: match item.dir.is_empty() {
                    true => tr("无法确定目录").to_string(),
                    false => tilde(&item.dir, home, windows),
                },
                error: item.error.clone(),
                who: match item.presets.is_empty() {
                    true => tr("手动添加").to_string(),
                    false => item.presets.join(tr("、")),
                },
                state,
                note,
            }
        })
        .collect()
}

/// 别的主机 `state.get` 读来的 `Store` 里的预设展开（内置的照程序表补齐，那台的插件带来的不算）。
pub fn presets_of(store: &fr_core::store::Store) -> Vec<Preset> {
    preset::resolved("", store)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Store;

    fn board() -> Board {
        let mut board = Board::default();
        board.set_store(Store::default());
        board
    }

    fn applied(board: &mut Board, ops: Vec<Op>) {
        let mut store = board.store().clone();
        store.apply(&ops, false).unwrap();
        board.set_store(store);
    }

    #[test]
    fn 运行的命令存成预设_排在最后() {
        let board = board();
        let ops = board.preset_add_command("  npm run dev ");
        let [Op::SetPresets { presets, default }] = ops.as_slice() else {
            panic!("{ops:?}");
        };
        let list = presets.as_ref().expect("加了一个，不再是内置的那几个");
        let last = list.last().unwrap();
        assert_eq!(last.command, "npm run dev");
        assert_eq!(last.icon, "play");
        assert!(last.id.starts_with("custom-"), "{}", last.id);
        assert!(default.is_empty());
    }

    #[test]
    fn 添加_编辑_排序_删除_默认跟着走() {
        let mut board = board();
        let mut draft = board.preset_draft("", false);
        draft.preset.name = " 开发服务器 ".into();
        draft.preset.command = "npm run dev".into();
        let mut unnamed = draft.clone();
        unnamed.preset.name = " ".into();
        assert!(board.preset_save(unnamed).is_err());
        let ops = board.preset_save(draft).unwrap();
        applied(&mut board, ops);
        let page = board.presets_page();
        let mine = page.rows.last().unwrap();
        assert_eq!((mine.name.as_str(), mine.builtin), ("开发服务器", false));
        let id = mine.id.clone();
        let ops = board.preset_set_default(&id);
        applied(&mut board, ops);
        assert_eq!(board.presets_page().default, id);
        // 拖到最前
        let last = board.presets_page().rows.len() - 1;
        let ops = board.preset_move(last, 0);
        applied(&mut board, ops);
        assert_eq!(board.presets_page().rows[0].id, id);
        // 编辑原位换掉
        let mut edit = board.preset_draft(&id, false);
        edit.preset.command = "pnpm dev".into();
        let ops = board.preset_save(edit).unwrap();
        applied(&mut board, ops);
        assert_eq!(board.presets_page().rows[0].command, "pnpm dev");
        // 删了，默认改回只开 shell
        let ops = board.preset_delete(&id);
        applied(&mut board, ops);
        assert!(board.presets_page().default.is_empty());
        assert!(board.presets_page().rows.iter().all(|row| row.builtin));
    }

    #[test]
    fn 表单_认出的程序决定配置目录() {
        let board = board();
        let mut draft = board.preset_draft("", false);
        draft.preset.command = "claude --verbose".into();
        let view = board.preset_form(draft.clone(), None, true);
        assert_eq!(view.config_var.as_deref(), Some("CLAUDE_CONFIG_DIR"));
        assert_eq!(view.home_kind, "checking");
        assert_eq!(view.auto_icon, "claude-code");
        draft.preset.command = "npm run dev".into();
        let view = board.preset_form(draft, None, false);
        assert_eq!(view.config_var, None);
        assert_eq!(view.auto_icon, "play");
    }

    #[test]
    fn 运行环境_填好才能存_放不进去的不能选() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        crate::start::tests::with_box(&mut board, "预设的主机");
        let mut draft = board.preset_draft("", false);
        assert!(draft.runner.is_none());
        (draft.preset.name, draft.preset.command) = ("容器".into(), "claude --verbose".into());
        let form = |draft: &PresetDraft| board.preset_form(draft.clone(), None, false).runner;
        let look = form(&draft);
        assert!(look.shown && look.blocked.is_empty());
        assert_eq!(look.text, "主机");
        // 选了还没填
        draft.runner = Some(crate::start::tests::in_box(""));
        let look = form(&draft);
        assert_eq!(look.missing, "请填写「镜像」");
        assert_eq!(look.note, "可访问 工作目录、~/.claude");
        assert_eq!(
            board.preset_save(draft.clone()).unwrap_err().to_string(),
            "请填写「镜像」"
        );
        // 命令要 shell 才懂、在后台运行的放不进去
        draft.runner = Some(crate::start::tests::in_box("node:22"));
        let mut piped = draft.clone();
        piped.preset.command = "claude | tee log".into();
        let why = "命令含「|」，无法在运行环境中运行。可将命令写入脚本。";
        assert_eq!(form(&piped).problem, why);
        assert_eq!(board.preset_save(piped).unwrap_err().to_string(), why);
        let mut quiet = draft.clone();
        quiet.preset.background = true;
        let why = "在后台运行的命令只能在主机上运行。";
        assert_eq!(form(&quiet).problem, why);
        assert_eq!(board.preset_save(quiet).unwrap_err().to_string(), why);
        // 存了再打开还是它；列表上标出来
        let ops = board.preset_save(draft).unwrap();
        applied(&mut board, ops);
        let row = board.presets_page().rows.last().unwrap().clone();
        assert_eq!(row.runner.unwrap().label, "node:22");
        let again = board.preset_draft(&row.id, false);
        assert!(again.preset.runner.is_none(), "只在 `runner` 里有一份");
        assert_eq!(again.runner.as_ref().unwrap().key, "box/docker");
        let text = serde_json::to_string(&again).unwrap();
        assert_eq!(serde_json::from_str::<PresetDraft>(&text).unwrap(), again);
        // 改回主机
        let mut host = again;
        host.runner = Some(Filling::default());
        let ops = board.preset_save(host).unwrap();
        applied(&mut board, ops);
        assert!(board.presets_page().rows.last().unwrap().runner.is_none());
    }

    #[test]
    fn 技能各行_主目录写成波浪号_状态和说明() {
        use fr_core::skill::SkillDir;
        let list = SkillList {
            version: "2.21.0".into(),
            items: vec![
                SkillDir {
                    dir: "/home/me/.claude/skills".into(),
                    presets: vec!["Claude Code".into(), "Claude 工作".into()],
                    state: SkillState::Installed,
                    version: "2.21.0".into(),
                    ..SkillDir::default()
                },
                SkillDir {
                    dir: "/opt/skills".into(),
                    state: SkillState::Outdated,
                    version: "2.20.0".into(),
                    ..SkillDir::default()
                },
                SkillDir {
                    error: "展开不了".into(),
                    presets: vec!["坏的".into()],
                    ..SkillDir::default()
                },
            ],
        };
        let rows = skill_rows(&list, "/home/me", false);
        assert_eq!(rows[0].shown, "~/.claude/skills");
        assert_eq!(rows[0].who, "Claude Code、Claude 工作");
        assert_eq!(
            (rows[0].state, rows[0].note.as_str()),
            ("installed", "2.21.0")
        );
        assert_eq!(rows[1].who, "手动添加");
        assert_eq!(
            (rows[1].state, rows[1].note.as_str()),
            ("outdated", "旧版 2.20.0")
        );
        assert_eq!(
            (rows[2].shown.as_str(), rows[2].state),
            ("无法确定目录", "")
        );
    }

    #[test]
    fn 脚本提示写出读到的程序的变量() {
        assert_eq!(
            preset_suggest("cw.cmd", "claude", "~/.cw").as_deref(),
            Some("cw.cmd 运行 Claude Code，设置 CLAUDE_CONFIG_DIR=~/.cw")
        );
        assert_eq!(preset_suggest("x", "没有这家", ""), None);
    }

    #[test]
    fn 复制别的主机的_同名替换_新的加上() {
        let mut board = board();
        let mut draft = board.preset_draft("", false);
        (draft.preset.name, draft.preset.command) = ("构建".into(), "make".into());
        let ops = board.preset_save(draft).unwrap();
        applied(&mut board, ops);
        let mine = board.presets_page().rows.last().unwrap().id.clone();
        let theirs = vec![
            Preset {
                id: "custom-other".into(),
                command: "make all".into(),
                ..board.preset_draft(&mine, false).preset
            },
            Preset {
                id: "custom-new".into(),
                name: "测试".into(),
                command: "make test".into(),
                ..board.preset_draft(&mine, false).preset
            },
        ];
        let rows = board.presets_compare(theirs.clone());
        assert_eq!(
            rows.iter().map(|row| row.state).collect::<Vec<_>>(),
            ["replace", "new"]
        );
        let ops = board.presets_copy(theirs);
        applied(&mut board, ops);
        let page = board.presets_page();
        let custom: Vec<_> = page
            .rows
            .iter()
            .filter(|row| !row.builtin)
            .map(|row| (row.id.as_str(), row.command.as_str()))
            .collect();
        assert_eq!(
            custom,
            [("custom-other", "make all"), ("custom-new", "make test")]
        );
    }
}
