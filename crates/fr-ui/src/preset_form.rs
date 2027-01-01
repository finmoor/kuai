//! 「添加预设」「编辑预设」对话框里的表单（见 `presets.rs` 的 `edit_dialog`）。
//!
//! 除了名称、命令这些，还有「程序」和「配置目录」（[`Preset::program`]、[`Preset::home`]）：
//!
//! - 程序默认按命令认；认不出的包装脚本、别名可以指定。命令是主机上的脚本时问主机它运行的是哪家、
//!   设了哪个目录（`preset.inspect`），提示一行，点「采用」填进去。
//! - 配置目录只有程序表里写了变量的几家有（Claude Code、Codex）。下拉里列主机上已有的目录和登录的
//!   账号（`preset.homes`），输入框下面写现在这个目录的情况：登录的账号、未登录、还不存在、写法不对。
//! - 运行环境（插件带来的，主机上有才有）选了就跟着预设走；命令放不进去的写原因、不能保存。
//! - 命令前面写了配置目录变量的（`CLAUDE_CONFIG_DIR=… claude`），离开命令框时移进「配置目录」。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use fr_core::i18n::{tr, trc};
use fr_core::preset::{Place, Preset};
use fr_core::program::Program;
use fr_core::programs::{Home, HomesAsk, Inspected, Login};
use fr_core::protocol::CAP_PRESET_PROGRAM;
use fr_core::span::Span;
use fr_core::task::PROGRAM_NONE;
use fr_core::tf;
use fr_front::runner::{Runs, Spot, reach};
use fr_front::task_edit::Filling;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::plugin_form::Layout;
use crate::presets::color;
use crate::runner::{self, RunnerEvent, RunnerField};
use crate::ui::Faces as _;
use crate::{leave, ui};
use fr_core::preset_edit::{
    GLYPHS, HomeState, dir_key, home_of, home_state, icon_for, lift_home, same_login,
};

/// 对话框里表单以外的高度：标题、按钮、上下留的边
const CHROME: f32 = 190.;

/// 停下不打字多久以后去问主机
const ASK_AFTER: Duration = Duration::from_millis(350);

/// 存：表单查过了，交出填好的预设。
/// 存到主机上；没成的回原因。
pub(crate) type OnSave = Rc<dyn Fn(Preset, &mut App) -> Task<Result<(), String>>>;

pub(crate) struct PresetForm {
    app: Entity<AppState>,
    machine: SharedString,
    /// 改的是哪个（新加的 id 是空的）：存的时候留着它的 id
    base: Preset,
    name: Entity<InputState>,
    command: Entity<InputState>,
    home: Entity<InputState>,
    resume: Entity<InputState>,
    runner: Entity<RunnerField>,
    /// [`Preset::program`]：空着按命令认
    program: String,
    icon: String,
    /// 自己挑过图标：不再跟着程序换
    icon_set: bool,
    hue: Option<usize>,
    /// 用在哪几台主机上
    span: Span,
    places: Vec<Place>,
    menu_only: bool,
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
    /// 现在两个输入框的占位文字（继续、配置目录）：变了才换，换一次输入框重画一次
    hints: [SharedString; 2],
    on_save: OnSave,
    saving: bool,
    /// 打开时的样子
    start: Option<(Preset, Option<Filling>)>,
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
        let runner = {
            let now = base.runner.as_ref().map(Filling::from);
            let app = app.clone();
            cx.new(|cx| RunnerField::new(app, &machine, Layout::Stack, now, cx).lead())
        };
        let subscriptions = vec![
            cx.subscribe_in(&runner, window, |this, _, event, window, cx| match event {
                RunnerEvent::Edited => {
                    this.problem = None;
                    cx.notify();
                }
                RunnerEvent::Entered => this.submit(window, cx),
                RunnerEvent::Install(plugin) => {
                    let (host, plugin) = (this.machine.clone(), plugin.clone());
                    leave::go(this.filling(cx), window, cx, move |window, cx| {
                        window.close_dialog(cx);
                        crate::hooks::plugin_intro(&host, &plugin, window, cx);
                    });
                }
            }),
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
        let auto = icon_for(base.program());
        let home_var = base.program().and_then(|program| program.config_env);
        let mut form = Self {
            app,
            machine,
            icon_set: !base.id.is_empty() && base.icon != auto,
            program: base.program.clone(),
            icon: base.icon.clone(),
            hue: base.hue,
            span: base.span.clone(),
            places: base.places.clone(),
            menu_only: base.aside(),
            background: base.background,
            base,
            name,
            command,
            home,
            resume,
            runner,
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
            saving: false,
            start: None,
            _subscriptions: subscriptions,
        };
        form.start = Some(form.shape(cx));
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
            icon: self.icon.clone(),
            hue: self.hue,
            shown: true,
            lack: None,
            span: self.span.clone(),
            places: self.places.clone(),
            menu_only: self.menu_only,
            background: self.background,
            program: self.program.clone(),
            home: Self::text(&self.home, cx),
            runner: self.base.runner.clone(),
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

    /// 现在填着的，和打开时比（图标跟着程序换的不算）。
    fn shape(&self, cx: &App) -> (Preset, Option<Filling>) {
        let mut draft = self.draft(cx);
        if !self.icon_set {
            draft.icon.clear();
        }
        (draft, self.runner.read(cx).now().cloned())
    }

    /// 填到哪了，见 [`leave::Leave`]。
    pub(crate) fn filling(&self, cx: &App) -> leave::Filling {
        leave::Filling {
            changed: self.start.as_ref() != Some(&self.shape(cx)),
            saving: self.saving,
        }
    }

    /// 「运行环境」跟上现在填的命令。
    fn sync_runner(&self, draft: &Preset, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let side = runner::on_host(app, &self.machine);
        let resume = draft.run_resume(app.machine_id(&self.machine));
        let (line, resume) = (draft.run(), resume.unwrap_or_default());
        let runs = match draft.background {
            true => Runs::Background,
            // 还没写命令：先不说写得对不对
            false if draft.command.is_empty() => Runs::Any,
            false => Runs::Command {
                line: &line,
                resume: &resume,
            },
        };
        let windows = side.windows;
        let seen = reach(Spot::Any, draft.program(), &draft.home, &side.home, windows);
        self.runner.update(cx, |runner, cx| {
            let look = (side.runners).look(runner.now(), None, &runs, &seen, windows);
            runner.sync(look, window, cx)
        });
    }

    /// 命令放不进选着的运行环境：为什么。这时不能保存。
    pub(crate) fn refused(&self, cx: &App) -> Option<SharedString> {
        let problem = &self.runner.read(cx).look().problem;
        (!problem.is_empty()).then(|| problem.clone().into())
    }

    /// 没填好的写在哪：对话框底下、按钮的上面，不跟着滚。
    pub(crate) fn render_problem(&self, cx: &App) -> Option<AnyElement> {
        let found = self.problem.clone()?;
        Some(
            div()
                .id("preset-problem")
                .test_support()
                .aria_label(found.clone())
                .text_sm()
                .text_color(cx.theme().danger)
                .child(found)
                .into_any_element(),
        )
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
        if self.saving {
            return;
        }
        // 焦点还在命令框里：前面写的配置目录先移过去
        self.lift(window, cx);
        let mut preset = self.draft(cx);
        self.sync_runner(&preset, window, cx);
        if self.refused(cx).is_some() {
            return;
        }
        if !self.runner.read(cx).look().missing.is_empty() {
            (self.runner).update(cx, |runner, cx| runner.complain(window, cx));
            if let Some(at) = self.runner.read(cx).missing_focus(cx) {
                at.focus(window, cx);
            }
            return;
        }
        let side = runner::on_host(self.app.read(cx), &self.machine);
        let picked = side.runners.pick(self.runner.read(cx).now(), None);
        let found = if preset.name.is_empty() {
            Some(tr("请填写名称"))
        } else if preset.command.is_empty() {
            Some(tr("请填写命令"))
        } else if !fr_core::preset::home_ok(&preset.home) {
            Some(tr("配置目录须为绝对路径，或以 ~ 开头。"))
        } else {
            None
        };
        let found = (found.map(str::to_string)).or(picked.as_ref().err().cloned());
        if let Some(found) = found {
            self.problem = Some(found.into());
            cx.notify();
            return;
        }
        preset.runner = picked.unwrap_or_default();
        self.saving = true;
        cx.notify();
        let asking = (self.on_save.clone())(preset, cx);
        leave::wait(asking, window, cx, |this, got, window, cx| {
            this.saving = false;
            cx.notify();
            match got {
                Ok(()) => window.close_dialog(cx),
                Err(err) => this.problem = Some(err.into()),
            }
        });
    }

    /// 「程序」那一格：现在算哪家、是不是按命令认的，点开选。
    fn render_program(&self, program: Option<Program>, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let name: SharedString = match program {
            Some(program) => program.name.into(),
            None => tr("无").into(),
        };
        let logo = icon_for(program);
        let (form, chosen) = (cx.entity().downgrade(), self.program.clone());
        let host = crate::presets::machine_id(&self.machine, cx);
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
            for program in Program::all_on(&host).filter(|program| program.preset.is_some()) {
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
                ui::field_button(Button::new("preset-program"), cx)
                    .accessibility_label(name.clone())
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(7.))
                            .child(crate::logo::logo(logo.clone(), None, 14.))
                            .child(div().min_w_0().truncate().child(name)),
                    )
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
            theme.foreground,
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
                    .child(div().flex_1().min_w_0().child(ui::input(&self.home, cx)))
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

impl PresetForm {
    /// 「运行环境」：左边选主机或哪一种，头一格在它右边，其余的在下面各占一行。命令放不进去的写在下面。
    fn render_runner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let look = self.runner.read(cx).look().clone();
        if !look.shown {
            return None;
        }
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let form = self.runner.read(cx).form();
        let lead = (form.as_ref()).and_then(|form| form.update(cx, |form, cx| form.lead(cx)));
        let rest = form.filter(|form| form.read(cx).has_rest());
        let (drop, lack) = self.runner.update(cx, |runner, cx| {
            let button = Button::new("preset-runner").w_full();
            let lack = look.gone.then(|| runner.render_lack(13., cx));
            (runner.render_drop(button, cx), lack)
        });
        let why = match (look.problem.is_empty(), look.key.is_empty()) {
            (false, _) => Some((look.problem, danger)),
            (true, true) if !look.blocked.is_empty() => Some((look.blocked, muted)),
            _ => None,
        };
        Some(
            v_flex()
                .gap_3()
                .child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            h_flex()
                                .gap_3()
                                .items_start()
                                .child(
                                    v_flex()
                                        .w(px(210.))
                                        .flex_none()
                                        .gap_1()
                                        .child(div().text_sm().child(trc("字段", "运行环境")))
                                        .child(drop),
                                )
                                .children(lead.map(|lead| div().flex_1().min_w_0().child(lead))),
                        )
                        .children(lack.map(|lack| h_flex().gap(px(8.)).children(lack)))
                        .children(why.map(|(text, color)| {
                            div()
                                .id("preset-runner-why")
                                .test_support()
                                .aria_label(text.clone())
                                .text_xs()
                                .text_color(color)
                                .whitespace_normal()
                                .child(text)
                        })),
                )
                .children(rest)
                .into_any_element(),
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
            self.icon = icon_for(program);
        }
        // 占位文字跟着命令、程序
        let draft = self.draft(cx);
        self.sync_runner(&draft, window, cx);
        let derived = Preset {
            resume: String::new(),
            ..draft.clone()
        }
        .resume_command(&crate::presets::machine_id(&self.machine, cx));
        let resume_hint: SharedString = match derived {
            Some(command) => tf!("留空使用 {command}", command = command).into(),
            None => tr("例如 claude -c").into(),
        };
        let home_hint: SharedString = match program.and_then(|program| program.config_dir) {
            Some(dir) => tf!("留空使用 {dir}", dir = format!("~/{dir}")).into(),
            None => SharedString::default(),
        };
        let hints = [resume_hint, home_hint];
        let inputs = [&self.resume, &self.home];
        for ((input, hint), had) in inputs.into_iter().zip(&hints).zip(&self.hints) {
            if hint != had {
                let hint = hint.clone();
                input.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
            }
        }
        self.hints = hints;

        let theme = cx.theme();
        let (muted, primary) = (theme.muted_foreground, theme.primary);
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
                    .card_face(cx)
                    .text_sm()
                    .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                    .child(
                        Button::new("preset-adopt")
                            .secondary()
                            .small()
                            .label(tr("采用"))
                            .on_click(cx.listener(|this, _, window, cx| this.adopt(window, cx))),
                    ),
            )
        });
        let home = (program.and_then(|program| Some((program, program.config_env?))))
            .map(|(program, var)| self.render_home(program, var, cx));
        let program_cell = self.render_program(program, cx);
        let runner = self.render_runner(cx);

        let chosen_icon = self.icon.clone();
        let chosen_hue = self.hue;
        let host = crate::presets::machine_id(&self.machine, cx);
        let logos = Program::all_on(&host).filter_map(|program| program.spec().logo);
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
                .when(on, |el| el.picked_face(cx))
                .cursor_pointer()
                .child(crate::logo::logo(choice, chosen_hue, 16.))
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
        let form = cx.entity();
        // 各台缺什么是照存着的说的：命令、配置目录改了就不准了
        let now = self.draft(cx);
        let same = (&now.command, &now.home) == (&self.base.command, &self.base.home);
        let key = match same && !self.base.id.is_empty() {
            true => fr_core::ledger::key(fr_core::ledger::PRESET, &self.base.id),
            false => String::new(),
        };
        let hosts = crate::sync::host_chips(&self.app, &self.machine, (&key, &self.span), cx, {
            move |span, cx| {
                form.update(cx, |this, cx| {
                    this.span = span;
                    cx.notify();
                })
            }
        });
        let hosts = hosts.map(|chips| v_flex().gap_2().child(label(tr("主机"))).child(chips));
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
                    .child(ui::input(&self.name, cx).aria_label(tr("名称"))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("命令")))
                    .child(ui::input(&self.command, cx).aria_label(tr("命令")))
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
            .children(runner)
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("继续上次的对话（可选）")))
                    .child(ui::input(&self.resume, cx)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(label(tr("图标和颜色")))
                    .child(h_flex().gap_1().flex_wrap().children(icons))
                    .child(h_flex().gap_1().children(colors)),
            )
            .children(hosts)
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
                                    .checked(!self.menu_only || self.places.is_empty())
                                    .disabled(self.places.is_empty())
                                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                                        this.menu_only = !*on;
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
    }
}
