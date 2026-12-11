//! 新建终端的预设：开一个终端，等 shell 的提示符出来替你输入一条命令、回车，比如 Claude Code、Codex
//! 这些命令行工具，或者自己加的 `npm run dev`。程序退出后终端留在 shell 里，可以接着敲命令。
//!
//! - 预设存在主机上（`fr_core::store::Store::presets`；没改过是 None，用 [`builtins`]）：命令是
//!   在主机上运行的，连着它的电脑看到、改的是同一份。「新终端」按钮、Ctrl+Shift+` 开哪个看那台主机的
//!   「默认运行」。界面各处按主机读全局的一份副本（[`sync`]），在「管理此主机 → 预设」里改
//!   （[`host_section`]）。旧设置里的预设第一次连上每台主机时并进去一次（`machines.rs`）。
//! - 会话是从哪个预设开的由 kuaid 记（开会话时交给它，[`Start`]）：重启这个终端时再输入一遍，程序没设
//!   标题时会话叫预设的名字，各个客户端看到的一样。接上已有的会话（重开 Kuai、在别处开着的）不再输入。
//! - 内置的四个用各家的图标（`assets/logos/`，单色，画的时候填颜色）；自己加的从一组线条图标里挑。
//! - 内置的命令都不用备用屏（`CSI ?1049h`）：用了的话程序的画面不进往回翻的记录，往回翻、消息刻度、
//!   固定输入区都用不上。所以 Codex 带 `--no-alt-screen`。OpenCode 例外，用完整的界面：不占满屏幕的
//!   `opencode mini` 进去以后换不了模型（2026-11-25 改回来的，旧设置里存着的见 [`upgrade_builtins`]）。
//!
//! 先开 shell、再输入命令（而不是让程序当终端里唯一的进程）：这些工具多半装在靠 `.bashrc` 加进 PATH
//! 的地方，只有交互式的 shell 找得到；程序退出后终端还在；也不用改 kuaid 和协议。

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use fr_core::agent::{Agent, Model};
use fr_core::i18n::tr;
pub use fr_core::preset::{Place, Preset, builtins, new_id, program_of, upgrade_builtins};
use fr_core::task::{ArgStyle, Shell};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::setting::{SettingGroup, SettingItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::ui;

/// 命令里的变量换成什么。没有的（比如在提交上点的没有 `$file`）换成空的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vars {
    pub sha: String,
    pub branch: String,
    pub file: String,
    pub repo: String,
    pub remote: String,
}

/// 命令里有没有 [`expand`] 认的变量（`$sha`、`$branch`、`$file`、`$repo`、`$remote`）：只有 Git 页
/// 知道它们的值，别处开的终端按原样运行，要说一声。
pub fn repo_vars_in(command: &str) -> bool {
    command.match_indices('$').any(|(at, _)| {
        let name: String = (command[at + 1..].chars())
            .take_while(|c| c.is_ascii_lowercase())
            .collect();
        matches!(name.as_str(), "sha" | "branch" | "file" | "repo" | "remote")
    })
}

/// 把命令里的 `$sha`、`$branch`、`$file`、`$repo`、`$remote` 换成值，按命令所在的 `shell` 引用：
/// 值里有空格、引号、`$` 这些字符时，Posix 用单引号（里面的 `'` 写成 `'\''`），PowerShell 用单引号
/// （里面的 `'` 写两遍），cmd 用双引号；已经写在引号里的按那种引号转义，不再加引号。值是别人推送的
/// 分支名、仓库里的文件名，不能让它在 shell 里被执行。cmd 里的 `"`、`%`、换行没有可靠的引用写法，
/// 返回说明、不运行。认不得的 `$名字`（shell 自己的变量）原样留着。
pub fn expand(command: &str, vars: &Vars, shell: Shell) -> Result<String, String> {
    let mut out = String::with_capacity(command.len() + 32);
    // 现在在哪种引号里：值要不要自己加引号看它
    let mut quote: Option<char> = None;
    let mut rest = command;
    while let Some(c) = rest.chars().next() {
        if c != '$' {
            let escape = match shell {
                Shell::Posix => '\\',
                Shell::PowerShell => '`',
                Shell::Cmd => '^',
            };
            // 转义符后面那个字符是字面的，不改变引号状态（单引号里没有转义）
            if c == escape && quote != Some('\'') && shell != Shell::Cmd {
                out.push(c);
                rest = &rest[c.len_utf8()..];
                if let Some(next) = rest.chars().next() {
                    out.push(next);
                    rest = &rest[next.len_utf8()..];
                }
                continue;
            }
            match (quote, c) {
                (None, '"') => quote = Some(c),
                (None, '\'') if shell != Shell::Cmd => quote = Some(c),
                (Some(open), c) if c == open => quote = None,
                _ => {}
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_lowercase())
            .collect();
        let value = match name.as_str() {
            "sha" => Some(&vars.sha),
            "branch" => Some(&vars.branch),
            "file" => Some(&vars.file),
            "repo" => Some(&vars.repo),
            "remote" => Some(&vars.remote),
            _ => None,
        };
        match value {
            Some(value) => {
                out.push_str(&quote_value(value, shell, quote, &name)?);
                rest = &rest[1 + name.len()..];
            }
            None => {
                out.push('$');
                rest = &rest[1..];
            }
        }
    }
    Ok(out)
}

/// 一个值在 `quote` 这种引号里（None 是不在引号里）怎样写进 `shell` 的命令。
fn quote_value(
    value: &str,
    shell: Shell,
    quote: Option<char>,
    name: &str,
) -> Result<String, String> {
    // 不加引号也不会被 shell 改写：开头的 `-`、`~`、`=`、`@` 另算（选项、主目录、命令展开、展开参数）
    let safe = !value.is_empty()
        && !value.starts_with(['-', '~', '=', '@'])
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || "_./:+-=@".contains(c));
    let mut out = String::with_capacity(value.len() + 2);
    match shell {
        Shell::Posix => match quote {
            Some('\'') => out.push_str(&value.replace('\'', "'\\''")),
            Some(_) => {
                for c in value.chars() {
                    match c {
                        '"' | '\\' | '$' | '`' => {
                            out.push('\\');
                            out.push(c);
                        }
                        // 交互的 bash 在双引号里也做历史展开
                        '!' => out.push_str("\"'!'\""),
                        _ => out.push(c),
                    }
                }
            }
            None if safe => out.push_str(value),
            None => {
                out.push('\'');
                out.push_str(&value.replace('\'', "'\\''"));
                out.push('\'');
            }
        },
        Shell::PowerShell => {
            // PowerShell 把弯引号当成直引号
            let single =
                |c: char| matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}');
            let double = |c: char| matches!(c, '"' | '\u{201c}' | '\u{201d}' | '\u{201e}');
            match quote {
                Some('\'') => {
                    for c in value.chars() {
                        out.push(c);
                        if single(c) {
                            out.push(c);
                        }
                    }
                }
                Some(_) => {
                    for c in value.chars() {
                        if double(c) || c == '`' || c == '$' {
                            out.push('`');
                        }
                        out.push(c);
                    }
                }
                None if safe => out.push_str(value),
                None => {
                    out.push('\'');
                    for c in value.chars() {
                        out.push(c);
                        if single(c) {
                            out.push(c);
                        }
                    }
                    out.push('\'');
                }
            }
        }
        Shell::Cmd => {
            // `%变量%` 在引号里也会展开，`"` 无法转义，换行会截断命令
            if value.contains(['"', '%', '\r', '\n']) {
                return Err(tf!(
                    "命令提示符无法安全引用 ${name} 中的引号、百分号或换行，已取消运行。",
                    name = name
                ));
            }
            match quote {
                Some(_) => out.push_str(value),
                None if safe => out.push_str(value),
                None => {
                    out.push('"');
                    out.push_str(value);
                    out.push('"');
                }
            }
        }
    }
    Ok(out)
}

/// 主机 `machine` 上出现在 `place` 这种对象的右键菜单里的命令。
pub fn for_place(machine: &str, place: Place, cx: &App) -> Vec<Preset> {
    all(machine, cx)
        .into_iter()
        .filter(|preset| preset.places.contains(&place))
        .collect()
}

/// 现成的例子（设置里「添加示例」）：把右键点的对象交给终端里的 AI。
fn examples() -> Vec<Preset> {
    let example = |name: &str, command: &str, place: Place| Preset {
        id: String::new(),
        name: name.to_string(),
        command: command.to_string(),
        resume: String::new(),
        icon: "claude-code".to_string(),
        hue: None,
        shown: false,
        places: vec![place],
        background: false,
    };
    vec![
        example(
            tr("让 Claude Code 评审此提交"),
            "claude \"评审提交 $sha，指出有风险的改动\"",
            Place::Commit,
        ),
        example(
            tr("让 Claude Code 讲解此文件"),
            "claude \"讲解 $file 的结构和关键逻辑\"",
            Place::File,
        ),
    ]
}

/// 新开的终端要替用户输入的命令：从预设开的，或者「运行命令」当场敲的。kuaid 记着它：会话叫它的
/// 名字、画它的图标，重启时再输入一遍。
pub use fr_core::protocol::SessionStart as Start;

// ---------- 各台主机的预设 ----------

/// 一台主机现在的预设和「默认运行」。
#[derive(Clone, PartialEq)]
struct Host {
    presets: Vec<Preset>,
    default: String,
}

/// 各台主机的（主机状态里那一份的副本），按主机的键（见 `machines.rs`）。
#[derive(Default)]
struct Current(HashMap<String, Host>);

impl Global for Current {}

/// 主机状态里存的：没改过用内置的；内置预设以前的命令换成现在的。
fn resolved(store: &fr_core::store::Store) -> Host {
    Host {
        presets: fr_core::preset::resolved(store),
        default: store.preset_default.clone(),
    }
}

/// 主机的状态变了（或者程序刚启动）：换成这一份。返回预设变了没有（快捷键跟着预设走）。
pub(crate) fn sync(machines: &HashMap<String, crate::machines::Machine>, cx: &mut App) -> bool {
    let next: HashMap<String, Host> = machines
        .iter()
        .map(|(key, machine)| (key.clone(), resolved(&machine.store)))
        .collect();
    if cx
        .try_global::<Current>()
        .is_some_and(|current| current.0 == next)
    {
        return false;
    }
    cx.set_global(Current(next));
    true
}

fn host<'a>(machine: &str, cx: &'a App) -> Option<&'a Host> {
    cx.try_global::<Current>()?.0.get(machine)
}

/// 主机 `machine` 的全部预设，按排的先后。还没读到它的（这次运行没连上过）是内置的那几个。
pub fn all(machine: &str, cx: &App) -> Vec<Preset> {
    host(machine, cx).map_or_else(builtins, |host| host.presets.clone())
}

/// 各台主机的预设合在一起，`first` 那台的排在前面，同一个 id 只留先看到的。快捷键按 id 绑：在哪台
/// 主机的窗口里按，运行的是那台的（那台没有这个 id 就不运行）。
pub fn everywhere(first: &str, cx: &App) -> Vec<Preset> {
    let mut found = all(first, cx);
    let Some(current) = cx.try_global::<Current>() else {
        return found;
    };
    let mut keys: Vec<&String> = current.0.keys().filter(|key| *key != first).collect();
    keys.sort();
    for key in keys {
        for preset in &current.0[key].presets {
            if !found.iter().any(|have| have.id == preset.id) {
                found.push(preset.clone());
            }
        }
    }
    found
}

/// 主机 `machine`「默认运行」的那个预设；是只开 shell（或者指着已经删掉的预设）是 None。
pub fn default_preset(machine: &str, cx: &App) -> Option<Preset> {
    let host = host(machine, cx)?;
    host.presets
        .iter()
        .find(|preset| preset.id == host.default)
        .cloned()
}

/// 「新终端」按钮、Ctrl+Shift+` 在主机 `machine` 上开的终端要输入什么。
pub fn default_start(machine: &str, cx: &App) -> Option<Start> {
    default_preset(machine, cx).map(|preset| Start::of(&preset))
}

/// 存回去用的：主窗口的 [`AppState`]。
struct Store(WeakEntity<AppState>);

impl Global for Store {}

/// 程序启动时调用一次。
pub fn init(app: &Entity<AppState>, cx: &mut App) {
    cx.set_global(Store(app.downgrade()));
}

/// 改主机 `machine` 的预设、「默认运行」，交给那台主机保存（它断开着、常驻进程太旧时改不了，会说一声）。
/// 改完和内置的一样就不存列表（以后内置的有变化也跟着变）。
fn edit(machine: &str, cx: &mut App, f: impl FnOnce(&mut Vec<Preset>, &mut String) + 'static) {
    let Some(app) = cx.try_global::<Store>().and_then(|store| store.0.upgrade()) else {
        return;
    };
    let Host {
        presets: mut list,
        mut default,
    } = host(machine, cx).cloned().unwrap_or_else(|| Host {
        presets: builtins(),
        default: String::new(),
    });
    f(&mut list, &mut default);
    if !list.iter().any(|preset| preset.id == default) {
        default.clear();
    }
    let presets = (list != builtins()).then_some(list);
    let machine = machine.to_string();
    app.update(cx, |app, cx| {
        app.set_presets(&machine, presets, default, cx);
    });
}

/// 给主机 `machine` 加一个自己的预设。
fn add(machine: &str, mut preset: Preset, cx: &mut App) {
    edit(machine, cx, move |list, _| {
        preset.id = new_id(list);
        list.push(preset);
    });
}

/// 拖着的第 `from` 个预设放到第 `index` 个上（排到它前面；`index` 是列表长度时排到最后）。
fn move_preset(machine: &str, from: usize, index: usize, cx: &mut App) {
    if from == index {
        return;
    }
    edit(machine, cx, move |list, _| {
        if from < list.len() {
            let preset = list.remove(from);
            let to = drop_index(from, index).min(list.len());
            list.insert(to, preset);
        }
    });
}

/// 第 `from` 个放到第 `index` 个前面以后在第几个：往下拖时先拿了出来，后面的都往前挪了一位。原来
/// 照 `index` 插，往下拖的落到了指示线下面那一行的后面。
fn drop_index(from: usize, index: usize) -> usize {
    match from < index {
        true => index - 1,
        false => index,
    }
}

/// `list` 里和 `preset` 是同一个预设的那一个：id 一样的，没有再找名称一样的。
fn matching(list: &[Preset], preset: &Preset) -> Option<usize> {
    list.iter()
        .position(|have| have.id == preset.id)
        .or_else(|| list.iter().position(|have| have.name == preset.name))
}

/// 从别的主机复制一个预设进来：这边有同一个（[`matching`]）就换成那边的（id 也用那边的），没有就加在
/// 最后。返回被换掉的那个原来的 id 和现在的 id（「默认运行」指着它时跟着改）。
fn copy_into(list: &mut Vec<Preset>, mut preset: Preset) -> Option<(String, String)> {
    match matching(list, &preset) {
        Some(at) => {
            let renamed = (list[at].id.clone(), preset.id.clone());
            list[at] = preset;
            Some(renamed)
        }
        None => {
            if list.iter().any(|have| have.id == preset.id) {
                preset.id = new_id(list);
            }
            list.push(preset);
            None
        }
    }
}

/// 终端叫什么：开在 Kuai 进程里的、还不在会话列表里的用（列表里的由 kuaid 算好），见
/// [`fr_core::session_name::display_name`]。
pub fn display_name(title: Option<&str>, start: Option<&Start>) -> Option<SharedString> {
    fr_core::session_name::display_name(title, start).map(SharedString::from)
}

pub use fr_core::session_name::{shell_title, without_folder};

/// 在跑的程序按主机 `machine` 的哪个预设起名，见 [`fr_core::session_name::program_start`]。
pub fn program_start(machine: &str, programs: &[String], cx: &App) -> Option<Start> {
    fr_core::session_name::program_start(programs, &all(machine, cx))
}

// ---------- 图标 ----------

/// 各家的图标：名字、文件、菜单和设置里的颜色（None 是文字的颜色：这家的标志是黑白的）。
/// 出处见 `assets/logos/README.md`。
const LOGOS: [(&str, &[u8], Option<u32>); 4] = [
    (
        "claude-code",
        include_bytes!("../../fr-app/assets/logos/claude-code.svg"),
        Some(0xD97757),
    ),
    (
        "openai",
        include_bytes!("../../fr-app/assets/logos/openai.svg"),
        None,
    ),
    (
        "opencode",
        include_bytes!("../../fr-app/assets/logos/opencode.svg"),
        None,
    ),
    (
        "antigravity",
        include_bytes!("../../fr-app/assets/logos/antigravity.svg"),
        Some(0x3186FF),
    ),
];

/// 资源里的路径前缀（[`Assets`]）。
const LOGO_DIR: &str = "kuai/logos/";

/// 自己加的预设可以挑的线条图标。
pub(crate) const GLYPHS: [&str; 12] = [
    "play", "terminal", "sparkles", "code", "rocket", "globe", "wrench", "package", "server",
    "database", "bot", "zap",
];

fn glyph(name: &str) -> Option<IconName> {
    Some(match name {
        "play" => IconName::Play,
        "terminal" => IconName::SquareTerminal,
        "sparkles" => IconName::Sparkles,
        "code" => IconName::CodeXml,
        "rocket" => IconName::Rocket,
        "globe" => IconName::Globe,
        "wrench" => IconName::Wrench,
        "package" => IconName::Package,
        "server" => IconName::Server,
        "database" => IconName::Database,
        "bot" => IconName::Bot,
        "zap" => IconName::Zap,
        _ => return None,
    })
}

fn logo(name: &str) -> Option<&'static (&'static str, &'static [u8], Option<u32>)> {
    LOGOS.iter().find(|(logo, ..)| *logo == name)
}

/// 预设的图标（没设颜色、大小）。认不出的名字画成三角。
pub fn icon(name: &str) -> Icon {
    match logo(name) {
        Some((logo, ..)) => Icon::empty().path(format!("{LOGO_DIR}{logo}.svg")),
        None => Icon::new(glyph(name).unwrap_or(IconName::Play)),
    }
}

/// 菜单、设置里预设图标的颜色：挑了颜色用挑的，没挑的各家用自己的颜色，线条图标用次要文字的灰。
pub fn color(icon: &str, hue: Option<usize>, cx: &App) -> Hsla {
    if let Some(hue) = hue {
        return ui::hue(hue, cx);
    }
    match logo(icon) {
        Some((_, _, Some(hex))) => rgb(*hex).into(),
        Some((_, _, None)) => cx.theme().foreground,
        None => cx.theme().muted_foreground,
    }
}

/// 内置的那几个程序的进程名和图标：内置的预设删了、手敲的 `claude` 也认得出。
const PROGRAMS: [(&str, &str); 4] = [
    ("claude", "claude-code"),
    ("codex", "openai"),
    ("opencode", "opencode"),
    ("agy", "antigravity"),
];

/// 内置的那几个程序（进程名 `bin`）的图标。
pub fn builtin_icon(bin: &str) -> Option<&'static str> {
    (PROGRAMS.iter())
        .find(|(program, _)| *program == bin)
        .map(|(_, icon)| *icon)
}

/// 终端里在跑的程序画哪个图标（会话页、仓库终端页侧栏的行）：先按预设的命令认（第一个词是这个
/// 程序），再按内置的那几个的进程名认。认不出是 None。
pub fn program_icon(machine: &str, programs: &[String], cx: &App) -> Option<String> {
    let presets = all(machine, cx);
    programs.iter().find_map(|name| {
        let name = program_of(name);
        if name.is_empty() {
            return None;
        }
        presets
            .iter()
            .find(|preset| program_of(&preset.command) == name)
            .map(|preset| preset.icon.clone())
            .or_else(|| {
                PROGRAMS
                    .iter()
                    .find(|(program, _)| *program == name)
                    .map(|(_, icon)| icon.to_string())
            })
    })
}

/// 界面库的整套图标，再加上各家的图标（[`LOGO_DIR`] 下面）。
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let wanted = path
            .strip_prefix(LOGO_DIR)
            .and_then(|file| file.strip_suffix(".svg"));
        if let Some((_, bytes, _)) = wanted.and_then(logo) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut found = gpui_kit::assets::AllAssets.list(path)?;
        found.extend(
            LOGOS
                .iter()
                .map(|(name, ..)| format!("{LOGO_DIR}{name}.svg"))
                .filter(|file| file.starts_with(path))
                .map(SharedString::from),
        );
        Ok(found)
    }
}

// ---------- 菜单 ----------

/// 对话框里「确定」要做的事，按钮和回车共用。
type Submit = Rc<dyn Fn(&mut Window, &mut App)>;

/// 选好了：开一个终端，替用户输入这个（None 是只开 shell）。
pub type OnStart = Rc<dyn Fn(Option<Start>, &mut Window, &mut App)>;

/// 新建终端的菜单，各处都是这一个：分体按钮的 ⌄、只有图标的「新建终端」按钮（会话页仓库行的 +、
/// 工作区页和子仓库、工作树总览的行尾、文件页顶栏的「新建会话」，点了就弹它）、右键菜单里「新建终端」
/// 的子菜单。列只开 shell、各个预设（只写名字）、继续上次的对话、运行命令、管理预设。`machine` 是开在
/// 哪台主机上（列它的预设）；`place` 是开在哪（仓库名或者仓库里的目录），写在「运行命令」对话框的标题里。
pub fn menu(
    mut menu: PopupMenu,
    machine: SharedString,
    place: SharedString,
    on_start: OnStart,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let presets = all(&machine, cx);
    let default = default_preset(&machine, cx).map(|preset| preset.id);
    // 行尾写快捷键：「默认运行」的那个写新建终端的键，别的写给它设的键（设置 → 快捷键）
    let key = |own: String, is_default: bool, cx: &App| {
        let default_key = is_default
            .then(|| crate::keymap::label("new.default", cx))
            .flatten();
        default_key.or_else(|| crate::keymap::label(&own, cx))
    };
    let shell_key = key("new.shell".to_string(), default.is_none(), cx);
    menu = menu.item(menu_row(
        ("menu-run", 0usize),
        None,
        shell_key,
        &on_start,
        cx,
    ));
    for (ix, preset) in presets.iter().filter(|preset| preset.shown).enumerate() {
        let is_default = default.as_deref() == Some(preset.id.as_str());
        let shortcut = key(crate::keymap::preset_id(&preset.id), is_default, cx);
        let row = menu_row(
            ("menu-run", ix + 1),
            Some(Start::of(preset)),
            shortcut,
            &on_start,
            cx,
        );
        menu = menu.item(row);
    }
    let resumable: Vec<Start> = presets
        .iter()
        .filter(|preset| preset.shown)
        .filter_map(Start::resume_of)
        .collect();
    if !resumable.is_empty() {
        let on = on_start.clone();
        // 叫「对话」：和标题栏的「会话」页、接回仍在运行的终端都不是一回事，这里是新开一个终端，
        // 让程序接着上次的对话（`claude --continue` 这类）
        menu = menu.separator().submenu_with_icon(
            Some(Icon::new(IconName::Undo2)),
            tr("在新终端继续上次对话"),
            window,
            cx,
            move |mut sub, _, cx| {
                for (ix, start) in resumable.iter().enumerate() {
                    let row = menu_row(("menu-resume", ix), Some(start.clone()), None, &on, cx);
                    sub = sub.item(row);
                }
                sub
            },
        );
    }
    let run = on_start.clone();
    let run_on = machine.clone();
    menu.separator()
        .item(
            PopupMenuItem::new(tr("运行命令…")).on_click(move |_, window, cx| {
                run_dialog(run_on.clone(), place.clone(), run.clone(), window, cx)
            }),
        )
        .item(PopupMenuItem::new(tr("管理预设…")).on_click(|_, _, cx| open_manage(cx)))
}

/// 菜单里预设的名字最宽这么多，再长省略（全称在设置的预设表里看，那里悬停显示）。界面库的菜单项外层
/// 不会收窄，只给省略不够：不换行的字最窄也是全长，会把菜单撑出去。弹出菜单里出不了悬停提示，所以给
/// 宽一点，正常的名字都写得下。
const MENU_NAME_MAX: f32 = 360.;

/// 菜单里的一行：图标、名字（只写名字，命令在设置里看），有快捷键的行尾写上（界面上的写法）。
fn menu_row(
    id: impl Into<ElementId>,
    start: Option<Start>,
    shortcut: Option<String>,
    on_start: &OnStart,
    cx: &App,
) -> PopupMenuItem {
    let theme = cx.theme();
    let (name, icon): (SharedString, Icon) = match &start {
        Some(start) => (
            start.name.clone().into(),
            icon(&start.icon).text_color(color(&start.icon, start.hue, cx)),
        ),
        None => (
            tr("终端").into(),
            Icon::new(IconName::SquareTerminal).text_color(theme.muted_foreground),
        ),
    };
    let (id, on) = (id.into(), on_start.clone());
    PopupMenuItem::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .w_full()
            .min_w(px(180.))
            .gap_3()
            .child(
                div()
                    .id(id.clone())
                    .min_w_0()
                    .max_w(px(MENU_NAME_MAX))
                    .truncate()
                    .child(name.clone()),
            )
            .when_some(shortcut.clone(), |row, shortcut| {
                row.child(
                    div()
                        .flex_none()
                        .ml_auto()
                        .text_xs()
                        .text_color(muted)
                        .child(shortcut),
                )
            })
    })
    .icon(icon)
    .on_click(move |_, window, cx| on(start.clone(), window, cx))
}

/// 下拉菜单的内容：在主机 `machine` 上 `place` 这个仓库里新建终端，选了交给 `on_start`。
pub fn menu_builder(
    machine: impl Into<SharedString>,
    place: SharedString,
    on_start: OnStart,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let machine = machine.into();
    move |popup, window, cx| {
        menu(
            popup,
            machine.clone(),
            place.clone(),
            on_start.clone(),
            window,
            cx,
        )
    }
}

/// 一个终端都没有时的按钮（仓库终端页、会话页）：「打开终端」（默认运行的是预设时是「打开」它）
/// 加 ⌄，下面一行「或者直接运行」列出其余的预设。
pub fn first_buttons(
    machine: &str,
    place: SharedString,
    on_start: OnStart,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let default = default_preset(machine, cx);
    let (main_icon, label): (Icon, SharedString) = match &default {
        Some(preset) => (
            icon(&preset.icon),
            tf!("打开 {name}", name = preset.name.clone()).into(),
        ),
        None => (ui::icon(IconName::Plus), tr("打开终端").into()),
    };
    let default_id = default.as_ref().map(|preset| preset.id.clone());
    // 「或者直接运行」：默认运行的那个已经在按钮上了，不再列；默认的是预设时列上只开 shell。
    // 只写名字，不提示命令（命令在设置里看）
    let mut others: Vec<(Option<Start>, Icon, SharedString, Option<SharedString>)> = Vec::new();
    if default.is_some() {
        others.push((
            None,
            ui::icon(IconName::SquareTerminal).text_color(muted),
            tr("仅 shell").into(),
            None,
        ));
    }
    for preset in all(machine, cx)
        .iter()
        .filter(|preset| preset.shown && Some(&preset.id) != default_id.as_ref())
    {
        others.push((
            Some(Start::of(preset)),
            icon(&preset.icon)
                .size_3p5()
                .text_color(color(&preset.icon, preset.hue, cx)),
            preset.name.clone().into(),
            None,
        ));
    }
    let links: Vec<Button> = others
        .into_iter()
        .enumerate()
        .map(|(ix, (start, glyph, name, tip))| {
            let on = on_start.clone();
            // 带边框：原来是没有底色、没有边框的按钮，和旁边的字连在一起，看不出能点
            Button::new(("first-run", ix))
                .outline()
                .xsmall()
                .icon(glyph)
                .label(name)
                .when_some(tip, |button, tip| button.tooltip(tip))
                .on_click(move |_, window, cx| on(start.clone(), window, cx))
        })
        .collect();
    let (on_main, start) = (on_start.clone(), default.as_ref().map(Start::of));
    v_flex()
        .items_center()
        .gap_3()
        .child(
            h_flex()
                .gap(px(1.))
                .child(
                    Button::new("first-open")
                        .primary()
                        .small()
                        .icon(main_icon)
                        .label(label)
                        .on_click(move |_, window, cx| on_main(start.clone(), window, cx)),
                )
                .child(
                    Button::new("first-menu")
                        .primary()
                        .small()
                        .icon(ui::icon_small(IconName::ChevronDown))
                        .tooltip(tr("选择要运行的程序"))
                        .dropdown_menu(menu_builder(machine.to_string(), place, on_start)),
                ),
        )
        .when(!links.is_empty(), |col| {
            col.child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .child(div().child(tr("或运行：")))
                    .children(links),
            )
        })
}

/// 「管理预设…」：到「管理此主机」的预设那一项（当前窗口的那台主机）。
pub(crate) fn open_manage(cx: &mut App) {
    crate::hooks::host_page(crate::hooks::HostPage::Presets, cx);
}

/// 「运行命令…」：问一条命令，开一个终端输入它；勾了「同时存为预设」的另外给主机 `machine` 存一个预设。
pub(crate) fn run_dialog(
    machine: SharedString,
    place: SharedString,
    on_start: OnStart,
    window: &mut Window,
    cx: &mut App,
) {
    ui::cancel_pending_tip(window, cx);
    let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("例如 npm run dev")));
    let save = Rc::new(Cell::new(false));
    let submit: Submit = {
        let (input, save) = (input.clone(), save.clone());
        Rc::new(move |window, cx| {
            let command = input.read(cx).value().trim().to_string();
            if command.is_empty() {
                return;
            }
            window.close_dialog(cx);
            let start = Start::command(&command);
            if save.get() {
                add(
                    &machine,
                    Preset {
                        id: String::new(),
                        name: start.name.clone(),
                        command: command.clone(),
                        resume: String::new(),
                        icon: start.icon.clone(),
                        hue: None,
                        shown: true,
                        places: Vec::new(),
                        background: false,
                    },
                    cx,
                );
            }
            on_start(Some(start), window, cx);
        })
    };
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            input.focus_handle(cx).focus(window, cx);
        }
        let muted = cx.theme().muted_foreground;
        let (ok, enter, toggle) = (submit.clone(), submit.clone(), save.clone());
        dialog
            .title(tf!("在 {repo} 中运行命令", repo = place.clone()))
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .child(
                v_flex()
                    .gap_3()
                    .child(Input::new(&input))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("在仓库目录的新终端中运行。")),
                    )
                    .child(
                        Checkbox::new("run-save")
                            .label(tr("同时存为预设"))
                            .checked(save.get())
                            .on_click(move |checked, window, _| {
                                toggle.set(*checked);
                                window.refresh();
                            }),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("运行"))
                            .on_click(move |_, window, cx| ok(window, cx)),
                    ),
            )
    });
}

// ---------- 设置里的一行、「管理此主机 → 预设」 ----------

/// 设置页终端那一页的「新建终端」一组：预设存在各台主机上，这里只留一行，点了到当前窗口那台主机的
/// 预设页。
pub fn settings_group() -> SettingGroup {
    let row = SettingItem::render(|_, _, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .w_full()
            .gap_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(tr("预设")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("保存在各主机上")),
                    ),
            )
            .child(
                Button::new("preset-manage")
                    .small()
                    .label(tr("管理此主机的预设…"))
                    .on_click(|_, _, cx| open_manage(cx)),
            )
    });
    SettingGroup::new().title(tr("新建终端")).item(row)
}

/// 能当复制来源的主机：读到了预设、现在连着的别的主机（本机总算），连同名称。本机排最前。
fn copy_sources(app: &AppState, machine: &str, cx: &App) -> Vec<(String, SharedString)> {
    let Some(current) = cx.try_global::<Current>() else {
        return Vec::new();
    };
    let mut found: Vec<(String, SharedString)> = current
        .0
        .keys()
        .filter(|key| key.as_str() != machine && app.writable(key))
        .map(|key| (key.clone(), app.machine_name(key)))
        .collect();
    found.sort_by(|a, b| (!a.0.is_empty(), &a.1).cmp(&(!b.0.is_empty(), &b.1)));
    found
}

/// 「管理此主机 → 预设」：主机 `machine` 的预设。默认运行、预设表、添加、从其他主机复制、恢复内置。
/// 这次运行没读到过它的只写「主机未连接」；断开着的照旧列出来、不能改。
pub fn host_section(app: &Entity<AppState>, machine: &str, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, warning) = (theme.muted_foreground, theme.border, theme.warning);
    let state = app.read(cx);
    let name = state.machine_name(machine);
    let loaded = state.machine(machine).is_some();
    let writable = state.presets_writable(machine);
    let has_sources = !copy_sources(state, machine, cx).is_empty();
    let key: SharedString = machine.to_string().into();
    let connect = {
        let (app, key) = (app.clone(), key.clone());
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            app.update(cx, |app, cx| match key.as_ref() {
                crate::machines::LOCAL => drop(app.connect_local(cx)),
                id => drop(app.connect(id, cx)),
            });
        }
    };
    let heading = |sub: Option<SharedString>| {
        v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("预设")),
            )
            .children(sub.map(|sub| div().text_xs().text_color(muted).child(sub)))
    };
    if !loaded {
        return v_flex()
            .gap_3()
            .items_start()
            .child(heading(None))
            .child(div().text_sm().text_color(muted).child(tr("主机未连接")))
            .child(
                Button::new("preset-connect")
                    .small()
                    .label(tr("连接"))
                    .on_click(connect),
            )
            .into_any_element();
    }
    let presets = all(machine, cx);
    let sub = tf!(
        "{name} · {n} 个预设 · 连接此主机的设备共用",
        name = name.clone(),
        n = presets.len()
    );
    // 改不了时上面一条说明原因：断开了的带「重新连接」
    let banner = (!writable).then(|| {
        let text = tf!(
            "与 {name} 的连接已断开，暂时无法修改。",
            name = name.clone()
        );
        h_flex()
            .px_3()
            .py_2()
            .gap_3()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(warning.opacity(0.4))
            .bg(warning.opacity(0.12))
            .text_sm()
            .child(div().flex_1().min_w_0().child(text))
            .child(
                Button::new("preset-reconnect")
                    .small()
                    .label(tr("重新连接"))
                    .on_click(connect.clone()),
            )
    });
    // 默认运行
    let chosen = default_preset(machine, cx);
    let chosen_id = chosen.as_ref().map(|preset| preset.id.clone());
    let chosen_name: SharedString = match &chosen {
        Some(preset) => preset.name.clone().into(),
        None => tr("仅 shell").into(),
    };
    let mut options: Vec<(String, SharedString)> = vec![(String::new(), tr("仅 shell").into())];
    options.extend(
        presets
            .iter()
            .map(|preset| (preset.id.clone(), preset.name.clone().into())),
    );
    let pick_on = key.clone();
    let default = h_flex()
        .px_3()
        .py_2()
        .gap_3()
        .rounded(px(ui::RADIUS))
        .border_1()
        .border_color(border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(tr("默认运行")))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(crate::keymap::with_key(
                            tr("用于侧栏「新终端」（Ctrl+Shift+`），也是「新建会话」页的初始选择。"),
                            "new.default",
                            cx,
                        )),
                ),
        )
        .child(
            Button::new("preset-default")
                .small()
                .label(chosen_name)
                .dropdown_caret(true)
                .disabled(!writable)
                .dropdown_menu(move |mut menu, _, _| {
                    for (id, name) in &options {
                        let (host, id) = (pick_on.clone(), id.clone());
                        let on = chosen_id.as_deref().unwrap_or_default() == id;
                        menu = menu.item(PopupMenuItem::new(name.clone()).checked(on).on_click(
                            move |_, _, cx| {
                                let id = id.clone();
                                edit(&host, cx, move |_, default| *default = id);
                            },
                        ));
                    }
                    menu
                }),
        );
    let table = table(app, machine, writable, has_sources, cx);
    v_flex()
        .gap_3()
        .child(heading(Some(sub.into())))
        .children(banner)
        .child(default)
        .child(
            div()
                .px_1()
                .py_2()
                .rounded(px(ui::RADIUS))
                .border_1()
                .border_color(border)
                .child(table),
        )
        .into_any_element()
}

/// 别的主机上的一个预设和这台的比。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Compared {
    /// 这台有同一个，内容也一样
    Same,
    /// 这台有同一个，内容不一样：复制过来是替换
    Replace,
    New,
}

fn compare(mine: &[Preset], theirs: &Preset) -> Compared {
    match matching(mine, theirs) {
        None => Compared::New,
        Some(at) => {
            let same = Preset {
                id: theirs.id.clone(),
                ..mine[at].clone()
            } == *theirs;
            match same {
                true => Compared::Same,
                false => Compared::Replace,
            }
        }
    }
}

/// 「从其他主机复制…」：挑别的主机上的预设复制到 `machine`。这台有同一个的换成那边的，没有的加进来；
/// 一样的不用选。默认勾着没有的那些。
fn copy_dialog(app: Entity<AppState>, machine: SharedString, window: &mut Window, cx: &mut App) {
    ui::cancel_pending_tip(window, cx);
    let sources = copy_sources(app.read(cx), &machine, cx);
    let Some((first, _)) = sources.first().cloned() else {
        return;
    };
    let source = Rc::new(RefCell::new(first));
    // 勾了哪些（按那边的 id）；None 是还没动过，按默认的
    let picked: Rc<RefCell<Option<HashSet<String>>>> = Rc::default();
    let target = app.read(cx).machine_name(&machine);
    window.open_dialog(cx, move |dialog, _, cx| {
        let theme = cx.theme();
        let (muted, border, success, warning, mono) = (
            theme.muted_foreground,
            theme.border,
            theme.success,
            theme.warning,
            theme.mono_font_family.clone(),
        );
        let from = source.borrow().clone();
        let mine = all(&machine, cx);
        let rows: Vec<(Preset, Compared)> = all(&from, cx)
            .into_iter()
            .map(|preset| {
                let compared = compare(&mine, &preset);
                (preset, compared)
            })
            .collect();
        let chosen: HashSet<String> = picked.borrow().clone().unwrap_or_else(|| {
            rows.iter()
                .filter(|(_, compared)| *compared == Compared::New)
                .map(|(preset, _)| preset.id.clone())
                .collect()
        });
        let picks: Vec<Preset> = rows
            .iter()
            .filter(|(preset, compared)| *compared != Compared::Same && chosen.contains(&preset.id))
            .map(|(preset, _)| preset.clone())
            .collect();
        let count = picks.len();
        let from_name = sources
            .iter()
            .find(|(key, _)| *key == from)
            .map(|(_, name)| name.clone())
            .unwrap_or_default();
        let source_menu = {
            let (sources, source, picked, from) = (
                sources.clone(),
                source.clone(),
                picked.clone(),
                from.clone(),
            );
            move |mut menu: PopupMenu, _: &mut Window, cx: &mut Context<PopupMenu>| {
                for (key, name) in &sources {
                    let (source, picked, key) = (source.clone(), picked.clone(), key.clone());
                    let n = all(&key, cx).len();
                    let on = key == from;
                    menu = menu.item(
                        PopupMenuItem::new(tf!("{name} · {n} 个预设", name = name.clone(), n))
                            .checked(on)
                            .on_click(move |_, window, _| {
                                *source.borrow_mut() = key.clone();
                                *picked.borrow_mut() = None;
                                window.refresh();
                            }),
                    );
                }
                menu
            }
        };
        let list = rows.iter().enumerate().map(|(ix, (preset, compared))| {
            let same = *compared == Compared::Same;
            let on = !same && chosen.contains(&preset.id);
            let (word, tone) = match compared {
                Compared::Same => (tr("相同"), muted),
                Compared::Replace => (tr("替换"), warning),
                Compared::New => (tr("新增"), success),
            };
            let (picked, chosen, id) = (picked.clone(), chosen.clone(), preset.id.clone());
            h_flex()
                .px_2()
                .py_1()
                .gap_3()
                .when(same, |row| row.text_color(muted))
                .child(
                    Checkbox::new(("copy-pick", ix))
                        .checked(on)
                        .disabled(same)
                        .on_click(move |on, window, _| {
                            let mut next = chosen.clone();
                            match *on {
                                true => next.insert(id.clone()),
                                false => next.remove(&id),
                            };
                            *picked.borrow_mut() = Some(next);
                            window.refresh();
                        }),
                )
                .child(
                    h_flex()
                        .w(px(170.))
                        .flex_none()
                        .gap_2()
                        .child(icon(&preset.icon).flex_none().size_4().text_color(color(
                            &preset.icon,
                            preset.hue,
                            cx,
                        )))
                        .child(ui::clipped(("copy-name", ix), preset.name.clone()).text_sm()),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        ui::clipped(("copy-command", ix), preset.command.clone())
                            .text_xs()
                            .font_family(mono.clone()),
                    ),
                )
                .child(
                    div()
                        .w(px(40.))
                        .flex_none()
                        .text_xs()
                        .text_color(tone)
                        .child(word),
                )
        });
        let ok = {
            let (machine, picks) = (machine.clone(), picks.clone());
            move |window: &mut Window, cx: &mut App| {
                if picks.is_empty() {
                    return;
                }
                window.close_dialog(cx);
                let picks = picks.clone();
                edit(&machine, cx, move |list, default| {
                    for preset in picks {
                        if let Some((old, new)) = copy_into(list, preset)
                            && *default == old
                        {
                            *default = new;
                        }
                    }
                });
            }
        };
        let enter = ok.clone();
        dialog
            .title(tr("从其他主机复制预设"))
            .w(px(600.))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(div().text_sm().text_color(muted).child(tr("来源")))
                            .child(
                                Button::new("copy-source")
                                    .small()
                                    .label(from_name)
                                    .dropdown_caret(true)
                                    .dropdown_menu(source_menu),
                            )
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(tf!("复制到 {name}", name = target.clone())),
                            ),
                    )
                    .child(
                        v_flex()
                            .py_1()
                            .rounded(px(ui::RADIUS))
                            .border_1()
                            .border_color(border)
                            .children(list),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("同名预设将被替换。")),
                    ),
            )
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tf!("复制 {n} 个", n = count))
                            .disabled(count == 0)
                            .on_click(move |_, window, cx| ok(window, cx)),
                    ),
            )
    });
}

/// 拖着排序时跟着鼠标的那一块：预设在第几个、叫什么。
#[derive(Clone)]
struct DragPreset {
    index: usize,
    name: SharedString,
}

impl Render for DragPreset {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        div()
            .px_2()
            .py_1()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_sm()
            .child(self.name.clone())
    }
}

/// 主机 `machine` 的预设表：图标、名字、命令、继续上次的对话、在菜单里显不显示、编辑、删除；拖着行
/// 排序。下面是「添加预设」「添加示例」「从其他主机复制」「恢复内置预设」。`writable`：现在能改
/// （不能改时按钮都灰着）；`has_sources`：有别的主机可以复制。
fn table(
    app: &Entity<AppState>,
    machine: &str,
    writable: bool,
    has_sources: bool,
    cx: &mut App,
) -> AnyElement {
    let presets = all(machine, cx);
    let machine: SharedString = machine.to_string().into();
    let builtin_ids: Vec<String> = builtins().into_iter().map(|preset| preset.id).collect();
    let theme = cx.theme();
    let (muted, border, hover, mono) = (
        theme.muted_foreground,
        theme.border,
        theme.list_hover,
        theme.mono_font_family.clone(),
    );
    // 每一列的宽度：名字固定，两列命令平分剩下的
    let name_col = |el: Div| el.w(px(170.)).flex_none();
    let cmd_col = |el: Div| el.flex_1().min_w_0();
    let header = h_flex()
        .px_2()
        .pb_1()
        .gap_3()
        .text_xs()
        .text_color(muted)
        .child(div().w(px(14.)).flex_none())
        .child(name_col(div()).child(tr("预设")))
        .child(cmd_col(div()).child(tr("命令")))
        .child(cmd_col(div()).child(tr("继续上次的对话")))
        .child(div().w(px(36.)).flex_none().child(tr("显示")))
        .child(div().w(px(52.)).flex_none());
    let rows = presets.iter().enumerate().map(|(index, preset)| {
        let builtin = builtin_ids.contains(&preset.id);
        let drag = DragPreset {
            index,
            name: preset.name.clone().into(),
        };
        let (shown_id, edit_one, delete_id) =
            (preset.id.clone(), preset.clone(), preset.id.clone());
        let (drop_on, shown_on, edit_on, delete_on) = (
            machine.clone(),
            machine.clone(),
            machine.clone(),
            machine.clone(),
        );
        h_flex()
            .id(("preset-row", index))
            .px_2()
            .py_1()
            .gap_3()
            .rounded(px(ui::RADIUS))
            .hover(|style| style.bg(hover))
            .cursor_grab()
            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .drag_over::<DragPreset>(move |style, _, _, cx| {
                style.border_t_2().border_color(cx.theme().primary)
            })
            .on_drop(move |drag: &DragPreset, _, cx| move_preset(&drop_on, drag.index, index, cx))
            .child(
                ui::icon(IconName::GripVertical)
                    .flex_none()
                    .text_color(muted.opacity(0.6)),
            )
            .child(
                name_col(v_flex())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(icon(&preset.icon).flex_none().size_4().text_color(color(
                                &preset.icon,
                                preset.hue,
                                cx,
                            )))
                            .child(
                                ui::clipped(("preset-name", index), preset.name.clone()).text_sm(),
                            )
                            .when(builtin, |name| {
                                name.child(
                                    div()
                                        .flex_none()
                                        .px_1()
                                        .rounded(px(3.))
                                        .border_1()
                                        .border_color(border)
                                        .text_xs()
                                        .text_color(muted)
                                        .child(tr("内置")),
                                )
                            }),
                    )
                    // 还出现在哪些右键菜单里：「显示」只管新建终端的菜单，关着也照样在右键菜单里
                    .when(!preset.places.is_empty(), |name| {
                        let places: Vec<&str> =
                            preset.places.iter().map(|place| place.label()).collect();
                        name.child(
                            ui::clipped(
                                ("preset-places", index),
                                tf!("右键菜单：{places}", places = places.join(tr("、"))),
                            )
                            .pl(px(24.))
                            .text_xs()
                            .text_color(muted),
                        )
                    }),
            )
            .child(
                cmd_col(div()).child(
                    ui::clipped(("preset-command", index), preset.command.clone())
                        .text_xs()
                        .font_family(mono.clone()),
                ),
            )
            .child(
                cmd_col(div()).child(match preset.resume.is_empty() {
                    true => div()
                        .text_xs()
                        .text_color(muted)
                        .child("—")
                        .into_any_element(),
                    false => ui::clipped(("preset-resume", index), preset.resume.clone())
                        .text_xs()
                        .font_family(mono.clone())
                        .into_any_element(),
                }),
            )
            .child(
                div().w(px(36.)).flex_none().child(
                    Switch::new(("preset-shown", index))
                        .small()
                        .checked(preset.shown)
                        .disabled(!writable)
                        .tooltip(tr("在新建终端的菜单中显示"))
                        .on_click(move |on, _, cx| {
                            let (id, on) = (shown_id.clone(), *on);
                            edit(&shown_on, cx, move |list, _| {
                                if let Some(preset) = list.iter_mut().find(|p| p.id == id) {
                                    preset.shown = on;
                                }
                            });
                        }),
                ),
            )
            .child(
                h_flex()
                    .w(px(52.))
                    .flex_none()
                    .gap_1()
                    .child(
                        Button::new(("preset-edit", index))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Pencil)
                            .tooltip(tr("编辑"))
                            .disabled(!writable)
                            .on_click(move |_, window, cx| {
                                edit_dialog(edit_on.clone(), Some(edit_one.clone()), window, cx)
                            }),
                    )
                    .child(
                        Button::new(("preset-delete", index))
                            .ghost()
                            .xsmall()
                            .icon(IconName::Trash)
                            .tooltip(tr("删除"))
                            .disabled(!writable)
                            .on_click(move |_, _, cx| {
                                let id = delete_id.clone();
                                edit(&delete_on, cx, move |list, _| list.retain(|p| p.id != id));
                            }),
                    ),
            )
    });
    let missing = builtins()
        .into_iter()
        .any(|builtin| !presets.iter().any(|preset| preset.id == builtin.id));
    // 拖到底下这一行：排到最后（每一行的指示线都画在上边，拖到一行上是排到它前面）
    let count = presets.len();
    let (end_on, add_on, example_on, copy_on, restore_on) = (
        machine.clone(),
        machine.clone(),
        machine.clone(),
        machine.clone(),
        machine.clone(),
    );
    let copy_app = app.clone();
    let footer = h_flex()
        .id("preset-footer")
        .pt_2()
        .gap_2()
        .flex_wrap()
        .drag_over::<DragPreset>(|style, _, _, cx| {
            style.border_t_2().border_color(cx.theme().primary)
        })
        .on_drop(move |drag: &DragPreset, _, cx| move_preset(&end_on, drag.index, count, cx))
        .child(
            Button::new("preset-add")
                .small()
                .icon(IconName::Plus)
                .label(tr("添加预设…"))
                .disabled(!writable)
                .on_click(move |_, window, cx| edit_dialog(add_on.clone(), None, window, cx)),
        )
        // 不加悬停提示：提示出现在按钮下面，会盖住弹出的菜单
        .child(
            Button::new("preset-example")
                .small()
                .label(tr("添加示例"))
                .dropdown_caret(true)
                .disabled(!writable)
                .dropdown_menu(move |mut menu, _, _| {
                    for example in examples() {
                        let (name, host) = (example.name.clone(), example_on.clone());
                        menu = menu.item(
                            PopupMenuItem::new(name)
                                .on_click(move |_, _, cx| add(&host, example.clone(), cx)),
                        );
                    }
                    menu.separator().label(tr(
                        "示例显示在提交和文件的右键菜单中。$sha 为提交哈希，$file 为文件路径。",
                    ))
                }),
        )
        .child(
            Button::new("preset-copy")
                .small()
                .icon(IconName::Copy)
                .label(tr("从其他主机复制…"))
                .disabled(!writable || !has_sources)
                .on_click(move |_, window, cx| {
                    copy_dialog(copy_app.clone(), copy_on.clone(), window, cx)
                }),
        )
        .child(
            Button::new("preset-restore")
                .small()
                .label(tr("恢复内置预设"))
                .disabled(!missing || !writable)
                .on_click(move |_, _, cx| edit(&restore_on, cx, restore_builtins)),
        );
    v_flex()
        .w_full()
        .child(header)
        .children(rows)
        .child(footer)
        .child(div().pt_2().text_xs().text_color(muted).child(tr(
            "命令在仓库目录中运行，使用仓库所在主机的程序。程序退出后返回 shell。",
        )))
        .into_any_element()
}

/// 删掉的内置预设加回原来的位置（按内置的先后，插在前一个内置预设后面）。
fn restore_builtins(list: &mut Vec<Preset>, _: &mut String) {
    for (order, builtin) in builtins().into_iter().enumerate() {
        if list.iter().any(|preset| preset.id == builtin.id) {
            continue;
        }
        let earlier: Vec<String> = builtins()
            .into_iter()
            .take(order)
            .map(|preset| preset.id)
            .collect();
        let at = list
            .iter()
            .rposition(|preset| earlier.contains(&preset.id))
            .map_or(0, |ix| ix + 1);
        list.insert(at, builtin);
    }
}

/// 添加、编辑主机 `machine` 的预设的对话框：名称、命令、继续上次的对话、图标和颜色。
fn edit_dialog(machine: SharedString, existing: Option<Preset>, window: &mut Window, cx: &mut App) {
    ui::cancel_pending_tip(window, cx);
    let field = |value: &str, placeholder: &'static str, window: &mut Window, cx: &mut App| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        if !value.is_empty() {
            let value = value.to_string();
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        }
        input
    };
    let base = existing.clone().unwrap_or(Preset {
        id: String::new(),
        name: String::new(),
        command: String::new(),
        resume: String::new(),
        icon: "play".to_string(),
        hue: None,
        shown: true,
        places: Vec::new(),
        background: false,
    });
    let name = field(&base.name, tr("例如 开发服务器"), window, cx);
    let command = field(&base.command, tr("例如 npm run dev"), window, cx);
    let resume = field(&base.resume, tr("例如 claude -c"), window, cx);
    let icon_choice = Rc::new(RefCell::new(base.icon.clone()));
    let hue_choice = Rc::new(Cell::new(base.hue));
    // 出现在哪：新建终端的菜单，提交、分支、文件的右键菜单
    let shown_choice = Rc::new(Cell::new(base.shown));
    let places_choice = Rc::new(RefCell::new(base.places.clone()));
    let background_choice = Rc::new(Cell::new(base.background));
    let problem: Rc<RefCell<Option<SharedString>>> = Rc::default();
    let submit: Submit = {
        let (name, command, resume) = (name.clone(), command.clone(), resume.clone());
        let (icon_choice, hue_choice, problem) =
            (icon_choice.clone(), hue_choice.clone(), problem.clone());
        let (shown_choice, places_choice, background_choice) = (
            shown_choice.clone(),
            places_choice.clone(),
            background_choice.clone(),
        );
        Rc::new(move |window, cx| {
            let text =
                |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
            let preset = Preset {
                id: base.id.clone(),
                name: text(&name, cx),
                command: text(&command, cx),
                resume: text(&resume, cx),
                icon: icon_choice.borrow().clone(),
                hue: hue_choice.get(),
                shown: shown_choice.get(),
                places: places_choice.borrow().clone(),
                background: background_choice.get(),
            };
            let found = if preset.name.is_empty() {
                Some(tr("请填写名称"))
            } else if preset.command.is_empty() {
                Some(tr("请填写命令"))
            } else {
                None
            };
            if let Some(found) = found {
                *problem.borrow_mut() = Some(found.into());
                window.refresh();
                return;
            }
            window.close_dialog(cx);
            if preset.id.is_empty() {
                add(&machine, preset, cx);
            } else {
                edit(&machine, cx, move |list, _| {
                    if let Some(slot) = list.iter_mut().find(|p| p.id == preset.id) {
                        *slot = preset;
                    }
                });
            }
        })
    };
    let title: SharedString = match existing {
        Some(_) => tr("编辑预设").into(),
        None => tr("添加预设").into(),
    };
    let first_build = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first_build.replace(false) {
            name.focus_handle(cx).focus(window, cx);
        }
        let theme = cx.theme();
        let (muted, danger, primary, border) = (
            theme.muted_foreground,
            theme.danger,
            theme.primary,
            theme.border,
        );
        let label = |text: &'static str| div().text_sm().child(text);
        let chosen_icon = icon_choice.borrow().clone();
        let chosen_hue = hue_choice.get();
        let icons = LOGOS
            .iter()
            .map(|(logo, ..)| *logo)
            .chain(GLYPHS)
            .enumerate()
            .map(|(ix, choice)| {
                let on = choice == chosen_icon;
                let pick = icon_choice.clone();
                div()
                    .id(("preset-icon", ix))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(ui::RADIUS))
                    .border_1()
                    .border_color(if on { primary } else { border })
                    .cursor_pointer()
                    .child(
                        icon(choice)
                            .size_4()
                            .text_color(color(choice, chosen_hue, cx)),
                    )
                    .on_click(move |_, window, _| {
                        *pick.borrow_mut() = choice.to_string();
                        window.refresh();
                    })
            });
        let colors = std::iter::once(None)
            .chain((0..ui::HUES).map(Some))
            .map(|hue| {
                let on = hue == chosen_hue;
                let pick = hue_choice.clone();
                let swatch = match hue {
                    Some(hue) => ui::hue(hue, cx),
                    None => color(&chosen_icon, None, cx),
                };
                div()
                    .id(("preset-hue", hue.map_or(0, |hue| hue + 1)))
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .border_2()
                    .border_color(if on { primary } else { transparent_black() })
                    .cursor_pointer()
                    .child(div().size(px(14.)).rounded_full().bg(swatch))
                    .when(hue.is_none(), |el| el.tooltip(|window, cx| ui::tip(tr("默认颜色"), window, cx)))
                    .on_click(move |_, window, _| {
                        pick.set(hue);
                        window.refresh();
                    })
            });
        let mut body = v_flex()
            .gap_3()
            .child(v_flex().gap_1().child(label(tr("名称"))).child(Input::new(&name)))
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("命令")))
                    .child(Input::new(&command))
                    .child(div().text_xs().text_color(muted).child(tr(
                        "在仓库目录的 shell 中运行。例如 claude --model opus。",
                    ))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("继续上次的对话（可选）")))
                    .child(Input::new(&resume)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(label(tr("图标和颜色")))
                    .child(h_flex().gap_1().flex_wrap().children(icons))
                    .child(h_flex().gap_1().children(colors)),
            )
            .child({
                let shown = shown_choice.clone();
                let chosen = places_choice.borrow().clone();
                let places = Place::ALL.into_iter().enumerate().map(|(ix, place)| {
                    let pick = places_choice.clone();
                    Checkbox::new(("preset-place", ix))
                        .label(place.label())
                        .checked(chosen.contains(&place))
                        .on_click(move |on, window, _| {
                            let mut list = pick.borrow_mut();
                            list.retain(|have| *have != place);
                            if *on {
                                list.push(place);
                            }
                            window.refresh();
                        })
                });
                let background = background_choice.clone();
                v_flex()
                    .gap_2()
                    .child(label(tr("出现在")))
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .child(
                                Checkbox::new("preset-place-new")
                                    .label(tr("新建终端"))
                                    .checked(shown.get())
                                    .on_click(move |on, window, _| {
                                        shown.set(*on);
                                        window.refresh();
                                    }),
                            )
                            .children(places),
                    )
                    .child(div().text_xs().text_color(muted).child(tr(
                        "勾选项决定命令显示在哪些右键菜单中。用 $sha、$branch、$file、$repo、$remote 引用所选对象和仓库信息。",
                    )))
                    .when(!chosen.is_empty(), |d| {
                        d.child(
                            Checkbox::new("preset-background")
                                .label(tr("右键菜单命令在后台运行并显示输出"))
                                .checked(background.get())
                                .on_click(move |on, window, _| {
                                    background.set(*on);
                                    window.refresh();
                                }),
                        )
                    })
            });
        if let Some(found) = problem.borrow().clone() {
            body = body.child(div().text_sm().text_color(danger).child(found));
        }
        let (ok, enter) = (submit.clone(), submit.clone());
        dialog
            .title(title.clone())
            .w(px(520.))
            .on_ok(move |_, window, cx| {
                enter(window, cx);
                false
            })
            .child(body)
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(tr("保存"))
                            .on_click(move |_, window, cx| ok(window, cx)),
                    ),
            )
    });
}

/// 弹层、按钮上写的程序名：开成对话时内置的那几家写程序的名字（Kuai 驱动的会话不叫「Claude Code」），
/// 自己起了名字的照写。
pub fn program_name(preset: &Preset, chat: bool) -> String {
    let agent = ArgStyle::detect(&preset.command).and_then(Agent::of_style);
    let builtin = || {
        builtins()
            .iter()
            .any(|own| own.id == preset.id && own.name == preset.name)
    };
    match agent {
        Some(agent) if chat && builtin() => agent.label().to_string(),
        _ => preset.name.clone(),
    }
}

/// 模型能选的思考深度，最前面是「默认」（空的：用程序自己的设置，用户在程序里设过的照用）。
pub fn effort_levels(model: &Model) -> Vec<String> {
    let mut levels = model.efforts.clone();
    if !levels.is_empty() && !levels.iter().any(String::is_empty) {
        levels.insert(0, String::new());
    }
    levels
}

#[cfg(test)]
mod tests {
    // 不用 `super::*`：那样会把界面库的 `test` 宏也带进来，盖掉标准的 `#[test]`
    use fr_core::task::Shell;

    use super::{
        Compared, Preset, Start, Vars, builtins, compare, copy_into, drop_index, expand, logo,
        new_id, program_of, restore_builtins, upgrade_builtins,
    };

    #[test]
    fn 拖到一行上是排到它前面() {
        let moved = |from: usize, index: usize| {
            let mut list = vec!['A', 'B', 'C'];
            let item = list.remove(from);
            list.insert(drop_index(from, index).min(list.len()), item);
            list.into_iter().collect::<String>()
        };
        // 往下拖：A 拖到 C 上，排在 C 前面
        assert_eq!(moved(0, 2), "BAC");
        // 往上拖：C 拖到 A 上
        assert_eq!(moved(2, 0), "CAB");
        // 拖到底下那一行：排到最后
        assert_eq!(moved(0, 3), "BCA");
        assert_eq!(moved(1, 3), "ACB");
    }

    #[test]
    fn 程序名取命令的第一个词() {
        assert_eq!(program_of("npm run dev"), "npm");
        assert_eq!(program_of("codex --no-alt-screen"), "codex");
        assert_eq!(program_of("C:\\Tools\\Claude.exe -c"), "claude");
        assert_eq!(program_of("\"/opt/x y/agy\""), "agy");
        assert_eq!(program_of("  "), "");
        // npm 装的、自己写的脚本：和定时任务认工具一样去掉 .cmd、.ps1
        assert_eq!(program_of("C:\\npm\\claude.cmd --model x"), "claude");
        assert_eq!(program_of("\"D:\\my tools\\codex.ps1\""), "codex");
        // 前面设环境变量的：跳过赋值和 env，和 kuaid 认程序一样
        assert_eq!(
            program_of("CLAUDE_CONFIG_DIR=C:\\Users\\x\\.claude claude --model opus"),
            "claude"
        );
        assert_eq!(program_of("env CODEX_HOME=~/.codex-b codex"), "codex");
        assert_eq!(program_of("A=1"), "");
    }

    #[test]
    fn 内置的命令不用备用屏() {
        let all = builtins();
        let command = |id: &str| {
            let preset = all.iter().find(|p| p.id == id).unwrap();
            (preset.command.clone(), preset.resume.clone())
        };
        let (codex, codex_resume) = command("codex");
        assert!(codex.contains("--no-alt-screen") && codex_resume.contains("--no-alt-screen"));
        // OpenCode 例外：`opencode mini` 换不了模型，用完整的界面
        assert_eq!(
            command("opencode"),
            ("opencode".into(), "opencode -c".into())
        );
        // 内置的 id 不重复，图标都是各家的
        let mut ids: Vec<&str> = all.iter().map(|p| p.id.as_str()).collect();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        assert!(all.iter().all(|p| logo(&p.icon).is_some()));
    }

    #[test]
    fn 存着的内置预设旧命令_原样的换成现在的() {
        let old = |command: &str, resume: &str| Preset {
            command: command.into(),
            resume: resume.into(),
            ..builtins().into_iter().find(|p| p.id == "opencode").unwrap()
        };
        let mut list = vec![old("opencode mini", "opencode mini -c")];
        upgrade_builtins(&mut list);
        assert_eq!(
            (list[0].command.as_str(), list[0].resume.as_str()),
            ("opencode", "opencode -c")
        );
        // 自己改过的不动；别的预设的同样命令也不动
        let mut list = vec![old("opencode mini --model x/y", "opencode mini -c")];
        upgrade_builtins(&mut list);
        assert_eq!(
            (list[0].command.as_str(), list[0].resume.as_str()),
            ("opencode mini --model x/y", "opencode -c")
        );
        let mut mine = old("opencode mini", "");
        mine.id = "custom-1".into();
        let mut list = vec![mine];
        upgrade_builtins(&mut list);
        assert_eq!(list[0].command, "opencode mini");
    }

    #[test]
    fn 恢复内置预设_加回原来的位置() {
        let mut list = builtins();
        list.retain(|p| p.id != "codex" && p.id != "claude");
        list.push(Preset {
            id: "custom-1".into(),
            ..preset_of(Start::command("npm run dev"))
        });
        restore_builtins(&mut list, &mut String::new());
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["claude", "codex", "opencode", "agy", "custom-1"]);
    }

    #[test]
    fn 存的预设_没写的项取默认() {
        let preset: Preset =
            serde_json::from_str(r#"{"id":"custom-1","name":"dev","command":"npm run dev"}"#)
                .unwrap();
        assert!(preset.shown && preset.resume.is_empty() && preset.hue.is_none());
        // 显示、没有颜色的不写出来
        let text = serde_json::to_string(&preset).unwrap();
        assert!(!text.contains("shown") && !text.contains("hue") && !text.contains("resume"));
    }

    #[test]
    fn 新的预设编号不重复_不按序号起() {
        let mut list = builtins();
        let first = new_id(&list);
        assert!(first.starts_with("custom-") && first.len() == "custom-".len() + 6);
        list.push(Preset {
            id: first.clone(),
            ..builtins().remove(0)
        });
        assert_ne!(new_id(&list), first);
    }

    #[test]
    fn 从别的主机复制_有的替换_没有的加进来() {
        let preset = |id: &str, name: &str, command: &str| Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            ..builtins().remove(0)
        };
        let mut mine = vec![
            preset("claude", "Claude Code", "claude"),
            preset("custom-1", "开发服务器", "npm run dev"),
            preset("custom-2", "格式化", "cargo fmt"),
        ];
        // 一样的、不一样的、没有的
        assert_eq!(compare(&mine, &mine[0].clone()), Compared::Same);
        let theirs = preset("claude", "Claude Code", "claude --verbose");
        assert_eq!(compare(&mine, &theirs), Compared::Replace);
        assert_eq!(
            copy_into(&mut mine, theirs),
            Some(("claude".into(), "claude".into()))
        );
        assert_eq!(mine[0].command, "claude --verbose");
        // 名称一样、id 不一样：换成那边的，id 也用那边的
        let theirs = preset("custom-9", "开发服务器", "pnpm dev");
        assert_eq!(compare(&mine, &theirs), Compared::Replace);
        assert_eq!(
            copy_into(&mut mine, theirs),
            Some(("custom-1".into(), "custom-9".into()))
        );
        // 名称一样、内容也一样，只是 id 不一样：算相同
        assert_eq!(
            compare(&mine, &preset("custom-7", "格式化", "cargo fmt")),
            Compared::Same
        );
        // 没有的加在最后，id 留着那边的
        let theirs = preset("custom-5", "单元测试", "cargo test");
        assert_eq!(compare(&mine, &theirs), Compared::New);
        assert_eq!(copy_into(&mut mine, theirs), None);
        let ids: Vec<&str> = mine.iter().map(|preset| preset.id.as_str()).collect();
        assert_eq!(ids, ["claude", "custom-9", "custom-2", "custom-5"]);
    }

    fn preset_of(start: Start) -> Preset {
        Preset {
            id: String::new(),
            name: start.name,
            command: start.command,
            resume: String::new(),
            icon: start.icon,
            hue: start.hue,
            shown: true,
            places: Vec::new(),
            background: false,
        }
    }

    fn vars(branch: &str) -> Vars {
        Vars {
            branch: branch.to_string(),
            file: branch.to_string(),
            ..Default::default()
        }
    }

    const NASTY: [&str; 6] = [
        "a$(calc)b",
        "x`calc`y",
        "it's;rm -rf",
        "a\"b & c",
        "-rf",
        "100%done !x",
    ];

    #[test]
    fn 变量按_posix_引用_值里的符号不被执行() {
        let one = |command: &str, value: &str| expand(command, &vars(value), Shell::Posix).unwrap();
        assert_eq!(one("git switch $branch", "main"), "git switch main");
        assert_eq!(
            one("git switch $branch", "a$(calc)b"),
            "git switch 'a$(calc)b'"
        );
        assert_eq!(one("echo $file", "it's;x"), r"echo 'it'\''s;x'");
        // 已在引号里：按那种引号转义
        assert_eq!(
            one(r#"echo "$file""#, "a$(c)`d`\"e\\"),
            r#"echo "a\$(c)\`d\`\"e\\""#
        );
        assert_eq!(one("echo '$file'", "it's"), r"echo 'it'\''s'");
        // 开头是减号、空值也加引号；认不得的变量原样
        assert_eq!(one("rm $file", "-rf"), "rm '-rf'");
        assert_eq!(one("rm $file", ""), "rm ''");
        assert_eq!(one("echo $HOME $branch", "x"), "echo $HOME x");
        // 命令里反斜杠转义的引号不改变引号状态
        assert_eq!(one(r#"echo \" $file"#, "a b"), r#"echo \" 'a b'"#);
    }

    #[test]
    fn 变量按_powershell_引用_值里的符号不被执行() {
        let one =
            |command: &str, value: &str| expand(command, &vars(value), Shell::PowerShell).unwrap();
        assert_eq!(one("git switch $branch", "main"), "git switch main");
        // 单引号里 $() 不展开；值里的单引号写两遍，弯单引号一样
        assert_eq!(
            one("git switch $branch", "a$(calc)b"),
            "git switch 'a$(calc)b'"
        );
        assert_eq!(one("echo $file", "it's"), "echo 'it''s'");
        assert_eq!(one("echo $file", "a\u{2019}b"), "echo 'a\u{2019}\u{2019}b'");
        // 双引号里：反引号转义 $、反引号、直弯双引号
        assert_eq!(
            one(r#"echo "$file""#, "a$(c)`d`\"\u{201c}"),
            "echo \"a`$(c)``d```\"`\u{201c}\""
        );
        assert_eq!(one("echo '$file'", "it's"), "echo 'it''s'");
        assert_eq!(one("echo $file", "a,b"), "echo 'a,b'");
    }

    #[test]
    fn 变量按_cmd_引用_没法安全引用的拒绝() {
        let one = |command: &str, value: &str| expand(command, &vars(value), Shell::Cmd);
        assert_eq!(
            one("git switch $branch", "main").unwrap(),
            "git switch main"
        );
        assert_eq!(one("echo $file", "a b&c").unwrap(), "echo \"a b&c\"");
        assert_eq!(one(r#"echo "$file""#, "a&b").unwrap(), "echo \"a&b\"");
        for bad in ["a\"&calc", "%PATH%", "a\nb"] {
            assert!(one("echo $file", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn 值里的变量名不会被再展开() {
        // 值里写着 `$file`：当成普通文字，不是占位符
        let vars = Vars {
            branch: "$file".into(),
            file: "SECRET".into(),
            ..Default::default()
        };
        for shell in [Shell::Posix, Shell::PowerShell, Shell::Cmd] {
            let out = expand("echo $branch", &vars, shell).unwrap();
            assert!(!out.contains("SECRET"), "{shell:?}: {out}");
        }
    }

    #[test]
    fn 各种值在_posix_和_powershell_里都被单引号括起来() {
        for shell in [Shell::Posix, Shell::PowerShell] {
            for value in NASTY {
                let out = expand("echo $file", &vars(value), shell).unwrap();
                assert!(
                    out.starts_with("echo '") && out.ends_with('\''),
                    "{shell:?} {out}"
                );
            }
        }
    }
}
