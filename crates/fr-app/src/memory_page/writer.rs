//! 整理用哪个预设、哪个模型：沿用一次性问答的，或者另选一个（选模型的弹层 [`AiPick`]，头一行是沿用）。选好存在主机上，
//! 自动、手动的整理都用它。

use fr_core::memory::Setup;
use fr_core::oneshot;
use fr_front::memory::MemSetup;
use fr_front::pick::AiNow;
use fr_ui::ai_pick::{self, AiEvent, AiPick, AiRead};
use fr_ui::caps;

use super::*;

pub(super) struct Writer {
    button: &'static str,
    host: Host,
    /// 主机上存着的；从会话里点开的先没有，自己去读
    now: Option<Setup>,
    setting: Option<Setting>,
    ai: Entity<AiPick>,
    _events: Subscription,
}

impl Writer {
    /// `id`：弹层的、按钮的编号。
    pub(super) fn new(
        (id, button): (&'static str, &'static str),
        host: Host,
        now: Option<Setup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ai = cx.new(|cx| AiPick::new(id, window, cx));
        let list = (now.is_none()).then(|| host.call::<Shelf>(method::LIST, json!({}), cx));
        let writer = Self {
            button,
            host,
            now,
            setting: None,
            _events: cx.subscribe_in(&ai, window, Self::picked),
            ai,
        };
        writer.ask(cx);
        if let Some(list) = list {
            cx.spawn(async move |this, cx| {
                let got = list.await;
                this.update(cx, |this, cx| {
                    if let Ok(shelf) = got {
                        this.set_now(shelf.setup, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        writer
    }

    pub(super) fn set_now(&mut self, now: Setup, cx: &mut Context<Self>) {
        self.now = Some(now);
        cx.notify();
    }

    /// 一次性问答现在用哪家：打开时再问，别处可能换了。
    fn ask(&self, cx: &mut Context<Self>) {
        let ask = (self.host).call::<Setting>(oneshot::GET, json!({}), cx);
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                if let Ok(setting) = got {
                    this.setting = Some(setting);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「使用的模型」下面那句。
    pub(super) fn note(&self, shelf: &Shelf) -> String {
        memory::model_note(shelf, self.setting.as_ref())
    }

    /// 想得深的提醒一句，一批要几分钟；不深的是空的。
    pub(super) fn slow(&self) -> String {
        match self.now {
            Some(_) => self.view().slow,
            None => String::new(),
        }
    }

    fn view(&self) -> MemSetup {
        let now = self.now.clone().unwrap_or_default();
        memory::setup(&now, self.setting.as_ref())
    }

    /// 弹层里点了什么。
    fn picked(
        &mut self,
        ai: &Entity<AiPick>,
        event: &AiEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conn = self.host.app.read(cx).live_conn(&self.host.key);
        match event {
            AiEvent::Open(true) => {
                self.ask(cx);
                if let Some(seat) = ai.read(cx).seat().cloned() {
                    caps::renew(conn.as_ref(), &self.host.key, &seat, cx);
                }
            }
            AiEvent::Set(next) => {
                let program = (ai.read(cx).seat_of(&next.seat))
                    .map_or(String::new(), |seat| seat.program.clone());
                self.set(program, next.clone(), window, cx)
            }
            AiEvent::Follow => self.set(String::new(), AiNow::default(), window, cx),
            AiEvent::Reload(seat) => caps::reload(conn.as_ref(), &self.host.key, seat, cx),
            AiEvent::Open(false) | AiEvent::HandOff(_) => {}
        }
        cx.notify();
    }

    /// 改用 `program`（空的是沿用一次性问答）的 `next`，存到主机上。
    fn set(&mut self, program: String, next: AiNow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = &self.now else { return };
        let AiNow {
            seat,
            model,
            effort,
            tier,
        } = next;
        let next = memory::set(
            now,
            &MemSet {
                program: Some(program),
                seat,
                model,
                effort,
                tier,
                ..MemSet::default()
            },
        );
        let was = self.now.replace(next.clone());
        let ask = (self.host).call::<Shelf>(method::SETUP, json!(next), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(shelf) => this.now = Some(shelf.setup),
                    Err(err) => {
                        this.now = was;
                        window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Writer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view();
        let shown = match &self.now {
            Some(_) => view.model,
            None => tr("正在读取…").to_string(),
        };
        let conn = self.host.app.read(cx).live_conn(&self.host.key);
        let off = self.now.is_none() || conn.is_none();
        let (key, setting) = (
            self.host.key.clone(),
            self.setting.clone().unwrap_or_default(),
        );
        let mut give = ai_pick::oneshot(&setting, view.now, &key, cx);
        give.follow = Some((view.follow.into(), view.follows));
        self.ai.update(cx, |ai, cx| {
            let open = ai.is_open();
            ai.give(give, |seat| match open {
                true => ai_pick::read_oneshot(&setting, conn.as_ref(), &key, seat, cx),
                // 按钮照存着的写，没打开的不用读
                false => AiRead::Loading,
            })
        });
        let trigger = (self.ai.read(cx))
            .button(self.button, Some(shown), cx)
            .disabled(off);
        match off {
            true => div().min_w_0().child(trigger),
            false => AiPick::popover(&self.ai, trigger, |drop| drop.right(), window, cx),
        }
    }
}
