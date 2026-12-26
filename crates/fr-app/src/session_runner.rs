//! 新建会话页的「运行环境」（插件带来的 `[[runner]]`）：选主机或哪一种，要填的在下面。没动过的照预设。主机上
//! 没有运行环境的没有这一节。

use fr_core::preset::Preset;
use fr_core::runners::{self, Picked};
use fr_core::tf;
use fr_front::runner::{Runs, Spot, kept, no_chat, only_host, reach};
use fr_ui::runner::{self, RunnerEvent, RunnerField};
use fr_ui::{fonts, ui};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::place::Place;
use super::{NewSession, Part, parts};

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

    /// 这次开在哪种运行环境里；在主机上运行的是 None。没填好的写在那一格下面，光标放进去，回 Err。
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
                if let Some(at) = self.runner.read(cx).missing_focus(cx) {
                    at.focus(window, cx);
                }
                self.show_part = Some(Part::Runner);
                cx.notify();
                Err(())
            }
        }
    }

    /// 「运行环境」一节：主机、各种运行环境；选着的那一种下面是要填的（插件不在的写缺什么），命令放不
    /// 进去的写原因，不然写里面看得到哪些地方。主机上没有运行环境的没有这一节。
    pub(super) fn render_runner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let look = self.runner.read(cx).look().clone();
        if !look.shown {
            return None;
        }
        let host = self.app.read(cx).machine_name(&self.target());
        let (muted, dim, danger) = {
            let theme = cx.theme();
            (theme.muted_foreground, ui::tones(cx).dim, theme.danger)
        };
        let rows = (look.choices.iter().enumerate())
            .map(|(index, one)| {
                let on = one.key == look.key;
                let at_host = one.key.is_empty();
                let off = !look.blocked.is_empty() && !at_host && !on;
                let small = match (at_host, on) {
                    (true, _) => tf!("直接在 {host} 上运行", host = host.as_ref()),
                    (false, true) => look.label.clone(),
                    (false, false) => String::new(),
                };
                let said = if on { &look.text } else { &one.name };
                let (key, tip) = (
                    one.key.clone(),
                    if on { look.tip.clone() } else { String::new() },
                );
                parts::choice(
                    ("new-runner-choice", index),
                    one.name.clone(),
                    small,
                    (on, !off),
                    cx,
                )
                .test_support()
                .aria_label(said.clone())
                .when(!tip.is_empty(), |el| {
                    el.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .when(!off, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        this.runner.update(cx, |field, cx| field.pick(&key, cx));
                    }))
                })
                .into_any_element()
            })
            .collect();
        let at_host = look.key.is_empty();
        let form = (!at_host).then(|| self.runner.read(cx).form()).flatten();
        let lack =
            (look.gone).then(|| (self.runner).update(cx, |field, cx| field.render_lack(12.5, cx)));
        let (note, color) = match (at_host, look.problem.is_empty()) {
            (true, _) => (look.blocked, muted),
            (false, true) => (look.note, dim),
            (false, false) => (look.problem, danger),
        };
        let filled = form.is_some() || lack.is_some() || !note.is_empty();
        Some(
            v_flex()
                .child(parts::choices(rows))
                .when(filled, |el| {
                    el.child(
                        v_flex()
                            .mt(px(8.))
                            .px(px(10.))
                            .gap(px(8.))
                            .children(lack.map(|lack| h_flex().gap(px(8.)).children(lack)))
                            .children(form)
                            .when(!note.is_empty(), |el| {
                                el.child(says("new-runner-note", note, color))
                            }),
                    )
                })
                .into_any_element(),
        )
    }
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
