//! 提交框里自动写说明（同网页 `CommitWriter.tsx`）：按钮、选程序和模型的弹层（[`AiPick`]）、说明框下面那一行。写
//! 什么字、什么时候能点由 [`fr_front::message`] 算；用哪个预设存在主机上，各端共用。

use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::oneshot::{MessageAsk, Setting};
use fr_core::protocol::ApiError;
use fr_core::state::InProgress;
use fr_front::message::{Writing, WritingAct, WritingLine, WritingLook, look};
use fr_front::pick::{AiNow, oneshot_choice, oneshot_now};
use fr_ui::ai_pick::{self, AiEvent, AiPick, AiRead};
use fr_ui::{caps, hooks, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable, WindowExt as _, h_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;

pub(super) struct Writer {
    /// 主机上用哪家。外层 None 是还没读到，里层 None 是主机不支持
    setting: Option<Option<Setting>>,
    /// 从哪条连接读的；0 是还没读、要重读
    from: usize,
    read: Option<Task<()>>,
    writing: Writing,
    /// 正在写；丢掉就是取消
    task: Option<Task<()>>,
    /// 选预设、模型的弹层
    ai: Entity<AiPick>,
    /// 刚在弹层里选的，主机还没回
    picked: Option<AiNow>,
}

impl Writer {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> Self {
        let ai = cx.new(|cx| AiPick::new("commit-writer-pick", window, cx));
        cx.subscribe_in(&ai, window, RepoView::writer_event)
            .detach();
        Self {
            setting: None,
            from: 0,
            read: None,
            writing: Writing::Idle,
            task: None,
            ai,
            picked: None,
        }
    }

    /// 正在写：说明不能改，也不能提交。
    pub(super) fn busy(&self) -> bool {
        self.writing == Writing::Busy
    }

    /// 再显示提交框时重读：别的端可能换了程序。
    pub(super) fn stale(&mut self) {
        self.from = 0;
    }

    /// 提交成了：下面那一行不留；正在写的说的是提交过的改动，也不要了。
    pub(super) fn stop(&mut self) {
        self.task = None;
        self.writing = Writing::Idle;
    }

    /// 下面那一行不留；正在写的不管。
    pub(super) fn clear(&mut self) {
        if !self.busy() {
            self.writing = Writing::Idle;
        }
    }

    fn setting(&self) -> Option<&Setting> {
        self.setting.as_ref().and_then(Option::as_ref)
    }
}

impl RepoView {
    fn writer_conn(&self, cx: &App) -> Option<Arc<Connection>> {
        let key = fr_ui::machines::machine_of(&self.entry);
        self.app.read(cx).live_conn(key)
    }

    /// 按钮和下面那一行怎么画；`ready` 是有要提交的改动。合并进行中的不画按钮。
    pub(super) fn writing_look(&self, ready: bool, cx: &App) -> WritingLook {
        let text = self.draft(cx);
        let (setting, writing) = (&self.writer.setting, &self.writer.writing);
        let mut now = match setting {
            Some(None) => WritingLook::default(),
            Some(Some(setting)) => look(Some(setting), writing, &text, ready),
            None => look(None, writing, &text, ready),
        };
        now.shown &= self.in_progress != Some(InProgress::Merge);
        now.usable &= self.op.is_none();
        now
    }

    /// 画提交框时：这条连接上还没读过用哪家的，读一次。
    pub(super) fn sync_writer(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.writer_conn(cx) else {
            return;
        };
        let from = Arc::as_ptr(&conn) as usize;
        if self.writer.from == from {
            return;
        }
        self.writer.from = from;
        let read = conn.oneshot();
        self.writer.read = Some(cx.spawn(async move |this, cx| {
            let got = read.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(setting) => this.writer.setting = Some(Some(setting)),
                    // 主机不支持；断开了的不算，连上再读
                    Err(err) if ApiError::code_of(&err).is_some() => {
                        this.writer.setting = Some(None)
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 照要提交的改动写说明，写好了换掉说明框里的。
    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = !self.writer.busy() && self.op.is_none();
        let Some(conn) = self.writer_conn(cx).filter(|_| idle) else {
            return;
        };
        let was = self.draft(cx);
        let ask = MessageAsk {
            repo: self.entry.path.clone(),
            amend: self.changes.amending(),
            using: None,
        };
        let made = conn.repo_message(&ask);
        self.writer.writing = Writing::Busy;
        self.writer.task = Some(cx.spawn_in(window, async move |this, cx| {
            let got = made.await;
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(made) => {
                        let text = made.text.clone();
                        this.writer.writing = Writing::done(made, &was);
                        this.set_draft(text, window, cx);
                    }
                    Err(err) => this.writer.writing = Writing::failed(&ApiError::from_anyhow(&err)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 说明框下面那一行后面的链接。
    fn writing_act(&mut self, act: WritingAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            WritingAct::None => {}
            WritingAct::Cancel => {
                self.writer.task = None;
                self.writer.writing = Writing::Idle;
            }
            WritingAct::Retry => self.write_message(window, cx),
            WritingAct::Undo => {
                if let Some(was) = self.writer.writing.undone().map(str::to_string) {
                    self.set_draft(was, window, cx);
                }
                self.writer.writing = Writing::Idle;
            }
            WritingAct::Programs => {
                self.writer.clear();
                cx.defer(|cx| hooks::host_page(hooks::HostPage::Programs, cx));
            }
        }
        cx.notify();
    }

    /// 弹层里点了什么。
    fn writer_event(
        &mut self,
        ai: &Entity<AiPick>,
        event: &AiEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let machine = fr_ui::machines::machine_of(&self.entry).to_string();
        let conn = self.writer_conn(cx);
        match event {
            AiEvent::Set(next) => self.set_writer(next.clone(), window, cx),
            AiEvent::Reload(seat) => caps::reload(conn.as_ref(), &machine, seat, cx),
            AiEvent::Open(true) => {
                if let Some(seat) = ai.read(cx).seat().cloned() {
                    caps::renew(conn.as_ref(), &machine, &seat, cx);
                }
            }
            AiEvent::Open(false) | AiEvent::HandOff(_) | AiEvent::Follow => {}
        }
        cx.notify();
    }

    /// 换一个预设、模型，存在主机上。
    fn set_writer(&mut self, next: AiNow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setting) = self.writer.setting() else {
            return;
        };
        let Some(conn) = self.writer_conn(cx) else {
            let note = fr_ui::failure::from_text(tr("主机未连接"));
            return window.push_notification(note, cx);
        };
        let set = conn.oneshot_set(&oneshot_choice(setting, &next));
        self.writer.picked = Some(next);
        self.writer.read = Some(cx.spawn_in(window, async move |this, cx| {
            let got = set.await;
            this.update_in(cx, |this, window, cx| {
                this.writer.picked = None;
                match got {
                    Ok(setting) => this.writer.setting = Some(Some(setting)),
                    Err(err) => {
                        let note = fr_ui::failure::from_text(&format!("{err:#}"));
                        window.push_notification(note, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 画之前交给弹层：主机上做得了的几个预设，用着的那个。
    fn give_writer(&self, cx: &mut Context<Self>) {
        let machine = fr_ui::machines::machine_of(&self.entry).to_string();
        let conn = self.writer_conn(cx);
        let setting = self.writer.setting().cloned().unwrap_or_default();
        let now = match &self.writer.picked {
            Some(picked) => picked.clone(),
            None => oneshot_now(&setting, setting.using.as_ref()),
        };
        let give = ai_pick::oneshot(&setting, now, &machine, cx);
        self.writer.ai.update(cx, |ai, cx| {
            let open = ai.is_open();
            ai.give(give, |seat| match open {
                true => ai_pick::read_oneshot(&setting, conn.as_ref(), &machine, seat, cx),
                // 按钮上不写模型，没打开的不用读
                false => AiRead::Loading,
            })
        });
    }

    // ---- 画 ----

    /// 「最近使用」后面的一组：写说明的按钮、选程序和模型的小箭头。`tight`：这一行挤。
    pub(super) fn render_writer(
        &self,
        look: &WritingLook,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !look.shown {
            return None;
        }
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let write = Button::new("commit-write")
            .ghost()
            .w(px(28.))
            .h(px(28.))
            .p_0()
            .rounded(px(7.))
            .disabled(!look.usable)
            .tooltip(look.tip.clone())
            .child(match look.busy {
                true => fr_ui::marks::sticks(14.).into_any_element(),
                false => Icon::new(IconName::Sparkles)
                    .size(px(14.))
                    .text_color(muted)
                    .into_any_element(),
            })
            .on_click(cx.listener(|this, _, window, cx| this.write_message(window, cx)));
        let caret = Caret {
            width: 16.,
            off: look.busy || !matches!(self.writer.setting, Some(Some(_))),
            open: false,
        };
        self.give_writer(cx);
        let picker = AiPick::popover(&self.writer.ai, caret, |drop| drop, window, cx);
        Some(
            h_flex()
                .flex_none()
                .rounded(px(7.))
                .when(!look.busy, |group| group.hover(|s| s.bg(hover)))
                .child(write)
                .child(picker.flex_none())
                .into_any_element(),
        )
    }

    /// 说明框下面那一行：写到哪了、没写成的原因，后面跟着能做的。
    pub(super) fn render_writing(&self, line: &WritingLine, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let act = line.act;
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .child(
                ui::clipped("commit-writing", line.text.clone())
                    .flex_shrink(1.)
                    .text_color(if line.bad { danger } else { muted })
                    .aria_label(line.text.clone())
                    .test_support(),
            )
            .when(!line.button.is_empty(), |row| {
                row.child(
                    ui::link_text("commit-writing-act", line.button.clone(), cx)
                        .test_support()
                        .whitespace_nowrap()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.writing_act(act, window, cx)
                        })),
                )
            })
    }
}

/// 点开弹层的小箭头。
#[derive(IntoElement)]
struct Caret {
    width: f32,
    off: bool,
    open: bool,
}

impl Selectable for Caret {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Caret {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let off = self.off;
        h_flex()
            .id("commit-writer")
            .aria_label(tr("选择程序和模型"))
            .w(px(self.width))
            .h(px(28.))
            .justify_center()
            .text_color(if self.open { fg } else { muted })
            .child(Icon::new(IconName::ChevronDown).size(px(11.)))
            // 开着时不提示：会压在弹层上
            .when(!self.open, |caret| {
                caret.tooltip(|window, cx| ui::tip(tr("选择程序和模型"), window, cx))
            })
            .map(|caret| match off {
                // 弹层照点击开：灰着的截住
                true => caret
                    .opacity(0.45)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                false => caret.cursor_pointer().hover(|s| s.text_color(fg)),
            })
            .test_support()
    }
}
