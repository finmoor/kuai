//! 一台主机的连接：主窗口标题栏上的一个标签，或者自己一个窗口（[`LinkPage::outside`]）。里面切换「桌面」「终端」
//! 「文件」，换过去的不断开；关掉它就是断开。设计见 `docs/design/host-desktop/`。
//!
//! - 都由这台电脑连过去，和窗口看着哪台主机无关。桌面见 [`desk`]；终端开在那台的 kuaid 里，初始目录是主目录，也
//!   列在那台的会话里；文件左边是本机，右边是那台。
//! - 标签、窗口由 fr-app 管：这里报 [`LinkEvent`]。换窗口用 [`LinkPage::pack`]、[`LinkPage::unpack`]，桌面的连接
//!   不断，终端按编号接上原来那个，文件从原来的目录开始。
//! - 顶上那一条在自己的窗口里画在标题栏上，由窗口来要（[`LinkPage::render_head`]）。

mod desk;
mod road;

use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::ssh::Target;
use fr_core::tf;
use fr_term::term_board::free_number;
use fr_term::term_end::{Ending, ask_first};
use fr_term::terminal::{Launch, TerminalView, session_key, session_number};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use futures::FutureExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::ssh::{FilesView, busy_title, cover, dot_title, tell_kept, why};
use desk::{DeskEvent, DeskView, Moved, State};

/// 顶栏的高度，同远程页
const HEAD: f32 = 48.;
/// 全屏时鼠标碰到顶边出工具条，离开它这么远收走；隔多久看一次
const PILL_ZONE: Pixels = px(56.);
const PILL_EVERY: Duration = Duration::from_millis(120);
const PILL_FIRST: Duration = Duration::from_secs(3);
/// 桌面固定的那种分辨率
const FIXED: (i32, i32) = (1920, 1080);

/// 看着哪一样。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LinkLook {
    Desk,
    Term,
    Files,
}

impl LinkLook {
    /// 主机是 Windows（`windows`）的默认开桌面；这台电脑上没有系统的远程桌面控件的开终端。
    pub fn first(windows: bool) -> LinkLook {
        match windows && fr_rdp::available() {
            true => LinkLook::Desk,
            false => LinkLook::Term,
        }
    }

    pub fn icon(self) -> IconName {
        match self {
            LinkLook::Desk => IconName::Monitor,
            LinkLook::Term => IconName::SquareTerminal,
            LinkLook::Files => IconName::Files,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            LinkLook::Desk => tr("桌面"),
            LinkLook::Term => tr("终端"),
            LinkLook::Files => tr("文件"),
        }
    }
}

/// 连的是哪台。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTo {
    /// 名单里的主机：桌面、终端、文件都有
    Machine(String),
    /// 「远程」页的 SSH 主机，由电脑 `home` 连过去。这里只有桌面，终端、文件在「远程」页
    Ssh { home: String, id: String },
}

impl LinkTo {
    pub fn name(&self, app: &AppState) -> SharedString {
        match self {
            LinkTo::Machine(key) => app.machine_name(key),
            LinkTo::Ssh { home, id } => match app.ssh_host(home, id) {
                Some(host) => host.name.into(),
                None => id.clone().into(),
            },
        }
    }

    /// 移除了、停用了。
    pub fn gone(&self, app: &AppState) -> bool {
        match self {
            LinkTo::Machine(key) => !app.knows_server(key) || app.server_disabled(key),
            // 那台没连着时列表可能还没读到
            LinkTo::Ssh { home, id } => {
                app.ssh_conn(home).is_some() && app.ssh_host(home, id).is_none()
            }
        }
    }

    /// 登录信息存在哪个名字下。
    fn secret(&self) -> String {
        match self {
            LinkTo::Machine(key) => key.clone(),
            LinkTo::Ssh { id, .. } => format!("ssh:{id}"),
        }
    }
}

/// 名单上写的用户名、地址；没有的是空的。
fn address(app: &AppState, to: &LinkTo) -> Target {
    let written = match to {
        LinkTo::Machine(key) => app.server(key).map(|server| server.destination.clone()),
        LinkTo::Ssh { home, id } => {
            let host = app.ssh_store(home).resolved(id);
            host.map(|host| host.destination)
        }
    };
    written
        .map(|written| Target::parse(&written))
        .unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    /// 看着的、状态变了：标签跟着重画
    Changed,
    /// 进、出全屏：外面那几条收起来、放回来
    Full(bool),
    /// 在标签和自己的窗口之间换
    Move,
    /// 断开了，标签、窗口可以关了
    Closed,
}

/// 主机连上以后知道的。
#[derive(Clone)]
struct Known {
    windows: bool,
    home: String,
}

enum Term {
    None,
    /// 正在看主机上有哪些终端
    Opening(#[allow(dead_code, reason = "丢掉就停")] Task<()>),
    Open(Entity<TerminalView>, u32),
}

pub struct LinkPage {
    app: Entity<AppState>,
    to: LinkTo,
    /// 没指定的等主机连上才知道
    look: Option<LinkLook>,
    known: Option<Known>,
    /// 主机连不上的原因
    trouble: Option<SharedString>,
    _connecting: Option<Task<()>>,
    desk: Option<(Entity<DeskView>, Subscription)>,
    term: Term,
    files: Option<Entity<FilesView>>,
    outside: bool,
    full: bool,
    /// 全屏时顶上的工具条露着
    pill: bool,
    _pill: Option<Task<()>>,
    focus: FocusHandle,
}

impl EventEmitter<LinkEvent> for LinkPage {}

/// 换窗口时交过去的。
pub struct Parcel {
    to: LinkTo,
    look: Option<LinkLook>,
    known: Option<Known>,
    desk: Option<Moved>,
    term: Option<u32>,
    /// 右栏的目录
    files: Option<String>,
}

impl LinkPage {
    pub fn new(
        app: Entity<AppState>,
        to: LinkTo,
        look: Option<LinkLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(app, to, look, cx);
        this.open(window, cx);
        this
    }

    fn blank(
        app: Entity<AppState>,
        to: LinkTo,
        look: Option<LinkLook>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            app,
            to,
            look,
            known: None,
            trouble: None,
            _connecting: None,
            desk: None,
            term: Term::None,
            files: None,
            outside: false,
            full: false,
            pill: false,
            _pill: None,
            focus: cx.focus_handle(),
        }
    }

    pub fn to(&self) -> &LinkTo {
        &self.to
    }

    /// 名单里的主机；「远程」页的没有。
    fn machine(&self) -> Option<String> {
        match &self.to {
            LinkTo::Machine(key) => Some(key.clone()),
            LinkTo::Ssh { .. } => None,
        }
    }

    pub fn look(&self) -> LinkLook {
        self.look.unwrap_or(LinkLook::Term)
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    /// 终端接上了（测试用）。
    pub fn terminal_ready(&self, cx: &App) -> bool {
        match &self.term {
            Term::Open(view, _) => view.read(cx).term_id().is_some(),
            _ => false,
        }
    }

    /// 在自己的窗口里：顶上那一条由窗口画。
    pub fn outside(&mut self) {
        self.outside = true;
    }

    fn name(&self, cx: &App) -> SharedString {
        self.to.name(self.app.read(cx))
    }

    // ---- 换窗口 ----

    /// 正在传文件：这时不能换窗口，会停下来。
    pub fn moving_files(&self, cx: &App) -> bool {
        self.files
            .as_ref()
            .is_some_and(|files| files.read(cx).busy())
    }

    pub fn pack(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Parcel {
        self.set_full(false, window, cx);
        let desk = self.desk.take();
        let files = self.files.take();
        if let Some(files) = &files {
            tell_kept(files.read(cx).unsynced_copies(), window, cx);
        }
        Parcel {
            to: self.to.clone(),
            look: self.look,
            known: self.known.clone(),
            desk: desk.map(|(desk, _)| desk.update(cx, |desk, cx| desk.pack(cx))),
            term: match std::mem::replace(&mut self.term, Term::None) {
                Term::Open(_, number) => Some(number),
                _ => None,
            },
            files: files.map(|files| files.read(cx).dir()),
        }
    }

    pub fn unpack(
        app: Entity<AppState>,
        parcel: Parcel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::blank(app, parcel.to, parcel.look, cx);
        this.known = parcel.known;
        if let Some(moved) = parcel.desk {
            let (app, to) = (this.app.clone(), this.to.clone());
            let desk = cx.new(|cx| DeskView::unpack(app, to, moved, window, cx));
            this.keep_desk(desk, window, cx);
        }
        if let Some(number) = parcel.term {
            this.open_term(number, window, cx);
        }
        if let Some(dir) = parcel.files {
            this.open_files(dir, window, cx);
        }
        this.open(window, cx);
        this
    }

    // ---- 打开 ----

    /// 先连上主机：桌面要问它，终端要知道主目录。
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trouble = None;
        if let (Some(_), Some(look)) = (&self.known, self.look) {
            return self.begin(look, window, cx);
        }
        let Some(host) = self.machine() else {
            // 路上的事都由桌面那边管
            self.known = Some(Known {
                windows: true,
                home: String::new(),
            });
            return self.begin(LinkLook::Desk, window, cx);
        };
        let connecting = self.app.update(cx, |app, cx| app.connect(&host, cx));
        self._connecting = Some(cx.spawn_in(window, async move |this, cx| {
            let connected = connecting.await;
            this.update_in(cx, |this, window, cx| {
                this._connecting = None;
                match connected {
                    Ok(conn) => {
                        let windows = conn.hello.os == "windows";
                        this.known = Some(Known {
                            windows,
                            home: conn.hello.home.clone(),
                        });
                        let look = this.look.unwrap_or_else(|| LinkLook::first(windows));
                        // 等着的时候人可能已经切到别的页打字去了：焦点还在这里才进去
                        let here = this.focus.contains_focused(window, cx);
                        this.begin(look, window, cx);
                        if here {
                            this.enter(window, cx);
                        }
                    }
                    Err(why) => {
                        this.trouble = Some(why);
                        this.changed(cx);
                    }
                }
            })
            .ok();
        }));
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(LinkEvent::Changed);
        cx.notify();
    }

    /// 能看哪几样；还不知道主机是什么系统时没有。
    fn looks(&self) -> Vec<LinkLook> {
        let mut all = Vec::new();
        let Some(known) = &self.known else { return all };
        if known.windows && fr_rdp::available() {
            all.push(LinkLook::Desk);
        }
        if self.machine().is_some() {
            all.extend([LinkLook::Term, LinkLook::Files]);
        }
        all
    }

    /// 换到 `look`；没开过的打开。焦点跟着进去。
    pub fn show(&mut self, look: LinkLook, window: &mut Window, cx: &mut Context<Self>) {
        self.begin(look, window, cx);
        self.enter(window, cx);
    }

    fn begin(&mut self, look: LinkLook, window: &mut Window, cx: &mut Context<Self>) {
        self.look = Some(look);
        if self.known.is_some() {
            match look {
                LinkLook::Desk if self.desk.is_none() => {
                    let (app, to) = (self.app.clone(), self.to.clone());
                    let desk = cx.new(|cx| DeskView::new(app, to, window, cx));
                    self.keep_desk(desk, window, cx);
                }
                LinkLook::Term if matches!(self.term, Term::None) => self.find_term(window, cx),
                LinkLook::Files if self.files.is_none() => {
                    self.open_files(String::new(), window, cx)
                }
                _ => {}
            }
        }
        self.changed(cx);
    }

    /// 焦点给看着的那一样。
    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle(cx).focus(window, cx);
    }

    fn keep_desk(&mut self, desk: Entity<DeskView>, window: &mut Window, cx: &mut Context<Self>) {
        let watch = cx.subscribe_in(&desk, window, |this, _, event, window, cx| match event {
            DeskEvent::Changed => this.changed(cx),
            DeskEvent::Full(full) => this.set_full(*full, window, cx),
            DeskEvent::Quit => this.close(window, cx),
        });
        self.desk = Some((desk, watch));
    }

    /// 在主机上开一个终端：编号用没占着的，不接别处开的。
    fn find_term(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.machine() else { return };
        let connecting = self.app.update(cx, |app, cx| app.connect(&host, cx));
        let home = (self.known.as_ref()).map(|known| known.home.clone());
        let home = home.unwrap_or_default();
        self.term = Term::Opening(cx.spawn_in(window, async move |this, cx| {
            let used = async {
                let terms = connecting.await.ok()?.term_list().await.ok()?;
                let numbers = terms
                    .iter()
                    .filter_map(|term| session_number(&home, &term.key));
                Some(numbers.collect::<Vec<u32>>())
            };
            // 列不出来的照样开：连不上由终端自己写
            let number = free_number(&used.await.unwrap_or_default());
            this.update_in(cx, |this, window, cx| {
                this.open_term(number, window, cx);
                if this.look == Some(LinkLook::Term) && this.focus.is_focused(window) {
                    this.enter(window, cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn open_term(&mut self, number: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.machine() else { return };
        let app = self.app.clone();
        let home = (self.known.as_ref()).map(|known| known.home.clone());
        let home = home.unwrap_or_default();
        let machine = host.clone();
        let view = cx.new(|cx| {
            let launch = move |cx: &mut App| {
                let connecting = app.update(cx, |app, cx| app.connect(&host, cx));
                Ok(Launch {
                    connect: connecting.boxed_local(),
                    key: session_key(&home, number),
                    cwd: home.clone(),
                    shell: Vec::new(),
                    fallback: None,
                    first: None,
                    worktree: None,
                    made: None,
                    archive: None,
                    ssh: None,
                })
            };
            let mut view = TerminalView::new(launch, window, cx);
            view.set_machine(machine);
            view
        });
        self.term = Term::Open(view, number);
    }

    fn open_files(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.machine() else { return };
        let app = self.app.clone();
        self.files = Some(cx.new(|cx| FilesView::of_machine(app, host, dir, window, cx)));
    }

    // ---- 断开 ----

    /// 断开：终端里还有程序在跑的先问。断开了报 [`LinkEvent::Closed`]。
    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Term::Open(view, _) = &self.term else {
            return self.shut(window, cx);
        };
        let term = view.read(cx);
        let ending = Ending {
            row: None,
            term: term.term_id(),
            exited: term.has_ended() || term.term_id().is_none(),
            conn: term.conn(),
            repo: self.name(cx),
            name: tr("终端").into(),
            restart: false,
        };
        ask_first(self, ending, window, cx, |this, window, cx| {
            this.shut(window, cx)
        });
    }

    fn shut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_full(false, window, cx);
        if let Term::Open(view, _) = std::mem::replace(&mut self.term, Term::None)
            && let Some(closing) = view.update(cx, |view, _| view.kill())
        {
            cx.background_spawn(async move {
                if let Err(err) = closing.await {
                    log::warn!("Could not close terminal: {err:#}");
                }
            })
            .detach();
        }
        if let Some(files) = self.files.take() {
            tell_kept(files.read(cx).unsynced_copies(), window, cx);
        }
        self.desk = None;
        self._connecting = None;
        cx.emit(LinkEvent::Closed);
    }

    // ---- 全屏 ----

    /// 进、出全屏：窗口铺满屏幕，只剩桌面，鼠标碰到顶边出工具条。
    pub fn set_full(&mut self, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((desk, _)) = &self.desk else {
            return;
        };
        let spread = desk.read(cx).look().all_monitors;
        desk.update(cx, |desk, cx| desk.set_full(full, cx));
        // 铺满所有显示器的那种是控件自己开的窗口，这边不动
        if spread || self.full == full {
            return;
        }
        self.full = full;
        // 刚进去先露一会，好知道从哪出来
        self.pill = full;
        let since = Instant::now();
        if window.is_fullscreen() != full {
            window.toggle_fullscreen();
        }
        self._pill = full.then(|| {
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(PILL_EVERY).await;
                    let alive = this.update_in(cx, |this, window, cx| {
                        if since.elapsed() >= PILL_FIRST {
                            this.look_up(window, cx);
                        }
                    });
                    if alive.is_err() {
                        return;
                    }
                }
            })
        });
        self.enter(window, cx);
        cx.emit(LinkEvent::Full(full));
        cx.notify();
    }

    /// 全屏时看鼠标在哪：桌面上的移动只有自己去问才知道。
    fn look_up(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((desk, _)) = &self.desk else {
            return;
        };
        let desk = desk.read(cx);
        let pointer = desk.pointer(cx);
        let pill = match (desk.state(), self.pill, pointer) {
            // 没有桌面：上面盖着的那一层有按钮，工具条也留着
            (state, ..) if *state != State::Up => true,
            // 在工具条、它的菜单上时不在桌面上
            (_, true, None) => true,
            (_, true, Some(at)) => at.y < PILL_ZONE,
            (_, false, at) => at.unwrap_or(window.mouse_position()).y <= px(1.),
        };
        if std::mem::replace(&mut self.pill, pill) != pill {
            cx.notify();
        }
    }

    // ---- 画 ----

    /// 「桌面 · dev@10.0.0.8」
    fn about(&self, cx: &App) -> String {
        let Target { user, host: at, .. } = address(self.app.read(cx), &self.to);
        let account = (self.desk.as_ref())
            .filter(|_| self.look == Some(LinkLook::Desk))
            .and_then(|(desk, _)| desk.read(cx).account().map(str::to_string));
        let user = account.unwrap_or(user);
        let who = match user.is_empty() || at.is_empty() {
            true => at,
            false => format!("{user}@{at}"),
        };
        let look = self.look.map(|look| look.name().to_string());
        let parts = look.into_iter().chain([who]);
        let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
        parts.join(" · ")
    }

    /// 顶上那一条：名字、换看哪一样、全屏、换窗口、更多。
    pub fn render_head(&self, cx: &mut Context<Self>) -> Div {
        let look = self.look;
        let looks = self.looks().into_iter().map(|one| {
            let on = look == Some(one);
            let id = SharedString::from(format!("link-look-{one:?}").to_lowercase());
            (ui::seg(id, one.name(), on, cx).test_support()).when(!on, |seg| {
                seg.on_click(cx.listener(move |this, _, window, cx| this.show(one, window, cx)))
            })
        });
        let looks: Vec<_> = looks.collect();
        let (move_icon, move_tip) = match self.outside {
            true => (IconName::PanelTop, tr("移回主窗口")),
            false => (IconName::ExternalLink, tr("在新窗口打开")),
        };
        // 看着别的时留着它的位置：左边的「桌面｜终端｜文件」不挪，来回点不会点偏
        let full = self.looks().contains(&LinkLook::Desk).then(|| {
            if look != Some(LinkLook::Desk) {
                return div().size(px(28.)).into_any_element();
            }
            ui::head_button("link-full", IconName::Maximize2, false, cx)
                .tooltip(|window, cx| ui::tip(tr("全屏"), window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.set_full(true, window, cx)))
                .test_support()
                .into_any_element()
        });
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .child(
                        ui::clipped("link-name", self.name(cx))
                            .flex_none()
                            .max_w(px(240.))
                            .text_size(ui::text_px(13.5))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(
                        ui::clipped("link-about", self.about(cx))
                            .min_w_0()
                            .text_size(ui::text_px(12.5))
                            .text_color(cx.theme().muted_foreground),
                    ),
            )
            .child(
                // 单独窗口里它在标题栏上：挡住鼠标，不然系统把点击当成拖窗口
                h_flex()
                    .flex_none()
                    .occlude()
                    .gap(px(6.))
                    .children((looks.len() > 1).then(|| ui::segs(cx).mr(px(4.)).children(looks)))
                    .children(full)
                    .child(
                        ui::head_button("link-move", move_icon, false, cx)
                            .tooltip(move |window, cx| ui::tip(move_tip, window, cx))
                            .on_click(cx.listener(|this, _, window, cx| this.ask_move(window, cx)))
                            .test_support(),
                    )
                    .child(ui::more_tools("link-more", self.menu(cx))),
            )
    }

    fn ask_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.moving_files(cx) {
            let text = tr("正在传输文件，无法移动到其他窗口。请等待传输完成。");
            return window.push_notification(Notification::warning(text), cx);
        }
        cx.emit(LinkEvent::Move);
    }

    /// 「更多」。
    fn menu(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        type Act = fn(&mut LinkPage, &mut Window, &mut Context<LinkPage>);
        let this = cx.entity().downgrade();
        let item = move |label: &'static str, on: bool, act: Act| {
            let this = this.clone();
            PopupMenuItem::new(label)
                .checked(on)
                .on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| act(this, window, cx)).ok();
                })
        };
        let desk = self
            .desk
            .as_ref()
            .filter(|_| self.look == Some(LinkLook::Desk));
        let look = desk.map(|(desk, _)| desk.read(cx).look());
        let outside = self.outside;
        move |menu, _, _| {
            let mut menu = menu.min_w(px(190.));
            if let Some(look) = look {
                menu = menu
                    .item(item(tr("重新连接"), false, |this, window, cx| {
                        this.with_desk(cx, |desk, cx| desk.dial(window, cx))
                    }))
                    .separator()
                    .label(tr("画面"))
                    .item(item(
                        tr("跟随窗口大小"),
                        look.fixed.is_none(),
                        |this, window, cx| this.edit_look(window, cx, |look| look.fixed = None),
                    ))
                    .item(item(
                        "1920×1080",
                        look.fixed.is_some(),
                        |this, window, cx| {
                            this.edit_look(window, cx, |look| look.fixed = Some(FIXED))
                        },
                    ))
                    .item(item(
                        tr("使用所有显示器"),
                        look.all_monitors,
                        |this, window, cx| {
                            this.set_full(false, window, cx);
                            this.edit_look(window, cx, |look| {
                                look.all_monitors = !look.all_monitors
                            })
                        },
                    ))
                    .separator()
                    .item(item(
                        tr("共享本机磁盘"),
                        look.drives,
                        |this, window, cx| {
                            this.edit_look(window, cx, |look| look.drives = !look.drives)
                        },
                    ))
                    .item(item(
                        tr("更改登录信息…"),
                        false,
                        |this, window, cx| {
                            this.with_desk(cx, |desk, cx| desk.change_login(window, cx))
                        },
                    ))
                    .separator();
            }
            if outside {
                menu = menu.item(item(tr("移回主窗口"), false, |this, window, cx| {
                    this.ask_move(window, cx)
                }));
            }
            menu.item(item(tr("断开连接"), false, |this, window, cx| {
                this.close(window, cx)
            }))
        }
    }

    fn with_desk(
        &mut self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut DeskView, &mut Context<DeskView>),
    ) {
        if let Some((desk, _)) = &self.desk {
            desk.update(cx, act);
        }
    }

    fn edit_look(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut fr_rdp::Look),
    ) {
        self.with_desk(cx, |desk, cx| {
            let mut look = desk.look();
            edit(&mut look);
            desk.set_look(look, window, cx);
        });
    }

    /// 全屏时顶上的工具条。
    fn render_pill(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let shut = ui::head_button("link-pill-close", IconName::X, false, cx)
            .tooltip(|window, cx| ui::tip(tr("断开连接"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        let back = ui::head_button("link-pill-full", IconName::Minimize2, false, cx)
            .tooltip(|window, cx| ui::tip(tr("退出全屏"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.set_full(false, window, cx)));
        let pill = h_flex()
            .relative()
            .occlude()
            .h(px(40.))
            .pl(px(14.))
            .pr(px(6.))
            .gap(px(4.))
            .rounded_b(px(10.))
            .border_1()
            .border_t_0()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(
                div()
                    .mr(px(8.))
                    .text_size(ui::text_px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name(cx)),
            )
            .child(back.test_support())
            .child(ui::more_tools("link-pill-more", self.menu(cx)))
            .child(shut);
        h_flex()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .justify_center()
            .child(pill)
            .into_any_element()
    }

    /// 主机还没连上、连不上。
    fn render_opening(&self, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name(cx);
        let quit = |label: &'static str, cx: &mut Context<Self>| {
            Button::new("link-quit")
                .secondary()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
        };
        let inner = match &self.trouble {
            None => v_flex()
                .child(busy_title(tf!("正在连接 {name}…", name)))
                .child(quit(tr("取消"), cx)),
            Some(text) => v_flex()
                .child(dot_title(
                    cx.theme().danger,
                    tf!("无法连接 {host}", host = name),
                ))
                .child(why(text.clone(), true, cx))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            Button::new("link-again")
                                .primary()
                                .label(tr("重试"))
                                .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
                        )
                        .child(quit(tr("关闭"), cx)),
                ),
        };
        cover(inner, cx)
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let bg = cx.theme().background;
        let term = match &self.term {
            Term::Open(view, _) => Some(view.clone()),
            _ => None,
        };
        match self.look {
            Some(LinkLook::Desk) if let Some((desk, _)) = &self.desk => {
                let edge = self.full;
                desk.update(cx, |desk, cx| desk.set_edge(edge, cx));
                div()
                    .size_full()
                    .when(!edge, |el| el.px(px(12.)).pb(px(12.)))
                    .child(
                        div()
                            .size_full()
                            .overflow_hidden()
                            .when(!edge, |el| el.rounded(px(14.)))
                            .child(desk.clone()),
                    )
                    .into_any_element()
            }
            Some(LinkLook::Term) if let Some(term) = term => div()
                .size_full()
                .pl(px(12.))
                .pr(px(4.))
                .pb(px(6.))
                .overflow_hidden()
                .child(term)
                .into_any_element(),
            Some(LinkLook::Files) if let Some(files) = &self.files => {
                files.clone().into_any_element()
            }
            _ => div()
                .relative()
                .size_full()
                .bg(bg)
                .child(self.render_opening(cx))
                .into_any_element(),
        }
    }
}

impl Focusable for LinkPage {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let inner = match (self.look, &self.term) {
            (Some(LinkLook::Desk), _) => {
                (self.desk.as_ref()).map(|(desk, _)| desk.read(cx).focus_handle(cx))
            }
            (Some(LinkLook::Term), Term::Open(view, _)) => Some(view.read(cx).focus_handle(cx)),
            (Some(LinkLook::Files), _) => {
                (self.files.as_ref()).map(|files| files.read(cx).focus_handle(cx))
            }
            _ => None,
        };
        inner.unwrap_or_else(|| self.focus.clone())
    }
}

impl Render for LinkPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bg = cx.theme().background;
        let head = (!self.full && !self.outside).then(|| {
            h_flex()
                .h(px(HEAD))
                .flex_none()
                .pl(px(20.))
                .pr(px(12.))
                .child(self.render_head(cx))
        });
        let body = self.render_body(cx);
        let pill = (self.full && self.pill).then(|| self.render_pill(cx));
        v_flex()
            .id("link-page")
            .test_support()
            .relative()
            .size_full()
            .bg(bg)
            .track_focus(&self.focus)
            .children(head)
            .child(div().flex_1().min_h_0().child(body))
            .children(pill)
    }
}
