//! 界面这一半：各种状态，焦点怎么进出。摆在哪、被盖住了怎么办见 [`crate::stage`]。

use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};
use std::pin::pin;
use std::rc::Rc;
use std::time::Duration;

use fr_core::i18n::{lang, tr};
use fr_ui::{FindCommit, GoBack, GoForward, Refresh};
use fr_ui::{floating, keymap, shell, ui, win};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::future::{Either, select};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::page::{self, Enter, Event, Keys, Load, Page, Setup};
use crate::policy::{Access, Origin};
use crate::stage::{Area, Native as _, Stage, Staged};
use crate::style::{self, Look};
use crate::support;

/// 藏起来这么久就关掉，再看时重新载入。
const RELEASE_AFTER: Duration = Duration::from_secs(5 * 60);
/// 这么久还没打开就算失败。
const OPEN_LIMIT: Duration = Duration::from_secs(30);
/// 有了内容、一直没排完（在等慢的资源），也先显示出来。
const SHOW_ANYWAY: Duration = Duration::from_secs(1);
/// 打开得比这慢才写「正在打开网页…」。
const SAY_LOADING: Duration = Duration::from_millis(400);
/// 隔这么久问一次滚到哪了。
const FOLLOW: Duration = Duration::from_millis(150);
/// WebView2 运行库的下载页。
const RUNTIME_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/consumer/";

type Ask = Rc<dyn Fn(&mut Window, &mut App) -> Task<Result<String, String>>>;
type OpenOutside = Rc<dyn Fn(&mut Window, &mut App)>;
/// 一块显示网页的区域。用法见[模块说明](crate)。
pub struct WebView {
    source: Source,
    space: String,
    keep: bool,
    terminal_keys: bool,
    themed: bool,
    open_outside: Option<OpenOutside>,
    focus: FocusHandle,

    state: State,
    look: Look,
    stage: Stage<Page>,
    /// 第几次打开：前几次的网页报的事不算
    turn: usize,
    keys: Keys,
    notes: UnboundedSender<Note>,

    /// 跟着看滚到哪一个的元素（见 [`WebView::follow`]），和上次问到的
    followed: Rc<[SharedString]>,
    reached: Option<(Option<usize>, f32)>,
    /// 网页还没好时要滚到的元素
    waiting: Option<SharedString>,
    following: Option<Task<()>>,

    opening: Option<Task<()>>,
    renewing: Option<Task<()>>,
    timer: Option<Task<()>>,
    resting: Option<Task<()>>,
    _listen: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// 报给用它的那一页。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WebViewEvent {
    /// 有东西可看了（重新打开的也算）
    Shown,
    /// 滚动了：看到 [`WebView::follow`] 给的第几个元素（还没到头一个是 None），滚下去多远
    Reached { at: Option<usize>, top: f32 },
}

impl EventEmitter<WebViewEvent> for WebView {}

enum Source {
    Html(SharedString),
    Live(Ask),
}

/// 打开本机地址 `url`，只在它的来源里走。
fn go(page: &Page, url: &str) -> Result<(), String> {
    let origin = Origin::of_local(url).ok_or_else(|| tr("仅支持本机地址").to_string())?;
    page.show_url(url, Access::Live(origin))
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    /// 没打开：还没显示过，或者藏久了关了
    Idle,
    Opening {
        /// 等了一会儿了，写上「正在打开网页…」
        slow: bool,
    },
    Ready,
    Failed {
        title: SharedString,
        why: Option<SharedString>,
    },
    /// 没装运行库，或者这个系统不嵌网页
    Unsupported,
}

/// 要在更新界面之外做的事（挪焦点会带出别的窗口消息），排队交给 [`listen`]。
enum Note {
    /// 第几次打开的网页报的
    Page(usize, Event),
    /// 这块区域不在画面上了
    Gone,
    FocusIn(Enter),
    FocusOut,
}

/// 听到 [`Note`] 以后要做的。
enum After {
    Enter(Rc<Page>, Enter),
    Leave(Rc<Page>),
    TabOut {
        page: Rc<Page>,
        focus: FocusHandle,
        forward: bool,
    },
    Key(String),
    Click(Point<Pixels>),
    Open(String),
}

impl WebView {
    /// 显示一份 HTML：不跑脚本、不联网，点了链接交给系统浏览器。没写样式的照主题显示。
    pub fn html(
        html: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(Source::Html(html.into()), "static", window, cx)
    }

    /// 显示本机服务的网页（`http://127.0.0.1:端口/…`）：脚本能跑，只在这个来源里跳，别的链接、新窗口
    /// 交给系统浏览器；下载、权限请求一律不给。
    ///
    /// `ask` 在每次打开时问一次地址（藏久了关掉、点了「重试」会再问），地址可以是一次性的；问不到要
    /// 报错，这里不限时。`space` 一样的共用 Cookie、存储，它们只在内存里；端口不分 Cookie，互不相干的
    /// 网页要用不同的名字。
    pub fn live(
        space: &str,
        ask: impl Fn(&mut Window, &mut App) -> Task<Result<String, String>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new(Source::Live(Rc::new(ask)), space, window, cx)
    }

    /// 藏起来也接着跑，不停脚本、不关（远程桌面这类连着东西的）。
    pub fn keep_running(mut self) -> Self {
        self.keep = true;
        self
    }

    /// 只留终端里也归 Kuai 的那些快捷键，别的都给网页（远程桌面这类要按键的）。
    pub fn terminal_keys(mut self) -> Self {
        self.terminal_keys = true;
        self
    }

    /// 网页是 Kuai 自己的、照主题配色的：没画出来之前的底色随主题（别的网页是白的）。
    pub fn themed(mut self) -> Self {
        self.themed = true;
        self
    }

    /// 显示不了时给的「在浏览器中打开」怎么做。
    pub fn on_open_outside(mut self, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.open_outside = Some(Rc::new(open));
        self
    }

    fn new(source: Source, space: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let (notes, inbox) = unbounded();
        let gone = notes.clone();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, _| {
                let how = page::tabbing().unwrap_or(Enter::Program);
                this.note(Note::FocusIn(how));
            }),
            cx.on_blur(&focus, window, |this, _, _| this.note(Note::FocusOut)),
            cx.observe_global_in::<Theme>(window, |this, _, cx| this.restyle(cx)),
            cx.observe_window_bounds(window, |this, _, _| {
                if let Some(page) = this.page() {
                    page.moved();
                }
            }),
            // 最小化、收进托盘
            cx.observe_window_visibility(window, |this, visibility, _, cx| {
                match visibility.is_visible() {
                    true if this.stage.present() => this.wake(),
                    true => {}
                    false => this.rest(cx),
                }
            }),
            // 照提示去装了运行库，回到窗口
            cx.observe_window_activation(window, |this, window, cx| {
                if this.state == State::Unsupported && window.is_window_active() {
                    support::look_again(cx);
                    if support::available(cx) {
                        this.reopen(cx);
                    }
                }
            }),
            cx.on_release_in(window, |this, window, cx| this.stage.release(window, cx)),
        ];
        Self {
            source,
            space: profile_name(space),
            keep: false,
            terminal_keys: false,
            themed: false,
            open_outside: None,
            focus,
            state: State::Idle,
            look: Look::of(cx),
            stage: Stage::new(move || drop(gone.unbounded_send(Note::Gone))),
            turn: 0,
            keys: Keys::default(),
            notes,
            followed: Rc::default(),
            reached: None,
            waiting: None,
            following: None,
            opening: None,
            renewing: None,
            timer: None,
            resting: None,
            _listen: cx.spawn_in(window, async move |this, cx| listen(this, inbox, cx).await),
            _subscriptions: subscriptions,
        }
    }

    // ---------- 给用它的那一页 ----------

    /// 四个角的圆角：贴着圆角框的边放时，和框里侧的一样。画它的那一页画之前给。
    pub fn set_corners(&mut self, corners: Corners<Pixels>) {
        self.stage.set_corners(corners);
    }

    /// 换一份 HTML，停在原来看到的地方。
    pub fn set_html(&mut self, html: impl Into<SharedString>, cx: &mut Context<Self>) {
        let html = html.into();
        if let Source::Html(before) = &self.source
            && *before == html
        {
            return;
        }
        self.source = Source::Html(html);
        self.reload(cx);
    }

    /// 重新载入，停在原来看到的地方；没打开成的重新打开。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        match (&self.state, &self.source, self.page()) {
            (State::Failed { .. }, ..) => self.reopen(cx),
            (_, Source::Html(html), Some(page)) => {
                if let Err(err) = page.show_html(style::dress(html, &self.look)) {
                    self.fail(err, cx);
                }
            }
            (_, Source::Live(_), Some(page)) => page.reload(),
            _ => {}
        }
    }

    /// 再问一次地址，在原来那个网页里打开：它存在 `sessionStorage` 里的（看到哪了）还在。没打开着的不用管，
    /// 要显示时本来就会问。
    pub fn renew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Source::Live(ask) = &self.source else {
            return;
        };
        match self.state {
            State::Ready => {
                let (ask, turn) = (ask.clone(), self.turn);
                // 用它的那一页可能正在更新自己（画的时候叫的），问地址又要读它：等这一轮完了再问
                self.renewing = Some(cx.spawn_in(window, async move |this, cx| {
                    let Ok(address) = cx.update(|window, cx| ask(window, cx)) else {
                        return;
                    };
                    let address = address.await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(page) = this.page().filter(|_| this.turn == turn) else {
                            return;
                        };
                        if let Err(err) = address.and_then(|url| go(&page, &url)) {
                            this.fail(err, cx);
                        }
                    });
                }));
            }
            // 正在打开的已经问过了，问到的是旧的
            State::Opening { .. } | State::Failed { .. } => self.reopen(cx),
            State::Idle | State::Unsupported => {}
        }
    }

    /// 替人在网页里按一下 Ctrl+`key`，交给网页自己的快捷键。返回假：网页没打开着。
    pub fn press_ctrl(&self, key: &str) -> bool {
        let page = self.page().filter(|_| self.state == State::Ready);
        page.inspect(|page| page.press_ctrl(key)).is_some()
    }

    /// 打开网页自己的查找条。返回假：打不开。
    pub fn find(&self) -> bool {
        self.page().is_some_and(|page| page.find())
    }

    /// 滚到元素 `id`；网页还没好的，好了再滚。
    pub fn scroll_to(&mut self, id: impl Into<SharedString>) {
        let id = id.into();
        match self.page().filter(|_| self.state == State::Ready) {
            Some(page) => page.scroll_to(&id),
            None => self.waiting = Some(id),
        }
    }

    /// 看着滚到这些元素（`id`，照网页里的先后）里的哪一个，变了报 [`WebViewEvent::Reached`]。空的是不看。
    ///
    /// 网页自己的脚本关着，听不到它滚动，所以隔一会儿问一次；不在画面上时不问。
    pub fn follow(&mut self, ids: Rc<[SharedString]>, cx: &mut Context<Self>) {
        if self.followed == ids {
            return;
        }
        self.followed = ids;
        self.reached = None;
        self.following = (!self.followed.is_empty()).then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    let asked = this.update(cx, |this, _| {
                        let page = this.page().filter(|page| page.is_shown());
                        if let Some(page) = page.filter(|_| this.state == State::Ready) {
                            page.ask_reached(&this.followed);
                        }
                    });
                    if asked.is_err() {
                        return;
                    }
                    cx.background_executor().timer(FOLLOW).await;
                }
            })
        });
    }

    // ---------- 打开、关掉 ----------

    fn page(&self) -> Option<Rc<Page>> {
        self.stage.native()
    }

    fn note(&self, note: Note) {
        let _ = self.notes.unbounded_send(note);
    }

    fn open(&mut self, parent: win::Hwnd, window: &mut Window, cx: &mut Context<Self>) {
        self.turn += 1;
        self.state = State::Opening { slow: false };
        self.refresh_keys(cx);
        let (turn, notes) = (self.turn, self.notes.clone());
        let report = Rc::new(move |event| {
            let _ = notes.unbounded_send(Note::Page(turn, event));
        });
        let setup = Setup {
            data: support::data_dir(),
            language: lang().code().to_string(),
            space: self.space.clone(),
            keys: self.keys.clone(),
            ground: self.page_ground(),
        };
        let address = match &self.source {
            Source::Html(_) => None,
            Source::Live(ask) => Some(ask.clone()(window, cx)),
        };
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let limit = cx.background_executor().timer(OPEN_LIMIT);
            let open = pin!(Page::open(parent, setup, report));
            let page = match select(open, limit).await {
                Either::Left((page, _)) => page,
                Either::Right(_) => Err(tr("等待超时").to_string()),
            };
            let address = match address {
                Some(address) => Some(address.await),
                None => None,
            };
            let _ = this.update(cx, |this, cx| this.opened(page, address, cx));
        }));
        self.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAY_LOADING).await;
            let _ = this.update(cx, |this, cx| {
                if this.state == (State::Opening { slow: false }) {
                    this.state = State::Opening { slow: true };
                    cx.notify();
                }
            });
        }));
    }

    fn opened(
        &mut self,
        page: Result<Page, String>,
        address: Option<Result<String, String>>,
        cx: &mut Context<Self>,
    ) {
        let started = page.and_then(|page| {
            page.set_dark(self.look.dark);
            page.set_zoom(self.look.zoom);
            match (&self.source, address) {
                (Source::Html(html), _) => page.show_html(style::dress(html, &self.look))?,
                (Source::Live(_), address) => {
                    go(&page, &address.unwrap_or_else(|| Err(String::new()))?)?;
                }
            }
            Ok(page)
        });
        match started {
            Ok(page) => {
                if !self.stage.present() && !self.keep {
                    page.sleep();
                }
                self.stage.put(Rc::new(page));
            }
            Err(err) => self.fail(err, cx),
        }
    }

    fn ready(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state, State::Opening { .. }) {
            self.state = State::Ready;
            self.timer = None;
            if let Some((page, id)) = self.page().zip(self.waiting.take()) {
                page.scroll_to(&id);
            }
            cx.emit(WebViewEvent::Shown);
            cx.notify();
        }
    }

    fn fail(&mut self, why: String, cx: &mut Context<Self>) {
        self.stop(tr("无法打开网页"), Some(why), cx);
    }

    fn stop(&mut self, title: &'static str, why: Option<String>, cx: &mut Context<Self>) {
        self.close(cx);
        self.state = State::Failed {
            title: title.into(),
            why: why.filter(|why| !why.is_empty()).map(Into::into),
        };
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.turn += 1;
        self.state = State::Idle;
        (self.opening, self.timer, self.resting) = (None, None, None);
        drop(self.stage.clear(cx));
    }

    fn reopen(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
        cx.notify();
    }

    fn wake(&mut self) {
        self.resting = None;
        if let Some(page) = self.page() {
            page.wake();
        }
    }

    /// 没人看了：先停下，过一阵关掉。没打开的（换成了一句说明）不用管。
    fn rest(&mut self, cx: &mut Context<Self>) {
        if self.keep || !matches!(self.state, State::Opening { .. } | State::Ready) {
            return;
        }
        if let Some(page) = self.page() {
            page.sleep();
        }
        self.resting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RELEASE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.close(cx));
        }));
    }

    // ---------- 样子 ----------

    /// 主题、界面字号变了。
    fn restyle(&mut self, cx: &mut Context<Self>) {
        let look = Look::of(cx);
        if look == self.look {
            return;
        }
        let before = std::mem::replace(&mut self.look, look);
        if let Some(page) = self.page() {
            page.set_dark(self.look.dark);
            page.set_ground(self.page_ground());
            if before.zoom != self.look.zoom {
                page.set_zoom(self.look.zoom);
            }
            if matches!(&self.source, Source::Html(html) if style::follows(html)) {
                self.reload(cx);
            }
        }
        cx.notify();
    }

    /// 网页没写底色时的底色。
    fn page_ground(&self) -> Rgba {
        match &self.source {
            Source::Html(html) => style::ground(html, &self.look).into(),
            Source::Live(_) if self.themed => self.look.ground.into(),
            Source::Live(_) => white().into(),
        }
    }

    // ---------- 焦点、按键 ----------

    /// 设置里改过快捷键的，焦点再进来时就是新的。
    fn refresh_keys(&self, cx: &App) {
        let keys = match self.terminal_keys {
            true => keymap::terminal_keeps(cx),
            false => keymap::web_keeps(cx),
        };
        *self.keys.borrow_mut() = keys.into_iter().collect();
    }

    fn hear(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) -> Option<After> {
        let page = self.page();
        match note {
            Note::Page(turn, _) if turn != self.turn => None,
            Note::Page(_, event) => self.page_said(event, window, cx),
            Note::Gone if self.stage.present() => None,
            Note::Gone => {
                floating::unwatch(window.window_handle().window_id(), cx);
                self.stage.reset(cx);
                self.rest(cx);
                page.filter(|_| window.is_window_active()).map(After::Leave)
            }
            Note::FocusIn(how) => {
                self.refresh_keys(cx);
                let ready = self.focus.is_focused(window) && window.is_window_active();
                page.filter(|page| ready && page.is_shown())
                    .map(|page| After::Enter(page, how))
            }
            // 切到别的程序去了的不管：这时抢焦点会把窗口叫到前面
            Note::FocusOut => page
                .filter(|_| window.is_window_active() && !self.focus.is_focused(window))
                .map(After::Leave),
        }
    }

    fn page_said(
        &mut self,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<After> {
        match event {
            Event::Load(Load::Started) => {
                if matches!(self.state, State::Opening { .. }) {
                    self.timer = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SHOW_ANYWAY).await;
                        let _ = this.update(cx, |this, cx| this.ready(cx));
                    }));
                }
                None
            }
            Event::Load(Load::Parsed | Load::Done) => {
                self.ready(cx);
                None
            }
            Event::Load(Load::Failed(why)) => {
                self.fail(why, cx);
                None
            }
            Event::Crashed => {
                self.stop(tr("网页意外退出"), None, cx);
                None
            }
            Event::Reached { at, top } => {
                if self.reached != Some((at, top)) {
                    self.reached = Some((at, top));
                    cx.emit(WebViewEvent::Reached { at, top });
                }
                None
            }
            Event::Open(url) => Some(After::Open(url)),
            Event::Key(keys) => Some(After::Key(keys)),
            Event::Pressed(at) => Some(After::Click(at)),
            Event::Focused => {
                self.refresh_keys(cx);
                if !self.focus.is_focused(window) {
                    self.focus.focus(window, cx);
                }
                None
            }
            Event::TabbedOut { forward } => Some(After::TabOut {
                page: self.page()?,
                focus: self.focus.clone(),
                forward,
            }),
        }
    }

    // ---------- 画 ----------

    fn render_notice(
        &self,
        title: SharedString,
        why: Option<SharedString>,
        actions: Vec<Button>,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(14.))
            .p(px(24.))
            .child(ui::empty_mark(Icon::new(IconName::Globe).size(px(28.)), cx))
            .child(
                v_flex()
                    .items_center()
                    .gap(px(6.))
                    .max_w(px(460.))
                    .text_center()
                    .child(
                        div()
                            .text_size(ui::text_px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(fg)
                            .child(title),
                    )
                    .children(why.map(|why| {
                        div()
                            .text_size(ui::text_px(13.))
                            .text_color(muted)
                            .whitespace_normal()
                            .child(why)
                    })),
            )
            .child(h_flex().gap(px(8.)).children(actions))
            .into_any_element()
    }

    fn outside_button(&self, primary: bool) -> Option<Button> {
        let open = self.open_outside.clone()?;
        let button = Button::new("web-outside")
            .secondary()
            .label(tr("在浏览器中打开"))
            .on_click(move |_, window, cx| open(window, cx));
        Some(match primary {
            true => button.primary(),
            false => button,
        })
    }

    fn render_unsupported(&self, cx: &App) -> AnyElement {
        let outside = self.outside_button(true);
        if !cfg!(windows) {
            let title = tr("此系统不支持在 Kuai 中显示网页").into();
            return self.render_notice(title, None, outside.into_iter().collect(), cx);
        }
        let download = Button::new("web-runtime")
            .secondary()
            .label(tr("下载 WebView2"))
            .on_click(|_, window, cx| shell::report(shell::open_url(RUNTIME_PAGE), window, cx));
        self.render_notice(
            tr("未安装 WebView2").into(),
            Some(tr("在 Kuai 中显示网页需要此组件。").into()),
            outside.into_iter().chain([download]).collect(),
            cx,
        )
    }
}

impl Focusable for WebView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for WebView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let body = match &self.state {
            State::Unsupported => self.render_unsupported(cx),
            State::Failed { title, why } => {
                let retry = Button::new("web-retry")
                    .primary()
                    .label(tr("重试"))
                    .on_click(cx.listener(|this, _, _, cx| this.reopen(cx)));
                let actions = [Some(retry), self.outside_button(false)];
                let actions = actions.into_iter().flatten().collect();
                self.render_notice(title.clone(), why.clone(), actions, cx)
            }
            State::Idle | State::Opening { .. } | State::Ready => {
                Area(cx.entity()).into_any_element()
            }
        };
        let slow = self.state == (State::Opening { slow: true });
        let history = |back: bool| {
            cx.listener(move |this: &mut Self, _: &(), _, cx| {
                if !this.page().is_some_and(|page| page.go(back)) {
                    cx.propagate();
                }
            })
        };
        let (go_back, go_forward) = (history(true), history(false));
        div()
            .id("web-view")
            .test_support()
            .track_focus(&self.focus)
            .key_context("WebView")
            .relative()
            .size_full()
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.reload(cx)))
            .on_action(move |_: &GoBack, window, cx| go_back(&(), window, cx))
            .on_action(move |_: &GoForward, window, cx| go_forward(&(), window, cx))
            .on_action(cx.listener(|this, _: &FindCommit, _, cx| {
                if !this.find() {
                    cx.propagate();
                }
            }))
            .child(body)
            .when(slow, |view| {
                view.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(ui::text_px(13.))
                        .text_color(muted)
                        .child(tr("正在打开网页…")),
                )
            })
    }
}

/// 把听到的事一件件做完。做的时候没有在更新界面，挪焦点、发按键带出来的事照常处理。
async fn listen(
    this: WeakEntity<WebView>,
    mut notes: UnboundedReceiver<Note>,
    cx: &mut AsyncWindowContext,
) {
    while let Some(note) = notes.next().await {
        let after = this.update_in(cx, |this, window, cx| this.hear(note, window, cx));
        let Ok(after) = after else { return };
        if let Some(after) = after
            && after.run(cx).is_err()
        {
            return;
        }
    }
}

impl After {
    fn run(self, cx: &mut AsyncWindowContext) -> anyhow::Result<()> {
        match self {
            After::Enter(page, how) => {
                if !page.has_focus() {
                    page.focus(how);
                }
            }
            After::Leave(page) => page.leave(),
            After::TabOut {
                page,
                focus,
                forward,
            } => {
                page.leave();
                let stayed = cx.update(|window, cx| {
                    match forward {
                        true => window.focus_next(cx),
                        false => window.focus_prev(cx),
                    }
                    focus.is_focused(window)
                })?;
                // 没有别的能停的地方，从另一头再进来
                if stayed {
                    page.focus(match forward {
                        true => Enter::Forward,
                        false => Enter::Backward,
                    });
                }
            }
            After::Key(keys) => cx.update(|window, cx| keymap::press(&keys, window, cx))?,
            After::Open(url) => {
                cx.update(|window, cx| shell::report(shell::open_link(&url), window, cx))?
            }
            // GPUI 不知道网页里点了一下：替它点，菜单会关，焦点会过来
            After::Click(position) => cx.update(|window, cx| {
                let modifiers = window.modifiers();
                let down = MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                    first_mouse: false,
                };
                let up = MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers,
                    click_count: 1,
                };
                window.dispatch_event(PlatformInput::MouseDown(down), cx);
                window.dispatch_event(PlatformInput::MouseUp(up), cx);
            })?,
        }
        Ok(())
    }
}

impl Staged for WebView {
    type Native = Page;

    fn stage(&self) -> &Stage<Page> {
        &self.stage
    }

    fn stage_mut(&mut self) -> &mut Stage<Page> {
        &mut self.stage
    }

    fn ready(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Rc<Page>> {
        if self.state == State::Idle && !support::available(cx) {
            self.state = State::Unsupported;
            cx.notify();
            return None;
        }
        // 测试用的窗口没有句柄
        let parent = win::hwnd(window)?;
        if self.page().is_some_and(|page| !page.belongs_to(parent)) {
            self.close(cx);
        }
        if self.state == State::Idle {
            self.open(parent, window, cx);
        }
        self.wake();
        self.page().filter(|_| self.state == State::Ready)
    }

    fn revealed(&self, window: &Window) {
        if self.focus.is_focused(window) {
            self.note(Note::FocusIn(Enter::Program));
        }
    }
}

/// WebView2 的配置名：只能有字母、数字和几个符号，64 个字符以内，不分大小写。写不进去的换成散列，各是
/// 各的。
fn profile_name(space: &str) -> String {
    let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c);
    if (1..=64).contains(&space.len()) && space.chars().all(fits) {
        return space.to_string();
    }
    let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(space);
    format!("space-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Task, Window, div};

    use super::{State, WebView, profile_name};

    /// 放着网页的那一页。
    struct Host {
        web: Option<Entity<WebView>>,
        at: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// 换地址多半是那一页画的时候叫的，问地址又要读那一页：不能当场就问。
    #[gpui_kit::test]
    async fn 换地址等那一页更新完了再问(cx: &mut gpui_kit::TestAppContext) {
        cx.update(gpui_kit::init);
        let asked = Rc::new(Cell::new(0));
        let seen = asked.clone();
        let window = cx.add_window(|window, cx| {
            let host = cx.weak_entity();
            let ask = move |_: &mut Window, cx: &mut gpui_kit::App| {
                seen.set(host.read_with(cx, |host: &Host, _| host.at).unwrap());
                Task::ready(Err(String::new()))
            };
            let web = cx.new(|cx| {
                let mut web = WebView::live("test", ask, window, cx);
                web.state = State::Ready;
                web
            });
            let web = Some(web);
            Host { web, at: 1 }
        });
        window
            .update(cx, |host, window, cx| {
                host.at = 7;
                let web = host.web.clone().unwrap();
                web.update(cx, |web, cx| web.renew(window, cx));
                assert_eq!(asked.get(), 0);
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(asked.get(), 7);
    }

    #[test]
    fn 配置名系统都认_各是各的() {
        assert_eq!(profile_name("plugin-vnc_1"), "plugin-vnc_1");
        let long = "x".repeat(80);
        let spaces = [
            "",
            "a",
            "A",
            "插件",
            "插头",
            "a b",
            "a.b",
            &long,
            &long[1..],
        ];
        let names: Vec<String> = spaces.iter().map(|space| profile_name(space)).collect();
        for (ix, name) in names.iter().enumerate() {
            assert!((1..=64).contains(&name.len()), "{name}");
            assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
            let same = |other: &String| other.eq_ignore_ascii_case(name);
            assert!(!names[..ix].iter().any(same), "{name}");
        }
    }
}
