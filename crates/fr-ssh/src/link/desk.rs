//! 桌面：找路（[`road`](super::road)）、问登录、连接，断了怎么办。画面是 [`fr_rdp::Desktop`]，没连上、断开的时候
//! 上面盖一层写着怎么了。
//!
//! 登录信息只存在这台电脑上（系统的凭据管理器），连上了才存。

use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_rdp::{Desktop, DesktopEvent, End, Live, Look, Plan};
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::{plugin_form, secrets, ui};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::LinkTo;
use super::road::{self, Road, Stop};
use crate::ssh::{busy_title, cover, dot_title, route_graph, route_once, why};

/// 网络断了自己重连几次，隔多久试一次（一次比一次久，到这么久为止）。
const TRIES: u32 = 10;
const LONGEST: Duration = Duration::from_secs(15);

/// 四个角的圆角，和远程页的网页一样。
const RADIUS: Pixels = px(14.);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum State {
    /// 正在找路、登录
    Dialing,
    /// 等着填用户名、密码；为真是刚才的不对
    Asking(bool),
    Up,
    /// 断线了，正在自己重连
    Again,
    /// 主机没开远程桌面
    Off,
    Failed(SharedString),
    /// 断开了，附原因；自己断开、在远程里注销的没有
    Lost(Option<SharedString>),
}

pub(super) enum DeskEvent {
    /// 状态、设定变了
    Changed,
    /// 远程那边要进、出全屏
    Full(bool),
    /// 不连了
    Quit,
}

impl EventEmitter<DeskEvent> for DeskView {}

#[derive(Clone)]
struct Login {
    user: String,
    password: String,
}

pub(super) struct DeskView {
    app: Entity<AppState>,
    to: LinkTo,
    view: Entity<Desktop>,
    state: State,
    look: Look,
    login: Option<Login>,
    /// 存着的还没读
    unread: bool,
    /// 连上以后存、删登录信息：刚填过的才有
    keeping: Option<bool>,
    keep: bool,
    user: Entity<InputState>,
    password: Entity<InputState>,
    road: Option<Road>,
    /// 这次断线以后自己试了几次
    tries: u32,
    /// 现在这次连接是按「所有显示器」连的：全屏由控件自己做
    spread: bool,
    _dial: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// 换窗口时交过去的。
pub(super) struct Moved {
    live: Option<Live>,
    state: State,
    look: Look,
    spread: bool,
    login: Option<Login>,
    road: Option<Road>,
}

impl DeskView {
    pub(super) fn new(
        app: Entity<AppState>,
        to: LinkTo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(app, to, window, cx);
        this.dial(window, cx);
        this
    }

    fn blank(
        app: Entity<AppState>,
        to: LinkTo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let view = cx.new(|cx| Desktop::new(window, cx));
        let user = cx.new(|cx| InputState::new(window, cx));
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let entered = |this: &mut Self,
                       _: &Entity<InputState>,
                       event: &InputEvent,
                       window: &mut Window,
                       cx: &mut Context<Self>| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
        };
        let subscriptions = vec![
            cx.subscribe_in(&view, window, Self::heard),
            cx.subscribe_in(&user, window, entered),
            cx.subscribe_in(&password, window, entered),
        ];
        Self {
            app,
            to,
            view,
            state: State::Dialing,
            look: Look::default(),
            login: None,
            unread: true,
            keeping: None,
            keep: true,
            user,
            password,
            road: None,
            tries: 0,
            spread: false,
            _dial: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn state(&self) -> &State {
        &self.state
    }

    pub(super) fn look(&self) -> Look {
        self.look
    }

    pub(super) fn spread(&self) -> bool {
        self.spread
    }

    /// 登录用的账户。
    pub(super) fn account(&self) -> Option<&str> {
        self.login.as_ref().map(|login| login.user.as_str())
    }

    /// 鼠标在桌面上时，它在窗口里的位置。
    pub(super) fn pointer(&self, cx: &App) -> Option<Point<Pixels>> {
        self.view.read(cx).pointer()
    }

    /// 交给另一个窗口里的（[`Self::unpack`]），连接不断。
    pub(super) fn pack(&mut self, cx: &mut Context<Self>) -> Moved {
        Moved {
            live: self.view.update(cx, |view, cx| view.take(cx)),
            state: self.state.clone(),
            look: self.look,
            spread: self.spread,
            login: self.login.take(),
            road: self.road.take(),
        }
    }

    pub(super) fn unpack(
        app: Entity<AppState>,
        to: LinkTo,
        moved: Moved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(app, to, window, cx);
        (this.look, this.login, this.road) = (moved.look, moved.login, moved.road);
        match (moved.live, moved.state) {
            (Some(live), State::Up) => {
                (this.state, this.spread) = (State::Up, moved.spread);
                (this.view).update(cx, |view, cx| view.adopt(live, window, cx));
            }
            // 正在连、正在填的从头来
            (_, State::Up | State::Dialing | State::Again | State::Asking(_)) => {
                this.dial(window, cx)
            }
            (_, state) => this.state = state,
        }
        this
    }

    // ---- 连接 ----

    /// 从头连：先找路，要登录信息的再问。
    pub(super) fn dial(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tries = 0;
        self.look_for(State::Dialing, Duration::ZERO, window, cx);
    }

    fn look_for(
        &mut self,
        state: State,
        wait: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view.update(cx, |view, cx| view.disconnect(cx));
        self.road = None;
        let (app, to) = (self.app.clone(), self.to.clone());
        self._dial = Some(cx.spawn_in(window, async move |this, cx| {
            if !wait.is_zero() {
                cx.background_executor().timer(wait).await;
            }
            let found = road::find(app, to, cx).await;
            this.update_in(cx, |this, window, cx| this.found(found, window, cx))
                .ok();
        }));
        self.set_state(state, cx);
    }

    fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.emit(DeskEvent::Changed);
        cx.notify();
    }

    fn found(&mut self, found: Result<Road, Stop>, window: &mut Window, cx: &mut Context<Self>) {
        let road = match found {
            Ok(road) => road,
            Err(Stop::Off) => return self.set_state(State::Off, cx),
            Err(Stop::Failed(why)) if self.tries > 0 => return self.heal(why, window, cx),
            Err(Stop::Failed(why)) => return self.set_state(State::Failed(why), cx),
        };
        if self.login.is_none() && std::mem::take(&mut self.unread) {
            let saved = secrets::desktop(&self.to.secret());
            self.login = saved.map(|(user, password)| Login { user, password });
        }
        let user = road.user.clone();
        self.road = Some(road);
        match self.login.is_some() {
            true => self.log_in(cx),
            false => self.ask(&user, false, window, cx),
        }
    }

    fn log_in(&mut self, cx: &mut Context<Self>) {
        let (Some(road), Some(login)) = (&self.road, &self.login) else {
            return;
        };
        let plan = Plan {
            server: road.server.clone(),
            port: road.port,
            direct: road.direct,
            user: login.user.clone(),
            password: login.password.clone(),
            title: self.to.name(self.app.read(cx)).to_string(),
            look: self.look,
        };
        self.spread = self.look.all_monitors;
        self.view.update(cx, |view, cx| view.connect(plan, cx));
        let again = self.tries > 0;
        self.set_state(if again { State::Again } else { State::Dialing }, cx);
    }

    fn heard(
        &mut self,
        _: &Entity<Desktop>,
        event: &DesktopEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DesktopEvent::Up => {
                self.tries = 0;
                self.keep_login();
                self.set_state(State::Up, cx);
            }
            DesktopEvent::Again => self.set_state(State::Again, cx),
            DesktopEvent::Full(full) => cx.emit(DeskEvent::Full(*full)),
            DesktopEvent::Focused => {}
            DesktopEvent::Down(End::Refused) => {
                let user = self.login.take().map(|login| login.user);
                self.ask(&user.unwrap_or_default(), true, window, cx);
            }
            DesktopEvent::Down(End::Left) => self.set_state(State::Lost(None), cx),
            DesktopEvent::Down(End::Failed(why)) if self.tries == 0 => {
                self.set_state(State::Failed(why.clone().into()), cx)
            }
            DesktopEvent::Down(End::Lost(why)) => {
                self.set_state(State::Lost(Some(why.clone().into())), cx)
            }
            DesktopEvent::Down(End::Cut(why) | End::Failed(why)) => {
                self.heal(why.clone().into(), window, cx)
            }
        }
    }

    /// 网络断的：过一会儿自己再连，试够了才写断开。
    fn heal(&mut self, why: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if self.tries >= TRIES {
            return self.set_state(State::Lost(Some(why)), cx);
        }
        let wait = Duration::from_secs(1 << self.tries.min(4)).min(LONGEST);
        self.tries += 1;
        self.look_for(State::Again, wait, window, cx);
    }

    // ---- 登录信息 ----

    fn ask(&mut self, user: &str, refused: bool, window: &mut Window, cx: &mut Context<Self>) {
        // 换主机、换页时填到一半的留着
        if !user.is_empty() && self.user.read(cx).value().is_empty() {
            (self.user).update(cx, |input, cx| input.set_value(user, window, cx));
        }
        (self.password).update(cx, |input, cx| input.set_value("", window, cx));
        let known = !self.user.read(cx).value().is_empty();
        let first = if known { &self.password } else { &self.user };
        let focus = first.read(cx).focus_handle(cx);
        self.set_state(State::Asking(refused), cx);
        // 等着的时候焦点在这里才挪：人可能已经切到别的页打字去了
        if self.view.read(cx).focus_handle(cx).is_focused(window) {
            focus.focus(window, cx);
        }
    }

    /// 「更改登录信息…」
    pub(super) fn change_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 正在找路、等着再连的也停下，不然过一会儿把填到一半的冲掉
        (self.tries, self._dial) = (0, None);
        self.view.update(cx, |view, cx| view.disconnect(cx));
        let user = self.login.take().map(|login| login.user);
        self.view.read(cx).focus_handle(cx).focus(window, cx);
        self.ask(&user.unwrap_or_default(), false, window, cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user.read(cx).value().trim().to_string();
        let password = self.password.read(cx).value().to_string();
        if user.is_empty() || password.is_empty() {
            return;
        }
        (self.password).update(cx, |input, cx| input.set_value("", window, cx));
        self.login = Some(Login { user, password });
        self.keeping = Some(self.keep);
        self.view.read(cx).focus_handle(cx).focus(window, cx);
        match self.road.is_some() {
            true => self.log_in(cx),
            // 改登录信息以前转发已经停了
            false => self.dial(window, cx),
        }
    }

    /// 刚填的连上了：照「保存密码」存下，没选的把以前存的删掉。
    fn keep_login(&mut self) {
        let (Some(keep), Some(login)) = (self.keeping.take(), &self.login) else {
            return;
        };
        let login = keep.then_some((login.user.as_str(), login.password.as_str()));
        if let Err(err) = secrets::keep_desktop(&self.to.secret(), login) {
            log::warn!("Could not save remote desktop sign-in: {err}");
        }
    }

    // ---- 显示设定 ----

    pub(super) fn set_look(&mut self, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.look, look);
        let done = self.view.read(cx).set_look(was, look);
        // 连接时才定的几样：重新连一次
        if !done && self.login.is_some() {
            self.dial(window, cx);
        }
        cx.emit(DeskEvent::Changed);
        cx.notify();
    }

    /// 全屏了没有。
    pub(super) fn set_full(&mut self, full: bool, cx: &mut Context<Self>) {
        self.view.read(cx).set_full(full);
        // 从「所有显示器」出来：以后照窗口来
        if !full {
            self.look.all_monitors = false;
        }
        cx.notify();
    }

    // ---- 画 ----

    fn render_login(&self, refused: bool, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let danger = cx.theme().danger;
        let keep = Switch::new("desk-keep")
            .small()
            .checked(self.keep)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.keep = *on;
                cx.notify();
            }));
        let inner = v_flex()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tf!("登录 {name}", name)),
            )
            .child(
                v_flex()
                    .w(px(380.))
                    .max_w_full()
                    .gap(px(10.))
                    .child(plugin_form::row(
                        tr("用户名"),
                        false,
                        ui::input(&self.user, cx),
                        cx,
                    ))
                    .child(plugin_form::row(
                        tr("密码"),
                        false,
                        ui::input(&self.password, cx),
                        cx,
                    ))
                    .children(refused.then(|| {
                        div()
                            .id("desk-refused")
                            .test_support()
                            .text_size(ui::text_px(13.))
                            .text_color(danger)
                            .child(tr("用户名或密码不正确"))
                    }))
                    .child(plugin_form::row(
                        tr("保存密码"),
                        false,
                        h_flex().h(px(32.)).child(keep),
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        Button::new("desk-login")
                            .primary()
                            .label(tr("连接"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    )
                    .child(Self::quit_button(tr("取消"), cx)),
            );
        cover(inner, cx)
    }

    fn quit_button(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("desk-quit")
            .secondary()
            .label(label)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DeskEvent::Quit)))
    }

    fn redial_button(label: &'static str, cx: &mut Context<Self>) -> Button {
        Button::new("desk-redial")
            .primary()
            .label(label)
            .on_click(cx.listener(|this, _, window, cx| {
                this.view.read(cx).focus_handle(cx).focus(window, cx);
                this.dial(window, cx)
            }))
    }

    fn render_cover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let (name, here) = (self.to.name(app), app.machine_name(LOCAL));
        let danger = cx.theme().danger;
        let trouble = |title: String, text: SharedString, raw: bool, cx: &mut Context<Self>| {
            v_flex()
                .child(dot_title(danger, title))
                .children((!text.is_empty()).then(|| why(text, raw, cx)))
        };
        let buttons = |all: Vec<Button>| h_flex().gap(px(8.)).children(all);
        let inner = match &self.state {
            State::Up => return None,
            State::Asking(refused) => return Some(self.render_login(*refused, &name, cx)),
            State::Dialing => {
                let rows = route_once(
                    &here,
                    std::slice::from_ref(&name),
                    tr("正在连接…").into(),
                    false,
                );
                v_flex()
                    .child(busy_title(tf!("正在连接 {name}…", name)))
                    .child(route_graph(rows, cx))
                    .child(Self::quit_button(tr("取消"), cx))
            }
            State::Again => v_flex()
                .child(busy_title(tf!("正在重新连接 {name}…", name)))
                .child(Self::quit_button(tr("断开连接"), cx)),
            State::Off => {
                let hint = tr("请在该主机的「设置 → 系统 → 远程桌面」中开启。");
                trouble(tf!("{name} 未开启远程桌面", name), hint.into(), false, cx)
                    .child(Self::redial_button(tr("重试"), cx))
            }
            State::Failed(text) => {
                trouble(tf!("无法连接 {host}", host = name), text.clone(), false, cx).child(
                    buttons(vec![
                        Self::redial_button(tr("重试"), cx),
                        Self::quit_button(tr("关闭"), cx),
                    ]),
                )
            }
            State::Lost(text) => trouble(
                tr("连接已断开").to_string(),
                text.clone().unwrap_or_default(),
                false,
                cx,
            )
            .child(buttons(vec![
                Self::redial_button(tr("重新连接"), cx),
                Self::quit_button(tr("关闭"), cx),
            ])),
        };
        Some(cover(inner, cx))
    }

    /// 贴着边放（全屏）的没有圆角。
    pub(super) fn set_edge(&mut self, edge: bool, cx: &mut Context<Self>) {
        let radius = if edge { px(0.) } else { RADIUS };
        (self.view).update(cx, |view, _| view.set_corners(Corners::all(radius)));
    }
}

impl Focusable for DeskView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.state {
            State::Asking(_) => {
                let known = !self.user.read(cx).value().is_empty();
                let first = if known { &self.password } else { &self.user };
                first.read(cx).focus_handle(cx)
            }
            _ => self.view.read(cx).focus_handle(cx),
        }
    }
}

impl Render for DeskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cover = self.render_cover(cx);
        div()
            .relative()
            .size_full()
            .child(self.view.clone())
            .children(cover)
    }
}
