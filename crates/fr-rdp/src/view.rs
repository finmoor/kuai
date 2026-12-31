//! 界面这一半：什么时候建、焦点怎么进出。摆在哪、被盖住了怎么办见 [`fr_webview::stage`]。

use std::rc::Rc;

use fr_ui::win;
use fr_webview::stage::{Area, Native as _, Stage, Staged};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::imp::Control;
use crate::{End, Event, Look, Plan};

/// 报给用它的那一页。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopEvent {
    /// 桌面出来了
    Up,
    Down(End),
    /// 断线了，正在自动重新连接
    Again,
    /// 远程那边要进、出全屏
    Full(bool),
    /// 焦点进了桌面
    Focused,
}

impl EventEmitter<DesktopEvent> for Desktop {}

/// 一块显示远程桌面的区域。用法见[模块说明](crate)。
pub struct Desktop {
    stage: Stage<Control>,
    focus: FocusHandle,
    /// 等着有地方画了再连的
    plan: Option<Plan>,
    /// 第几次：前几次的控件报的事不算
    turn: usize,
    opening: Option<Task<()>>,
    notes: UnboundedSender<Note>,
    _listen: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// 一条连着的，换窗口时交过去。
pub struct Live(Rc<Control>);

/// 要在更新界面之外做的事（挪焦点会带出别的窗口消息），排队交给 [`listen`]。
enum Note {
    /// 第几次的控件报的
    Heard(usize, Event),
    /// 这块区域不在画面上了
    Gone,
    FocusIn,
    FocusOut,
}

/// 听到 [`Note`] 以后要做的。
enum After {
    Enter(Rc<Control>),
    Leave(Rc<Control>),
    Click(Point<Pixels>),
}

impl Desktop {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let (notes, inbox) = unbounded();
        let gone = notes.clone();
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, _| this.note(Note::FocusIn)),
            cx.on_blur(&focus, window, |this, _, _| this.note(Note::FocusOut)),
            // 从别的程序切回来：焦点原来在桌面里的，放回去
            cx.observe_window_activation(window, |this, window, _| {
                if window.is_window_active() && this.focus.is_focused(window) {
                    this.note(Note::FocusIn);
                }
            }),
            cx.on_release_in(window, |this, window, cx| this.stage.release(window, cx)),
        ];
        Self {
            stage: Stage::new(move || drop(gone.unbounded_send(Note::Gone))),
            focus,
            plan: None,
            turn: 0,
            opening: None,
            notes,
            _listen: cx.spawn_in(window, async move |this, cx| listen(this, inbox, cx).await),
            _subscriptions: subscriptions,
        }
    }

    /// 照 `plan` 连；连着的先断开。
    pub fn connect(&mut self, plan: Plan, cx: &mut Context<Self>) {
        self.disconnect(cx);
        self.plan = Some(plan);
        cx.notify();
    }

    /// 断开，不再报事。
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.turn += 1;
        (self.plan, self.opening) = (None, None);
        drop(self.stage.clear(cx));
    }

    /// 连着的交出去（换窗口）。
    pub fn take(&mut self, cx: &mut Context<Self>) -> Option<Live> {
        self.turn += 1;
        (self.plan, self.opening) = (None, None);
        self.stage.clear(cx).map(Live)
    }

    /// 接过别的窗口里交来的，连接不断。
    pub fn adopt(&mut self, live: Live, window: &mut Window, cx: &mut Context<Self>) {
        self.disconnect(cx);
        let Some(parent) = win::hwnd(window) else {
            return;
        };
        let report = self.report();
        // 换父窗口会带出别的窗口消息：等这一轮完了再换
        self.opening = Some(cx.spawn(async move |this, cx| {
            live.0.adopt(parent, report);
            let _ = this.update(cx, |this, cx| {
                this.opening = None;
                this.stage.put(live.0);
                cx.notify();
            });
        }));
    }

    /// 全屏了没有：全屏时 Win、Alt+Tab 这些归远程。
    pub fn set_full(&self, full: bool) {
        if let Some(control) = self.stage.native() {
            control.set_full(full);
        }
    }

    /// 改了显示设定。返回假：要重新连接才算数。
    pub fn set_look(&self, was: Look, now: Look) -> bool {
        if (was.all_monitors, was.drives) != (now.all_monitors, now.drives) {
            return false;
        }
        if let Some(control) = self.stage.native() {
            control.set_fixed(now.fixed);
        }
        true
    }

    /// 四个角的圆角：贴着圆角框的边放时，画之前给。
    pub fn set_corners(&mut self, corners: Corners<Pixels>) {
        self.stage.set_corners(corners);
    }

    /// 鼠标在桌面上时，它在窗口里的位置。GPUI 收不到桌面上的鼠标移动，要的自己来问。
    pub fn pointer(&self) -> Option<Point<Pixels>> {
        self.stage.native()?.pointer()
    }

    fn note(&self, note: Note) {
        let _ = self.notes.unbounded_send(note);
    }

    fn report(&self) -> Rc<dyn Fn(Event)> {
        let (turn, notes) = (self.turn, self.notes.clone());
        Rc::new(move |event| drop(notes.unbounded_send(Note::Heard(turn, event))))
    }

    fn open(&mut self, parent: win::Hwnd, plan: Plan, cx: &mut Context<Self>) {
        let report = self.report();
        // 建控件会带出别的窗口消息：等这一轮完了再建
        self.opening = Some(cx.spawn(async move |this, cx| {
            let made = Control::open(parent, plan, report);
            let _ = this.update(cx, |this, cx| {
                this.opening = None;
                match made {
                    Ok(control) => this.stage.put(Rc::new(control)),
                    Err(err) => cx.emit(DesktopEvent::Down(End::Failed(err))),
                }
                cx.notify();
            });
        }));
    }

    fn hear(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) -> Option<After> {
        let control = self.stage.native();
        match note {
            Note::Heard(turn, _) if turn != self.turn => None,
            Note::Heard(_, event) => self.heard(event, window, cx),
            Note::Gone if self.stage.present() => None,
            Note::Gone => {
                self.stage.reset(cx);
                let active = window.is_window_active();
                control.filter(|_| active).map(After::Leave)
            }
            Note::FocusIn => {
                let ready = self.focus.is_focused(window) && window.is_window_active();
                let enters =
                    |control: &Rc<Control>| ready && control.is_shown() && !control.has_focus();
                control.filter(enters).map(After::Enter)
            }
            // 切到别的程序去了的不管：这时抢焦点会把窗口叫到前面
            Note::FocusOut => control
                .filter(|_| window.is_window_active() && !self.focus.is_focused(window))
                .map(After::Leave),
        }
    }

    fn heard(
        &mut self,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<After> {
        match event {
            Event::Up => {
                // 人在别的页上：藏起来，回来再露
                if let Some(control) = self.stage.native().filter(|_| !self.stage.present()) {
                    control.hide();
                }
                cx.emit(DesktopEvent::Up);
                // 连上后有的会改自己里面的焦点：等着焦点的再给一次
                self.note(Note::FocusIn);
                None
            }
            Event::Down(end) => {
                cx.emit(DesktopEvent::Down(end));
                None
            }
            Event::Again => {
                cx.emit(DesktopEvent::Again);
                None
            }
            Event::Full(full) => {
                cx.emit(DesktopEvent::Full(full));
                None
            }
            Event::Focused(at) => {
                if !self.focus.is_focused(window) {
                    self.focus.focus(window, cx);
                }
                cx.emit(DesktopEvent::Focused);
                at.map(After::Click)
            }
            Event::Released => {
                window.focus_next(cx);
                self.stage.native().map(After::Leave)
            }
        }
    }
}

impl Focusable for Desktop {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Staged for Desktop {
    type Native = Control;

    fn stage(&self) -> &Stage<Control> {
        &self.stage
    }

    fn stage_mut(&mut self) -> &mut Stage<Control> {
        &mut self.stage
    }

    fn ready(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Rc<Control>> {
        // 测试用的窗口没有句柄
        let parent = win::hwnd(window)?;
        if self.opening.is_none()
            && let Some(plan) = self.plan.take()
        {
            self.open(parent, plan, cx);
        }
        self.stage
            .native()
            .filter(|control| control.belongs_to(parent))
    }

    fn revealed(&self, window: &Window) {
        if self.focus.is_focused(window) {
            self.note(Note::FocusIn);
        }
    }
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("desktop-view")
            .test_support()
            .track_focus(&self.focus)
            .key_context("Desktop")
            .size_full()
            .child(Area(cx.entity()))
    }
}

/// 把听到的事一件件做完。做的时候没有在更新界面，挪焦点带出来的事照常处理。
async fn listen(
    this: WeakEntity<Desktop>,
    mut notes: UnboundedReceiver<Note>,
    cx: &mut AsyncWindowContext,
) {
    while let Some(note) = notes.next().await {
        let after = this.update_in(cx, |this, window, cx| this.hear(note, window, cx));
        match after {
            Err(_) => return,
            Ok(None) => {}
            Ok(Some(After::Enter(control))) => control.focus(),
            Ok(Some(After::Leave(control))) => control.leave(),
            // GPUI 不知道桌面里点了一下：替它点，菜单会关
            Ok(Some(After::Click(position))) => {
                if cx.update(|window, cx| click(position, window, cx)).is_err() {
                    return;
                }
            }
        }
    }
}

fn click(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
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
}
