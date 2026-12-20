//! 「管理此主机 → AI 程序」（见 [`fr_core::programs`]）：四家的版本、新版、登录状态和账号；安装、更新、
//! 登录在这台主机的新终端里运行官方的命令，要输入的在终端里完成，回到这一页时再问一遍。预设用了别的
//! 配置目录的（[`fr_core::preset::Preset::home`]），程序下面每个目录多一行：是另一个登录。

use fr_core::i18n::{tr, tr_key};
use fr_core::programs::{Home, Login, Programs, ProgramsAsk, State};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::presets::{self, Start};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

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
}

impl EventEmitter<ProgramsEvent> for ProgramsPage {}

impl ProgramsPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            app,
            key: key.to_string(),
            status: None,
            loading: false,
            again: false,
        };
        page.load(false, cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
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
        }));
    }

    fn render_row(&self, index: usize, state: &State, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, warning) = (theme.muted_foreground, theme.border, theme.warning);
        let label = state.program.spec().name;
        let icon = state.program.spec().logo.unwrap_or_default();
        let color = presets::color(icon, None, cx);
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
        if state.version.is_empty() {
            // 和终端里找不到程序时提示的同一条命令（Claude Code 用官方脚本，不要 Node.js）
            let windows = (self.app.read(cx).live_conn(&self.key))
                .is_some_and(|conn| conn.hello.os == "windows");
            if let Some(command) = fr_core::programs::install_for(state.program.bin(), windows)
                .map(|(command, _)| command.to_string())
            {
                let name = tf!("安装 {program}", program = label);
                actions = actions.child(
                    Button::new(("program-install", index))
                        .small()
                        .outline()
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
                && let Some(command) = state.program.spec().setup.update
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
                && let Some(command) = state.program.spec().setup.login
            {
                let (me, command) = (state.clone(), command.to_string());
                let name = tf!("登录 {program}", program = label);
                actions = actions.child(
                    Button::new(("program-login", index))
                        .small()
                        .outline()
                        .label(tr("登录…"))
                        .tooltip(command.clone())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run(&me, name.clone(), command.clone(), cx)
                        })),
                );
            }
        }
        cells(
            border,
            h_flex()
                .gap(px(8.))
                .child(presets::icon(icon).size(px(15.)).text_color(color))
                .child(label)
                .into_any_element(),
            version,
            login,
            actions.into_any_element(),
        )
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
        if home.login != Login::Yes
            && let Some(login) = state.program.spec().setup.login
            && let Some(var) = state.program.config_env
        {
            let command = format!("{} {login}", fr_core::task::env_word(var, &home.dir));
            let name = tf!("登录 {program}", program = state.program.spec().name);
            let me = state.clone();
            actions = actions.child(
                Button::new(("home-login", id))
                    .small()
                    .outline()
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
                .pl(px(23.))
                .text_xs()
                .font_family(mono)
                .into_any_element(),
            ui::clipped(("home-presets", id), presets)
                .text_color(muted)
                .into_any_element(),
            login,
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

/// 表格的一行：程序、版本、登录、按钮。
fn cells(
    border: Hsla,
    program: AnyElement,
    version: AnyElement,
    login: AnyElement,
    act: AnyElement,
) -> Div {
    h_flex()
        .gap(px(12.))
        .px(px(14.))
        .min_h(px(44.))
        .border_t_1()
        .border_color(border)
        .child(div().w(px(200.)).flex_none().min_w_0().child(program))
        .child(div().w(px(180.)).flex_none().child(version))
        .child(div().flex_1().min_w_0().child(login))
        .child(div().flex_none().child(act))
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
                let mut rows: Vec<Div> = Vec::new();
                for (index, state) in status.items.iter().enumerate() {
                    rows.push(self.render_row(index, state, cx));
                    for (sub, home) in state.homes.iter().enumerate() {
                        rows.push(self.render_home(index * 100 + sub, state, home, cx));
                    }
                }
                table = table.children(rows);
            }
        }
        v_flex().gap(px(16.)).child(head).child(table)
    }
}
