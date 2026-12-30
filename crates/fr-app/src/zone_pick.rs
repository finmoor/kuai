//! 设置里选时区：点开是能搜的列表，城市、时区名、`+8` 都能搜；没搜时第一项是跟随系统，下面是常用的。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_core::zone::{self, Choice, SYSTEM};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

const WIDTH: f32 = 340.;

pub struct ZonePick {
    app: Entity<AppState>,
    query: Entity<InputState>,
    open: bool,
    _typed: Subscription,
}

impl ZonePick {
    pub fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索城市或 UTC 偏移")));
        let typed = cx.subscribe_in(
            &query,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    if let Some(first) = this.found(cx).into_iter().next() {
                        this.pick(first.name, window, cx);
                    }
                }
                _ => {}
            },
        );
        Self {
            app,
            query,
            open: false,
            _typed: typed,
        }
    }

    fn found(&self, cx: &App) -> Vec<Choice> {
        let query = self.query.read(cx).value();
        zone::choices(&query, fr_ui::clock::now().timestamp())
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if !open {
            self.query
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        cx.notify();
    }

    fn pick(&mut self, zone: String, window: &mut Window, cx: &mut Context<Self>) {
        self.app
            .update(cx, |app, cx| app.update_settings(cx, |s| s.zone = zone));
        self.set_open(false, window, cx);
    }

    /// 列表里的一行：城市、时区名、时差、现在几点。
    fn row(&self, at: usize, one: &Choice, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let tint = ui::pick_tint(cx);
        let side = |text: &str, width: f32| {
            div()
                .flex_none()
                .min_w(px(width))
                .text_right()
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(text.to_string())
        };
        let zone = one.name.clone();
        h_flex()
            .id(("zone-item", at))
            .test_support()
            .aria_label(format!("{} {}", one.city, one.offset))
            .aria_selected(on)
            .flex_none()
            .h(px(30.))
            .px(px(8.))
            .gap(px(8.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .when(on, |row| row.bg(tint.picked))
            .hover(move |s| match on {
                true => s.bg(tint.picked_hover),
                false => s.bg(tint.hover),
            })
            .child(div().flex_none().child(one.city.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(one.note.clone()),
            )
            .child(side(&one.offset, 0.))
            .child(side(&one.time, 38.))
            .child(div().flex_none().w(px(13.)).when(on, |mark| {
                mark.child(
                    Icon::new(IconName::Check)
                        .size(px(13.))
                        .text_color(tint.mark),
                )
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.pick(zone.clone(), window, cx);
            }))
            .into_any_element()
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.app.read(cx).settings.zone.clone();
        let searching = !self.query.read(cx).value().trim().is_empty();
        let found = self.found(cx);
        let mut rows = v_flex().px(px(6.)).pb(px(6.));
        if !searching {
            let system = zone::system_choice(fr_ui::clock::now().timestamp());
            let line = div().mx(px(8.)).my(px(4.)).h(px(1.)).bg(cx.theme().border);
            rows = rows
                .child(self.row(0, &system, picked == SYSTEM, cx))
                .child(line);
        }
        if found.is_empty() {
            let none = div().px(px(8.)).py(px(12.)).text_size(ui::text_px(12.5));
            rows = rows.child(
                none.text_color(cx.theme().muted_foreground)
                    .child(tr("没有匹配的时区")),
            );
        }
        for (at, one) in found.iter().enumerate() {
            rows = rows.child(self.row(at + 1, one, picked == one.name, cx));
        }
        v_flex()
            .w(px(WIDTH))
            .max_h(px(380.))
            .child(
                div()
                    .flex_none()
                    .p(px(6.))
                    .child(ui::input(&self.query, cx).small().cleanable(true)),
            )
            .child(
                div()
                    .id("zone-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(rows),
            )
            .into_any_element()
    }
}

/// 选着的写成什么：「上海 UTC+8」，跟随系统的写明是哪个。
fn shown(picked: &str, now: i64) -> String {
    match zone::Zone::named(picked) {
        Some(zone) => zone.label(now),
        None => tf!("跟随系统（{zone}）", zone = zone::system().label(now)),
    }
}

impl Render for ZonePick {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = shown(
            &self.app.read(cx).settings.zone,
            fr_ui::clock::now().timestamp(),
        );
        let (this, toggle) = (cx.entity(), cx.entity());
        Popover::new("zone-pop")
            .anchor(Anchor::TopRight)
            .p_0()
            .open(self.open)
            .track_focus(&self.query.focus_handle(cx))
            .on_open_change(move |open, window, cx| {
                toggle.update(cx, |this, cx| this.set_open(*open, window, cx));
            })
            .trigger(
                ui::field_button(Button::new("zone"), cx)
                    .small()
                    .accessibility_label(tf!("时区 {zone}", zone = shown.as_str()))
                    .label(shown)
                    .dropdown_caret(true),
            )
            .content(move |_, _, cx| this.update(cx, |this, cx| this.list(cx)))
    }
}
