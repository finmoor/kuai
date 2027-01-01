//! 三张走势：CPU、内存、网络。指着一张，三张写同一刻的数。

use fr_core::i18n::tr;
use fr_front::system::InfoView;
use fr_front::uses::{Line, Spot};
use fr_ssh::load;
use fr_ui::marks::Part;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{OverviewPage, head, tile};

/// 一张图里的一条线。
struct Set {
    line: Line,
    part: Part,
    /// 在 [`Spot::at`] 的第几个
    at: usize,
}

impl OverviewPage {
    pub(super) fn charts(
        &self,
        info: Option<&InfoView>,
        thin: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        // 指着的那一刻；没指着写现在的
        let near = self.aim.and_then(|aim| self.lines.near(aim));
        let spot = near.map(|(_, spot)| spot.clone());
        let small = |id: &'static str, text: String| {
            ui::clipped(id, text)
                .flex_1()
                .text_size(ui::text_px(12.))
                .text_color(muted)
        };
        let big = |percent: Option<u32>| {
            div()
                .flex_none()
                .text_size(ui::text_px(20.))
                .line_height(px(24.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(load::percent(percent))
        };
        let (cpu, mem) = match &spot {
            Some(spot) => (Some(spot.cpu), spot.mem),
            None => (
                info.and_then(|info| info.cpu),
                info.and_then(|info| info.mem.percent),
            ),
        };
        let size = match (&spot, info) {
            (Some(spot), _) => spot.size.clone(),
            (None, Some(info)) => info.mem.pair.clone(),
            (None, None) => String::new(),
        };
        let (down, up) = match (&spot, info) {
            (Some(spot), _) => (spot.down.clone(), spot.up.clone()),
            (None, Some(info)) => (info.down.clone(), info.up.clone()),
            (None, None) => Default::default(),
        };
        let cores = info.map_or_else(String::new, |info| info.cores.clone());
        let flow =
            |icon: IconName, part: Part, rate: String, id: &'static str, tip: &'static str| {
                h_flex()
                    .id(id)
                    .flex_none()
                    .gap(px(5.))
                    .whitespace_nowrap()
                    .child(
                        Icon::new(icon)
                            .size(px(12.))
                            .text_color(part.color(false, cx)),
                    )
                    .child(if rate.is_empty() { "—".into() } else { rate })
                    .tooltip(move |window, cx| ui::tip(tip, window, cx))
            };
        let net = h_flex()
            .flex_1()
            .justify_end()
            .gap(px(12.))
            .text_size(ui::text_px(12.5))
            .child(flow(
                IconName::ArrowDownToLine,
                Part::Cpu,
                down,
                "overview-down",
                tr("下行"),
            ))
            .child(flow(
                IconName::ArrowUpFromLine,
                Part::Mem,
                up,
                "overview-up",
                tr("上行"),
            ));
        let heads = [
            head("CPU")
                .child(small("overview-cores", cores))
                .child(big(cpu)),
            head(tr("内存"))
                .child(small("overview-mem-size", size))
                .child(big(mem)),
            head(tr("网络")).child(net),
        ];
        let set = |line: &Line, part: Part, at: usize| Set {
            line: line.clone(),
            part,
            at,
        };
        let lines = &self.lines;
        let plots = [
            (
                "overview-cpu",
                format!("CPU {}", load::percent(cpu)),
                vec![set(&lines.cpu, Part::Cpu, 0)],
                ["100%".to_string(), "50%".to_string()],
            ),
            (
                "overview-mem",
                format!("{} {}", tr("内存"), load::percent(mem)),
                vec![set(&lines.mem, Part::Mem, 1)],
                ["100%".to_string(), "50%".to_string()],
            ),
            (
                "overview-net",
                tr("网络").to_string(),
                vec![set(&lines.down, Part::Cpu, 2), set(&lines.up, Part::Mem, 3)],
                [lines.top.clone(), String::new()],
            ),
        ];
        let tiles = heads
            .into_iter()
            .zip(plots)
            .map(|(head, (id, label, sets, marks))| {
                let near = near.map(|(x, spot)| (x, spot.clone()));
                tile(cx)
                    .flex_1()
                    .child(head)
                    .child(self.plot(id, label, sets, marks, near, thin, cx))
                    .child(self.axis(spot.as_ref(), cx))
            });
        let tiles: Vec<Div> = tiles.collect();
        match thin {
            true => v_flex().gap(px(10.)).children(tiles),
            false => h_flex().items_stretch().gap(px(10.)).children(tiles),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plot(
        &self,
        id: &'static str,
        label: String,
        sets: Vec<Set>,
        marks: [String; 2],
        near: Option<(f32, Spot)>,
        thin: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, tones) = (theme.muted_foreground, theme.border, ui::tones(cx));
        let (line, card) = (tones.line_strong, tones.card);
        let grid = || div().absolute().left_0().w_full().h(px(1.)).bg(border);
        let [top, half] = marks;
        // 刻度写在图里面：垫一层底，压着线也看得清
        let scale = |text: String| {
            div()
                .absolute()
                .left_0()
                .mt(px(2.))
                .pr(px(4.))
                .rounded(px(3.))
                .bg(card.opacity(0.72))
                .text_size(ui::text_px(11.))
                .line_height(px(14.))
                .text_color(muted)
                .child(text)
        };
        let cross = near.as_ref().map(|(x, _)| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(*x))
                .w(px(1.))
                .bg(muted)
        });
        let dots: Vec<Div> = (near.iter())
            .flat_map(|(x, spot)| {
                sets.iter().map(|set| {
                    div()
                        .absolute()
                        .left(relative(*x))
                        .top(relative(spot.at[set.at]))
                        .ml(px(-3.5))
                        .mt(px(-3.5))
                        .size(px(7.))
                        .rounded_full()
                        .bg(set.part.color(false, cx))
                })
            })
            .collect();
        let drawn: Vec<AnyElement> = (sets.iter())
            .map(|set| load::lines(&set.line, set.part.color(false, cx)).into_any_element())
            .collect();
        let aiming = aiming(cx);
        div()
            .id(id)
            .test_support()
            .aria_label(label)
            .relative()
            .h(px(if thin { 64. } else { 104. }))
            .mt(px(12.))
            .border_b_1()
            .border_color(line)
            .child(aiming)
            .child(grid().top_0())
            .child(grid().top(relative(0.5)))
            .children(drawn)
            .child(scale(top).top_0())
            .when(!half.is_empty(), |plot| {
                plot.child(scale(half).top(relative(0.5)))
            })
            .children(cross)
            .children(dots)
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.aim.take().is_some() {
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// 横轴：多久以前，指着的是什么时候，现在。
    fn axis(&self, spot: Option<&Spot>, cx: &App) -> Div {
        let (dim, fg) = (ui::tones(cx).dim, cx.theme().foreground);
        h_flex()
            .justify_between()
            .mt(px(5.))
            .text_size(ui::text_px(11.))
            .line_height(px(14.))
            .text_color(dim)
            .child(self.lines.from.clone())
            .children(spot.map(|spot| div().text_color(fg).child(spot.when.clone())))
            .child(tr("现在"))
    }
}

/// 铺满一张图、接着鼠标走：记下指着图的哪里。
fn aiming(cx: &mut Context<OverviewPage>) -> impl IntoElement + use<> {
    let page = cx.weak_entity();
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if !phase.bubble() || !hitbox.is_hovered(window) {
                    return;
                }
                let aim = (event.position.x - bounds.left()) / bounds.size.width.max(px(1.));
                page.update(cx, |page, cx| {
                    page.aim = Some(aim.clamp(0., 1.));
                    cx.notify();
                })
                .ok();
            });
        },
    )
    .absolute()
    .inset_0()
    .size_full()
}
