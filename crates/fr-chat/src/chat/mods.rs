//! 程序的 mod 画的横条、面板（树见 [`fr_front::mods`]）画成 GPUI 的元素。等宽字；宽按格算，高按行算。

use fr_front::mods::{ModNode, ModPlace, ModSpan, ModTree, block, color};
use fr_ui::fonts;
use fr_ui::ui::{self, Faces as _};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 面板照这么多格宽画（小 mod 照它要的）
const COLUMNS: f32 = 48.;
/// 字多大：再大一格放不下
const TEXT: f32 = 12.;

/// 一格多宽、一行多高、字多大。
#[derive(Clone, Copy)]
struct Scale {
    cell: Pixels,
    line: Pixels,
    text: Pixels,
}

/// 一个等宽字多宽。
fn advance(size: Pixels, window: &Window) -> Pixels {
    let run = TextRun {
        len: 1,
        font: font(fonts::mono()),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    (window
        .text_system()
        .shape_line("0".into(), size, &[run], None))
    .width
}

/// 一个面板，画满 `width` 宽。
pub fn panel(tree: &ModTree, width: Pixels, window: &Window, cx: &App) -> AnyElement {
    let cell = width / COLUMNS;
    // 宽一点的等宽字缩小，一格放得下
    let wide = advance(fonts::chat_px(TEXT), window);
    let text = match wide > cell {
        true => fonts::chat_px(TEXT) * (cell / wide),
        false => fonts::chat_px(TEXT),
    };
    let scale = Scale {
        cell,
        line: fonts::chat_px(18.),
        text,
    };
    v_flex()
        .w(width)
        .font_family(fonts::mono())
        .children(roots(tree, scale, cx))
        .into_any_element()
}

/// 输入框上方的横条：几个 mod 画了就有几行；放不下的横着滚。
pub fn band(tree: &ModTree, window: &Window, cx: &App) -> Option<AnyElement> {
    if tree.roots.is_empty() {
        return None;
    }
    let text = fonts::chat_px(12.5);
    let scale = Scale {
        cell: advance(text, window),
        line: fonts::chat_px(18.),
        text,
    };
    Some(
        div()
            .id("chat-band")
            .test_support()
            .flex_none()
            .w_full()
            .mb(px(8.))
            .rounded(px(14.))
            .card_face(cx)
            .child(
                v_flex()
                    .id("chat-band-scroll")
                    .w_full()
                    .px(px(14.))
                    .py(px(8.))
                    .gap(px(2.))
                    .font_family(fonts::mono())
                    .overflow_x_scroll()
                    .whitespace_nowrap()
                    .children(roots(tree, scale, cx)),
            )
            .into_any_element(),
    )
}

fn roots(tree: &ModTree, scale: Scale, cx: &App) -> Vec<AnyElement> {
    (tree.roots.iter())
        .filter_map(|at| node(tree, *at, scale, cx))
        .collect()
}

/// 颜色的名字（见 [`fr_front::mods::color`]）；空的是 None。
fn paint(name: &str, cx: &App) -> Option<Hsla> {
    let theme = cx.theme();
    match name {
        "" => None,
        "muted" => Some(theme.muted_foreground),
        "border" => Some(theme.border),
        "accent" => Some(theme.link),
        "panel" => Some(theme.list_hover),
        name => {
            let hex = color(name, theme.mode.is_dark());
            let hex = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
            Some(rgb(hex).into())
        }
    }
}

/// 色点、色条用的：空的、认不出的用次要字的颜色。
pub fn dot(name: &str, cx: &App) -> Hsla {
    match name {
        "panel" => cx.theme().muted,
        name => paint(name, cx).unwrap_or(cx.theme().muted_foreground),
    }
}

fn node(tree: &ModTree, at: u32, scale: Scale, cx: &App) -> Option<AnyElement> {
    Some(match tree.nodes.get(at as usize)? {
        ModNode::Box { style, kids } => {
            let kids: Vec<AnyElement> = (kids.iter())
                .filter_map(|kid| node(tree, *kid, scale, cx))
                .collect();
            let across = |cells: u32| scale.cell * cells as f32;
            // 空的一行比字的一行矮
            let down = |rows: u32| scale.line * rows as f32 * 0.78;
            let el = match style.column {
                true => v_flex().gap(down(style.gap)),
                false => h_flex().gap(across(style.gap)),
            };
            let el = match style.align {
                ModPlace::Center => el.items_center(),
                ModPlace::End => el.items_end(),
                _ => el.items_stretch(),
            };
            let el = match style.justify {
                ModPlace::Start => el,
                ModPlace::Center => el.justify_center(),
                ModPlace::End => el.justify_end(),
                ModPlace::Between => el.justify_between(),
                ModPlace::Around => el.justify_around(),
            };
            el.when(!style.firm, |el| el.min_w_0())
                .when(style.firm, |el| el.flex_shrink_0())
                .when(style.wrap, |el| el.flex_wrap())
                .when(style.grow > 0, |el| el.flex_1())
                .when_some(style.width, |el, cells| el.w(across(cells)))
                .when_some(style.share, |el, share| el.w(relative(share as f32 / 100.)))
                .when_some(style.height, |el, rows| el.h(scale.line * rows as f32))
                .pt(down(style.pad.top))
                .pr(across(style.pad.right))
                .pb(down(style.pad.bottom))
                .pl(across(style.pad.left))
                .mt(down(style.margin.top))
                .mr(across(style.margin.right))
                .mb(down(style.margin.bottom))
                .ml(across(style.margin.left))
                .when_some(paint(&style.back, cx), |el, back| el.bg(back))
                .when_some(paint(&style.border, cx), |el, line| {
                    el.border_1()
                        .border_color(line)
                        .rounded(px(6.))
                        .px(scale.cell)
                })
                .children(kids)
                .into_any_element()
        }
        ModNode::Text { spans, cut } => {
            let (mut text, mut marks) = (String::new(), Vec::new());
            for span in spans {
                let from = text.len();
                text.push_str(&span.text);
                marks.push((from..text.len(), look(span, cx)));
            }
            div()
                .min_w_0()
                .text_size(scale.text)
                .line_height(scale.line)
                .when(*cut, |el| el.truncate())
                .child(StyledText::new(text).with_highlights(marks))
                .into_any_element()
        }
        ModNode::Raster { columns, rows } => raster(*columns, rows, scale, cx),
        ModNode::Bar {
            label,
            note,
            fill,
            color,
        } => {
            let hue = paint(color, cx).unwrap_or(cx.theme().primary);
            let said = match (note.is_empty(), fill) {
                (false, _) => note.clone(),
                (true, Some(fill)) => format!("{fill}%"),
                (true, None) => String::new(),
            };
            let part = fill.unwrap_or(100).min(100) as f32 / 100.;
            v_flex()
                .w_full()
                .gap(px(3.))
                .text_size(scale.text)
                .child(
                    h_flex()
                        .gap(scale.cell)
                        .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                        .child(div().text_color(cx.theme().muted_foreground).child(said)),
                )
                .child(
                    div()
                        .h(px(4.))
                        .w_full()
                        .rounded_full()
                        .bg(ui::tones(cx).send)
                        .child(
                            div()
                                .h_full()
                                .rounded_full()
                                .w(relative(part))
                                .bg(hue)
                                // 不知道什么时候完的：淡淡的一整条
                                .when(fill.is_none(), |el| el.opacity(0.4)),
                        ),
                )
                .into_any_element()
        }
    })
}

fn look(span: &ModSpan, cx: &App) -> HighlightStyle {
    let own = paint(&span.color, cx);
    let color = match (own, span.dim) {
        (Some(color), true) => Some(color.opacity(0.75)),
        (None, true) => Some(cx.theme().muted_foreground),
        (own, false) => own,
    };
    HighlightStyle {
        color,
        background_color: paint(&span.back, cx),
        font_weight: span.bold.then_some(FontWeight::SEMIBOLD),
        font_style: span.italic.then_some(FontStyle::Italic),
        underline: span.underline.then(|| UnderlineStyle {
            thickness: px(1.),
            ..UnderlineStyle::default()
        }),
        strikethrough: span.strike.then(|| StrikethroughStyle {
            thickness: px(1.),
            ..StrikethroughStyle::default()
        }),
        ..HighlightStyle::default()
    }
}

/// 一截：从第几格起、几格宽、字、颜色、底色。
struct Piece {
    from: f32,
    cells: f32,
    text: SharedString,
    color: Hsla,
    back: Option<Hsla>,
}

/// 一格一格的图：方块字画成矩形，别的字照字画。
fn raster(columns: u32, rows: &[Vec<ModSpan>], scale: Scale, cx: &App) -> AnyElement {
    let (plain, high) = (cx.theme().foreground, scale.line);
    let rows: Vec<Vec<Piece>> = (rows.iter())
        .map(|row| {
            let mut from = 0;
            (row.iter())
                .map(|span| {
                    let cells = span.text.chars().map(cells_of).sum::<usize>();
                    let piece = Piece {
                        from: from as f32,
                        cells: cells as f32,
                        text: span.text.clone().into(),
                        color: paint(&span.color, cx).unwrap_or(plain),
                        back: paint(&span.back, cx),
                    };
                    from += cells;
                    piece
                })
                .collect()
        })
        .collect();
    let count = rows.len() as f32;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let cell = bounds.size.width / columns.max(1) as f32;
            for (row, pieces) in rows.iter().enumerate() {
                let top = bounds.top() + high * row as f32;
                for piece in pieces {
                    let left = bounds.left() + cell * piece.from;
                    let area = |from: f32, cells: f32, down: f32, part: f32| {
                        // 右边、下边各多画一点：和挨着的块之间不留缝
                        let extra = |whole: bool| px(if whole { 0.5 } else { 0. });
                        Bounds::new(
                            point(left + cell * from, top + high * down),
                            size(cell * cells + px(0.5), high * part + extra(part >= 1.)),
                        )
                    };
                    if let Some(back) = piece.back {
                        window.paint_quad(fill(area(0., piece.cells, 0., 1.), back));
                    }
                    let mut at = 0.;
                    let mut rest = piece.text.chars().peekable();
                    let mut words = String::new();
                    while let Some(glyph) = rest.next() {
                        match block(glyph) {
                            Some((down, part)) => {
                                let mut cells = 1.;
                                while rest.peek() == Some(&glyph) {
                                    rest.next();
                                    cells += 1.;
                                }
                                let (down, part) = (down as f32 / 1000., part as f32 / 1000.);
                                window.paint_quad(fill(area(at, cells, down, part), piece.color));
                                at += cells;
                            }
                            None => {
                                words.clear();
                                words.push(glyph);
                                let from = at;
                                at += cells_of(glyph) as f32;
                                while let Some(next) = rest.next_if(|next| block(*next).is_none()) {
                                    words.push(next);
                                    at += cells_of(next) as f32;
                                }
                                if words.trim().is_empty() {
                                    continue;
                                }
                                let run = TextRun {
                                    len: words.len(),
                                    font: font(fonts::mono()),
                                    color: piece.color,
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                };
                                let line = window.text_system().shape_line(
                                    words.clone().into(),
                                    scale.text,
                                    &[run],
                                    None,
                                );
                                let origin = point(left + cell * from, top);
                                line.paint(origin, high, TextAlign::Left, None, window, cx)
                                    .ok();
                            }
                        }
                    }
                }
            }
        },
    )
    .w_full()
    .h(high * count)
    .into_any_element()
}

/// 一个字占几格：中文、全角的两格。
fn cells_of(glyph: char) -> usize {
    unicode_width::UnicodeWidthChar::width(glyph).unwrap_or(0)
}
