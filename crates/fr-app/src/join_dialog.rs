//! 「加入已有主机」：粘贴加入码，或者输入短码和地址；没有加入码的用那台的密码。本机不可连接其他主机时是「连接其他主机」：向别的主机
//! 请求，或者输入加入码。

use fr_channel::SecretKind;
use fr_core::i18n::tr;
use fr_core::join::{self, Invite, JoinAsk, Joined};
use fr_core::protocol::method;
use fr_core::ssh::Target;
use fr_core::store::Op;
use fr_core::tf;
use fr_front::roll::RollView;
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::machines::LOCAL;
use fr_ui::settings::{Auth, Server};
use fr_ui::sync::HostSync;
use fr_ui::{lay, roll, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// 请求，在别处允许
    Ask,
    Code,
    Password,
}

enum Phase {
    Form,
    /// 正在加入
    Busy,
    /// 用密码：等连上（名单里的编号）
    Connecting(String),
    /// 等别处允许
    Waiting,
    Done(Joined),
}

pub struct JoinDialog {
    app: Entity<AppState>,
    /// 本机已经在名单里，只是不可连接其他主机
    open: bool,
    way: Way,
    phase: Phase,
    problem: Option<SharedString>,
    code: Entity<InputState>,
    address: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    name: Entity<InputState>,
    _job: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// 打开「加入已有主机」；本机已经在名单里、不可连接其他主机的是「连接其他主机」。
pub fn show(app: &Entity<AppState>, window: &mut Window, cx: &mut App) {
    let app = app.clone();
    let view = cx.new(|cx| JoinDialog::new(app, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
        let (enter, closing) = (view.clone(), view.clone());
        dialog
            .w(px(480.))
            .overlay_closable(false)
            .on_ok(move |_, window, cx| {
                enter.update(cx, |view, cx| view.submit(window, cx));
                false
            })
            .on_close(move |_, window, cx| closing.update(cx, |view, cx| view.closing(window, cx)))
            .child(view.clone())
    });
}

impl JoinDialog {
    fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = roll::view(&app, cx).unwrap_or_default();
        let mut field = |hint: String, value: &str| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value.to_string(), window, cx);
                state
            })
        };
        let code = field(tr("在已有主机的「添加主机」中生成").into(), "");
        let address = field(tr("已有主机的地址").into(), "");
        let user = field(tr("留空使用本机用户名").into(), "");
        let password = field(String::new(), "");
        let name = field(String::new(), &view.own.name);
        password.update(cx, |state, cx| state.set_masked(true, window, cx));
        let mut subscriptions: Vec<Subscription> = [&code, &address, &user, &password, &name]
            .into_iter()
            .map(|input| {
                cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.problem = None;
                    }
                    cx.notify()
                })
            })
            .collect();
        let sync = HostSync::of(&app, LOCAL, cx);
        subscriptions.push(cx.observe_in(&sync, window, |this, _, window, cx| {
            this.answered(window, cx)
        }));
        subscriptions.push(cx.observe_in(&app, window, |this, _, window, cx| {
            this.connected(window, cx)
        }));
        let open = view.listed && !view.can;
        Self {
            app,
            open,
            way: if open { Way::Ask } else { Way::Code },
            phase: match open && view.asked {
                true => Phase::Waiting,
                false => Phase::Form,
            },
            problem: None,
            code,
            address,
            user,
            password,
            name,
            _job: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        let input = match self.way {
            Way::Password => &self.address,
            _ => &self.code,
        };
        if self.way != Way::Ask {
            input.focus_handle(cx).focus(window, cx);
        }
    }

    fn text(input: &Entity<InputState>, cx: &App) -> String {
        input.read(cx).value().trim().to_string()
    }

    /// 只有短码：还要地址。
    fn short(&self, cx: &App) -> bool {
        self.way == Way::Code && join::clean(&Self::text(&self.code, cx)).is_some()
    }

    fn ready(&self, cx: &App) -> bool {
        let filled = |input: &Entity<InputState>| !Self::text(input, cx).is_empty();
        match self.way {
            Way::Ask => true,
            Way::Password => filled(&self.address) && filled(&self.password),
            Way::Code => match self.short(cx) {
                true => filled(&self.address),
                false => Invite::decode(&Self::text(&self.code, cx)).is_some(),
            },
        }
    }

    /// 填的地址和用户名。
    fn destination(&self, cx: &App) -> String {
        let mut target = Target::parse(&Self::text(&self.address, cx));
        let user = Self::text(&self.user, cx);
        if !user.is_empty() {
            target.user = user;
        }
        target.compose()
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Phase::Done(_) = self.phase {
            return window.close_dialog(cx);
        }
        if !matches!(self.phase, Phase::Form) || !self.ready(cx) {
            return;
        }
        self.problem = None;
        match self.way {
            Way::Ask => {
                self.phase = Phase::Waiting;
                roll::ask(&self.app, false, window, cx);
            }
            Way::Code => {
                self.rename(cx);
                let destination = match self.short(cx) {
                    true => self.destination(cx),
                    false => String::new(),
                };
                let ask = JoinAsk {
                    code: Self::text(&self.code, cx),
                    destination,
                    server: String::new(),
                };
                self.join(ask, window, cx);
            }
            Way::Password => {
                self.rename(cx);
                self.connect(window, cx);
            }
        }
        cx.notify();
    }

    /// 改了本机名称的先存：加入时报的就是新的。
    fn rename(&self, cx: &mut Context<Self>) {
        let label = Self::text(&self.name, cx);
        let was = roll::view(&self.app, cx).map(|view| view.own.name);
        if !self.open && was.as_deref() != Some(label.as_str()) {
            self.app.update(cx, |app, cx| {
                app.apply(LOCAL, vec![Op::SetLabel { label }], cx)
            });
        }
    }

    fn join(&mut self, ask: JoinAsk, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(LOCAL) else {
            self.problem = Some(tr("主机未连接").into());
            return;
        };
        self.phase = Phase::Busy;
        let call = conn.host_act::<Joined>(method::HOST_JOIN, &ask);
        self._job = cx.spawn_in(window, async move |this, cx| {
            let joined = async {
                let mut joined = call.await?;
                if let Some(elevate) = joined.elevate.take()
                    && let Err(err) = fr_ui::elevate::run_for(&conn, elevate).await
                {
                    // 已经加入了，只是别的主机还不能凭钥匙登录这台
                    log::warn!("Could not write host keys: {err:#}");
                }
                anyhow::Ok(joined)
            };
            let joined = joined.await;
            this.update_in(cx, |this, _, cx| {
                match joined {
                    Ok(joined) => this.phase = Phase::Done(joined),
                    Err(err) => {
                        this.problem = Some(format!("{err:#}").into());
                        this.phase = Phase::Form;
                        this.drop_added(&ask.server, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// 用密码：先照普通的主机添加、连上（要核对主机密钥的由它问），连上了再加入（[`Self::connected`]）。
    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let server = Server {
            destination: self.destination(cx),
            auth: Auth::Password,
            ..Server::default()
        };
        let secret = Self::text(&self.password, cx);
        let app = self.app.clone();
        let Some(id) = app.update(cx, |app, cx| app.add_server(server.clone(), cx)) else {
            return;
        };
        self.phase = Phase::Connecting(id.clone());
        let (kind, binding) = (Some(SecretKind::Password), Some(server.binding()));
        let saving = app.update(cx, |app, cx| {
            app.set_host_secret(&id, secret, kind, binding, cx)
        });
        self._job = cx.spawn_in(window, async move |_, cx| {
            if let Err(err) = saving.await {
                // 没存上的连接时再问
                log::warn!("Could not save host password: {err:#}");
            }
            cx.update(|_, cx| app.update(cx, |app, cx| drop(app.connect_fresh(&id, cx))))
                .ok();
        });
    }

    fn connected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Connecting(id) = &self.phase else {
            return;
        };
        let id = id.clone();
        match self.app.read(cx).status(&id) {
            ConnStatus::Ready(_) => {
                let ask = JoinAsk {
                    server: id,
                    ..JoinAsk::default()
                };
                self.join(ask, window, cx);
            }
            ConnStatus::Failed(err) => {
                self.problem = Some(err);
                self.phase = Phase::Form;
                self.drop_added(&id, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    /// 没加入成：为它添加的那台不留。
    fn drop_added(&self, id: &str, cx: &mut Context<Self>) {
        if !id.is_empty() {
            self.app.update(cx, |app, cx| app.remove_server(id, cx));
        }
    }

    /// 请求有答复了没有。
    fn answered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !matches!(self.phase, Phase::Waiting) {
            return;
        }
        let Some(view) = roll::view(&self.app, cx) else {
            return;
        };
        if view.can {
            self.phase = Phase::Form;
            window.close_dialog(cx);
            window.push_notification(Notification::success(tr("已可连接其他主机")), cx);
        }
    }

    fn closing(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Phase::Connecting(id) = &self.phase {
            let id = id.clone();
            self.phase = Phase::Form;
            self.drop_added(&id, cx);
        }
    }

    fn radio(&self, way: Way, id: &'static str, view: &RollView, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let (label, note): (_, SharedString) = match way {
            Way::Ask => (
                tr("在其他主机上允许"),
                match view.able.is_empty() {
                    true => tr("向其他主机发送请求").into(),
                    false => tf!("向 {names} 发送请求", names = view.able.join(tr("、"))).into(),
                },
            ),
            _ => (
                tr("输入加入码"),
                tr("在其他主机的「添加主机」中生成").into(),
            ),
        };
        v_flex()
            .gap(px(3.))
            .child(
                Radio::new(id)
                    .label(label)
                    .checked(self.way == way)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.way = way;
                        this.problem = None;
                        this.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .pl(px(24.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .whitespace_normal()
                    .child(note),
            )
    }

    fn render_form(&mut self, cx: &mut Context<Self>) -> Div {
        let row = |label: &'static str, input: &Entity<InputState>, cx: &App| {
            lay::form_row(label, ui::input(input, cx).aria_label(label), cx)
        };
        let ways = self.open.then(|| {
            let view = roll::view(&self.app, cx).unwrap_or_default();
            v_flex()
                .gap(px(12.))
                .child(self.radio(Way::Ask, "join-ask", &view, cx))
                .child(self.radio(Way::Code, "join-code", &view, cx))
        });
        let full = Invite::decode(&Self::text(&self.code, cx));
        let from = full.and_then(|invite| invite.a.first().cloned());
        let (code, password) = (self.way == Way::Code, self.way == Way::Password);
        let place = password || self.short(cx);
        let other = (!self.open).then(|| {
            let label = match password {
                true => tr("使用加入码"),
                false => tr("使用主机密码"),
            };
            h_flex().child(
                ui::link_text("join-other", label, cx)
                    .test_support()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.way = if password { Way::Code } else { Way::Password };
                        this.problem = None;
                        this.focus(window, cx);
                        cx.notify();
                    })),
            )
        });
        v_flex()
            .gap(px(14.))
            .children(ways)
            .when(code, |form| {
                form.child(row(tr("加入码"), &self.code, cx)).children(
                    from.map(|from| lay::form_row(Empty, lay::form_note(from, cx), cx).mt(px(-8.))),
                )
            })
            .when(place, |form| {
                form.child(row(tr("主机地址"), &self.address, cx))
                    .child(row(tr("用户名"), &self.user, cx))
            })
            .when(password, |form| {
                form.child(row(tr("密码"), &self.password, cx))
            })
            .when(!self.open, |form| {
                form.child(row(tr("本机名称"), &self.name, cx))
            })
            .children(self.problem.clone().map(|problem| {
                div()
                    .id("join-problem")
                    .test_support()
                    .aria_label(problem.clone())
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .children(other)
    }

    fn render_done(&self, joined: &Joined, cx: &App) -> Div {
        let text = match joined.limited {
            true => tf!(
                "{name} 不可连接其他主机，无法代为允许。已向其他主机发送请求，允许后此主机即可连接。",
                name = joined.name.as_str()
            ),
            false => tf!(
                "名单中另有 {n} 台主机。远程、插件、预设和界面设置正在同步。",
                n = joined.hosts
            ),
        };
        div()
            .text_size(ui::text_px(13.5))
            .text_color(cx.theme().muted_foreground)
            .whitespace_normal()
            .child(text)
    }
}

impl Render for JoinDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let busy = |text: SharedString| {
            h_flex()
                .py(px(8.))
                .gap(px(10.))
                .child(fr_ui::marks::sticks(15.))
                .child(div().text_size(ui::text_px(13.5)).child(text))
        };
        let (title, body) = match &self.phase {
            Phase::Done(joined) => {
                let joined = joined.clone();
                (tr("已加入"), self.render_done(&joined, cx))
            }
            Phase::Busy => (tr("加入已有主机"), busy(tr("正在加入…").into())),
            Phase::Connecting(id) => {
                let text = self.app.read(cx).connecting_text(id);
                (tr("加入已有主机"), busy(text))
            }
            Phase::Waiting => {
                let view = roll::view(&self.app, cx).unwrap_or_default();
                let names = view.able.join(tr("、"));
                let note = match names.is_empty() {
                    true => tr("请在其他主机或手机上允许。").to_string(),
                    false => tf!("请在 {names} 或手机上允许。", names),
                };
                let note = div()
                    .pl(px(25.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .whitespace_normal()
                    .child(note);
                let body = v_flex().child(busy(tr("等待允许").into())).child(note);
                (tr("连接其他主机"), body)
            }
            Phase::Form => {
                let title = match self.open {
                    true => tr("连接其他主机"),
                    false => tr("加入已有主机"),
                };
                (title, self.render_form(cx))
            }
        };
        let (done, waiting) = (
            matches!(self.phase, Phase::Done(_)),
            matches!(self.phase, Phase::Waiting),
        );
        let form = matches!(self.phase, Phase::Form);
        let cancel = (!done).then(|| {
            let label = match waiting {
                true => tr("取消请求"),
                false => tr("取消"),
            };
            Button::new("join-cancel")
                .secondary()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if waiting {
                        roll::ask(&this.app, true, window, cx);
                    }
                    window.close_dialog(cx);
                }))
        });
        let label = match (done, self.way) {
            (true, _) => tr("完成"),
            (_, Way::Ask) => tr("发送请求"),
            _ => tr("加入"),
        };
        let ready = done || (form && self.ready(cx));
        let ok = (!waiting).then(|| {
            Button::new("join-ok")
                .primary()
                .label(label)
                .disabled(!ready)
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        });
        v_flex()
            .gap(px(16.))
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(body)
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1())
                    .children(cancel)
                    .children(ok),
            )
    }
}
