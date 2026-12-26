//! 「管理此主机 → AI 程序」（见 [`fr_core::programs`]）：四家的版本、新版、登录状态和账号；安装、更新、
//! 登录在这台主机的新终端里运行官方的命令，要输入的在终端里完成，回到这一页时再问一遍。预设用了别的
//! 配置目录的（[`fr_core::preset::Preset::home`]），程序下面每个目录多一行：是另一个登录。

use std::collections::HashSet;

use fr_core::i18n::{tr, tr_key};
use fr_core::plugins::{Choice, GroupRow, Provider};
use fr_core::programs::{Home, Login, Programs, ProgramsAsk, State};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::presets::{self, Start};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::plugins_page::PluginsPage;

pub enum ProgramsEvent {
    /// 在这台主机的新终端里运行
    Run(Start),
}

pub struct ProgramsPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；还没读过是 None
    status: Option<Result<Programs, String>>,
    loading: bool,
    /// 正在问的时候又要重问（装完、登录完回来）：问完再问一遍
    again: bool,
    /// 各家程序由谁提供（「插件」页读到的那一份）；主机没有插件这项功能是 None，不画「提供方」
    plugins: Option<Entity<PluginsPage>>,
    /// 点开了的程序（看四个组各由谁提供）
    open: HashSet<String>,
    /// 标出来的那一组（程序、组）：从对话页「更换提供方」来的
    pointed: Option<(String, String)>,
    _watch: Option<Subscription>,
}

impl EventEmitter<ProgramsEvent> for ProgramsPage {}

impl ProgramsPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        plugins: Option<Entity<PluginsPage>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self {
            app,
            key: key.to_string(),
            status: None,
            loading: false,
            again: false,
            plugins: None,
            open: HashSet::new(),
            pointed: None,
            _watch: None,
        };
        page.follow(plugins, cx);
        page.load(false, cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 提供方照这一份「插件」页的：换过主机再回来，那一页是重新建的。
    pub fn follow(&mut self, plugins: Option<Entity<PluginsPage>>, cx: &mut Context<Self>) {
        if self.plugins == plugins {
            return;
        }
        self._watch = (plugins.as_ref()).map(|plugins| cx.observe(plugins, |_, _, cx| cx.notify()));
        self.plugins = plugins;
        cx.notify();
    }

    /// 点开程序 `program`，标出它的 `group` 那一组；点了哪一行、换了一栏再回来就不标了。
    pub fn point(&mut self, program: &str, group: &str, cx: &mut Context<Self>) {
        self.open.insert(program.to_string());
        self.pointed = Some((program.to_string(), group.to_string()));
        cx.notify();
    }

    /// 不标了。
    pub fn unpoint(&mut self) {
        self.pointed = None;
    }

    /// 问主机；`refresh` 时不用它存着的（装完、登录完回来）。
    pub fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.loading {
            self.again |= refresh;
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.status = Some(Err(tr("主机未连接").to_string()));
            cx.notify();
            return;
        };
        self.loading = true;
        let ask = conn.programs_status(&ProgramsAsk { refresh });
        cx.spawn(async move |this, cx| {
            let status = ask.await.map_err(|err| format!("{err:#}"));
            this.update(cx, |this, cx| {
                this.loading = false;
                this.status = Some(status);
                if std::mem::take(&mut this.again) {
                    this.load(true, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn run(&mut self, state: &State, name: String, command: String, cx: &mut Context<Self>) {
        log::info!("AI 程序：{command}");
        let icon = state.program.spec().logo.unwrap_or_default();
        cx.emit(ProgramsEvent::Run(Start {
            name,
            command,
            icon: icon.to_string(),
            hue: None,
            chat: false,
            runner: None,
        }));
    }

    /// 这家程序由谁提供：「插件」页读到了才有；没有插件在做的是 None（只能在终端里用）。
    fn provider(&self, program: &str, cx: &App) -> Option<Provider> {
        let view = self.plugins.as_ref()?.read(cx).view(cx)?;
        (view.providers.iter())
            .find(|one| one.program == program)
            .cloned()
    }

    /// 提供方的下拉：选了就让主机改（`group` 空着是整家）。
    fn choice(
        &self,
        id: impl Into<ElementId>,
        program: &str,
        group: &str,
        choice: &Choice,
        cx: &App,
    ) -> AnyElement {
        let Some(plugins) = self.plugins.clone() else {
            return div().into_any_element();
        };
        let busy = plugins.read(cx).busy(cx);
        let (program, group, choice) = (program.to_string(), group.to_string(), choice.clone());
        // 行本身点了是展开：按下的事件到这里为止
        div()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new(id)
                    .small()
                    .secondary()
                    .label(choice.label().to_string())
                    .dropdown_caret(true)
                    .disabled(busy)
                    .dropdown_menu(move |mut menu, _, _| {
                        for option in &choice.options {
                            let (plugins, program, group, value) = (
                                plugins.clone(),
                                program.clone(),
                                group.clone(),
                                option.value.clone(),
                            );
                            menu = menu.item(
                                PopupMenuItem::new(option.label.clone())
                                    .checked(option.value == choice.picked)
                                    .on_click(move |_, window, cx| {
                                        plugins.update(cx, |page, cx| {
                                            page.pick(&program, &group, &value, window, cx)
                                        });
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .into_any_element()
    }

    /// 点开一家程序看到的一个组：由谁提供、怎么定的；有第二个候选时带下拉。
    fn render_group(&self, id: usize, program: &str, group: &GroupRow, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, warning) = (theme.muted_foreground, theme.border, theme.warning);
        let accent = theme.primary;
        let pointed =
            (self.pointed.as_ref()).is_some_and(|(at, id)| at == program && *id == group.group);
        let who: AnyElement = match group.by.is_empty() {
            true => ui::clipped(("group-missing", id), group.missing.clone())
                .text_color(warning)
                .into_any_element(),
            false => h_flex()
                .gap(px(6.))
                .child(group.by.clone())
                .child(div().text_color(muted).child("·"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(ui::clipped(("group-why", id), group.why.clone()).text_color(muted)),
                )
                .into_any_element(),
        };
        let choice = (group.choice.as_ref())
            .map(|choice| self.choice(("group-pick", id), program, &group.group, choice, cx));
        h_flex()
            .gap(px(12.))
            .px(px(14.))
            .relative()
            .min_h(px(34.))
            .border_t_1()
            .border_color(border)
            .bg(match pointed {
                true => accent.opacity(0.1),
                false => theme.background.opacity(0.5),
            })
            .when(pointed, |row| {
                row.child(
                    div()
                        .id("group-pointed")
                        .test_support()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.))
                        .bg(accent),
                )
            })
            .text_size(ui::text_px(12.5))
            .child(
                div()
                    .w(px(200.))
                    .flex_none()
                    .pl(px(43.))
                    .child(group.label.clone()),
            )
            .child(div().flex_1().min_w_0().child(who))
            .child(div().w(px(PROVIDER)).flex_none().children(choice))
            .child(div().w(px(ACTIONS)).flex_none())
            .into_any_element()
    }

    fn render_row(&self, index: usize, state: &State, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let provider = self.provider(state.program.id, cx);
        let expands = provider.as_ref().is_some_and(|one| !one.groups.is_empty());
        let open = expands && self.open.contains(state.program.id);
        let theme = cx.theme();
        let (muted, border, warning) = (theme.muted_foreground, theme.border, theme.warning);
        let hover = theme.list_hover;
        let label = state.program.spec().name;
        let icon = state.program.spec().logo.unwrap_or_default();
        let color = presets::color(None, cx);
        let version: AnyElement = match (state.version.is_empty(), state.outdated()) {
            (true, _) => div()
                .text_color(muted)
                .child(tr("未安装"))
                .into_any_element(),
            (false, true) => h_flex()
                .gap(px(4.))
                .child(state.version.clone())
                .child(div().text_color(muted).child("→"))
                .child(div().text_color(warning).child(state.latest.clone()))
                .into_any_element(),
            (false, false) => div().child(state.version.clone()).into_any_element(),
        };
        let login: AnyElement = match state.version.is_empty() {
            true => div().into_any_element(),
            false => login_cell(
                ("program-account", index),
                state.login,
                &state.account,
                &state.plan,
                cx,
            ),
        };
        let mut actions = h_flex().gap(px(6.)).justify_end();
        let me = state.clone();
        let host = presets::machine_id(&self.key, cx);
        let setup = &state
            .program
            .on(&host)
            .unwrap_or(state.program)
            .spec()
            .setup;
        if state.version.is_empty() {
            // 和终端里找不到程序时提示的同一条命令（Claude Code 用官方脚本，不要 Node.js）
            let windows = (self.app.read(cx).live_conn(&self.key))
                .is_some_and(|conn| conn.hello.os == "windows");
            let install = fr_core::programs::install_for(&host, state.program.bin(), windows);
            if let Some(command) = install.map(|(command, _)| command.to_string()) {
                let name = tf!("安装 {program}", program = label);
                actions = actions.child(
                    Button::new(("program-install", index))
                        .small()
                        .secondary()
                        .icon(ui::icon(IconName::Download))
                        .label(tr("安装"))
                        .tooltip(command.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run(&me, name.clone(), command.clone(), cx)
                        })),
                );
            }
        } else {
            if state.outdated()
                && let Some(command) = setup.update
            {
                let (me, command) = (state.clone(), command.to_string());
                let name = tf!("更新 {program}", program = label);
                actions = actions.child(
                    Button::new(("program-update", index))
                        .small()
                        .primary()
                        .icon(ui::icon(IconName::Download))
                        .label(tr("更新"))
                        .tooltip(command.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run(&me, name.clone(), command.clone(), cx)
                        })),
                );
            }
            if state.login == Login::No
                && let Some(command) = setup.login
            {
                let (me, command) = (state.clone(), command.to_string());
                let name = tf!("登录 {program}", program = label);
                actions = actions.child(
                    Button::new(("program-login", index))
                        .small()
                        .secondary()
                        .label(tr("登录…"))
                        .tooltip(command.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run(&me, name.clone(), command.clone(), cx)
                        })),
                );
            }
        }
        // 提供方：有下拉的照下拉，只有一家的写它（随 Kuai 提供的写「内置」），没有插件在做的只能在终端里用
        let provided = self.plugins.as_ref().map(|_| match &provider {
            Some(one) => match &one.choice {
                Some(choice) => {
                    self.choice(("program-pick", index), state.program.id, "", choice, cx)
                }
                None => div()
                    .text_color(muted)
                    .child(one.text.clone())
                    .into_any_element(),
            },
            None => div()
                .text_color(muted)
                .child(tr("仅终端"))
                .into_any_element(),
        });
        let caret = self.plugins.as_ref().map(|_| {
            div().w(px(12.)).flex_none().children(expands.then(|| {
                ui::icon(match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                })
                .size(px(12.))
                .text_color(muted)
            }))
        });
        let row = cells(
            border,
            h_flex()
                .gap(px(8.))
                .children(caret)
                .child(presets::icon(icon).size(px(15.)).text_color(color))
                .child(label)
                .into_any_element(),
            version,
            login,
            provided,
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(actions)
                .into_any_element(),
        );
        if !expands {
            return vec![row.into_any_element()];
        }
        let id = state.program.id.to_string();
        let mut rows = vec![
            row.id(("program-row", index))
                .cursor_pointer()
                .hover(|row| row.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.pointed = None;
                    if !this.open.remove(&id) {
                        this.open.insert(id.clone());
                    }
                    cx.notify();
                }))
                .into_any_element(),
        ];
        if open && let Some(provider) = &provider {
            for (sub, group) in provider.groups.iter().enumerate() {
                rows.push(self.render_group(index * 100 + sub, state.program.id, group, cx));
            }
        }
        rows
    }
}

impl ProgramsPage {
    /// 预设用的别的配置目录一行：目录、用它的预设、登录状态；没登录的带「登录…」（带着这个目录运行
    /// 登录命令）。
    fn render_home(&self, id: usize, state: &State, home: &Home, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, mono) = (
            theme.muted_foreground,
            theme.border,
            theme.mono_font_family.clone(),
        );
        let presets = home.presets.join(tr("、"));
        let login: AnyElement = match home.exists {
            true => login_cell(
                ("home-account", id),
                home.login,
                &home.account,
                &home.plan,
                cx,
            ),
            false => div()
                .text_color(muted)
                .child(tr("目录不存在"))
                .into_any_element(),
        };
        let mut actions = h_flex().gap(px(6.)).justify_end();
        let host = presets::machine_id(&self.key, cx);
        let program = state.program.on(&host).unwrap_or(state.program);
        if home.login != Login::Yes
            && let Some(login) = program.spec().setup.login
            && let Some(var) = program.config_env
        {
            let command = format!("{} {login}", fr_core::task::env_word(var, &home.dir));
            let name = tf!("登录 {program}", program = state.program.spec().name);
            let me = state.clone();
            actions = actions.child(
                Button::new(("home-login", id))
                    .small()
                    .secondary()
                    .label(tr("登录…"))
                    .tooltip(command.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run(&me, name.clone(), command.clone(), cx)
                    })),
            );
        }
        cells(
            border,
            ui::clipped(("home-dir", id), home.dir.clone())
                .pl(px(match self.plugins {
                    Some(_) => 43.,
                    None => 23.,
                }))
                .text_xs()
                .font_family(mono)
                .into_any_element(),
            ui::clipped(("home-presets", id), presets)
                .text_color(muted)
                .into_any_element(),
            login,
            self.plugins.as_ref().map(|_| div().into_any_element()),
            actions.into_any_element(),
        )
        .min_h(px(36.))
    }
}

/// 「登录」那一格：已登录（后面是账号、订阅）、未登录；不知道的空着。
fn login_cell(
    id: impl Into<ElementId>,
    login: Login,
    account: &str,
    plan: &str,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, warning) = (theme.muted_foreground, theme.success, theme.warning);
    match login {
        Login::Unknown => div().into_any_element(),
        Login::No => div()
            .text_color(warning)
            .child(tr("未登录"))
            .into_any_element(),
        Login::Yes => {
            let who: Vec<&str> = [account, plan]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            h_flex()
                .gap(px(8.))
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(4.))
                        .text_color(success)
                        .child(ui::icon(IconName::Check).size(px(13.)))
                        .child(tr("已登录")),
                )
                .when(!who.is_empty(), |cell| {
                    cell.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::clipped(id, who.join(" · ")).text_color(muted)),
                    )
                })
                .into_any_element()
        }
    }
}

/// 「版本」「提供方」「按钮」三列的宽度：有「提供方」时按钮那列定宽（前面的各列才对得齐）、版本那列收窄，
/// 给「登录」留地方
const VERSION: f32 = 180.;
const VERSION_NARROW: f32 = 140.;
const PROVIDER: f32 = 150.;
const ACTIONS: f32 = 130.;

/// 表格的一行：程序、版本、登录、提供方（主机有插件这项功能才有）、按钮。窗口窄时程序、版本、提供方三列
/// 收窄，按钮那列不动。
fn cells(
    border: Hsla,
    program: AnyElement,
    version: AnyElement,
    login: AnyElement,
    provider: Option<AnyElement>,
    act: AnyElement,
) -> Div {
    let version_width = match provider {
        Some(_) => VERSION_NARROW,
        None => VERSION,
    };
    h_flex()
        .gap(px(12.))
        .px(px(14.))
        .min_h(px(44.))
        .border_t_1()
        .border_color(border)
        .child(div().w(px(200.)).min_w(px(120.)).child(program))
        .child(div().w(px(version_width)).min_w(px(90.)).child(version))
        .child(div().flex_1().min_w(px(80.)).child(login))
        .children(provider.map(|provider| div().w(px(PROVIDER)).min_w(px(90.)).child(provider)))
        .child(h_flex().w(px(ACTIONS)).flex_none().justify_end().child(act))
}

impl Render for ProgramsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.sidebar);
        // 主机名左上角已有：这里只写 node 版本
        let node = match &self.status {
            Some(Ok(status)) if !status.node.is_empty() => Some(format!("node {}", status.node)),
            _ => None,
        };
        let refresh = Button::new("programs-refresh")
            .ghost()
            .small()
            .icon(ui::icon(IconName::RefreshCw))
            .tooltip(tr("刷新"))
            .disabled(self.loading)
            .on_click(cx.listener(|this, _, _, cx| this.load(true, cx)));
        // 和「仓库」「常驻进程」一样：标题、说明一行，按钮靠右
        let head = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("AI 程序")),
            )
            .children(node.map(|node| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(node)
            }))
            .child(div().flex_1())
            .child(refresh);
        let head_cell = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr(text))
                .into_any_element()
        };
        let mut table = v_flex()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(panel)
            .text_sm()
            .child(
                cells(
                    border,
                    head_cell(tr_key("程序")),
                    head_cell(tr_key("版本")),
                    head_cell(tr_key("登录")),
                    self.plugins.as_ref().map(|_| head_cell(tr_key("提供方"))),
                    div().into_any_element(),
                )
                .border_t_0(),
            );
        match &self.status {
            None => {
                table = table.child(
                    div()
                        .px(px(14.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(border)
                        .text_color(muted)
                        .child(tr("正在检查…")),
                );
            }
            Some(Err(err)) => {
                table = table.child(
                    div()
                        .px(px(14.))
                        .py(px(12.))
                        .border_t_1()
                        .border_color(border)
                        .text_color(muted)
                        .whitespace_normal()
                        .child(err.clone()),
                );
            }
            Some(Ok(status)) => {
                let mut rows: Vec<AnyElement> = Vec::new();
                for (index, state) in status.items.iter().enumerate() {
                    rows.extend(self.render_row(index, state, cx));
                    for (sub, home) in state.homes.iter().enumerate() {
                        let home = self.render_home(index * 100 + sub, state, home, cx);
                        rows.push(home.into_any_element());
                    }
                }
                table = table.children(rows);
            }
        }
        v_flex().gap(px(16.)).child(head).child(table)
    }
}
