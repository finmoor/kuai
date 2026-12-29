//! 插件库和「已安装」共用的几样：勾选框、底部那一条、做完以后的一条，和用键盘走到一行、一张卡片。
//!
//! 勾着哪些、做到哪了归主机那一份（[`fr_ui::plugin_host::HostPlugins::batch`]）：换分类、搜索、换页都在。

use fr_core::i18n::tr;
use fr_front::batch::{BatchBar, BatchNote};
use fr_front::store::StorePick;
use fr_ui::ui::{self, Faces as _};
use fr_ui::{lay, marks};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::PluginsPage;

/// 底部那一条盖住的高度：列表末尾多留这么多，键盘走到的也让开它
pub(super) const UNDER: f32 = 58.;

/// 能用 Tab 走到的一处。
pub(super) struct Stop {
    key: String,
    focus: FocusHandle,
    /// 正停在这里，是用键盘走来的
    pub lit: bool,
}

/// 勾选框画在哪。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tick {
    /// 卡片的图上面
    Card,
    /// 列表的一行里
    Row,
}

impl PluginsPage {
    /// `key` 是哪一处：换了排法、筛选过，还是它。
    pub(super) fn stop(&mut self, key: String, window: &Window, cx: &mut Context<Self>) -> Stop {
        let focus = self.stops.entry(key.clone());
        let focus = focus.or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true));
        Stop {
            key,
            lit: focus.is_focused(window) && window.last_input_was_keyboard(),
            focus: focus.clone(),
        }
    }

    /// 点了、停在上面按 Enter 做 `go`（收到的是不是按的空格）；走到看不见的地方时滚过去。
    pub(super) fn reach<E>(
        &self,
        line: E,
        stop: &Stop,
        go: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> E
    where
        E: StatefulInteractiveElement + ParentElement + Styled,
    {
        let ring = cx.theme().ring;
        line.track_focus(&stop.focus)
            .focus_visible(move |s| s.shadow(ui::inner_line(1.5, ring)))
            .children(self.follow(stop, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let space = match event {
                    ClickEvent::Keyboard(key) => key.button == KeyboardButton::Space,
                    _ => false,
                };
                go(this, space, window, cx);
            }))
    }

    /// 走到一处只滚一回：之后用滚轮看别的，不会又滚回来。
    fn follow(&self, stop: &Stop, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !stop.lit || self.led == stop.key {
            return None;
        }
        let (page, key, scroll) = (
            cx.entity().downgrade(),
            stop.key.clone(),
            self.scroll.clone(),
        );
        let measure = canvas(
            move |bounds, _, cx| {
                let room = scroll.bounds();
                let above = bounds.top() - px(8.) - room.top();
                let below = bounds.bottom() + px(UNDER) - room.bottom();
                let by = match (above < px(0.), below > px(0.)) {
                    (true, _) => above,
                    (_, true) => below.min(above),
                    _ => px(0.),
                };
                cx.defer(move |cx| {
                    page.update(cx, |page, cx| {
                        page.led = key;
                        let now = scroll.offset();
                        scroll.set_offset(point(now.x, now.y - by));
                        cx.notify();
                    })
                    .ok();
                });
            },
            |_, _, _, _| {},
        );
        Some(measure.absolute().inset_0().into_any_element())
    }

    /// 勾选框：平时停在那一行上才画，有勾着的以后一直画。做不了的画灰的，悬停写原因；没有要做的不画。
    pub(super) fn tick(
        &self,
        id: (&'static str, usize),
        (name, source): (&str, &str),
        pick: &StorePick,
        look: Tick,
        shown: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let can = !pick.act.is_empty();
        if !can && pick.tip.is_empty() {
            return None;
        }
        let state = Some(pick.on);
        let on = can && !self.busy(cx);
        let mark = ui::check_box("tick", state, on, cx);
        let mark = match look {
            Tick::Card => mark
                .size(px(20.))
                .rounded(px(6.))
                .when(!pick.on, |mark| mark.bg(cx.theme().popover)),
            Tick::Row => mark,
        };
        let group = group(id);
        let tip = SharedString::from(pick.tip.clone());
        let (name, source) = (name.to_string(), source.to_string());
        let hit = div()
            .id(id)
            .test_support()
            .flex_none()
            .size(px(30.))
            .flex()
            .items_center()
            .justify_center()
            .role(Role::CheckBox)
            .aria_label(name.clone())
            .aria_toggled(match pick.on {
                true => Toggled::True,
                false => Toggled::False,
            })
            .when(!pick.on && !shown, |hit| {
                hit.opacity(0.).group_hover(group, |s| s.opacity(1.))
            })
            .when(!tip.is_empty(), |hit| {
                hit.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            })
            .child(mark)
            // 点它不算点那一行
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if on {
                    this.toggle(&name, &source, cx);
                }
            }));
        Some(hit.into_any_element())
    }

    pub(super) fn toggle(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        (self.host).update(cx, |host, cx| host.tick(name, source, cx));
    }

    fn start_batch(&mut self, enable: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.here(cx);
        let listing = self.listing.clone().unwrap_or_default();
        (self.host).update(cx, |host, cx| {
            host.start_batch(enable, &listing, &here, window, cx)
        });
    }

    /// 底部那一条，盖在列表上面。
    pub(super) fn render_bar(&self, bar: &BatchBar, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (popover, line) = (theme.popover, ui::tones(cx).line_strong);
        let off = self.live(cx).is_none() || self.busy(cx);
        let button = |id: &'static str, label: &str| {
            Button::new(id)
                .ghost()
                .small()
                .h(px(28.))
                .label(label.to_string())
        };
        let text = h_flex()
            .gap(px(8.))
            .px(px(10.))
            .text_size(ui::text_px(13.))
            .when(bar.busy, |text| text.child(marks::sticks(15.)))
            .child(bar.text.clone());
        let inside = h_flex()
            .id("batch-bar")
            .test_support()
            .aria_label(bar.text.clone())
            .occlude()
            .max_w_full()
            .min_h(px(40.))
            .px(px(6.))
            .py(px(5.))
            .gap(px(3.))
            .flex_wrap()
            .justify_center()
            .rounded(px(12.))
            .bg(popover)
            .shadow_lg()
            .border_1()
            .border_color(line)
            .child(text)
            .when(!bar.main.is_empty(), |el| {
                let split = div().flex_none().w(px(1.)).h(px(18.)).mr(px(5.)).bg(line);
                el.child(split).child(
                    button("batch-main", &bar.main)
                        .primary()
                        .disabled(off)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.start_batch(true, window, cx)),
                        ),
                )
            })
            .when(!bar.only.is_empty(), |el| {
                el.child(button("batch-only", &bar.only).disabled(off).on_click(
                    cx.listener(|this, _, window, cx| this.start_batch(false, window, cx)),
                ))
            })
            .when(!bar.all.is_empty(), |el| {
                let rest = bar.rest.clone();
                el.child(button("batch-all", &bar.all).on_click(cx.listener(
                    move |this, _, _, cx| {
                        (this.host).update(cx, |host, cx| host.tick_rest(&rest, cx))
                    },
                )))
            })
            .when(!bar.busy, |el| {
                el.child(
                    Button::new("batch-none")
                        .ghost()
                        .small()
                        .size(px(28.))
                        .icon(ui::icon(IconName::X))
                        .tooltip(tr("取消选择"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.host.update(cx, |host, cx| host.tick_none(cx))
                        })),
                )
            });
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(UNDER - 40.))
            .px(px(12.))
            .flex()
            .justify_center()
            .child(inside)
    }

    /// 做完以后列表上面的一条：哪几个没成，哪几个还要填设置。
    pub(super) fn render_note(&self, note: &BatchNote, cx: &mut Context<Self>) -> AnyElement {
        let warning = cx.theme().warning;
        let lines = (note.lines.iter()).map(|line| div().whitespace_normal().child(line.clone()));
        let lacks = (!note.lacks.is_empty()).then(|| {
            let names = note.lacks.iter().enumerate().map(|(at, name)| {
                let open = name.clone();
                ui::link_text(("batch-lacks", at), name.clone(), cx)
                    .test_support()
                    .tooltip(|window, cx| ui::tip(tr("设置…"), window, cx))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.settings(&open, window, cx)),
                    )
                    .into_any_element()
            });
            let names: Vec<AnyElement> = names.collect();
            h_flex()
                .flex_wrap()
                .gap(px(10.))
                .child(note.lacks_text.clone())
                .children(names)
        });
        let said: Vec<&str> = (note.lines.iter().map(String::as_str))
            .chain(note.lacks.iter().map(String::as_str))
            .collect();
        div()
            .id("batch-note")
            .test_support()
            .aria_label(said.join("\n"))
            .mb(px(12.))
            .child(
                lay::strip(IconName::TriangleAlert, warning, cx)
                    .child(v_flex().flex_1().min_w_0().children(lines).children(lacks))
                    .child(
                        Button::new("batch-shut")
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::X))
                            .tooltip(tr("关闭"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.host.update(cx, |host, cx| host.shut_batch(cx))
                            })),
                    ),
            )
            .into_any_element()
    }
}

/// 一行、一张卡片的组名：停在上面时画出它的勾选框。
pub(super) fn group(id: (&'static str, usize)) -> SharedString {
    format!("{}-{}", id.0, id.1).into()
}

/// 勾着的那一行、那张卡片的一圈主色。
pub(super) fn ringed<E: Styled>(el: E, cx: &App) -> E {
    el.card_face(cx)
        .shadow(ui::inner_line(1.5, cx.theme().primary))
}
