//! 新建会话页的「运行环境」（插件带来的 `[[runner]]`）：仓库、位置后面的小块，点开选主机或哪一种，要填的在它
//! 下面。没动过的照预设。主机上没有运行环境的没有这一块。

use fr_chat::chat::picker;
use fr_core::i18n::trc;
use fr_core::preset::Preset;
use fr_core::runners::{self, Picked};
use fr_front::runner::{Runs, Spot, kept, no_chat, only_host, reach};
use fr_ui::runner::{self, RunnerEvent, RunnerField};
use fr_ui::{fonts, kinds, ui};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::NewSession;
use super::place::{Chip, Place};

impl NewSession {
    pub(super) fn runner_event(
        &mut self,
        _: &Entity<RunnerField>,
        event: &RunnerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            RunnerEvent::Edited => cx.notify(),
            RunnerEvent::Entered => self.begin(window, cx),
            RunnerEvent::Install(plugin) => {
                self.runner_open = false;
                cx.notify();
                let host = self.target();
                fr_ui::hooks::plugin_intro(&host, plugin, window, cx);
            }
        }
    }

    /// 照现在选的预设、位置算一遍。画的时候、开始之前叫。
    pub(super) fn sync_runner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.target();
        let side = runner::on_host(self.app.read(cx), &host);
        let (preset, place, windows) = (self.chosen(cx), self.place(cx), side.windows);
        let dir = self.repo.as_ref().map(|entry| entry.path.as_str());
        let spot = match (&place, dir) {
            (Place::New(_), _) => Spot::Tree,
            (Place::Tree(path), _) => Spot::Dir(path),
            (Place::Here, Some(dir)) => Spot::Dir(dir),
            (Place::Here, None) => Spot::Temp,
        };
        let (runs, own, seen) = match &preset {
            None => (Runs::Shell, None, String::new()),
            Some(preset) => (
                Runs::Preset(preset),
                preset.runner.as_ref(),
                reach(spot, preset.program(), &preset.home, &side.home, windows),
            ),
        };
        self.runner.update(cx, |field, cx| {
            field.set_host(&host, cx);
            let look = (side.runners).look(field.now(), own, &runs, &seen, windows);
            field.sync(look, window, cx);
        });
    }

    /// 换预设之前叫：选过的还留不留。
    pub(super) fn keep_runner(&self, next: Option<&Preset>, cx: &mut Context<Self>) {
        let was = self.chosen(cx).and_then(|preset| preset.runner);
        let new = next.and_then(|preset| preset.runner.clone());
        self.runner.update(cx, |field, cx| {
            let now = kept(field.now().cloned(), was.as_ref(), new.as_ref());
            field.set_now(now, cx);
        });
    }

    /// 放进运行环境里运行。
    fn inside(&self, cx: &App) -> bool {
        !self.runner.read(cx).look().key.is_empty()
    }

    /// 开不成对话：为什么。
    pub(super) fn no_chat(&self, cx: &App) -> Option<SharedString> {
        let Some(agent) = self.agent(cx) else {
            return Some(fr_core::i18n::tr("此程序只能在终端中运行").into());
        };
        let why = match self.inside(cx) {
            true => no_chat(Some(agent)),
            false => String::new(),
        };
        (!why.is_empty()).then(|| why.into())
    }

    /// 选着运行环境时，命令放不进去的预设不能选：为什么。
    pub(super) fn bound(&self, preset: &Preset, cx: &App) -> Option<SharedString> {
        if !self.inside(cx) || self.preset.as_ref() == Some(&preset.id) {
            return None;
        }
        let windows = (self.app.read(cx).machine(&self.target())).is_some_and(|one| one.windows);
        let why = only_host(&Runs::Preset(preset), windows);
        (!why.is_empty()).then(|| why.into())
    }

    /// 这次开在哪种运行环境里；在主机上运行的是 None。没填好的弹开让人填，回 Err。
    pub(super) fn runner_picked(
        &mut self,
        preset: Option<&Preset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<Picked>, ()> {
        self.sync_runner(window, cx);
        let Some(preset) = preset else {
            return Ok(None);
        };
        let field = self.runner.read(cx);
        let look = field.look();
        let side = runner::on_host(self.app.read(cx), &self.target());
        let picked = side.runners.pick(field.now(), preset.runner.as_ref());
        match picked {
            Ok(own) if look.problem.is_empty() && look.missing.is_empty() => {
                Ok(runners::chosen(own.as_ref(), preset.runner.as_ref()))
            }
            _ => {
                (self.runner).update(cx, |field, cx| field.complain(window, cx));
                // 弹层正开着的光标直接放进去；还没开的打开时放进去（见 [`Self::render_runner`]）
                let at = self.runner.read(cx).missing_focus(cx);
                if let Some(at) = at.filter(|_| self.runner_open) {
                    at.focus(window, cx);
                }
                self.runner_open = true;
                cx.notify();
                Err(())
            }
        }
    }

    /// 位置后面的小块。
    pub(super) fn render_runner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let field = self.runner.read(cx);
        let look = field.look();
        if !look.shown {
            return None;
        }
        let theme = cx.theme();
        let bad = !look.problem.is_empty() || field.wrong();
        let color = match (bad, look.key.is_empty()) {
            (true, _) => Some(theme.danger),
            (false, false) => Some(theme.primary),
            (false, true) => None,
        };
        let tip: SharedString = match look.key.is_empty() {
            true => trc("字段", "运行环境").into(),
            false => look.tip.clone().into(),
        };
        let content = h_flex()
            .min_w_0()
            .gap(px(6.))
            .child(kinds::mark(
                &look.mark,
                13.,
                color.unwrap_or(theme.muted_foreground),
            ))
            .child(div().min_w_0().truncate().child(look.text.clone()))
            .when_some(color, |el, color| el.text_color(color));
        let chip = Chip::new("new-runner-chip", content.into_any_element(), color)
            .tip(tip)
            .label(look.text.clone());
        let view = cx.entity().downgrade();
        let opened = view.clone();
        Some(
            Popover::new("new-runner")
                .anchor(Anchor::TopLeft)
                .p_0()
                .open(self.runner_open)
                .overlay_closable(!(field.form()).is_some_and(|form| form.read(cx).spreads()))
                .when_some(field.missing_focus(cx), |popover, at| {
                    popover.track_focus(&at)
                })
                .on_open_change(move |open, _, cx| {
                    let open = *open;
                    opened
                        .update(cx, |this, cx| {
                            this.runner_open = open;
                            cx.notify();
                        })
                        .ok();
                })
                .trigger(chip)
                .content(move |_, window, cx| {
                    let popover = cx.entity();
                    runner_menu(&view, &popover, window, cx)
                })
                .into_any_element(),
        )
    }
}

/// 弹层：主机、各种运行环境，选着的那一种下面是要填的。选主机关弹层，选别的留着填。
fn runner_menu(
    view: &WeakEntity<NewSession>,
    popover: &Entity<PopoverState>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(this) = view.upgrade() else {
        return div().into_any_element();
    };
    let (field, host) = {
        let this = this.read(cx);
        let host = this.app.read(cx).machine_name(&this.target());
        (this.runner.clone(), host)
    };
    let look = field.read(cx).look().clone();
    let muted = cx.theme().muted_foreground;
    let mut rows = v_flex().p(px(6.)).gap(px(2.));
    for (index, one) in look.choices.iter().enumerate() {
        let on = one.key == look.key;
        let at_host = one.key.is_empty();
        let off = !look.blocked.is_empty() && !at_host && !on;
        let (field, popover, key) = (field.clone(), popover.clone(), one.key.clone());
        rows = rows.child(
            picker::row(("new-runner-choice", index), !off, on, cx)
                .test_support()
                .aria_label(one.name.clone())
                .child(kinds::mark(&one.mark, 13., muted))
                .child(div().min_w_0().truncate().child(one.name.clone()))
                .child(
                    h_flex()
                        .ml_auto()
                        .flex_none()
                        .gap(px(6.))
                        .when(at_host, |el| el.child(picker::sub(host.clone(), cx)))
                        .when(on, |el| el.child(picker::check(cx))),
                )
                .when(!off, |row| {
                    row.on_click(move |_, window, cx| {
                        field.update(cx, |field, cx| field.pick(&key, cx));
                        if at_host {
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }
                    })
                }),
        );
        if on && !at_host {
            rows = rows.child(runner_form(&field_of(&this, cx), cx));
        }
    }
    if look.key.is_empty() && !look.blocked.is_empty() {
        rows = rows.child(
            says("new-runner-blocked", look.blocked, muted)
                .pl(px(31.))
                .pr(px(10.))
                .pt(px(4.))
                .pb(px(8.)),
        );
    }
    // 格子多、窗口矮时在里面滚
    let room = (window.viewport_size().height - px(140.)).max(px(180.));
    v_flex()
        .w(px(380.))
        .child(picker::column_head(trc("字段", "运行环境"), None, cx))
        .child(
            div()
                .id("new-runner-list")
                .max_h(room)
                .overflow_y_scroll()
                .child(rows),
        )
        .into_any_element()
}

fn field_of(view: &Entity<NewSession>, cx: &App) -> Entity<RunnerField> {
    view.read(cx).runner.clone()
}

/// 选着的那一种下面：要填的（插件不在的写缺什么），命令放不进去的写原因，不然写里面看得到哪些地方。
fn runner_form(field: &Entity<RunnerField>, cx: &mut App) -> Div {
    let look = field.read(cx).look().clone();
    let (dim, danger) = (ui::tones(cx).dim, cx.theme().danger);
    let form = field.read(cx).form();
    let lack = (look.gone).then(|| field.update(cx, |field, cx| field.render_lack(12.5, cx)));
    let (note, color) = match look.problem.is_empty() {
        true => (look.note, dim),
        false => (look.problem, danger),
    };
    v_flex()
        .pl(px(31.))
        .pr(px(10.))
        .pt(px(4.))
        .pb(px(8.))
        .gap(px(8.))
        .children(lack.map(|lack| h_flex().gap(px(8.)).children(lack)))
        .children(form)
        .when(!note.is_empty(), |el| {
            el.child(says("new-runner-note", note, color))
        })
}

fn says(id: &'static str, text: String, color: Hsla) -> impl IntoElement + Styled {
    div()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .text_size(fonts::chat_px(12.))
        .text_color(color)
        .whitespace_normal()
        .child(text)
}
