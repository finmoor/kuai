//! 「管理此主机 → AI 程序」（见 [`fr_core::programs`]）：四家的版本、新版、登录状态和账号；安装、更新、
//! 登录在这台主机的新终端里运行官方的命令，要输入的在终端里完成，回到这一页时再问一遍。预设用了别的
//! 配置目录的（[`fr_core::preset::Preset::home`]），程序下面每个目录多一行：是另一个登录。

use std::collections::HashSet;

use fr_core::i18n::tr;
use fr_core::plugins::{Choice, GroupRow, Provider};
use fr_core::programs::{Home, Login, Programs, ProgramsAsk, State};
use fr_core::store::{QUOTA_CHOICES, every_text};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::logo::logo;
use fr_ui::presets::{self, Start};
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex};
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
        log::info!("AI program: {command}");
        let icon = state.program.spec().logo.unwrap_or_default();
        cx.emit(ProgramsEvent::Run(Start {
            name,
            command,
            icon: icon.to_string(),
            hue: None,
            chat: false,
            term: true,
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
                ui::field_button(Button::new(id), cx)
                    .small()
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
        let look = lay::Look::of(cx);
        let pointed =
            (self.pointed.as_ref()).is_some_and(|(at, id)| at == program && *id == group.group);
        let who: AnyElement = match group.by.is_empty() {
            true => ui::clipped(("group-missing", id), group.missing.clone())
                .text_color(look.warning)
                .into_any_element(),
            false => h_flex()
                .gap(px(8.))
                .child(group.by.clone())
                .child(
                    ui::clipped(("group-why", id), group.why.clone())
                        .flex_1()
                        .text_color(look.muted),
                )
                .into_any_element(),
        };
        let choice = (group.choice.as_ref())
            .map(|choice| self.choice(("group-pick", id), program, &group.group, choice, cx));
        h_flex()
            .relative()
            .gap(px(12.))
            .min_h(px(38.))
            .pl(px(INNER))
            .pr(px(16.))
            .text_size(ui::text_px(12.5))
            .when(pointed, |row| {
                row.bg(look.selected).child(
                    div()
                        .id("group-pointed")
                        .test_support()
                        .absolute()
                        .left_0()
                        .top(px(9.))
                        .bottom(px(9.))
                        .w(px(3.))
                        .rounded(px(2.))
                        .bg(ui::pick_tint(cx).mark),
                )
            })
            .child(
                div()
                    .w(px(150.))
                    .flex_none()
                    .text_color(look.muted)
                    .child(group.label.clone()),
            )
            .child(div().flex_1().min_w_0().child(who))
            .children(choice)
            .into_any_element()
    }

    fn render_row(&self, index: usize, state: &State, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let provider = self.provider(state.program.id, cx);
        let expands = provider.as_ref().is_some_and(|one| !one.groups.is_empty());
        let open = expands && self.open.contains(state.program.id);
        let look = lay::Look::of(cx);
        let muted = look.muted;
        let label = state.program.spec().name;
        let icon = state.program.spec().logo.unwrap_or_default();
        // 没装的去掉颜色
        let bare = state.version.is_empty();
        let version = match (state.version.is_empty(), state.outdated()) {
            (true, _) => tr("未安装").to_string(),
            (false, true) => format!("{} → {}", state.version, state.latest),
            (false, false) => state.version.clone(),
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
                    prefs::button(("program-install", index), tr("安装"))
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
                    prefs::button(("program-update", index), tr("更新"))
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
                    prefs::button(("program-login", index), tr("登录…"))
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
        let row = prefs::list_row(("program-row", index), cx)
            .children(caret)
            .child(
                div()
                    .flex_none()
                    .when(bare, |el| el.opacity(0.5))
                    .child(logo(icon, None, 17.).plain(bare)),
            )
            .child(lay::words(("program", index), label, version, look))
            .child(login)
            .children(provided.map(|one| place(PROVIDER).child(one)))
            .child(
                place(ACTIONS)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(actions),
            );
        if !expands {
            return vec![row.into_any_element()];
        }
        let id = state.program.id.to_string();
        let mut rows = vec![
            row.cursor_pointer()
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
    fn render_home(
        &self,
        id: usize,
        state: &State,
        home: &Home,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let look = lay::Look::of(cx);
        let presets = home.presets.join(tr("、"));
        let login: AnyElement = match home.exists {
            true => login_cell(
                ("home-account", id),
                home.login,
                &home.account,
                &home.plan,
                cx,
            ),
            false => login_text(tr("目录不存在"), cx).into_any_element(),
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
                prefs::button(("home-login", id), tr("登录…"))
                    .tooltip(command.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.run(&me, name.clone(), command.clone(), cx)
                    })),
            );
        }
        prefs::list_row(("program-home", id), cx)
            .pl(px(match self.plugins {
                Some(_) => INNER,
                None => INNER - 24.,
            }))
            .child(lay::words(
                ("home-dir", id),
                home.dir.clone(),
                presets,
                look,
            ))
            .child(login)
            .children(self.plugins.as_ref().map(|_| place(PROVIDER)))
            .child(place(ACTIONS).child(actions))
    }
}

/// 「登录」那一格：账号、订阅；不知道是谁的写「已登录」，没登录的写「未登录」，问不出来的空着。
fn login_cell(
    id: impl Into<ElementId>,
    login: Login,
    account: &str,
    plan: &str,
    cx: &App,
) -> AnyElement {
    match login {
        Login::Unknown => login_text("", cx).into_any_element(),
        Login::No => login_text(tr("未登录"), cx).into_any_element(),
        Login::Yes => {
            let who: Vec<&str> = [account, plan]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect();
            match who.is_empty() {
                true => login_text(tr("已登录"), cx).into_any_element(),
                false => login_text("", cx)
                    .child(ui::clipped(id, who.join(" · ")).max_w_full())
                    .into_any_element(),
            }
        }
    }
}

fn login_text(text: &'static str, cx: &App) -> Div {
    h_flex()
        .flex_1()
        .min_w(px(60.))
        .justify_end()
        .text_size(ui::text_px(12.5))
        .text_color(cx.theme().muted_foreground)
        .when(!text.is_empty(), |cell| cell.child(text))
}

/// 行首的小箭头、标志占的宽度：展开的组、别的配置目录从这里开始写
const INNER: f32 = 69.;
/// 「提供方」、按钮两格：定宽，各行对得齐
const PROVIDER: f32 = 140.;
const ACTIONS: f32 = 110.;

fn place(width: f32) -> Div {
    h_flex()
        .flex_none()
        .w(ui::text_px(width))
        .justify_end()
        .text_size(ui::text_px(12.5))
}

impl ProgramsPage {
    /// 「额度」：开关、间隔，存在这台主机上；常驻进程太旧（没有这个设置）、没连着的不画。
    fn quota_line(&self, cx: &App) -> Option<AnyElement> {
        let state = self.app.read(cx);
        let conn = state.live_conn(&self.key)?;
        conn.can(fr_core::protocol::CAP_QUOTA_SET).then_some(())?;
        let store = &state.machine(&self.key)?.store;
        let (on, every) = (!store.quota_off, store.quota_minutes());
        let go_on = (conn.can(fr_core::protocol::CAP_GO_ON)).then_some(!store.go_on_off);
        let title = tr("定时查询用量");
        let pick = {
            let (app, key) = (self.app.clone(), self.key.clone());
            ui::field_button(Button::new("quota-every"), cx)
                .small()
                .label(every_text(every))
                .dropdown_caret(true)
                .disabled(!on)
                .dropdown_menu(move |mut menu, _, _| {
                    for choice in QUOTA_CHOICES {
                        let (app, key) = (app.clone(), key.clone());
                        menu = menu.item(
                            PopupMenuItem::new(every_text(choice))
                                .checked(choice == every)
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |app, cx| app.set_quota(&key, true, choice, cx));
                                }),
                        );
                    }
                    menu
                })
        };
        let (app, key) = (self.app.clone(), self.key.clone());
        let toggle = Switch::new("quota-on")
            .small()
            .accessibility_label(title)
            .checked(on)
            .on_click(move |on: &bool, _, cx| {
                app.update(cx, |app, cx| app.set_quota(&key, *on, 0, cx));
            });
        let line = prefs::line(
            title,
            Some(tr("Claude Code、Codex、Antigravity CLI 的订阅；查询不消耗额度，关闭后不显示额度。").into()),
            h_flex().flex_none().gap(px(8.)).child(pick).child(toggle),
            cx,
        );
        let go_on = go_on.map(|on| {
            let title = tr("额度重置后自动继续");
            let (app, key) = (self.app.clone(), self.key.clone());
            let toggle = Switch::new("quota-go-on")
                .small()
                .accessibility_label(title)
                .checked(on)
                .on_click(move |on: &bool, _, cx| {
                    app.update(cx, |app, cx| app.set_go_on(&key, *on, cx));
                });
            prefs::line(
                title,
                Some(tr("会话因额度用完停下的，重置后自动发送“继续”；可在会话中单独开关。").into()),
                toggle,
                cx,
            )
        });
        let lines = [line.into_any_element()].into_iter();
        let lines = lines.chain(go_on.map(|line| line.into_any_element()));
        Some(prefs::section(Some(tr("额度").into()), prefs::card(lines, cx), cx).into_any_element())
    }
}

impl Render for ProgramsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 主机名左上角已有：这里只写 node 版本
        let node = match &self.status {
            Some(Ok(status)) if !status.node.is_empty() => format!("node {}", status.node),
            _ => String::new(),
        };
        let refresh = lay::refresh("programs-refresh", self.loading, cx)
            .disabled(self.loading)
            .on_click(cx.listener(|this, _, _, cx| this.load(true, cx)));
        let head = lay::page_head(tr("AI 程序"), node, refresh, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        match &self.status {
            None => rows.push(prefs::nothing(tr("正在检查…"), cx)),
            Some(Err(err)) => rows.push(prefs::nothing(err.clone(), cx)),
            Some(Ok(status)) => {
                for (index, state) in status.items.iter().enumerate() {
                    rows.extend(self.render_row(index, state, cx));
                    for (sub, home) in state.homes.iter().enumerate() {
                        let home = self.render_home(index * 100 + sub, state, home, cx);
                        rows.push(home.into_any_element());
                    }
                }
            }
        }
        let list = prefs::list(rows, cx).into_any_element();
        let more = tr("Qwen Code、CodeBuddy 等其他 AI 程序在「插件」中安装");
        let more = prefs::lead(more, cx).mt(px(8.)).into_any_element();
        let parts = [list, more].into_iter().chain(self.quota_line(cx));
        prefs::page("host-programs", head, prefs::WIDE, None, parts)
    }
}
