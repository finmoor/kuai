//! 添加主机页（主机菜单里的「添加主机…」；原型见 `docs/design/host-pages/design-demos/
//! host-pages-v2.html` 的「添加主机」）。
//!
//! 左边填：先只有一行「用户名@主机地址」（也可以从 `~/.ssh/config` 里选），登录方式默认密钥，要指定
//! 私钥文件、用密码时再展开；端口、跳板机、初始目录收在「高级」里。右边显示连接到哪一步了：点
//! 「连接」就把这台主机存下来去连，连上了给两个去处（在这个窗口打开、在新窗口打开）；连不上写明
//! 原因，可以改了再连、「仍然保存」，取消就把它移除（连得上才算添加）。
//!
//! 第一次连接要确认的主机密钥指纹、要输入的密码照旧由连接时的对话框问（`prompt.rs`）。

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::{AppState, ConnStatus};
use crate::settings::{Auth, Server, Target};
use crate::ui;

pub enum HostAddEvent {
    /// 连上了，要看这台：`fresh` 是在新窗口里看
    Open { id: String, fresh: bool },
    /// 不加了（没存，或者存了又移除了）、存下了但先不看：关掉这一页
    Close,
}

/// 密钥登录时用哪把：默认的那些，还是指定的文件。
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyFrom {
    Default,
    File,
}

pub struct HostAdd {
    app: Entity<AppState>,
    address: Entity<InputState>,
    name: Entity<InputState>,
    key_file: Entity<InputState>,
    passphrase: Entity<InputState>,
    password: Entity<InputState>,
    port: Entity<InputState>,
    start_dir: Entity<InputState>,
    auth: Auth,
    key_from: KeyFrom,
    /// 跳板机：另一台已配置的主机的 id
    jump: Option<String>,
    advanced: bool,
    /// 表单里的毛病（地址没填、格式不对）
    problem: Option<SharedString>,
    /// 已经存下、正在连或者连过的那台
    added: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostAddEvent> for HostAdd {}

impl HostAdd {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = |placeholder: &'static str, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            })
        };
        let address = input(tr("用户名@主机地址，例如 dev@192.0.2.10"), false);
        let name = input(tr("留空则用主机地址"), false);
        let key_file = input(tr("例如 ~/.ssh/id_ed25519"), false);
        let passphrase = input(tr("留空则在连接时输入"), true);
        let password = input(tr("留空则在连接时输入"), true);
        let port = input("22", false);
        let start_dir = input(tr("留空则为主目录"), false);
        let subscriptions = vec![
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &address,
                window,
                |this, _, event: &InputEvent, _, cx| match event {
                    InputEvent::PressEnter { .. } => this.connect(cx),
                    InputEvent::Change => {
                        this.problem = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        Self {
            app,
            address,
            name,
            key_file,
            passphrase,
            password,
            port,
            start_dir,
            auth: Auth::Key,
            key_from: KeyFrom::Default,
            jump: None,
            advanced: false,
            problem: None,
            added: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus_address(&self, window: &mut Window, cx: &mut App) {
        self.address.focus_handle(cx).focus(window, cx);
    }

    /// 照表单拼出这台主机的设置；填得不对是给用户看的那句话。
    fn server(&self, cx: &App) -> Result<(Server, Option<String>), SharedString> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let address = text(&self.address);
        if address.is_empty() {
            return Err(tr("请填写主机").into());
        }
        if !Target::well_formed(&address) {
            return Err(tr("主机地址格式不正确").into());
        }
        let mut target = Target::parse(&address);
        // 「高级」里填了端口的，以它为准
        let port = text(&self.port);
        if !port.is_empty() {
            target.port = port;
        }
        if target.host.is_empty() {
            return Err(tr("请填写主机").into());
        }
        if !target.port.is_empty() && !target.port_ok() {
            return Err(tr("端口须为 1～65535 的整数").into());
        }
        let destination = target.compose();
        let name = match text(&self.name) {
            // 不是默认端口的带上端口：同一个地址上的几台分得开
            name if name.is_empty() && !target.port.is_empty() && target.port != "22" => {
                format!("{}:{}", target.host, target.port)
            }
            name if name.is_empty() => target.host.clone(),
            name => name,
        };
        let identity_file = (self.auth == Auth::Key && self.key_from == KeyFrom::File)
            .then(|| text(&self.key_file))
            .filter(|file| !file.is_empty());
        if let Some(key) = &identity_file {
            if key.to_lowercase().ends_with(".pub") {
                return Err(tr("请选择无 .pub 后缀的私钥文件").into());
            }
            // ~ 开头的由 ssh 自己展开，这里不查
            if !key.starts_with('~') && !std::path::Path::new(key).is_file() {
                return Err(tr("未找到私钥文件").into());
            }
        }
        let secret = match (self.auth, self.key_from) {
            (Auth::Password, _) => self.password.read(cx).value().to_string(),
            (Auth::Key, KeyFrom::File) => self.passphrase.read(cx).value().to_string(),
            (Auth::Key, KeyFrom::Default) => String::new(),
        };
        let start_dir = Some(text(&self.start_dir)).filter(|dir| !dir.is_empty());
        let server = Server {
            name,
            destination,
            auth: self.auth,
            identity_file,
            jump: self.jump.clone(),
            start_dir,
            ..Server::default()
        };
        Ok((server, Some(secret).filter(|s| !s.is_empty())))
    }

    /// 「连接」：第一次把这台存下来去连；连不上以后改了再点，是照新填的更新了再连。
    fn connect(&mut self, cx: &mut Context<Self>) {
        let (mut server, secret) = match self.server(cx) {
            Ok(built) => built,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        self.problem = None;
        let id = match self.added.clone() {
            Some(id) => {
                server.id = id.clone();
                self.app.update(cx, |app, cx| {
                    app.update_server(server.clone(), true, cx);
                });
                id
            }
            None => {
                let id = self
                    .app
                    .update(cx, |app, cx| app.add_server(server.clone(), cx));
                server.id = id.clone();
                self.added = Some(id.clone());
                id
            }
        };
        // 密码、口令先存进系统的凭据管理器（可能要等用户解锁钥匙圈，在后台做），存完再连：连接时读它
        let app = self.app.clone();
        let saving = cx.background_executor().spawn(async move {
            match secret {
                Some(secret) => crate::secrets::set(&server, &secret).err(),
                None => None,
            }
        });
        cx.spawn(async move |this, cx| {
            let failed = saving.await;
            this.update(cx, |this, cx| {
                if let Some(err) = failed {
                    this.problem = Some(tf!("密码保存失败：{err}。连接时请重新输入。", err).into());
                }
                app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 关掉这一页（标签上的 ×、Ctrl+W）：连上了的留着，没连上的同「取消」。
    pub fn close(&mut self, cx: &mut Context<Self>) {
        match self.status(cx) {
            Step::Ready(_) => cx.emit(HostAddEvent::Close),
            _ => self.cancel(cx),
        }
    }

    /// 「取消」：已经存下的移除（连得上才算添加）。
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.added.take() {
            crate::secrets::delete(&id);
            self.app.update(cx, |app, cx| app.remove_server(&id, cx));
        }
        cx.emit(HostAddEvent::Close);
    }

    fn status(&self, cx: &App) -> Step {
        let Some(id) = &self.added else {
            return Step::Form;
        };
        let app = self.app.read(cx);
        match app.status(id) {
            ConnStatus::Idle | ConnStatus::Connecting => Step::Connecting(app.connecting_text(id)),
            ConnStatus::Ready(conn) => Step::Ready(
                tf!(
                    "kuaid {version} · git {git}",
                    version = conn.hello.version,
                    git = conn.hello.git.trim_start_matches("git version ")
                )
                .into(),
            ),
            ConnStatus::Failed(err) => Step::Failed(err),
        }
    }

    fn field(label: &'static str, child: impl IntoElement, cx: &App) -> Div {
        v_flex()
            .gap(px(5.))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(child)
    }

    fn segment(
        id: &'static str,
        label: &'static str,
        on: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self) + 'static,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        div()
            .id(id)
            .px(px(14.))
            .h(px(26.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .text_sm()
            .cursor_pointer()
            .when(on, |seg| seg.bg(theme.background).shadow_sm())
            .when(!on, |seg| seg.text_color(theme.muted_foreground))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                pick(this);
                cx.notify();
            }))
    }

    fn render_form(&self, step: &Step, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, secondary, danger) = (
            theme.muted_foreground,
            theme.primary,
            theme.secondary,
            theme.danger,
        );
        let busy = matches!(step, Step::Connecting(_));
        let done = matches!(step, Step::Ready(_));
        // ~/.ssh/config 里的主机：点了填进地址
        let hosts = fr_core::ssh::user_config_hosts();
        let address = self.address.clone();
        let pick_host = (!hosts.is_empty()).then(|| {
            Button::new("add-ssh-config")
                .ghost()
                .xsmall()
                .label(tr("从 ~/.ssh/config 选择"))
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    menu = menu.min_w(px(260.)).max_h(px(360.)).scrollable(true);
                    for host in &hosts {
                        let (address, host) = (address.clone(), host.clone());
                        menu = menu.item(
                            PopupMenuItem::new(host.clone())
                                .icon(ui::icon(IconName::Server))
                                .on_click(move |_, window, cx| {
                                    let host = host.clone();
                                    address
                                        .update(cx, |input, cx| input.set_value(host, window, cx));
                                }),
                        );
                    }
                    menu
                })
        });
        let auth = h_flex()
            .p(px(2.))
            .rounded(px(7.))
            .bg(secondary)
            .child(Self::segment(
                "add-auth-key",
                tr("密钥"),
                self.auth == Auth::Key,
                cx,
                |this| this.auth = Auth::Key,
            ))
            .child(Self::segment(
                "add-auth-password",
                tr("密码"),
                self.auth == Auth::Password,
                cx,
                |this| this.auth = Auth::Password,
            ));
        let secret: AnyElement = match (self.auth, self.key_from) {
            (Auth::Password, _) => {
                Self::field(tr("密码"), Input::new(&self.password).mask_toggle(), cx)
                    .into_any_element()
            }
            (Auth::Key, KeyFrom::File) => v_flex()
                .gap(px(12.))
                .child(Self::field(tr("私钥文件"), Input::new(&self.key_file), cx))
                .child(Self::field(
                    tr("私钥口令"),
                    Input::new(&self.passphrase).mask_toggle(),
                    cx,
                ))
                .into_any_element(),
            (Auth::Key, KeyFrom::Default) => h_flex()
                .gap(px(6.))
                .text_xs()
                .text_color(muted)
                .child(tr("使用默认密钥和 ssh-agent。"))
                .child(
                    div()
                        .id("add-key-file")
                        .text_color(primary)
                        .cursor_pointer()
                        .child(tr("指定私钥文件…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.key_from = KeyFrom::File;
                            cx.notify();
                        })),
                )
                .into_any_element(),
        };
        // 高级：端口、跳板机、初始目录
        let advanced = self.advanced.then(|| {
            let app = self.app.read(cx);
            let jump_name: SharedString = match &self.jump {
                Some(id) => app.machine_name(id),
                None => tr("直接连接").into(),
            };
            let servers: Vec<(String, SharedString)> = app
                .settings
                .servers
                .iter()
                .filter(|server| Some(&server.id) != self.added.as_ref())
                .map(|server| (server.id.clone(), server.name.clone().into()))
                .collect();
            let this = cx.entity().downgrade();
            let jump = Button::new("add-jump")
                .outline()
                .small()
                .label(jump_name)
                .dropdown_caret(true)
                .dropdown_menu(move |mut menu, _, _| {
                    let direct = this.clone();
                    menu = menu.item(PopupMenuItem::new(tr("直接连接")).on_click(
                        move |_, _, cx| {
                            direct
                                .update(cx, |this, cx| {
                                    this.jump = None;
                                    cx.notify();
                                })
                                .ok();
                        },
                    ));
                    if !servers.is_empty() {
                        menu = menu.separator();
                    }
                    for (id, name) in &servers {
                        let (this, id) = (this.clone(), id.clone());
                        menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                            move |_, _, cx| {
                                let id = id.clone();
                                this.update(cx, |this, cx| {
                                    this.jump = Some(id);
                                    cx.notify();
                                })
                                .ok();
                            },
                        ));
                    }
                    menu
                });
            v_flex()
                .gap(px(12.))
                .p(px(14.))
                .rounded(px(9.))
                .border_1()
                .border_color(cx.theme().border)
                .child(Self::field(
                    tr("端口"),
                    div().w(px(110.)).child(Input::new(&self.port)),
                    cx,
                ))
                .child(Self::field(tr("跳板机"), h_flex().child(jump), cx))
                .child(Self::field(tr("初始目录"), Input::new(&self.start_dir), cx))
        });
        let buttons = (!done).then(|| {
            let failed = matches!(step, Step::Failed(_));
            h_flex()
                .gap(px(8.))
                .pt(px(4.))
                .child(
                    Button::new("add-connect")
                        .primary()
                        .label(match failed {
                            true => tr("重新连接"),
                            false => tr("连接"),
                        })
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
                )
                .child(
                    Button::new("add-cancel")
                        .label(tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
                .child(div().flex_1())
                .when(failed, |row| {
                    row.child(
                        Button::new("add-keep")
                            .ghost()
                            .label(tr("仍然保存"))
                            .tooltip(tr("保存这台主机，稍后再连接"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(HostAddEvent::Close))),
                    )
                })
        });
        v_flex()
            .w(px(470.))
            .flex_none()
            .gap(px(14.))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("添加主机")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(tr(
                                "主机要求：x86_64（amd64）的 Linux 或 Windows，Git 2.31 及以上。",
                            )),
                    ),
            )
            .child(
                v_flex()
                    .gap(px(5.))
                    .child(
                        h_flex()
                            .child(div().text_sm().text_color(muted).child(tr("主机")))
                            .child(div().flex_1())
                            .children(pick_host),
                    )
                    .child(Input::new(&self.address).large()),
            )
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .child(Self::field(tr("登录方式"), h_flex().child(auth), cx))
            .child(secret)
            .child(Self::field(tr("名称"), Input::new(&self.name), cx))
            .child(
                div()
                    .id("add-advanced")
                    .text_sm()
                    .text_color(primary)
                    .cursor_pointer()
                    .child(match self.advanced {
                        true => tr("▾ 高级：端口、跳板机、初始目录"),
                        false => tr("▸ 高级：端口、跳板机、初始目录"),
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.advanced = !this.advanced;
                        cx.notify();
                    })),
            )
            .children(advanced)
            .children(buttons)
            .into_any_element()
    }

    /// 右边：连接到哪一步了。
    fn render_progress(&self, step: &Step, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel, success, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.sidebar,
            theme.success,
            theme.danger,
        );
        let card = v_flex()
            .gap(px(10.))
            .p(px(18.))
            .rounded(px(10.))
            .border_1()
            .border_color(border)
            .bg(panel);
        let name: SharedString = self
            .added
            .as_ref()
            .map(|id| self.app.read(cx).machine_name(id))
            .unwrap_or_default();
        let body = match step {
            Step::Form => card
                .border_dashed()
                .items_center()
                .py(px(30.))
                .text_sm()
                .text_color(muted)
                .child(ui::icon(IconName::Plug))
                .child(tr("填好主机后点「连接」。"))
                .child(tr("连得上才算添加；连不上时这里写明原因。")),
            Step::Connecting(text) => card
                .child(
                    h_flex().gap(px(10.)).child(Spinner::new().small()).child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tf!("正在连接 {name}", name = name.as_ref())),
                    ),
                )
                .child(div().text_sm().text_color(muted).child(text.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr(
                            "第一次连接会请你确认主机密钥指纹，并在主机的 ~/.kuai/ 安装 kuaid。",
                        )),
                ),
            Step::Failed(err) => {
                let (app, id) = (self.app.clone(), self.added.clone().unwrap_or_default());
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(danger))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("没连上 {name}", name = name.as_ref())),
                        ),
                )
                .child(div().text_sm().whitespace_normal().child(err.clone()))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(tr("可在左边修改后重新连接。")),
                        )
                        .child(
                            Button::new("add-diagnose")
                                .small()
                                .label(tr("诊断…"))
                                .on_click(move |_, window, cx| {
                                    crate::diagnose::Diagnose::open(
                                        app.clone(),
                                        &id,
                                        None,
                                        window,
                                        cx,
                                    )
                                }),
                        ),
                )
            }
            Step::Ready(text) => {
                let id = self.added.clone().unwrap_or_default();
                let (here, fresh) = (id.clone(), id);
                card.child(
                    h_flex()
                        .gap(px(8.))
                        .child(div().size(px(8.)).rounded_full().bg(success))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(tf!("已连接 {name}", name = name.as_ref())),
                        ),
                )
                .child(div().text_sm().text_color(muted).child(text.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr("打开后可添加主机上的仓库、克隆或新建项目。")),
                )
                .child(
                    h_flex()
                        .gap(px(8.))
                        .pt(px(6.))
                        .child(
                            Button::new("add-open")
                                .primary()
                                .label(tf!("打开 {name}", name = name.as_ref()))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: here.clone(),
                                        fresh: false,
                                    })
                                })),
                        )
                        .child(
                            Button::new("add-open-fresh")
                                .label(tr("在新窗口打开"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(HostAddEvent::Open {
                                        id: fresh.clone(),
                                        fresh: true,
                                    })
                                })),
                        ),
                )
            }
        };
        v_flex()
            .flex_1()
            .min_w(px(280.))
            .pt(px(58.))
            .child(body)
            .into_any_element()
    }
}

/// 走到哪一步了。
enum Step {
    Form,
    Connecting(SharedString),
    Failed(SharedString),
    Ready(SharedString),
}

impl Render for HostAdd {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let step = self.status(cx);
        let form = self.render_form(&step, cx);
        let progress = self.render_progress(&step, cx);
        div()
            .id("host-add")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .items_start()
                    .gap(px(34.))
                    .w_full()
                    .max_w(px(1040.))
                    .mx_auto()
                    .px(px(40.))
                    .py(px(28.))
                    .child(form)
                    .child(progress),
            )
    }
}
