//! 插件给的内容画成 Kuai 的样子：页面、会话详情里的面板共用，面板窄，另收紧。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::chat::{DiffKind, FileView};
use fr_front::view::{
    ViewBlock, ViewButton, ViewColumn, ViewGoes, ViewItem, ViewPair, ViewRow, ViewShape,
};
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::Confirm;
use gpui_kit::component::input::Enter;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::parts::{glyph, plain, status_dot};
use super::{Picture, PluginView};

/// 表格里别的列最宽
const CELL_MAX: f32 = 280.;

impl PluginView {
    /// 页面标题右边的按钮，面板底下的按钮。
    pub fn render_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(drawn) = &self.drawn else {
            return Vec::new();
        };
        let buttons = drawn.buttons.clone();
        (buttons.iter())
            .map(|one| {
                let button = self.button("head", one, "", cx);
                match self.panel() {
                    true => button.small().label(one.text.clone()),
                    false => ui::page_button(button, one.text.clone()),
                }
                .into_any_element()
            })
            .collect()
    }

    /// 一个按钮：执行中转圈、点不了。`item` 是表格里那一行的编号。
    /// 大小和字由用的地方给。
    fn button(&self, at: &str, one: &ViewButton, item: &str, cx: &mut Context<Self>) -> Button {
        let busy = self.is_busy(&one.id, item);
        let (button, row) = (one.clone(), item.to_string());
        Button::new(SharedString::from(format!("pv-{at}-{}-{item}", one.id)))
            .secondary()
            .map(|button| match one.style.as_str() {
                "primary" => button.primary(),
                "danger" => button.danger(),
                _ => button.secondary(),
            })
            .loading(busy)
            .disabled(busy || !self.ready)
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.press(&button, &row, window, cx)
            }))
    }

    /// 各块。
    pub(super) fn render_blocks(
        &mut self,
        blocks: &[ViewBlock],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        (blocks.iter())
            .map(|block| self.render_block(block, window, cx))
            .collect()
    }

    fn render_block(
        &mut self,
        block: &ViewBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = &block.key;
        let panel = self.panel();
        match &block.what {
            ViewShape::Text { text } => self.markdown(key, text.clone(), cx).into_any_element(),
            ViewShape::Plain { text } => TextView::markdown(id("pv-plain", key), plain(text))
                .selectable(true)
                .w_full()
                .text_size(ui::text_px(13.5))
                .into_any_element(),
            ViewShape::Code { text, lang } => self.code(key, text, lang, cx),
            ViewShape::Diff { files } => v_flex()
                .w_full()
                .gap(px(14.))
                .children(files.iter().map(|file| diff_file(key, file, cx)))
                .into_any_element(),
            ViewShape::Image { path, alt } => self.picture(path, alt, cx),
            ViewShape::Table {
                columns,
                rows,
                ops,
                none,
            } => self.table(key, columns, rows, *ops, none, window, cx),
            ViewShape::Pairs { pairs } => self.pairs(key, pairs, window, cx),
            ViewShape::Items { items, none } => self.list(key, items, none, cx),
            ViewShape::Form { submit, single, .. } => self.form(key, submit, *single && !panel, cx),
            ViewShape::Buttons { buttons } => {
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children((buttons.iter()).map(|one| {
                        ui::note_button(self.button(key, one, "", cx), one.text.clone())
                    }))
                    .into_any_element()
            }
            ViewShape::Progress { progress } => {
                let size = if panel { 13. } else { 13.5 };
                fr_ui::plugin_work::progress_bar(format!("pv-going-{key}"), progress, size, cx)
                    .w_full()
                    .into_any_element()
            }
            ViewShape::Group {
                title,
                open,
                blocks,
            } => {
                let open = self.folds.get(key).copied().unwrap_or(*open);
                let (hover, muted) = (cx.theme().list_hover, cx.theme().muted_foreground);
                let at = key.clone();
                let head = h_flex()
                    .id(id("pv-group", key))
                    .test_support()
                    .h(px(28.))
                    .ml(px(-4.))
                    .pl(px(4.))
                    .pr(px(8.))
                    .gap(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .text_size(ui::text_px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        Icon::new(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        })
                        .size(px(13.))
                        .text_color(muted),
                    )
                    .child(title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.folds.insert(at.clone(), !open);
                        cx.notify();
                    }));
                v_flex()
                    .w_full()
                    .items_start()
                    .child(head)
                    .when(open, |group| {
                        let inside = self.render_blocks(blocks, window, cx);
                        group.child(v_flex().w_full().mt(px(6.)).gap(px(10.)).children(inside))
                    })
                    .into_any_element()
            }
        }
    }

    fn markdown(&self, key: &str, text: String, cx: &mut Context<Self>) -> TextView {
        let (app, host) = (self.app.clone(), self.key.clone());
        let size = if self.panel() { 13. } else { 14. };
        let _ = cx;
        TextView::markdown(id("pv-text", key), text)
            .selectable(true)
            .w_full()
            .text_size(ui::text_px(size))
            .line_height(relative(1.65))
            .on_link_click(move |url, _, window, cx| {
                fr_ui::plugin_work::open_url(&app, &host, url, window, cx)
            })
    }

    fn code(&self, key: &str, text: &str, lang: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let card = ui::tones(cx).card;
        let size = if self.panel() { 12. } else { 12.5 };
        let mut style = StyleRefinement::default()
            .bg(card)
            .border_color(theme.border)
            .rounded(px(10.))
            .font_family(fr_ui::fonts::mono())
            .text_size(ui::text_px(size));
        style = match self.panel() {
            true => style.pt(px(8.)).pb(px(8.)).pl(px(10.)).pr(px(34.)),
            false => style.pt(px(11.)).pb(px(11.)).pl(px(14.)).pr(px(44.)),
        };
        let done = self.copied.as_deref() == Some(key);
        let (at, code) = (key.to_string(), SharedString::from(text.to_string()));
        let (icon, tip) = match done {
            true => (IconName::Check, tr("已复制")),
            false => (IconName::Copy, tr("复制")),
        };
        let copy = ui::icon_button(id("pv-copy", key), icon, false, (26., 14.), cx)
            .test_support()
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.copy(at.clone(), code.clone(), cx);
            }));
        div()
            .relative()
            .w_full()
            .child(
                TextView::markdown(id("pv-code", key), fenced(text, lang))
                    .selectable(true)
                    .w_full()
                    .style(TextViewStyle {
                        code_block: style,
                        ..TextViewStyle::default()
                    })
                    // 角上放复制按钮，不写语言
                    .code_block_actions(|_, _, _| Empty),
            )
            .child(div().absolute().top(px(6.)).right(px(6.)).child(copy))
            .into_any_element()
    }

    /// 主机上的一张图：点开看大图。
    fn picture(&self, path: &str, alt: &str, cx: &mut Context<Self>) -> AnyElement {
        let (border, muted) = (cx.theme().border, cx.theme().muted_foreground);
        let shown = match self.pictures.get(path) {
            None => None,
            Some(Picture::Failed(err)) => Some(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .border_1()
                    .border_color(border)
                    .rounded(px(10.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(tf!("读取失败：{err}", err))
                    .into_any_element(),
            ),
            Some(Picture::Done(image, _)) => {
                let big = image.clone();
                Some(
                    div()
                        .id(id("pv-img", path))
                        .test_support()
                        .max_w(px(420.))
                        .border_1()
                        .border_color(border)
                        .rounded(px(10.))
                        .overflow_hidden()
                        .cursor_pointer()
                        .tooltip(|window, cx| ui::tip(tr("放大"), window, cx))
                        .child(
                            img(ImageSource::Image(image.clone()))
                                .max_w_full()
                                .rounded(px(9.)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.zoom = Some(big.clone());
                            cx.notify();
                        }))
                        .into_any_element(),
                )
            }
        };
        v_flex()
            .w_full()
            .items_start()
            .gap(px(6.))
            .children(shown)
            .when(!alt.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(alt.to_string()),
                )
            })
            .into_any_element()
    }

    /// 圆角的框：列表、表格、表单。面板里不画框。
    fn boxed(&self, cx: &App) -> Div {
        let theme = cx.theme();
        v_flex().w_full().when(!self.panel(), |el| {
            el.border_1()
                .border_color(theme.border)
                .rounded(px(12.))
                .bg(ui::tones(cx).card)
                .overflow_hidden()
        })
    }

    fn list(
        &self,
        key: &str,
        items: &[ViewItem],
        none: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = self.panel();
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
        let dim = ui::tones(cx).dim;
        let shell = |at: usize| {
            h_flex()
                .w_full()
                .gap(px(10.))
                .text_size(ui::text_px(if panel { 13. } else { 13.5 }))
                .map(|row| match panel {
                    true => row.min_h(px(32.)).px(px(10.)).rounded(px(9.)),
                    false => row
                        .min_h(px(40.))
                        .px(px(14.))
                        .when(at > 0, |row| row.border_t_1().border_color(border)),
                })
        };
        let rows: Vec<AnyElement> = (items.iter().enumerate())
            .map(|(at, item)| {
                let tip = match item.tip.is_empty() {
                    true => item.text.clone(),
                    false => item.tip.clone(),
                };
                let dot = || {
                    status_dot(id("pv-dot", &item.key), item, cx)
                        .map(|dot| div().flex_none().mx(px(4.)).child(dot))
                };
                let goes = item.goes.clone();
                let mark = goes.as_ref().map(|goes| match goes {
                    ViewGoes::Url { .. } => IconName::ExternalLink,
                    _ => IconName::ChevronRight,
                });
                let row = shell(at)
                    .id(id("pv-item", &item.key))
                    .test_support()
                    .map(|row| match item.icon.is_empty() {
                        true => row.children(dot()),
                        false => row.child(glyph(&item.icon).size(px(15.)).text_color(muted)),
                    })
                    .child(
                        ui::clipped_with_tip(id("pv-item-name", &item.key), item.text.clone(), tip)
                            .flex_1(),
                    )
                    .when(!item.detail.is_empty(), |row| {
                        row.child(
                            ui::clipped(id("pv-item-detail", &item.key), item.detail.clone())
                                .max_w(relative(0.5))
                                .text_size(ui::text_px(12.5))
                                .text_color(muted),
                        )
                    })
                    .when(!item.icon.is_empty(), |row| row.children(dot()))
                    .children(mark.map(|icon| Icon::new(icon).size(px(13.)).text_color(dim)));
                match goes {
                    None => row.into_any_element(),
                    Some(goes) => row
                        .cursor_pointer()
                        .hover(|s| s.bg(hover))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.go(&goes, window, cx)),
                        )
                        .into_any_element(),
                }
            })
            .collect();
        let _ = key;
        self.boxed(cx)
            // 面板里的行比别的内容往两边多出一截，字和别的对齐
            .when(panel, |el| el.w_auto().mx(px(-10.)))
            .children(rows)
            .when(!none.is_empty(), |el| {
                el.child(shell(0).text_color(muted).child(none.to_string()))
            })
            .into_any_element()
    }

    /// 名字、值一对一对的，宽的地方排成几列。
    fn pairs(
        &self,
        key: &str,
        pairs: &[ViewPair],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let panel = self.panel();
        let _ = window;
        h_flex()
            .w_full()
            .flex_wrap()
            .items_start()
            .text_size(ui::text_px(if panel { 13. } else { 13.5 }))
            .map(|el| match panel {
                true => el,
                false => el.gap_x(px(24.)).gap_y(px(4.)),
            })
            .children(pairs.iter().enumerate().map(|(at, pair)| {
                let at = format!("{key}-{at}");
                h_flex()
                    .map(|row| match panel {
                        true => row.w_full(),
                        false => row.w(px(260.)).flex_grow(1.),
                    })
                    .min_w_0()
                    .min_h(px(26.))
                    .gap(px(12.))
                    .child(
                        ui::clipped(id("pv-pair", &at), pair.name.clone())
                            .flex_none()
                            .min_w(px(72.))
                            .max_w(relative(0.45))
                            .text_color(muted),
                    )
                    .child(ui::clipped(id("pv-value", &at), pair.value.clone()).flex_1())
            }))
            .into_any_element()
    }

    /// 一张表单：只有一格的，按钮接在右边。
    fn form(&self, key: &str, submit: &str, single: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(ui_) = self.forms.get(key) else {
            return div().into_any_element();
        };
        let danger = cx.theme().danger;
        let busy = self.is_busy(&ui_.id, "");
        let (at, on_enter, on_confirm) = (key.to_string(), key.to_string(), key.to_string());
        let button = ui::page_button(
            Button::new(id("pv-submit", key)).secondary(),
            submit.to_string(),
        )
        .primary()
        .loading(busy)
        .disabled(busy || !self.ready)
        .on_click(cx.listener(move |this, _, window, cx| this.submit(&at, window, cx)));
        let send = h_flex()
            .gap(px(12.))
            .child(button)
            .when(!ui_.bad.is_empty(), |row| {
                row.child(
                    div()
                        .id(id("pv-bad", key))
                        .test_support()
                        .min_w_0()
                        .text_size(ui::text_px(13.))
                        .text_color(danger)
                        .child(ui_.bad.clone()),
                )
            });
        let panel = self.panel();
        let theme = cx.theme();
        let form = div().w_full().max_w(px(560.)).child(ui_.form.clone());
        div()
            .id(id("pv-form", key))
            .test_support()
            .w_full()
            .border_1()
            .border_color(theme.border)
            .rounded(px(12.))
            .bg(ui::tones(cx).card)
            .map(|el| match panel {
                true => el.px(px(12.)).py(px(10.)),
                false => el.px(px(16.)).py(px(14.)),
            })
            // 单行框里按回车就是提交
            .on_action(
                cx.listener(move |this, _: &Enter, window, cx| this.submit(&on_enter, window, cx)),
            )
            // 多行框里按 Ctrl+回车
            .on_action(cx.listener(move |this, _: &Confirm, window, cx| {
                this.submit(&on_confirm, window, cx)
            }))
            .map(|el| match single {
                true => el.child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .items_start()
                        .gap(px(8.))
                        .child(form.flex_shrink(1.).min_w(px(200.)))
                        .child(send.min_h(px(32.))),
                ),
                false => el.child(form).child(send.mt(px(12.))),
            })
            .into_any_element()
    }

    /// 表格：第一列占剩下的，放不下的省略；别的列照内容宽。
    #[allow(clippy::too_many_arguments)]
    fn table(
        &mut self,
        key: &str,
        columns: &[ViewColumn],
        rows: &[ViewRow],
        ops: bool,
        none: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = self.panel();
        let pad = if panel { 10. } else { 14. };
        let widths = self.measure(key, columns, rows, ops, window, cx);
        let theme = cx.theme();
        let (border, muted, side) = (theme.border, theme.muted_foreground, theme.sidebar);
        let dim = ui::tones(cx).dim;
        let last = columns.len();
        let slot = |at: usize| {
            let width = widths.get(at).copied().unwrap_or(px(0.));
            let mut cell = div().h_full().flex().items_center();
            cell = match (at, panel) {
                // 面板里各格只在左边留空，第一列不留
                (0, true) => cell,
                (_, true) => cell.pl(px(pad)),
                (at, false) if at == last => cell.pr(px(8.)),
                (_, false) => cell.px(px(pad)),
            };
            if at == 0 {
                // 占六成，剩下的别的列照各自的宽分；没有别的列就全占
                cell.flex_basis(relative(0.6))
                    .flex_shrink(1.)
                    .flex_grow(if last > 1 { 0. } else { 1. })
                    .min_w(width)
            } else if at == last {
                cell.flex_none().w(width).justify_end()
            } else {
                cell.flex_basis(width)
                    .flex_shrink_0()
                    .flex_grow(f32::from(width) / 100.)
            }
        };
        let align = |cell: Div, column: &ViewColumn| match column.align.as_str() {
            "right" => cell.justify_end(),
            "center" => cell.justify_center(),
            _ => cell,
        };
        let head = h_flex()
            .w_full()
            .h(px(if panel { 24. } else { 32. }))
            .text_size(ui::text_px(12.))
            .map(|head| match panel {
                true => head.text_color(dim),
                false => head.text_color(muted).bg(side),
            })
            .children(columns.iter().enumerate().map(|(at, column)| {
                align(slot(at), column).child(div().min_w_0().truncate().child(column.name.clone()))
            }))
            .when(ops, |head| head.child(slot(last)));
        let body: Vec<Div> = (rows.iter().enumerate())
            .map(|(line, row)| {
                let cells = columns.iter().enumerate().map(|(at, column)| {
                    let text = row.cells.get(at).cloned().unwrap_or_default();
                    let cell = ui::clipped(id("pv-cell", &format!("{key}-{line}-{at}")), text);
                    align(slot(at), column).child(cell)
                });
                let cells: Vec<Div> = cells.collect();
                let buttons = ops.then(|| {
                    let buttons = row.buttons.iter().map(|one| {
                        let button = self.button(&format!("{key}-{line}"), one, &row.id, cx);
                        // 表格里的按钮不画框
                        match one.style.is_empty() {
                            true => button.ghost(),
                            false => button,
                        }
                        .small()
                        .label(one.text.clone())
                    });
                    let buttons: Vec<Button> = buttons.collect();
                    slot(last).gap(px(2.)).children(buttons)
                });
                h_flex()
                    .w_full()
                    .h(px(if panel { 26. } else { 40. }))
                    .when(!panel, |row| row.border_t_1().border_color(border))
                    .children(cells)
                    .children(buttons)
            })
            .collect();
        let least = widths.iter().fold(px(0.), |all, one| all + *one);
        let table = v_flex()
            .w_full()
            .min_w(least)
            .text_size(ui::text_px(if panel { 13. } else { 13.5 }))
            .child(head)
            .children(body)
            .when(!none.is_empty(), |el| {
                el.child(
                    h_flex()
                        .h(px(if panel { 26. } else { 40. }))
                        .when(!panel, |row| {
                            row.px(px(pad)).border_t_1().border_color(border)
                        })
                        .text_color(muted)
                        .child(none.to_string()),
                )
            });
        // 别的列加起来放不下：横着滚
        self.boxed(cx)
            .child(
                div()
                    .id(id("pv-table", key))
                    .test_support()
                    .w_full()
                    .overflow_x_scroll()
                    .child(table),
            )
            .into_any_element()
    }

    /// 各列要多宽（最后一格是按钮那一列）：内容、字号没变的不重量。
    fn measure(
        &mut self,
        key: &str,
        columns: &[ViewColumn],
        rows: &[ViewRow],
        ops: bool,
        window: &mut Window,
        cx: &App,
    ) -> Vec<Pixels> {
        let rem = window.rem_size();
        if let Some((at, known)) = self.widths.get(key)
            && *at == rem
        {
            return known.clone();
        }
        let panel = self.panel();
        let pad = if panel { 10. } else { 14. } * if panel { 1. } else { 2. };
        let family = cx.theme().font_family.clone();
        let width = |text: &str, size: f32| {
            let text = ui::one_line(text.to_string());
            let run = TextRun {
                len: text.len(),
                font: font(family.clone()),
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = ui::text_px(size).to_pixels(rem);
            (window.text_system().shape_line(text, size, &[run], None)).width
        };
        let mut widths: Vec<Pixels> = (columns.iter().enumerate())
            .map(|(at, column)| {
                // 第一列放不下的省略：只保证表头写得全
                let cells = (rows.iter().filter(|_| at > 0)).filter_map(|row| row.cells.get(at));
                let widest = cells.fold(px(0.), |most, cell| {
                    most.max(width(cell, if panel { 13. } else { 13.5 }))
                });
                widest.min(px(CELL_MAX)).max(width(&column.name, 12.)) + px(pad + 2.)
            })
            .collect();
        if ops {
            let row = |row: &ViewRow| {
                (row.buttons.iter()).fold(px(0.), |all, one| all + width(&one.text, 14.) + px(20.))
            };
            let widest = rows.iter().fold(px(0.), |most, one| most.max(row(one)));
            widths.push(widest + px(if panel { 6. } else { 8. }));
        }
        self.widths.insert(key.to_string(), (rem, widths.clone()));
        widths
    }
}

fn id(kind: &str, key: &str) -> SharedString {
    format!("{kind}-{key}").into()
}

/// 包成 Markdown 的代码块：围栏比里面最长的一串反引号长。
fn fenced(text: &str, lang: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat((longest + 1).max(3));
    let lang: String = lang.chars().filter(|c| c.is_alphanumeric()).collect();
    let text = text.strip_suffix('\n').unwrap_or(text);
    format!("{fence}{lang}\n{text}\n{fence}")
}

/// 一个文件的改动。
fn diff_file(key: &str, file: &FileView, cx: &App) -> Div {
    let theme = cx.theme();
    let (border, muted, success, danger, bg) = (
        theme.border,
        theme.muted_foreground,
        theme.success,
        theme.danger,
        theme.background,
    );
    let path = match file.path.is_empty() {
        true => tr("改动").to_string(),
        false => file.path.clone(),
    };
    let count = |text: String, color: Hsla| {
        div()
            .flex_none()
            .text_size(ui::text_px(12.))
            .text_color(color)
            .child(text)
    };
    v_flex()
        .w_full()
        .border_1()
        .border_color(border)
        .rounded(px(12.))
        .bg(ui::tones(cx).card)
        .overflow_hidden()
        .child(
            h_flex()
                .h(px(36.))
                .px(px(14.))
                .gap(px(8.))
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(12.5))
                .child(Icon::new(IconName::File).size(px(14.)).text_color(muted))
                .child(ui::clipped(id("pv-diff", &format!("{key}-{path}")), path))
                .when(file.added > 0, |row| {
                    row.child(count(format!("+{}", file.added), success))
                })
                .when(file.removed > 0, |row| {
                    row.child(count(format!("−{}", file.removed), danger))
                }),
        )
        .when(!file.lines.is_empty(), |el| {
            el.child(diff_lines(file, cx).bg(bg).rounded_b(px(11.)))
        })
}

fn diff_lines(file: &FileView, cx: &App) -> Div {
    let (theme, tones) = (cx.theme(), ui::tones(cx));
    let (muted, hunk, success, danger) = (
        theme.muted_foreground,
        theme.secondary,
        theme.success,
        theme.danger,
    );
    let number = |no: u32| {
        div()
            .w(px(34.))
            .flex_none()
            .pr(px(6.))
            .flex()
            .justify_end()
            .text_size(ui::text_px(11.5))
            .text_color(muted)
            .when(no > 0, |el| el.child(no.to_string()))
    };
    let rows = (file.lines.iter()).filter_map(|line| {
        let (sign, bg, color) = match line.kind {
            DiffKind::Gap => return None,
            DiffKind::Hunk => {
                return Some(
                    h_flex()
                        .h(px(22.))
                        .pl(px(10.))
                        .bg(hunk.opacity(0.6))
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(line.text.clone()),
                );
            }
            DiffKind::Add => ("+", Some(tones.add), success),
            DiffKind::Remove => ("-", Some(tones.del), danger),
            _ => ("", None, muted),
        };
        Some(
            h_flex()
                .w_full()
                .items_start()
                .when_some(bg, |row, bg| row.bg(bg))
                .child(number(line.old))
                .child(number(line.new))
                .child(
                    div()
                        .w(px(16.))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .text_color(color)
                        .child(sign),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr(px(10.))
                        .whitespace_normal()
                        .child(line.text.clone()),
                ),
        )
    });
    v_flex()
        .w_full()
        .py(px(2.))
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.5))
        .line_height(ui::text_px(19.))
        .children(rows)
        .when(file.more > 0, |el| {
            el.child(
                div()
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(tf!("{n} 行未显示", n = file.more)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::fenced;

    #[test]
    fn 代码里有反引号时围栏更长() {
        assert_eq!(fenced("a\n", "rust"), "```rust\na\n```");
        assert_eq!(fenced("```\nx\n```", ""), "````\n```\nx\n```\n````");
    }
}
