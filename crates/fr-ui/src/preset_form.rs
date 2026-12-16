//! 「添加预设」「编辑预设」对话框里的表单（见 `presets.rs` 的 `edit_dialog`）。
//!
//! 除了名称、命令这些，还有「程序」和「配置目录」（[`Preset::program`]、[`Preset::home`]）：
//!
//! - 程序默认按命令认；认不出的包装脚本、别名可以指定。命令是主机上的脚本时问主机它运行的是哪家、
//!   设了哪个目录（`preset.inspect`），提示一行，点「采用」填进去。
//! - 配置目录只有程序表里写了变量的几家有（Claude Code、Codex）。下拉里列主机上已有的目录和登录的
//!   账号（`preset.homes`），输入框下面写现在这个目录的情况：登录的账号、未登录、还不存在、写法不对。
//! - 命令前面写了配置目录变量的（`CLAUDE_CONFIG_DIR=… claude`），离开命令框时移进「配置目录」。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::preset::{Place, Preset};
use fr_core::program::{Driver, Program};
use fr_core::programs::{Home, HomesAsk, Inspected, Login};
use fr_core::protocol::CAP_PRESET_PROGRAM;
use fr_core::task::PROGRAM_NONE;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::presets::{GLYPHS, color, icon};
use crate::ui;

/// 对话框里表单以外的高度：标题、按钮、上下留的边
const CHROME: f32 = 190.;

/// 停下不打字多久以后去问主机
const ASK_AFTER: Duration = Duration::from_millis(350);

/// 存：表单查过了，交出填好的预设。
pub(crate) type OnSave = Rc<dyn Fn(Preset, &mut Window, &mut App)>;

/// 配置目录现在的情况（输入框下面那一行）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeState {
    /// 写法不对：不是绝对路径，也不以 `~` 开头
    Bad,
    /// 还在问主机
    Checking,
    /// 目录还不存在
    Missing,
    LoggedIn {
        account: String,
        plan: String,
    },
    LoggedOut,
    /// 问不出来（主机没连着、太旧、程序没装）：不写
    Unknown,
}

/// 目录的写法比是不是同一个：分隔符不分正反，末尾的不算。
fn dir_key(dir: &str) -> String {
    dir.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string()
}

/// `homes`（主机上这家程序的配置目录）里 `typed` 填的那一个；空着是默认的。
pub(crate) fn home_of<'a>(homes: &'a [Home], typed: &str) -> Option<&'a Home> {
    match typed.trim().is_empty() {
        true => homes.iter().find(|home| home.default),
        false => (homes.iter()).find(|home| dir_key(&home.dir) == dir_key(typed)),
    }
}

/// 填的配置目录 `typed` 现在的情况；`homes` 是主机上读到的（None 是还没读到），`asking`：正在问主机。
pub(crate) fn home_state(homes: Option<&[Home]>, typed: &str, asking: bool) -> HomeState {
    if !fr_core::preset::home_ok(typed) {
        return HomeState::Bad;
    }
    match homes.and_then(|homes| home_of(homes, typed)) {
        None if asking => HomeState::Checking,
        None => HomeState::Unknown,
        Some(home) if !home.exists => HomeState::Missing,
        Some(home) => match home.login {
            Login::Yes => HomeState::LoggedIn {
                account: home.account.clone(),
                plan: home.plan.clone(),
            },
            Login::No => HomeState::LoggedOut,
            Login::Unknown => HomeState::Unknown,
        },
    }
}

/// 别的预设里和这个是同一个登录的（同一家程序、同一个配置目录）头一个的名称。`homes` 用来认默认目录
/// 写出来的样子（留空和写了默认目录是同一个）。
pub(crate) fn same_login(
    others: &[Preset],
    skip: &str,
    program: Program,
    typed: &str,
    homes: &[Home],
) -> Option<String> {
    let default = (homes.iter().find(|home| home.default)).map(|home| dir_key(&home.dir));
    let key = |home: &str| match home.trim().is_empty() {
        true => default.clone().unwrap_or_default(),
        false => dir_key(home),
    };
    let mine = key(typed);
    (others.iter())
        .filter(|preset| preset.id != skip && (preset.shown || !preset.places.is_empty()))
        .find(|preset| preset.program() == Some(program) && key(&preset.home) == mine)
        .map(|preset| preset.name.clone())
}

/// 命令前面写的这家程序的配置目录变量：返回去掉它的命令和它的值。没写是 None。
pub(crate) fn lift_home(command: &str) -> Option<(String, &'static str, String)> {
    let var = Program::of_command(command)?.config_env?;
    let (_, home) =
        (fr_core::task::command_env(command).into_iter().rev()).find(|(name, _)| name == var)?;
    Some((fr_core::task::without_env(command, &[var]), var, home))
}

pub(crate) struct PresetForm {
    app: Entity<AppState>,
    machine: SharedString,
    /// 改的是哪个（新加的 id 是空的）：存的时候留着它的 id
    base: Preset,
    name: Entity<InputState>,
    command: Entity<InputState>,
    home: Entity<InputState>,
    resume: Entity<InputState>,
    acp: Entity<InputState>,
    /// [`Preset::program`]：空着按命令认
    program: String,
    icon: String,
    /// 自己挑过图标：不再跟着程序换
    icon_set: bool,
    hue: Option<usize>,
    shown: bool,
    places: Vec<Place>,
    background: bool,
    problem: Option<SharedString>,
    /// 刚把命令前面的哪个变量移进了「配置目录」
    moved: Option<&'static str>,
    /// 主机上各家程序的配置目录（读到的）
    homes: HashMap<&'static str, Vec<Home>>,
    asking_homes: Option<Task<()>>,
    /// 问过主机的命令和它读出来的（包装脚本运行的程序、设的目录）
    inspected: Option<(String, Inspected)>,
    inspecting: Option<Task<()>>,
    /// 上一次画的时候是哪家：换了就问主机它的配置目录
    seen: Option<Option<Program>>,
    /// 「配置目录」里填的是哪个变量的：换成变量不一样的程序，原来填的不再适用
    home_var: Option<&'static str>,
    /// 现在三个输入框的占位文字（继续、ACP、配置目录）：变了才换，换一次输入框重画一次
    hints: [SharedString; 3],
    on_save: OnSave,
    _subscriptions: Vec<Subscription>,
}

impl PresetForm {
    pub(crate) fn new(
        app: Entity<AppState>,
        machine: SharedString,
        base: Preset,
        on_save: OnSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = |value: &str, placeholder: &'static str, window: &mut Window, cx: &mut App| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            if !value.is_empty() {
                let value = value.to_string();
                input.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            input
        };
        let name = field(&base.name, tr("例如 开发服务器"), window, cx);
        let command = field(&base.command, tr("例如 npm run dev"), window, cx);
        let home = field(&base.home, "", window, cx);
        let resume = field(&base.resume, "", window, cx);
        let acp = field(&base.acp, "", window, cx);
        let subscriptions = vec![
            cx.subscribe_in(
                &command,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::Change => {
                            this.moved = None;
                            this.problem = None;
                            this.inspect_soon(cx);
                        }
                        InputEvent::Blur => this.lift(window, cx),
                        _ => {}
                    }
                    cx.notify();
                },
            ),
            cx.subscribe_in(&home, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    this.ask_homes_soon(cx);
                    cx.notify();
                }
            }),
            cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify();
                }
            }),
        ];
        let auto = Self::icon_for(base.program());
        let home_var = base.program().and_then(|program| program.config_env);
        let mut form = Self {
            app,
            machine,
            icon_set: !base.id.is_empty() && base.icon != auto,
            program: base.program.clone(),
            icon: base.icon.clone(),
            hue: base.hue,
            shown: base.shown,
            places: base.places.clone(),
            background: base.background,
            base,
            name,
            command,
            home,
            resume,
            acp,
            problem: None,
            moved: None,
            homes: HashMap::new(),
            asking_homes: None,
            inspected: None,
            inspecting: None,
            seen: None,
            home_var,
            hints: Default::default(),
            on_save,
            _subscriptions: subscriptions,
        };
        form.inspect_soon(cx);
        form
    }

    /// 「名称」输入框：对话框打开时焦点放在它上面。
    pub(crate) fn name_input(&self) -> Entity<InputState> {
        self.name.clone()
    }

    fn text(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    /// 没挑过图标时用的：程序的图标，哪家都不是用三角。
    fn icon_for(program: Option<Program>) -> String {
        (program.and_then(|program| program.spec().logo))
            .unwrap_or("play")
            .to_string()
    }

    /// 现在填的这些算哪家程序。
    fn program_now(&self, cx: &App) -> Option<Program> {
        self.draft(cx).program()
    }

    /// 现在填的预设（没查过）。
    fn draft(&self, cx: &App) -> Preset {
        let mut preset = Preset {
            id: self.base.id.clone(),
            name: Self::text(&self.name, cx),
            command: Self::text(&self.command, cx),
            resume: Self::text(&self.resume, cx),
            acp: Self::text(&self.acp, cx),
            icon: self.icon.clone(),
            hue: self.hue,
            shown: self.shown,
            places: self.places.clone(),
            background: self.background,
            program: self.program.clone(),
            home: Self::text(&self.home, cx),
        };
        // 这家没有配置目录的变量：不存
        if preset
            .program()
            .and_then(|program| program.config_env)
            .is_none()
        {
            preset.home.clear();
        }
        preset
    }

    fn conn(&self, cx: &App) -> Option<std::sync::Arc<fr_channel::Connection>> {
        (self.app.read(cx).live_conn(&self.machine)).filter(|conn| conn.can(CAP_PRESET_PROGRAM))
    }

    /// 命令前面写的配置目录变量移进「配置目录」（离开命令框时）。
    fn lift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let command = Self::text(&self.command, cx);
        let Some((rest, var, home)) = lift_home(&command) else {
            return;
        };
        (self.command).update(cx, |state, cx| state.set_value(rest, window, cx));
        (self.home).update(cx, |state, cx| state.set_value(home, window, cx));
        self.moved = Some(var);
        self.home_var = Some(var);
        self.ask_homes_soon(cx);
        cx.notify();
    }

    /// 命令认不出是哪家：停下不打字一会儿以后问主机它是不是脚本、运行的是哪家。
    fn inspect_soon(&mut self, cx: &mut Context<Self>) {
        let command = Self::text(&self.command, cx);
        self.inspecting = None;
        if command.is_empty()
            || Program::of_command(&command).is_some()
            || (self.inspected.as_ref()).is_some_and(|(asked, _)| *asked == command)
        {
            return;
        }
        let Some(conn) = self.conn(cx) else {
            return;
        };
        self.inspecting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ASK_AFTER).await;
            let found = conn.preset_inspect(&command).await.unwrap_or_default();
            this.update(cx, |this, cx| {
                this.inspected = Some((command, found));
                cx.notify();
            })
            .ok();
        }));
    }

    /// 包装脚本里读出来的、现在该提示的：命令没改过、还按命令认、读出了程序。
    fn suggestion(&self, cx: &App) -> Option<&Inspected> {
        let (asked, found) = self.inspected.as_ref()?;
        let shown = self.program.is_empty()
            && *asked == Self::text(&self.command, cx)
            && found.program.is_some();
        shown.then_some(found)
    }

    /// 点「采用」：照脚本里读出来的填程序和配置目录。
    fn adopt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.suggestion(cx).cloned() else {
            return;
        };
        let Some(program) = found.program else {
            return;
        };
        self.program = program.id.to_string();
        (self.home).update(cx, |state, cx| state.set_value(found.home, window, cx));
        self.home_var = program.config_env;
        self.ask_homes_soon(cx);
        cx.notify();
    }

    /// 这家程序在主机上的配置目录还没读到、填的目录不在读到的里面：停下不打字一会儿以后问主机。
    fn ask_homes_soon(&mut self, cx: &mut Context<Self>) {
        self.asking_homes = None;
        let Some(program) = (self.program_now(cx)).filter(|program| program.config_env.is_some())
        else {
            return;
        };
        let typed = Self::text(&self.home, cx);
        if !fr_core::preset::home_ok(&typed) {
            return;
        }
        let known = self.homes.get(program.id);
        if known.is_some_and(|homes| home_of(homes, &typed).is_some()) {
            return;
        }
        let Some(conn) = self.conn(cx) else {
            return;
        };
        // 头一次马上问；打着字的等停下来
        let wait = known.map(|_| ASK_AFTER);
        self.asking_homes = Some(cx.spawn(async move |this, cx| {
            if let Some(wait) = wait {
                cx.background_executor().timer(wait).await;
            }
            let ask = HomesAsk {
                program,
                home: typed,
                refresh: false,
            };
            let found = conn.preset_homes(&ask).await;
            this.update(cx, |this, cx| {
                this.asking_homes = None;
                if let Ok(found) = found {
                    this.homes.insert(program.id, found.items);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 点「保存」、按 Enter：查一遍，没问题就交出去。
    pub(crate) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 焦点还在命令框里：前面写的配置目录先移过去
        self.lift(window, cx);
        let preset = self.draft(cx);
        let found = if preset.name.is_empty() {
            Some(tr("请填写名称"))
        } else if preset.command.is_empty() {
            Some(tr("请填写命令"))
        } else if !fr_core::preset::home_ok(&preset.home) {
            Some(tr("配置目录须为绝对路径，或以 ~ 开头。"))
        } else {
            None
        };
        if let Some(found) = found {
            self.problem = Some(found.into());
            cx.notify();
            return;
        }
        (self.on_save.clone())(preset, window, cx);
    }

    /// 「程序」那一格：现在算哪家、是不是按命令认的，点开选。
    fn render_program(&self, program: Option<Program>, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let name: SharedString = match program {
            Some(program) => program.name.into(),
            None => tr("无").into(),
        };
        let logo = Self::icon_for(program);
        let (form, chosen) = (cx.entity().downgrade(), self.program.clone());
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let item = |label: SharedString, value: &'static str| {
                let form = form.clone();
                PopupMenuItem::new(label)
                    .checked(chosen == value)
                    .on_click(move |_, _, cx| {
                        form.update(cx, |form, cx| {
                            form.program = value.to_string();
                            form.problem = None;
                            form.inspect_soon(cx);
                            cx.notify();
                        })
                        .ok();
                    })
            };
            menu = menu.item(item(tr("按命令识别").into(), "")).separator();
            for program in Program::all().filter(|program| program.preset.is_some()) {
                menu = menu.item(item(program.name.into(), program.id));
            }
            menu.separator()
                .item(item(tr("无 · 仅运行命令").into(), PROGRAM_NONE))
        };
        v_flex()
            .w(px(210.))
            .flex_none()
            .gap_1()
            .child(div().text_sm().child(tr("程序")))
            .child(
                Button::new("preset-program")
                    .icon(icon(&logo).text_color(color(&logo, None, cx)))
                    .label(name)
                    .dropdown_caret(true)
                    .dropdown_menu(menu),
            )
            .child(div().text_xs().text_color(muted).child(
                match (self.program.is_empty(), program.is_some()) {
                    (true, _) => tr("按命令识别"),
                    (false, true) => tr("用于对话、模型和额度"),
                    (false, false) => tr("仅运行命令"),
                },
            ))
    }

    /// 「配置目录」那一格：输入框、列主机上已有目录的下拉、现在这个目录的情况。
    fn render_home(&self, program: Program, var: &'static str, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, success, warning, danger, mono) = (
            theme.muted_foreground,
            theme.success,
            theme.warning,
            theme.danger,
            theme.mono_font_family.clone(),
        );
        let typed = Self::text(&self.home, cx);
        let homes = self.homes.get(program.id);
        let asking = self.asking_homes.is_some();
        let state = home_state(homes.map(Vec::as_slice), &typed, asking);
        let same = homes.and_then(|homes| {
            let others = crate::presets::all(&self.machine, cx);
            same_login(&others, &self.base.id, program, &typed, homes)
        });
        let status: AnyElement = match state {
            HomeState::Bad => div()
                .text_color(danger)
                .child(tr("配置目录须为绝对路径，或以 ~ 开头。"))
                .into_any_element(),
            HomeState::Checking => div().child(tr("正在检查…")).into_any_element(),
            HomeState::Missing => div()
                .child(tr("目录不存在，首次运行时创建。"))
                .into_any_element(),
            HomeState::LoggedOut => div()
                .text_color(warning)
                .child(tr("未登录"))
                .into_any_element(),
            HomeState::LoggedIn { account, plan } => {
                let mut parts = vec![tr("已登录").to_string()];
                parts.extend([account, plan].into_iter().filter(|part| !part.is_empty()));
                let mut text = parts.join(" · ").replacen(" · ", " ", 1);
                if let Some(name) = same {
                    text.push_str(" · ");
                    text.push_str(&tf!("与「{name}」同一登录", name = name));
                }
                h_flex()
                    .gap_1()
                    .child(ui::icon(IconName::Check).size(px(13.)).text_color(success))
                    .child(ui::clipped("preset-home-state", text))
                    .into_any_element()
            }
            HomeState::Unknown => div().into_any_element(),
        };
        // 下拉：主机上已有的目录，默认的在最前
        let listed: Vec<Home> = homes.cloned().unwrap_or_default();
        let (form, current) = (cx.entity().downgrade(), dir_key(&typed));
        let has_list = !listed.is_empty();
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            for home in &listed {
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
                // 默认的目录留空：以后程序换了默认位置也跟着
                let value = match home.default {
                    true => String::new(),
                    false => home.dir.clone(),
                };
                let on = match home.default {
                    true => current.is_empty() || current == dir_key(&home.dir),
                    false => current == dir_key(&home.dir),
                };
                let form = form.clone();
                menu = menu.item(PopupMenuItem::new(parts.join(" · ")).checked(on).on_click(
                    move |_, window, cx| {
                        let value = value.clone();
                        form.update(cx, |form, cx| {
                            (form.home).update(cx, |state, cx| state.set_value(value, window, cx));
                            form.problem = None;
                            form.ask_homes_soon(cx);
                            cx.notify();
                        })
                        .ok();
                    },
                ));
            }
            menu
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(div().text_sm().child(tr("配置目录")))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .font_family(mono)
                            .child(var),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.home)))
                    .when(has_list, |row| {
                        row.child(
                            Button::new("preset-home-list")
                                .ghost()
                                .icon(IconName::ChevronDown)
                                .tooltip(tr("此主机上的配置目录"))
                                .dropdown_menu(menu),
                        )
                    }),
            )
            .child(
                div()
                    .min_h(px(18.))
                    .text_xs()
                    .text_color(muted)
                    .child(status),
            )
    }
}

impl Render for PresetForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let program = self.program_now(cx);
        // 换成配置目录变量不一样的程序：原来填的不再适用（命令打到一半认不出程序时不动）
        if let Some(var) = program.and_then(|program| program.config_env) {
            if self.home_var.is_some_and(|before| before != var)
                && !Self::text(&self.home, cx).is_empty()
            {
                (self.home).update(cx, |state, cx| state.set_value("", window, cx));
            }
            self.home_var = Some(var);
        }
        if self.seen != Some(program) {
            self.seen = Some(program);
            self.ask_homes_soon(cx);
        }
        if !self.icon_set {
            self.icon = Self::icon_for(program);
        }
        // 占位文字跟着命令、程序
        let draft = self.draft(cx);
        let derived = Preset {
            resume: String::new(),
            ..draft.clone()
        }
        .resume_command();
        let resume_hint: SharedString = match derived {
            Some(command) => tf!("留空使用 {command}", command = command).into(),
            None => tr("例如 claude -c").into(),
        };
        // 程序表里走 ACP 的：留空照表拼
        let acp_default = (program.and_then(Program::driver) == Some(Driver::Acp)).then(|| {
            Preset {
                acp: String::new(),
                ..draft.clone()
            }
            .chat_command()
        });
        let acp_hint: SharedString = match &acp_default {
            Some(command) => tf!("留空使用 {command}", command = command.as_str()).into(),
            None => tr("例如 qwen --acp").into(),
        };
        // 有自己的对话驱动的几家（Claude Code、Codex、OpenCode、Antigravity CLI）用不上 ACP 命令
        let takes_acp = matches!(program.and_then(Program::driver), None | Some(Driver::Acp));
        let home_hint: SharedString = match program.and_then(|program| program.config_dir) {
            Some(dir) => tf!("留空使用 {dir}", dir = format!("~/{dir}")).into(),
            None => SharedString::default(),
        };
        let hints = [resume_hint, acp_hint, home_hint];
        let inputs = [&self.resume, &self.acp, &self.home];
        for ((input, hint), had) in inputs.into_iter().zip(&hints).zip(&self.hints) {
            if hint != had {
                let hint = hint.clone();
                input.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
            }
        }
        self.hints = hints;

        let theme = cx.theme();
        let (muted, danger, primary, border) = (
            theme.muted_foreground,
            theme.danger,
            theme.primary,
            theme.border,
        );
        let label = |text: &'static str| div().text_sm().child(text);
        let hint = |text: SharedString| div().text_xs().text_color(muted).child(text);
        // 命令下面：一句说明，或刚把前面的变量移走了
        let command_hint: SharedString = match self.moved {
            Some(var) => tf!("已将 {var} 移入「配置目录」。", var = var).into(),
            None => tr("在仓库目录中运行。").into(),
        };
        let suggestion = self.suggestion(cx).cloned().and_then(|found| {
            let program = found.program?;
            let text = match (program.config_env, found.home.is_empty()) {
                (Some(var), false) => tf!(
                    "{file} 运行 {program}，设置 {var}={home}",
                    file = found.file.as_str(),
                    program = program.name,
                    var = var,
                    home = found.home.as_str()
                ),
                _ => tf!(
                    "{file} 运行 {program}",
                    file = found.file.as_str(),
                    program = program.name
                ),
            };
            Some(
                h_flex()
                    .mt_1()
                    .px_3()
                    .py_1p5()
                    .gap_3()
                    .rounded(px(ui::RADIUS))
                    .border_1()
                    .border_color(primary.opacity(0.4))
                    .bg(primary.opacity(0.12))
                    .text_sm()
                    .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                    .child(
                        Button::new("preset-adopt")
                            .small()
                            .label(tr("采用"))
                            .on_click(cx.listener(|this, _, window, cx| this.adopt(window, cx))),
                    ),
            )
        });
        let home = (program.and_then(|program| Some((program, program.config_env?))))
            .map(|(program, var)| self.render_home(program, var, cx));
        let program_cell = self.render_program(program, cx);

        let chosen_icon = self.icon.clone();
        let chosen_hue = self.hue;
        let logos = Program::all().filter_map(|program| program.spec().logo);
        let mut choices: Vec<&'static str> = Vec::new();
        for choice in logos.chain(GLYPHS) {
            if !choices.contains(&choice) {
                choices.push(choice);
            }
        }
        let icons = choices.into_iter().enumerate().map(|(ix, choice)| {
            let on = choice == chosen_icon;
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.icon = choice.to_string();
                    this.icon_set = true;
                    cx.notify();
                }))
        });
        let colors = std::iter::once(None)
            .chain((0..ui::HUES).map(Some))
            .map(|hue| {
                let on = hue == chosen_hue;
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
                    .when(hue.is_none(), |el| {
                        el.tooltip(|window, cx| ui::tip(tr("默认颜色"), window, cx))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hue = hue;
                        cx.notify();
                    }))
            });
        let places = Place::ALL.into_iter().enumerate().map(|(ix, place)| {
            Checkbox::new(("preset-place", ix))
                .label(place.label())
                .checked(self.places.contains(&place))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.places.retain(|have| *have != place);
                    if *on {
                        this.places.push(place);
                    }
                    cx.notify();
                }))
        });
        // 窗口矮时内容比对话框高：留出标题和按钮的位置，里面滚动
        let room = (window.viewport_size().height - px(CHROME)).max(px(240.));
        v_flex()
            .id("preset-form")
            .max_h(room)
            .overflow_y_scroll()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("名称")))
                    .child(Input::new(&self.name)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("命令")))
                    .child(Input::new(&self.command))
                    .child(hint(command_hint))
                    .children(suggestion),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(program_cell)
                    .children(home),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("继续上次的对话（可选）")))
                    .child(Input::new(&self.resume)),
            )
            .when(takes_acp, |body| {
                body.child(
                    v_flex()
                        .gap_1()
                        .child(label(tr("ACP 命令（可选）")))
                        .child(Input::new(&self.acp))
                        .child(hint(tr("以对话会话打开时运行。").into())),
                )
            })
            .child(
                v_flex()
                    .gap_2()
                    .child(label(tr("图标和颜色")))
                    .child(h_flex().gap_1().flex_wrap().children(icons))
                    .child(h_flex().gap_1().children(colors)),
            )
            .child(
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
                                    .checked(self.shown)
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        this.shown = *on;
                                        cx.notify();
                                    })),
                            )
                            .children(places),
                    )
                    .child(hint(
                        tr("可用变量：$sha、$branch、$file、$repo、$remote").into(),
                    ))
                    .when(!self.places.is_empty(), |d| {
                        d.child(
                            Checkbox::new("preset-background")
                                .label(tr("右键菜单命令在后台运行并显示输出"))
                                .checked(self.background)
                                .on_click(cx.listener(|this, on: &bool, _, cx| {
                                    this.background = *on;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .children(
                (self.problem.clone()).map(|found| div().text_sm().text_color(danger).child(found)),
            )
    }
}

#[cfg(test)]
mod tests {
    // 不用 `super::*`：那样会把界面库的 `test` 宏也带进来，盖掉标准的 `#[test]`
    use super::{Home, HomeState, Login, Program, home_state, lift_home, same_login};

    fn home(dir: &str, default: bool, exists: bool, login: Login, account: &str) -> Home {
        Home {
            dir: dir.into(),
            default,
            exists,
            login,
            account: account.into(),
            plan: "Max 5x".into(),
            presets: Vec::new(),
        }
    }

    #[test]
    fn 配置目录的情况_留空是默认的_写法不分正反斜杠() {
        let homes = [
            home("~/.claude", true, true, Login::Yes, "main@example.com"),
            home("~/.claude-work", false, true, Login::No, ""),
            home("~/.claude-new", false, false, Login::Unknown, ""),
        ];
        let state = |typed: &str| home_state(Some(&homes), typed, true);
        assert!(
            matches!(state(""), HomeState::LoggedIn { account, .. } if account == "main@example.com")
        );
        assert!(matches!(state(" ~/.claude/ "), HomeState::LoggedIn { .. }));
        assert_eq!(state(r"~\.claude-work"), HomeState::LoggedOut);
        assert_eq!(state("~/.claude-new"), HomeState::Missing);
        assert_eq!(state("rel/dir"), HomeState::Bad);
        // 不在读到的里面：能问的在问，不能问的不写
        assert_eq!(state("~/.claude-other"), HomeState::Checking);
        assert_eq!(
            home_state(Some(&homes), "~/.claude-other", false),
            HomeState::Unknown
        );
        assert_eq!(home_state(None, "", true), HomeState::Checking);
        assert_eq!(home_state(None, "", false), HomeState::Unknown);
    }

    #[test]
    fn 同一家程序同一个目录是同一个登录() {
        let homes = [home("~/.claude", true, true, Login::Yes, "")];
        let mut main = fr_core::preset::builtin_of("claude").unwrap();
        let mut second = main.clone();
        (second.id, second.name) = ("custom-1".into(), "Claude Work".into());
        second.home = "~/.claude-work".into();
        let others = [main.clone(), second];
        let same =
            |skip: &str, typed: &str| same_login(&others, skip, Program::CLAUDE, typed, &homes);
        assert_eq!(same("custom-9", "").as_deref(), Some("Claude Code"));
        assert_eq!(
            same("custom-9", "~/.claude/").as_deref(),
            Some("Claude Code")
        );
        assert_eq!(
            same("custom-9", r"~\.claude-work").as_deref(),
            Some("Claude Work")
        );
        assert_eq!(same("custom-1", "~/.claude-work"), None, "自己不算");
        assert_eq!(same("custom-9", "~/.claude-x"), None);
        assert_eq!(same_login(&others, "", Program::CODEX, "", &homes), None);
        // 关着的预设不算
        main.shown = false;
        assert_eq!(same_login(&[main], "x", Program::CLAUDE, "", &homes), None);
    }

    #[test]
    fn 命令前面的配置目录变量移进配置目录() {
        assert_eq!(
            lift_home("CLAUDE_CONFIG_DIR=~/.claude-work claude --verbose"),
            Some((
                "claude --verbose".into(),
                "CLAUDE_CONFIG_DIR",
                "~/.claude-work".into()
            ))
        );
        assert_eq!(
            lift_home(r#"env A=1 CODEX_HOME="~/my codex" codex"#),
            Some(("env A=1 codex".into(), "CODEX_HOME", "~/my codex".into()))
        );
        // 别的变量、别家的变量、认不出的程序不动
        assert_eq!(lift_home("FOO=1 claude"), None);
        assert_eq!(lift_home("CODEX_HOME=~/x claude"), None);
        assert_eq!(lift_home("CLAUDE_CONFIG_DIR=~/x npm run dev"), None);
        assert_eq!(lift_home("claude"), None);
    }
}
