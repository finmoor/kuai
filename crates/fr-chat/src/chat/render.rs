//! 对话页的画法（第六版，照 T3 Code）：一栏居中、最宽 736，正文 15 px；用户的话靠右放在气泡里。
//! 结束了的一轮，过程折成一行「用时 …」，下面是计划、最后的回答、复制和这一轮改了的文件（一张
//! 卡片）；进行中的一轮里，连着的几次工具调用只露最新的一步。工具调用是没有边框的一行，点开看细节
//! （对比的配色和 Git 页一样）。输入框见 [`super::composer`]。

use fr_core::agent::{
    Body, EditOp, Fail, Hunk, Image as AgentImage, Item, ItemStatus, TodoState, ToolClass,
};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner as Busy;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::find::{LIST_BOTTOM, LIST_TOP, Target};
use super::model::{self, End, Glyph, Line, Step, chip_of, edit_verb, read_verb};
use super::{Banner, ChatView, HISTORY_PAGE, ListRow, Picture, Role, Zoom};

/// 一栏最宽（第六版 `.col` 784 减去两边的 24）
pub(super) const COLUMN: f32 = 736.;
/// 缩略图最高、最宽
const THUMB_HIGH: f32 = 190.;
const THUMB_WIDE: f32 = 360.;
/// 摆在过程下面的：只有一张的大一些，几张的小一些
const SHOT_ONE: (f32, f32) = (480., 260.);
const SHOT_MANY: (f32, f32) = (240., 130.);
/// 对比、命令输出最多显示这么多行
pub(super) const MAX_LINES: usize = 80;

/// 改动的底色：和 Git 页（`repo/changes.rs` 的 `colors`）一样
pub(super) fn added_bg() -> Hsla {
    hsla(135. / 360., 0.55, 0.45, 0.16)
}
pub(super) fn removed_bg() -> Hsla {
    hsla(0., 0.7, 0.55, 0.15)
}

/// 一步前面的图标。
pub(super) fn glyph(icon: Glyph) -> IconName {
    match icon {
        Glyph::FileText => IconName::FileText,
        Glyph::Search => IconName::Search,
        Glyph::FolderSearch => IconName::FolderSearch,
        Glyph::Globe => IconName::Globe,
        Glyph::Wrench => IconName::Wrench,
        Glyph::FilePlus => IconName::FilePlus,
        Glyph::FileMinus => IconName::FileMinus,
        Glyph::ArrowRightLeft => IconName::ArrowRightLeft,
        Glyph::Pencil => IconName::Pencil,
        Glyph::Terminal => IconName::SquareTerminal,
        Glyph::ListTodo => IconName::ListTodo,
        Glyph::Brain => IconName::Brain,
        Glyph::Bot => IconName::Bot,
        Glyph::Plug => IconName::Plug,
        Glyph::ShieldAlert => IconName::ShieldAlert,
        Glyph::Circle => IconName::Circle,
    }
}

/// 缩到框里的大小（不放大）。
fn fit(width: u32, height: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.);
    ((w * scale).max(24.), (h * scale).max(24.))
}

impl ChatView {
    pub(super) fn cwd(&self) -> &str {
        match self.state.info.cwd.is_empty() {
            true => &self.entry.path,
            false => &self.state.info.cwd,
        }
    }

    /// 程序的名字（Claude、Codex、OpenCode）。
    pub(super) fn agent_name(&self) -> &str {
        self.state.info.agent.label()
    }

    /// 列表里的第 `ix` 行。
    pub(super) fn render_row(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.layout.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let top = self.top_space(ix, row);
        let mut target = None;
        let body = match row {
            ListRow::Older => self.render_older(cx),
            ListRow::Plain(at) => self.render_note(at, cx),
            ListRow::User(at) => self.render_user(at, &mut target, cx),
            ListRow::Step(at, _) => self.render_step(at, cx),
            ListRow::Answer(at) => self.render_answer(at, cx),
            ListRow::Fold(t) => self.render_fold(t, cx),
            ListRow::Run(r) => self.render_run(r, cx),
            ListRow::Shots(at) => self.render_shown(at, cx),
            ListRow::Copy(t) => self.render_copy(t, cx),
            ListRow::Changes(t) => self.render_changes(t, cx),
            ListRow::Queued(at) => self.render_queued(at, cx),
            ListRow::Pending => self.render_pending(cx),
            ListRow::Working => self.render_working(cx),
            ListRow::Banner(banner) => self.render_banner(banner, cx),
        };
        let item = match row {
            ListRow::User(at) | ListRow::Answer(at) => Some(at),
            ListRow::Step(at, _) => match &self.layout.steps[at] {
                Step::One(at) => Some(*at),
                _ => None,
            },
            _ => None,
        };
        let item = item.map(|at| self.state.items[at].id.as_str());
        let body = self.centered(item, target, body);
        let body = match row {
            // 点开的过程：缩进，左边一道竖线（上面空的也在竖线里，几行连成一道）
            ListRow::Step(_, Role::Inner) => div()
                .ml(px(6.))
                .pl(px(14.))
                .pt(px(top))
                .border_l_2()
                .border_color(cx.theme().border)
                .child(body),
            _ => div().pt(px(top)).child(body),
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(24.))
            .child(div().w_full().max_w(px(COLUMN)).child(body))
            .into_any_element()
    }

    /// 第 `ix` 行上面空多少：一轮和一轮之间宽，一轮里面的过程紧。
    fn top_space(&self, ix: usize, row: ListRow) -> f32 {
        let before = ix
            .checked_sub(1)
            .and_then(|at| self.layout.rows.get(at).copied());
        let items = &self.state.items;
        let text = |row: ListRow| match row {
            ListRow::Step(at, _) => matches!(
                &self.layout.steps[at],
                Step::One(item) if matches!(items[*item].body, Body::Assistant { .. } | Body::Notice { .. } | Body::Plan { .. })
            ),
            _ => false,
        };
        let after_fold = matches!(before, Some(ListRow::Fold(_)));
        let after_steps = matches!(before, Some(ListRow::Step(_, Role::Inner)));
        // 照第五版：气泡下面空 22，折叠行下面 16，点开的过程下面 14，改动卡片上面 6
        let space: f32 = match row {
            ListRow::Older | ListRow::Banner(_) => 14.,
            ListRow::User(_) if matches!(before, None | Some(ListRow::Older)) => 6.,
            ListRow::User(_) => 24.,
            ListRow::Plain(_) => 20.,
            ListRow::Step(_, Role::Inner) if after_fold => 8.,
            ListRow::Step(_, _) if text(row) => 8.,
            ListRow::Step(_, Role::Step) => 2.,
            ListRow::Step(_, Role::Inner) => 0.,
            ListRow::Answer(_) if after_fold => 16.,
            ListRow::Answer(_) if after_steps => 14.,
            ListRow::Answer(_) => 8.,
            ListRow::Fold(_) => 22.,
            ListRow::Run(_) | ListRow::Copy(_) => 2.,
            ListRow::Shots(_) if after_fold => 14.,
            ListRow::Shots(_) => 6.,
            ListRow::Changes(_) => 6.,
            ListRow::Queued(_) | ListRow::Pending => 16.,
            ListRow::Working => 10.,
        };
        // 紧挨着用户的话的，和气泡隔开一点
        match before {
            Some(ListRow::User(_)) => space.max(10.),
            Some(ListRow::Shots(_)) => space.max(12.),
            _ => space,
        }
    }

    fn render_older(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let loading = self.older.is_some();
        h_flex()
            .w_full()
            .justify_center()
            .child(
                Button::new("chat-older")
                    .ghost()
                    .small()
                    .loading(loading)
                    .icon(ui::icon_small(IconName::ChevronUp))
                    .label(tr("显示更早的对话"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_older(HISTORY_PAGE, cx))),
            )
            .into_any_element()
    }

    // ---------- 用户的话、回答 ----------

    /// 用户的话：靠右的气泡，贴的图在上面。没交给程序的（程序退出、启动失败、被拒收）下面标「未送达」。
    /// `target`：里面有查找停着的那一处的，写上它。
    fn render_user(
        &mut self,
        at: usize,
        target: &mut Option<Target>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = self.state.items[at].clone();
        let Body::User { text, images } = &item.body else {
            return div().into_any_element();
        };
        let undelivered = item.status == ItemStatus::Failed;
        let danger = cx.theme().danger;
        let thumbs: Vec<AnyElement> = (0..images.len())
            .map(|index| {
                let id = SharedString::from(format!("chat-img-{}-{index}", item.id));
                self.render_image(id, images, index, (THUMB_WIDE, THUMB_HIGH), cx)
            })
            .collect();
        v_flex()
            .w_full()
            .items_end()
            .gap(px(6.))
            .when(!thumbs.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap(px(6.))
                        .flex_wrap()
                        .justify_end()
                        .children(thumbs),
                )
            })
            .when(!text.is_empty(), |el| {
                let (said, at) = self.marked_text(&item.id, text, cx);
                *target = at;
                el.child(self.plugged(bubble(said, cx), &item.id, text, cx))
            })
            .when(undelivered, |el| {
                el.child(
                    div()
                        .text_size(fonts::chat_px(12.))
                        .text_color(danger)
                        .child(tr("未送达")),
                )
            })
            .into_any_element()
    }

    /// 工具结果里的图：一排缩略图。
    fn render_shots(
        &mut self,
        key: &str,
        images: &[AgentImage],
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if images.is_empty() {
            return None;
        }
        let thumbs: Vec<AnyElement> = (0..images.len())
            .map(|index| {
                let id = SharedString::from(format!("chat-shot-{key}-{index}"));
                self.render_image(id, images, index, (THUMB_WIDE, THUMB_HIGH), cx)
            })
            .collect();
        Some(h_flex().p(px(8.)).gap(px(6.)).flex_wrap().children(thumbs))
    }

    /// 折起来的过程下面的一行图：最后几张，更早的合成「+N」。
    fn render_shown(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some((key, images)) = self.layout.shots.get(at).cloned() else {
            return div().into_any_element();
        };
        let hidden = images.len().saturating_sub(model::SHOTS);
        let size = match images.len() {
            1 => SHOT_ONE,
            _ => SHOT_MANY,
        };
        let more = (hidden > 0).then(|| {
            let theme = cx.theme();
            let images = images.clone();
            h_flex()
                .id(SharedString::from(format!("chat-more-{key}")))
                .test_support()
                .flex_none()
                .w(px(64.))
                .h(px(SHOT_MANY.1))
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(theme.border)
                .text_size(fonts::chat_px(13.))
                .text_color(theme.muted_foreground)
                .cursor_pointer()
                .hover(|s| s.border_color(theme.primary))
                .child(format!("+{hidden}"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_among(images.clone(), hidden - 1, window, cx)
                }))
        });
        let thumbs: Vec<AnyElement> = (hidden..images.len())
            .map(|index| {
                let id = SharedString::from(format!("chat-shown-{key}-{index}"));
                self.render_image(id, &images, index, size, cx)
            })
            .collect();
        h_flex()
            .gap(px(6.))
            .flex_wrap()
            .children(more)
            .children(thumbs)
            .into_any_element()
    }

    /// 会话里的一张图（`images` 里的第 `at` 张）：缩略图，点了看大图，能换到别的几张。
    fn render_image(
        &mut self,
        id: SharedString,
        images: &[AgentImage],
        at: usize,
        (max_w, max_h): (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = &images[at];
        let theme = cx.theme();
        let (border, muted, primary) = (theme.border, theme.muted_foreground, theme.primary);
        match self.picture(image, cx) {
            Some((data, width, height)) => {
                let (w, h) = fit(width, height, max_w, max_h);
                let images = images.to_vec();
                let tip = format!("{width} × {height}");
                div()
                    .id(id)
                    .test_support()
                    .flex_none()
                    .w(px(w))
                    .h(px(h))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(border)
                    .bg(white())
                    .cursor_pointer()
                    .hover(|s| s.border_color(primary))
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .child(img(data.clone()).size_full().object_fit(ObjectFit::Contain))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_among(images.clone(), at, window, cx)
                    }))
                    .into_any_element()
            }
            None => {
                let failed = matches!(self.pictures.get(&image.id), Some(Picture::Failed));
                h_flex()
                    .flex_none()
                    .w(px(140.))
                    .h(px(90.))
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .text_size(fonts::chat_px(12.))
                    .text_color(muted)
                    .child(match failed {
                        true => div().child(tr("图片无法显示")).into_any_element(),
                        false => Busy::new().xsmall().color(muted).into_any_element(),
                    })
                    .into_any_element()
            }
        }
    }

    /// 回答、计划、一轮最后的出错。
    fn render_answer(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = self.state.items[at].clone();
        match &item.body {
            Body::Assistant { text } => self.render_said(&item.id, text, cx),
            Body::Plan { text } => self.render_plan(&item.id, text, cx),
            _ => self.render_note(at, cx),
        }
    }

    /// 程序说的一段话。
    fn render_said(&mut self, id: &str, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let body = div()
            .w_full()
            .child(self.markdown(id, text.to_string(), cx));
        self.plugged(body, id, text, cx).into_any_element()
    }

    /// 一条消息的那块字 `body`：右键出插件对它的命令（[`ChatView::message_menu`]）。`id` 是条目的编号。
    fn plugged(
        &self,
        body: Div,
        id: &str,
        said: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let listen = self.message_commands().then(|| {
            let (id, said) = (id.to_string(), said.to_string());
            cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                this.message_menu(&id, said.clone(), event.position, window, cx)
            })
        });
        body.id(SharedString::from(format!("chat-said-{id}")))
            .test_support()
            .when_some(listen, |body, listen| {
                body.on_mouse_up(MouseButton::Right, listen)
            })
    }

    /// 回复里的 Markdown（见 [`ChatView::linked_text`]）。
    fn markdown(&mut self, key: &str, text: String, cx: &mut Context<Self>) -> AnyElement {
        self.linked_text(key, &text, cx)
            .text_size(fonts::chat_px(15.))
            .line_height(relative(1.7))
            .into_any_element()
    }

    /// 一段 Markdown（回复、计划）。路径、网址变成链接（见 `links.rs`），点了见
    /// [`ChatView::link_clicked`]。`key` 每段不同（改写的结果按它存）；字号、颜色由外面接着设。
    pub(super) fn linked_text(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> TextView {
        let text = self.linked(key, text, cx);
        match self.said_state(key, &text, cx) {
            Some(state) => self.with_links(TextView::new(&state), cx),
            None => self.link_view(key, text, cx),
        }
    }

    /// 一段纯文字（卡片的标题、说明、程序的提问、提示）：照原样显示，路径、网址同样变成链接。
    pub(super) fn plain_text(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> TextView {
        let text = self.linked_plain(key, text, cx);
        self.link_view(key, text, cx)
    }

    /// 等确认的命令：样子同 [`code_block`]，里面确实在的路径、网址能点。
    pub(super) fn linked_code(
        &mut self,
        key: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (shown, cut) = head_lines(text, MAX_LINES);
        let body = self
            .plain_text(key, &shown, cx)
            .font_family(fonts::mono())
            .text_size(fonts::chat_px(12.5))
            .line_height(relative(1.55));
        let muted = cx.theme().muted_foreground;
        div()
            .w_full()
            .px(px(12.))
            .py(px(8.))
            .child(body)
            .when(cut > 0, |el| {
                el.child(
                    div()
                        .text_size(fonts::chat_px(12.))
                        .text_color(muted)
                        .child(tf!("{n} 行未显示", n = cut.to_string())),
                )
            })
            .into_any_element()
    }

    fn link_view(&self, key: &str, text: SharedString, cx: &mut Context<Self>) -> TextView {
        let id = SharedString::from(format!("chat-md-{key}"));
        self.with_links(TextView::markdown(id, text), cx)
    }

    fn with_links(&self, text: TextView, cx: &mut Context<Self>) -> TextView {
        let view = cx.entity().downgrade();
        text.selectable(true)
            .w_full()
            .when(!self.links.menu_open(), |text| {
                text.link_tooltip(fr_ui::plugin_links::tip)
            })
            .on_link_click(move |url, event, window, cx| {
                view.update(cx, |this, cx| this.link_clicked(url, event, window, cx))
                    .ok();
            })
    }

    /// 计划：卡片里的 Markdown，默认展开。
    fn render_plan(&mut self, key: &str, text: &str, cx: &mut Context<Self>) -> AnyElement {
        let key = key.to_string();
        let open = self.is_open(&key, true);
        let line = Line {
            mono: false,
            ..Line::new(Glyph::ListTodo, tr("计划"), "")
        };
        let head = self.draw_line(
            SharedString::from(format!("chat-plan-{key}")),
            line,
            Some((key.clone(), open)),
            cx,
        );
        let body = (open && !text.trim().is_empty()).then(|| {
            let body = div().px(px(14.)).pb(px(10.)).child(self.markdown(
                &format!("{key}-plan"),
                text.to_string(),
                cx,
            ));
            self.plugged(body, &key, text, cx)
        });
        card(cx)
            .child(div().px(px(10.)).py(px(2.)).child(head))
            .children(body)
            .into_any_element()
    }

    /// 提示（换了模型、压缩了对话）、出错。
    fn render_note(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, warning) = (theme.muted_foreground, theme.danger, theme.warning);
        let key = self.state.items[at].id.clone();
        // 字里的路径也能点（同回复）
        match self.state.items[at].body.clone() {
            Body::Error {
                fail: Fail::Limit,
                limit,
                resets,
                ..
            } => self.render_limit(&limit, resets, cx),
            body @ Body::Error { .. } => {
                // 先写原因，原话在下面一行；能处理的给按钮
                let text = body.said().to_string();
                let title = model::error_title(&body, self.state.info.agent, self.agent_name());
                let shown = match title.is_some() {
                    true => model::error_detail(&text),
                    false => text,
                };
                let raw = self.plain_text(&key, &shown, cx);
                let (head, detail) = match title {
                    Some(title) => (
                        div().child(title).into_any_element(),
                        Some(
                            raw.text_size(fonts::chat_px(12.))
                                .text_color(muted)
                                .into_any_element(),
                        ),
                    ),
                    None => (raw.text_color(danger).into_any_element(), None),
                };
                h_flex()
                    .gap(px(6.))
                    .items_start()
                    .text_size(fonts::chat_px(13.))
                    .text_color(danger)
                    .child(div().pt(px(2.)).child(ui::icon(IconName::CircleAlert)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(head)
                            .children(detail),
                    )
                    .into_any_element()
            }
            body @ Body::Notice { warn, .. } => {
                let text = body.said().to_string();
                let color = if warn { warning } else { muted };
                h_flex()
                    .gap(px(6.))
                    .items_start()
                    .text_size(fonts::chat_px(13.))
                    .text_color(color)
                    .when(warn, |el| {
                        el.child(div().pt(px(2.)).child(ui::icon(IconName::TriangleAlert)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.plain_text(&key, &text, cx).text_color(color)),
                    )
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    // ---------- 过程里的一步 ----------

    fn render_step(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(step) = self.layout.steps.get(at).cloned() else {
            return div().into_any_element();
        };
        let key = self.step_key(&step);
        match &step {
            Step::Reads(list) => self.render_reads(&key, list, cx),
            Step::Edits(list) => self.render_edits(&key, list, cx),
            Step::One(item) => self.render_item_step(&key, *item, cx),
        }
    }

    fn reads_line(&self, list: &[usize]) -> Line {
        self.ctx().reads_line(list)
    }

    /// 连着的几次读取、搜索：一行，点开列出每一次；只有一次的点开看结果。
    fn render_reads(&mut self, key: &str, list: &[usize], cx: &mut Context<Self>) -> AnyElement {
        let items = &self.state.items;
        let single = list.len() == 1;
        let (output, shots) = match single {
            true => match &items[list[0]].body {
                Body::Tool { output, images, .. } => (output.clone(), images.clone()),
                _ => Default::default(),
            },
            false => Default::default(),
        };
        let can_open = !single || !output.trim().is_empty() || !shots.is_empty();
        let open = can_open && self.is_open(key, false);
        let line = self.reads_line(list);
        let head = self.draw_line(
            SharedString::from(format!("chat-reads-{key}")),
            line,
            can_open.then(|| (key.to_string(), open)),
            cx,
        );
        let theme = cx.theme();
        let (muted, fg, border) = (theme.muted_foreground, theme.foreground, theme.border);
        let cwd = self.cwd().to_string();
        let sub = (open && !single).then(|| {
            v_flex()
                .ml(px(7.))
                .pl(px(15.))
                .border_l_1()
                .border_color(border)
                .children(list.iter().enumerate().filter_map(|(index, &at)| {
                    let item = &self.state.items[at];
                    let Body::Tool {
                        class,
                        name,
                        target,
                        detail,
                        ..
                    } = &item.body
                    else {
                        return None;
                    };
                    let (icon, verb) = read_verb(*class, name);
                    let path = matches!(class, ToolClass::Read | ToolClass::List);
                    let target = match path {
                        true => model::short_path(target, &cwd),
                        false => target.clone(),
                    };
                    let note = match chip_of(item) {
                        Some(chip) => chip.to_string(),
                        None => detail.clone(),
                    };
                    Some(
                        h_flex()
                            .min_h(px(26.))
                            .gap(px(8.))
                            .text_size(fonts::chat_px(13.))
                            .text_color(muted)
                            .child(ui::icon(glyph(icon)))
                            .child(div().flex_none().text_color(fg).child(verb))
                            .child(
                                ui::clipped(
                                    SharedString::from(format!("chat-reads-{key}-{index}")),
                                    target,
                                )
                                .flex_1()
                                .font_family(fonts::mono())
                                .text_size(fonts::chat_px(12.5))
                                .when(path, |el| el.text_ellipsis_start()),
                            )
                            .child(div().flex_none().text_size(fonts::chat_px(12.)).child(note)),
                    )
                }))
        });
        let shots = match open && single {
            true => self.render_shots(key, &shots, cx),
            false => None,
        };
        let detail = (open && single).then(|| {
            detail_box(cx)
                .when(!output.trim().is_empty(), |el| {
                    el.child(output_block(&output, cx))
                })
                .children(shots)
        });
        v_flex()
            .w_full()
            .child(head)
            .children(sub)
            .children(detail)
            .into_any_element()
    }

    fn edits_line(&self, list: &[usize]) -> Line {
        self.ctx().edits_line(list)
    }

    /// 改文件：一行写文件和加减了几行，点开看对比。几个文件的合成一行，点开列出每个文件，再点看对比。
    fn render_edits(&mut self, key: &str, list: &[usize], cx: &mut Context<Self>) -> AnyElement {
        let items: Vec<Item> = list
            .iter()
            .map(|&at| self.state.items[at].clone())
            .collect();
        let errors: Vec<String> = items
            .iter()
            .filter_map(|item| match &item.body {
                Body::Edit { output, .. }
                    if item.status == ItemStatus::Failed && !output.trim().is_empty() =>
                {
                    Some(output.clone())
                }
                _ => None,
            })
            .collect();
        // 每个文件的对比（同一个文件几次的连在一起）
        let mut files: Vec<(String, EditOp, Vec<Hunk>, u32, u32)> = Vec::new();
        for item in &items {
            let Body::Edit { files: edits, .. } = &item.body else {
                continue;
            };
            for file in edits {
                match files.iter_mut().find(|found| found.0 == file.path) {
                    Some(found) => {
                        found.2.extend(file.hunks.iter().cloned());
                        found.3 += file.added;
                        found.4 += file.removed;
                    }
                    None => files.push((
                        file.path.clone(),
                        file.op,
                        file.hunks.clone(),
                        file.added,
                        file.removed,
                    )),
                }
            }
        }
        let line = self.edits_line(list);
        let any_body = files.iter().any(|file| !file.2.is_empty()) || !errors.is_empty();
        let single = files.len() <= 1;
        let can_open = !single || any_body;
        let open = can_open && self.is_open(key, false);
        let head = self.draw_line(
            SharedString::from(format!("chat-edit-{key}")),
            line,
            can_open.then(|| (key.to_string(), open)),
            cx,
        );
        let errors_box = |cx: &mut Context<Self>| {
            (!errors.is_empty()).then(|| output_block(&errors.join("\n"), cx))
        };
        if single {
            let detail = open.then(|| {
                let hunks = files.first().map(|file| file.2.clone()).unwrap_or_default();
                detail_box(cx)
                    .when(!hunks.is_empty(), |el| el.child(diff_view(&hunks, cx)))
                    .children(errors_box(cx))
            });
            return v_flex()
                .w_full()
                .child(head)
                .children(detail)
                .into_any_element();
        }
        let mut sub = Vec::new();
        if open {
            let cwd = self.cwd().to_string();
            for (index, (path, op, hunks, added, removed)) in files.iter().enumerate() {
                let sub_key = format!("{key}/{index}");
                let sub_open = self.is_open(&sub_key, false);
                let (icon, verb) = edit_verb(*op);
                let line = Line {
                    added: *added,
                    removed: *removed,
                    path: true,
                    ..Line::new(icon, verb, model::short_path(path, &cwd))
                };
                let row = self.draw_line(
                    SharedString::from(format!("chat-edit-{key}-{index}")),
                    line,
                    (!hunks.is_empty()).then(|| (sub_key.clone(), sub_open)),
                    cx,
                );
                let detail = (sub_open && !hunks.is_empty())
                    .then(|| detail_box(cx).child(diff_view(hunks, cx)));
                sub.push(v_flex().w_full().child(row).children(detail));
            }
        }
        let border = cx.theme().border;
        let errors_el = match open {
            true => errors_box(cx).map(|el| detail_box(cx).child(el)),
            false => None,
        };
        v_flex()
            .w_full()
            .child(head)
            .when(!sub.is_empty(), |el| {
                el.child(
                    v_flex()
                        .ml(px(7.))
                        .pl(px(15.))
                        .border_l_1()
                        .border_color(border)
                        .children(sub),
                )
            })
            .children(errors_el)
            .into_any_element()
    }

    /// 一条的那一行怎么写（命令、别的工具、待办、思考）：进行中的一段露出最新一步时也用它。
    fn item_line(&self, at: usize) -> Line {
        self.ctx().item_line(at)
    }

    /// 过程里单独一条：命令、别的工具、待办、思考、中间说的话、计划、提示。
    fn render_item_step(&mut self, key: &str, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = self.state.items[at].clone();
        match &item.body {
            Body::Assistant { text } => self.render_said(&item.id, text, cx),
            Body::Plan { text } => self.render_plan(&item.id, text, cx),
            Body::Notice { .. } | Body::Error { .. } => self.render_note(at, cx),
            Body::User { .. } => self.render_user(at, &mut None, cx),
            Body::Edit { .. } => self.render_edits(key, &[at], cx),
            Body::Command {
                command,
                detail,
                output,
                ..
            } => {
                let multi = command.lines().count() > 1;
                let has_body = !output.trim().is_empty() || multi || !detail.is_empty();
                let open = has_body && self.is_open(key, false);
                let line = self.item_line(at);
                let head = self.draw_line(
                    SharedString::from(format!("chat-cmd-{key}")),
                    line,
                    has_body.then(|| (key.to_string(), open)),
                    cx,
                );
                let muted = cx.theme().muted_foreground;
                let body = open.then(|| {
                    detail_box(cx)
                        .when(multi, |el| el.child(code_block(command, cx)))
                        .when(!output.trim().is_empty(), |el| {
                            el.child(output_block(output, cx))
                        })
                        .when(!detail.is_empty(), |el| {
                            el.child(
                                div()
                                    .px(px(12.))
                                    .py(px(6.))
                                    .text_size(fonts::chat_px(12.))
                                    .text_color(muted)
                                    .child(detail.clone()),
                            )
                        })
                });
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            Body::Todo { todos } => {
                let has_body = !todos.is_empty();
                let open = has_body && self.is_open(key, false);
                let line = self.item_line(at);
                let head = self.draw_line(
                    SharedString::from(format!("chat-todo-{key}")),
                    line,
                    has_body.then(|| (key.to_string(), open)),
                    cx,
                );
                let body = open.then(|| {
                    detail_box(cx)
                        .px(px(12.))
                        .py(px(8.))
                        .child(todo_list(todos, cx))
                });
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            Body::Reasoning { text } => {
                let open = self.is_open(key, false);
                let line = self.item_line(at);
                let head = self.draw_line(
                    SharedString::from(format!("chat-think-{key}")),
                    line,
                    Some((key.to_string(), open)),
                    cx,
                );
                let muted = cx.theme().muted_foreground;
                let body = open.then(|| {
                    div()
                        .ml(px(22.))
                        .mb(px(6.))
                        .text_size(fonts::chat_px(13.5))
                        .line_height(relative(1.6))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(text.clone())
                });
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            Body::Tool {
                class: ToolClass::Agent,
                output,
                sub,
                ..
            } if sub.is_some() || !output.trim().is_empty() => {
                let open = self.is_open(key, false);
                let line = self.item_line(at);
                let head = self.draw_line(
                    SharedString::from(format!("chat-agent-{key}")),
                    line,
                    Some((key.to_string(), open)),
                    cx,
                );
                let body = open.then(|| {
                    let (lines, note) = match sub {
                        Some(sub) => (
                            fr_core::agent_view::sub_lines(sub, self.cwd()),
                            fr_core::agent_view::sub_note(sub),
                        ),
                        None => (Vec::new(), String::new()),
                    };
                    let rows: Vec<AnyElement> = (lines.into_iter().enumerate())
                        .map(|(index, line)| {
                            let id = SharedString::from(format!("chat-agent-{key}-{index}"));
                            self.draw_line(id, line, None, cx).into_any_element()
                        })
                        .collect();
                    let report = (!output.trim().is_empty()).then(|| {
                        self.linked_text(&format!("{key}~report"), output, cx)
                            .text_size(fonts::chat_px(13.5))
                            .line_height(relative(1.6))
                    });
                    let theme = cx.theme();
                    v_flex()
                        .ml(px(7.))
                        .pl(px(15.))
                        .mb(px(6.))
                        .border_l_1()
                        .border_color(theme.border)
                        .when(!note.is_empty(), |el| {
                            el.child(
                                div()
                                    .min_h(px(26.))
                                    .text_size(fonts::chat_px(12.))
                                    .text_color(theme.muted_foreground)
                                    .child(note),
                            )
                        })
                        .children(rows)
                        .children(report.map(|report| div().pt(px(4.)).child(report)))
                });
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            Body::Tool {
                input,
                output,
                images,
                ..
            } => {
                let has_body =
                    !input.trim().is_empty() || !output.trim().is_empty() || !images.is_empty();
                let open = has_body && self.is_open(key, false);
                let shots = match open {
                    true => self.render_shots(key, images, cx),
                    false => None,
                };
                let line = self.item_line(at);
                let head = self.draw_line(
                    SharedString::from(format!("chat-tool-{key}")),
                    line,
                    has_body.then(|| (key.to_string(), open)),
                    cx,
                );
                let input = pretty_json(input);
                let body = open.then(|| {
                    detail_box(cx)
                        .when(!input.is_empty(), |el| el.child(code_block(&input, cx)))
                        .when(!output.trim().is_empty(), |el| {
                            el.child(output_block(output, cx))
                        })
                        .children(shots)
                });
                v_flex()
                    .w_full()
                    .child(head)
                    .children(body)
                    .into_any_element()
            }
            _ => div().into_any_element(),
        }
    }

    /// 画一步的那一行。`toggle` 是点它展开、收起的 key 和现在开没开；None 的不能点。
    pub(super) fn draw_line(
        &self,
        id: SharedString,
        line: Line,
        toggle: Option<(String, bool)>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, fg, hover, warning, success, danger) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.warning,
            theme.success,
            theme.danger,
        );
        let lead = match line.busy {
            true => Busy::new().xsmall().color(muted).into_any_element(),
            false => ui::icon(glyph(line.icon))
                .text_color(if line.waiting { warning } else { muted })
                .into_any_element(),
        };
        let target = ui::clipped(SharedString::from(format!("{id}-t")), line.target)
            .flex_1()
            .text_color(if line.waiting { warning } else { fg })
            .when(line.mono, |el| {
                el.font_family(fonts::mono())
                    .text_size(fonts::chat_px(12.5))
            })
            .when(line.path, |el| el.text_ellipsis_start());
        let row = h_flex()
            .id(id)
            .w_full()
            .min_h(px(28.))
            .gap(px(8.))
            .px(px(6.))
            .mx(px(-6.))
            .rounded(px(ui::RADIUS))
            .text_size(fonts::chat_px(13.))
            .text_color(muted)
            .child(lead)
            .when(!line.verb.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .when(line.waiting, |el| el.text_color(warning))
                        .child(line.verb),
                )
            })
            .child(target)
            .when(line.added > 0, |el| {
                el.child(count_text(format!("+{}", line.added), success))
            })
            .when(line.removed > 0, |el| {
                el.child(count_text(format!("−{}", line.removed), danger))
            })
            .when(!line.note.is_empty(), |el| {
                el.child(
                    div()
                        .flex_none()
                        .text_size(fonts::chat_px(12.))
                        .child(line.note),
                )
            })
            .when_some(line.chip, |el, chip| el.child(chip_el(&chip, danger)));
        match toggle {
            Some((key, open)) => row
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .child(ui::icon_small(match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                }))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx))),
            None => row,
        }
    }

    // ---------- 一轮里现算的 ----------

    /// 结束了的一轮折起来的过程：「用时 2 分 14 秒 ›」，下面一条细线；点开看过程。
    fn render_fold(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.layout.turns.get(t) else {
            return div().into_any_element();
        };
        let has_steps = !turn.steps.is_empty();
        let label = model::fold_label(turn.end);
        let key = self.turn_key(turn, "fold");
        let open = self.is_open(&key, false);
        let theme = cx.theme();
        let (muted, fg, border, danger) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.danger,
        );
        let failed = matches!(turn.end, End::Failed(_));
        h_flex()
            .id(SharedString::from(format!("chat-fold-{key}")))
            .w_full()
            .gap(px(4.))
            .pb(px(12.))
            .border_b_1()
            .border_color(border)
            .text_size(fonts::chat_px(14.))
            .text_color(if failed { danger } else { muted })
            .child(label)
            .when(has_steps, |el| {
                el.cursor_pointer()
                    .hover(|s| s.text_color(fg))
                    .child(
                        Icon::new(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        })
                        .size(px(13.)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
            })
            .into_any_element()
    }

    /// 进行中的一轮里连着的几次工具调用：最后一段露出最新的一步（在等确认的就是它），之前的几段
    /// 写做了什么；点开列出这一段。
    fn render_run(&mut self, r: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(run) = self.layout.runs.get(r).cloned() else {
            return div().into_any_element();
        };
        let key = self.run_key(&self.layout.steps, &run);
        let open = self.is_open(&key, false);
        let active = self.layout.active_run == Some(r);
        let line = self.ctx().run_line(&self.layout.steps, &run, active);
        self.draw_line(
            SharedString::from(format!("chat-run-{key}")),
            line,
            Some((key, open)),
            cx,
        )
        .into_any_element()
    }

    /// 回答下面：复制这一轮的回答（靠右）；有插件对消息的命令时再加一个「⋯」，对着这一轮最后一段话。
    fn render_copy(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.layout.turns.get(t) else {
            return div().into_any_element();
        };
        let key = self.turn_key(turn, "copy");
        let last = (turn.answer.iter().rev())
            .map(|&at| &self.state.items[at])
            .find(|item| matches!(item.body, Body::Assistant { .. }))
            .filter(|_| self.message_commands())
            .map(|item| item.id.clone());
        let more = last.map(|item| {
            let commands = self.message_items(&item, cx);
            Button::new(SharedString::from(format!("chat-more-{key}")))
                .ghost()
                .xsmall()
                .icon(ui::icon_small(IconName::Ellipsis))
                .tooltip(tr("更多"))
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| commands(menu, cx))
        });
        let copied = self.copied.as_deref() == Some(key.as_str());
        let (icon, tip) = match copied {
            true => (IconName::Check, tr("已复制")),
            false => (IconName::Copy, tr("复制")),
        };
        h_flex()
            .w_full()
            .justify_end()
            .child(
                Button::new(SharedString::from(format!("chat-copy-{key}")))
                    .ghost()
                    .xsmall()
                    .icon(ui::icon_small(icon))
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_answer(t, cx))),
            )
            .children(more)
            .into_any_element()
    }

    /// 这一轮改了的文件（一张卡片）：「N 个文件 +a −b」和「查看改动」，点开列出每个文件和对比（只有
    /// 一个文件时直接是对比）。
    fn render_changes(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.layout.turns.get(t) else {
            return div().into_any_element();
        };
        let changes = model::changes(&self.state.items, &turn.edits);
        if changes.is_empty() {
            return div().into_any_element();
        }
        let key = self.turn_key(turn, "chg");
        let open = self.is_open(&key, false);
        let cwd = self.cwd().to_string();
        let (added, removed) = changes.iter().fold((0, 0), |(a, r), change| {
            (a + change.added, r + change.removed)
        });
        let single = changes.len() == 1;
        let theme = cx.theme();
        let (muted, fg, hover, border, bg, success, danger) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.border,
            theme.background,
            theme.success,
            theme.danger,
        );
        let card_bg = ui::tones(cx).card;
        let toggle_key = key.clone();
        let header = h_flex()
            .id(SharedString::from(format!("chat-chg-{key}")))
            .w_full()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .text_size(fonts::chat_px(14.))
            .text_color(fg)
            .cursor_pointer()
            .child(
                div()
                    .flex_none()
                    .child(tf!("{n} 个文件", n = changes.len().to_string())),
            )
            .when(added > 0, |el| {
                el.child(count_text(format!("+{added}"), success))
            })
            .when(removed > 0, |el| {
                el.child(count_text(format!("−{removed}"), danger))
            })
            .child(div().flex_1())
            .child(
                h_flex()
                    .gap(px(6.))
                    .text_size(fonts::chat_px(13.5))
                    .text_color(muted)
                    .hover(|s| s.text_color(fg))
                    .child(ui::icon(IconName::FileDiff))
                    .child(match open {
                        true => tr("收起改动"),
                        false => tr("查看改动"),
                    }),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx)));
        let mut files = Vec::new();
        if open {
            for (index, change) in changes.iter().enumerate() {
                let sub_key = format!("{key}/{index}");
                let sub_open = single || self.is_open(&sub_key, false);
                let (icon, _) = edit_verb(change.op);
                let row = h_flex()
                    .id(SharedString::from(format!("chat-chg-{key}-{index}")))
                    .w_full()
                    .min_h(px(32.))
                    .gap(px(8.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(border)
                    .text_color(muted)
                    .child(ui::icon(glyph(icon)))
                    .child(
                        ui::clipped(
                            SharedString::from(format!("chat-chg-t-{key}-{index}")),
                            model::short_path(&change.path, &cwd),
                        )
                        .flex_1()
                        .font_family(fonts::mono())
                        .text_size(fonts::chat_px(12.5))
                        .text_ellipsis_start(),
                    )
                    .when(change.added > 0, |el| {
                        el.child(count_text(format!("+{}", change.added), success))
                    })
                    .when(change.removed > 0, |el| {
                        el.child(count_text(format!("−{}", change.removed), danger))
                    })
                    .when(!single, |el| {
                        el.cursor_pointer()
                            .hover(|s| s.bg(hover))
                            .child(ui::icon_small(match sub_open {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&sub_key, cx)))
                    });
                files.push(row.into_any_element());
                if sub_open && !change.hunks.is_empty() {
                    files.push(
                        div()
                            .w_full()
                            .border_t_1()
                            .border_color(border)
                            .bg(bg)
                            .child(diff_view(&change.hunks, cx))
                            .into_any_element(),
                    );
                }
            }
        }
        v_flex()
            .w_full()
            .rounded(px(14.))
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .bg(card_bg)
            .child(header)
            .children(files)
            .into_any_element()
    }

    // ---------- 现算的 ----------

    /// 排着队的话：虚线框的气泡，下面写「排队中」。新建对话的第一句照发出去的画。
    fn render_queued(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(queued) = self.state.info.queued.get(at) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, line) = (theme.muted_foreground, ui::tones(cx).line_strong);
        let text = match queued.images {
            0 => queued.text.clone(),
            n => tf!(
                "{text}（{n} 张图片）",
                text = queued.text.as_str(),
                n = n.to_string()
            ),
        };
        if queued.is_first() {
            return v_flex()
                .w_full()
                .items_end()
                .child(bubble(StyledText::new(text), cx))
                .into_any_element();
        }
        v_flex()
            .w_full()
            .items_end()
            .child(
                v_flex()
                    .max_w(relative(0.78))
                    .px(px(16.))
                    .py(px(10.))
                    .rounded(px(18.))
                    .border_1()
                    .border_dashed()
                    .border_color(line)
                    .text_size(fonts::chat_px(15.))
                    .line_height(relative(1.6))
                    .text_color(muted)
                    .child(div().whitespace_normal().child(text))
                    .child(
                        h_flex()
                            .gap(px(10.))
                            .text_size(fonts::chat_px(12.))
                            .text_color(ui::tones(cx).dim)
                            .child(tr("排队中")),
                    ),
            )
            .into_any_element()
    }

    /// 刚发出去、还没出现在会话里的话（淡显）。
    fn render_pending(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(pending) = &self.pending else {
            return div().into_any_element();
        };
        let (text, images) = (pending.text.clone(), pending.images.clone());
        let border = cx.theme().border;
        v_flex()
            .w_full()
            .items_end()
            .gap(px(6.))
            .opacity(0.55)
            .when(!images.is_empty(), |el| {
                el.child(
                    h_flex()
                        .gap(px(6.))
                        .children(images.into_iter().map(|source| {
                            div()
                                .size(px(64.))
                                .rounded(px(8.))
                                .overflow_hidden()
                                .border_1()
                                .border_color(border)
                                .child(img(source).size_full().object_fit(ObjectFit::Cover))
                        })),
                )
            })
            .when(!text.is_empty(), |el| {
                el.child(bubble(StyledText::new(text), cx))
            })
            .into_any_element()
    }

    /// 最下面进行中的那一行（第六版 `.live`，画什么见 [`fr_front::chat::Activity`]）：在做什么、干了多久，
    /// 后面「停止」；在等主机的代理就绪时后面是「代理设置…」「取消」；在运行环境里启动的、没起来的下面
    /// 还有程序最后写的几行、「重新启动」「切换到终端」。
    fn render_working(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use fr_front::chat::ActivityKind as Kind;
        let Some(now) = self.activity(cx) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let failed = now.kind == Kind::Fail;
        let color = match now.kind {
            Kind::Busy | Kind::Proxy => muted,
            Kind::Fail => theme.danger,
            _ => theme.warning,
        };
        let glyph = match now.kind {
            Kind::Busy | Kind::Proxy => None,
            Kind::Answer => Some(IconName::MessageSquare),
            Kind::Plan => Some(IconName::ListTodo),
            Kind::Waiting => Some(IconName::ShieldAlert),
            Kind::Alert => Some(IconName::TriangleAlert),
            Kind::Fail => Some(IconName::CircleAlert),
        };
        let mark = match glyph {
            Some(name) => (Icon::new(name).size(px(15.)).flex_none()).into_any_element(),
            None => Busy::new().xsmall().color(muted).into_any_element(),
        };
        if !now.again.is_empty() || now.terminal {
            let button = |id: &'static str, label: SharedString| {
                Button::new(id).outline().small().label(label)
            };
            let buttons = h_flex()
                .gap(px(6.))
                .pt(px(4.))
                .when(!now.again.is_empty(), |el| {
                    el.child(
                        button("chat-restart", now.again.clone().into())
                            .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                    )
                })
                .when(now.terminal, |el| {
                    el.child(
                        button("chat-live-terminal", tr("切换到终端").into()).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(super::ChatEvent::ShowTerminal)),
                        ),
                    )
                });
            let said = match now.note.is_empty() {
                true => now.text.clone(),
                false => format!("{}\n{}", now.text, now.note),
            };
            return h_flex()
                .id("chat-live-start")
                .test_support()
                .aria_label(said)
                .items_start()
                .gap(px(9.))
                .py(px(2.))
                .text_size(fonts::chat_px(14.))
                .line_height(relative(1.5))
                .text_color(color)
                .child(div().flex_none().pt(px(3.)).child(mark))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(3.))
                        .child(div().whitespace_normal().child(now.text))
                        .when(failed && !now.note.is_empty(), |el| {
                            el.child(
                                div()
                                    .whitespace_normal()
                                    .text_size(fonts::chat_px(12.))
                                    .text_color(muted)
                                    .child(now.note),
                            )
                        })
                        .child(buttons),
                )
                .into_any_element();
        }
        let link = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .test_support()
                .flex_none()
                .ml(px(4.))
                .text_color(fg)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(label)
        };
        h_flex()
            .gap(px(9.))
            .min_h(px(26.))
            .text_size(fonts::chat_px(14.))
            .text_color(color)
            .child(mark)
            .child(
                (ui::clipped("chat-live", now.text.clone()).flex_shrink(1.))
                    .test_support()
                    .aria_label(now.text),
            )
            .when(now.kind == Kind::Proxy, |el| {
                el.child(
                    link("chat-proxy-settings", tr("代理设置…"))
                        .on_click(|_, _, cx| fr_ui::proxy::open_settings(cx)),
                )
                .child(
                    link("chat-proxy-cancel", tr("取消"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_wait(cx))),
                )
            })
            .when(now.stop, |el| {
                el.child(
                    link("chat-live-stop", tr("停止"))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
            })
            .into_any_element()
    }

    /// 用量到上限的那一条：哪一项、什么时候重置。
    fn render_limit(
        &mut self,
        limit: &str,
        resets: Option<u64>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let warning = cx.theme().warning;
        let line = model::limit_line(limit, resets, |secs| {
            resume_time(secs, chrono::Local::now())
        });
        h_flex()
            .gap(px(6.))
            .items_start()
            .text_size(fonts::chat_px(13.))
            .text_color(warning)
            .child(
                div()
                    .pt(px(2.))
                    .child(Icon::new(IconName::Clock).size(px(14.))),
            )
            .child(div().min_w_0().child(line))
            .into_any_element()
    }

    fn render_banner(&mut self, banner: Banner, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.secondary);
        let (icon, text): (Option<IconName>, SharedString) = match banner {
            Banner::Loading => (None, tr("正在读取会话…").into()),
            Banner::Empty => (Some(IconName::MessageSquare), tr("暂无消息").into()),
            Banner::Ended => (
                Some(IconName::CircleAlert),
                self.ended
                    .clone()
                    .unwrap_or_else(|| tr("会话已结束或主机连接已断开。").into()),
            ),
        };
        h_flex()
            .w_full()
            .gap(px(10.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .bg(panel.opacity(0.5))
            .text_size(fonts::chat_px(13.))
            .text_color(muted)
            .child(match icon {
                Some(icon) => ui::icon(icon).into_any_element(),
                None => Busy::new().xsmall().color(muted).into_any_element(),
            })
            .child(div().flex_1().min_w_0().child(text))
            .into_any_element()
    }

    /// 对话页顶上一条：程序在运行、它的界面认不出了，对话里操作不了。认得出就没有。
    fn render_unseen(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.archived || self.ended.is_some() || !self.state.info.unseen {
            return None;
        }
        let swap = (self.state.info.swap).then(|| self.swap_button("chat-unseen-swap", cx));
        let warning = cx.theme().warning;
        let terminal = Button::new("chat-unseen-terminal")
            .outline()
            .xsmall()
            .label(tr("切换到终端"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(super::ChatEvent::ShowTerminal)));
        Some(
            div()
                .w_full()
                .flex_none()
                .flex()
                .justify_center()
                .px(px(24.))
                .pt(px(10.))
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(COLUMN))
                        .gap(px(10.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(warning.opacity(0.45))
                        .bg(warning.opacity(0.08))
                        .text_size(fonts::chat_px(13.))
                        .child(
                            ui::icon(IconName::TriangleAlert)
                                .flex_none()
                                .text_color(warning),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .child(tr("无法识别程序的界面，请切换到终端操作。")),
                        )
                        .children(swap)
                        .child(terminal),
                )
                .into_any_element(),
        )
    }

    fn show_among(
        &mut self,
        images: Vec<AgentImage>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.zoom = Some(Zoom::Among(images, at));
        // 归档的没有输入框：焦点拿过来，左右键才到得了这里
        if self.archived {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn render_zoom(&mut self, zoom: Zoom, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let close = {
            let view = view.clone();
            move |_: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| {
                    this.zoom = None;
                    cx.notify();
                })
                .ok();
            }
        };
        let (images, at) = match zoom {
            Zoom::One(image) => return super::attach::zoom("chat-zoom", image, close),
            Zoom::Among(images, at) => (images, at),
        };
        let shown = self.picture(&images[at], cx);
        // 前后两张先取着
        for near in [at.checked_sub(1), Some(at + 1)].into_iter().flatten() {
            if let Some(image) = images.get(near) {
                self.picture(image, cx);
            }
        }
        let body = match shown {
            Some((image, ..)) => super::attach::whole(ImageSource::Image(image)),
            None if matches!(self.pictures.get(&images[at].id), Some(Picture::Failed)) => div()
                .text_size(fonts::chat_px(14.))
                .text_color(white())
                .child(tr("图片无法显示"))
                .into_any_element(),
            None => Busy::new().color(white()).into_any_element(),
        };
        let turn = move |forward: bool, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.turn_zoom(forward, cx)).ok();
        };
        super::attach::gallery("chat-zoom", body, (at, images.len()), turn, close)
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholder(window, cx);
        self.refresh_rules(cx);
        let bg = cx.theme().background;
        // 设置里改了字号、字体：每一行重新量高度
        let family = fonts::chat_family();
        let mark = (
            fonts::chat_scale().to_bits(),
            cx.theme().font_size,
            family.clone(),
        );
        if self.font_mark != mark {
            if self.font_mark.0 != 0 {
                self.list.remeasure();
            }
            self.font_mark = mark;
        }
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
        )
        .size_full()
        .pt(px(LIST_TOP))
        .pb(px(LIST_BOTTOM));
        let composer = (!self.archived).then(|| self.render_composer(window, cx));
        let zoom = self.zoom.clone().map(|image| self.render_zoom(image, cx));
        let unseen = self.render_unseen(cx);
        let find = self.render_find(cx);
        v_flex()
            .id("chat-view")
            .size_full()
            .relative()
            .bg(bg)
            .when_some(family, |view, family| view.font_family(family))
            .track_focus(&self.focus)
            // 点在空白处、按钮这类不拿焦点的地方：按下时就把焦点给输入框（里面的输入框、按钮先处理，
            // 拿了焦点或不让拿的都已 prevent_default）
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !window.default_prevented() && !this.archived {
                        window.prevent_default();
                        this.focus_input(window, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx)
            }))
            // 弹着 `/ $ @` 菜单时：上下、回车、Tab、Esc 归菜单
            .map(|el| super::menu::keys(el, cx))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let done = match event.keystroke.key.as_str() {
                    "escape" => this.close_zoom(cx),
                    "left" => this.turn_zoom(false, cx),
                    "right" => this.turn_zoom(true, cx),
                    _ => false,
                };
                if done {
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::type_elsewhere))
            .children(unseen)
            .children(find)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(rows)
                    .vertical_scrollbar(&self.list),
            )
            .children(composer)
            .children(zoom)
            .children(self.render_link_menu())
    }
}

/// 自动继续的时刻怎么写：今天的只写几点几分，别的带上日期。
fn resume_time(at: u64, now: chrono::DateTime<chrono::Local>) -> String {
    use chrono::TimeZone as _;
    let Some(when) = chrono::Local.timestamp_opt(at as i64, 0).single() else {
        return String::new();
    };
    match when.date_naive() == now.date_naive() {
        true => when.format("%H:%M").to_string(),
        false => when.format("%m-%d %H:%M").to_string(),
    }
}

/// 用户的话的气泡（第六版 `.u`，字里的换行照原样）。
pub(super) fn bubble(text: StyledText, cx: &App) -> Div {
    div()
        .max_w(relative(0.78))
        .px(px(16.))
        .py(px(10.))
        .rounded(px(18.))
        .bg(ui::tones(cx).bubble)
        .text_size(fonts::chat_px(15.))
        .line_height(relative(1.6))
        .whitespace_normal()
        .child(text)
}

/// 待办的每一项。
fn todo_list(todos: &[fr_core::agent::Todo], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, primary) = (theme.muted_foreground, theme.success, theme.primary);
    v_flex()
        .w_full()
        .gap(px(2.))
        .text_size(fonts::chat_px(13.))
        .children(todos.iter().map(|todo| {
            let (icon, color) = match todo.state {
                TodoState::Done => (IconName::CircleCheck, success),
                TodoState::Active => (IconName::CircleDashed, primary),
                _ => (IconName::Circle, muted),
            };
            h_flex()
                .gap(px(8.))
                .child(ui::icon(icon).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(todo.state == TodoState::Done, |el| {
                            el.text_color(muted).line_through()
                        })
                        .child(todo.text.clone()),
                )
        }))
        .into_any_element()
}

/// 参数原文排成多行的 JSON（不是 JSON 的原样）。
fn pretty_json(input: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(input) {
        Ok(serde_json::Value::Null) => String::new(),
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| input.to_string()),
        Err(_) => input.trim().to_string(),
    }
}

/// 计划的卡片外框。
pub(super) fn card(cx: &App) -> Div {
    v_flex()
        .w_full()
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// 一步点开以后的细节（命令的输出、对比……）：比那一行缩进一些的框。
fn detail_box(cx: &App) -> Div {
    v_flex()
        .ml(px(22.))
        .mt(px(2.))
        .mb(px(6.))
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// 小牌子（已拒绝、出错）。
fn chip_el(text: &str, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(color.opacity(0.5))
        .text_size(fonts::chat_px(11.5))
        .text_color(color)
        .whitespace_nowrap()
        .child(text.to_string())
        .into_any_element()
}

pub(super) fn count_text(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(12.))
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// 等宽的一段（多行的命令、参数）。
pub(super) fn code_block(text: &str, cx: &App) -> AnyElement {
    let (shown, cut) = head_lines(text, MAX_LINES);
    div()
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(12.5))
        .line_height(relative(1.55))
        .whitespace_normal()
        .child(shown)
        .when(cut > 0, |el| {
            el.child(
                div()
                    .text_size(fonts::chat_px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(tf!("{n} 行未显示", n = cut.to_string())),
            )
        })
        .into_any_element()
}

/// 命令的输出、工具的结果：等宽，只留最后几行（命令的输出要紧的多在后面）。
fn output_block(text: &str, cx: &App) -> AnyElement {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let cut = lines.len().saturating_sub(MAX_LINES);
    let shown = lines[cut..].join("\n");
    let theme = cx.theme();
    div()
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .bg(theme.secondary.opacity(0.5))
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(12.5))
        .line_height(relative(1.55))
        .whitespace_normal()
        .when(cut > 0, |el| {
            el.child(
                div()
                    .text_size(fonts::chat_px(12.))
                    .text_color(theme.muted_foreground)
                    .child(tf!("前 {n} 行未显示", n = cut.to_string())),
            )
        })
        .child(shown)
        .into_any_element()
}

/// 前 `max` 行和剩下几行没显示。
fn head_lines(text: &str, max: usize) -> (String, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let cut = lines.len().saturating_sub(max);
    (lines[..lines.len() - cut].join("\n"), cut)
}

/// 改文件的对比：每行前面是旧、新文件里的行号和加减号，加的、删的铺底色。
pub(super) fn diff_view(hunks: &[Hunk], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, hunk_bg, success, danger) = (
        theme.muted_foreground,
        theme.secondary,
        theme.success,
        theme.danger,
    );
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut left = MAX_LINES;
    let total: usize = hunks.iter().map(|hunk| hunk.lines.len()).sum();
    for hunk in hunks {
        if left == 0 {
            break;
        }
        // 整份新写的（旧文件从第 0 行起）不要对比头
        if hunk.old_start > 0 {
            rows.push(
                div()
                    .h(px(22.))
                    .pl(px(10.))
                    .flex()
                    .items_center()
                    .bg(hunk_bg.opacity(0.6))
                    .text_size(fonts::chat_px(12.))
                    .text_color(muted)
                    .child(format!("@@ -{} +{} @@", hunk.old_start, hunk.new_start))
                    .into_any_element(),
            );
        }
        let numbered = hunk.old_start > 0 || hunk.new_start > 0;
        let (mut old, mut new) = (hunk.old_start, hunk.new_start);
        for line in hunk.lines.iter().take(left) {
            left -= 1;
            let (sign, text) = match line.chars().next() {
                Some(c @ ('+' | '-' | ' ')) => (c, &line[1..]),
                _ => (' ', line.as_str()),
            };
            let (old_no, new_no) = match sign {
                '+' => {
                    new += 1;
                    (String::new(), (new - 1).to_string())
                }
                '-' => {
                    old += 1;
                    ((old - 1).to_string(), String::new())
                }
                _ => {
                    old += 1;
                    new += 1;
                    ((old - 1).to_string(), (new - 1).to_string())
                }
            };
            let (bg, sign_color) = match sign {
                '+' => (Some(added_bg()), success),
                '-' => (Some(removed_bg()), danger),
                _ => (None, muted),
            };
            let number = |text: String| {
                div()
                    .w(px(34.))
                    .flex_none()
                    .pr(px(6.))
                    .flex()
                    .justify_end()
                    .text_size(fonts::chat_px(11.5))
                    .text_color(muted)
                    .child(match numbered {
                        true => text,
                        false => String::new(),
                    })
            };
            rows.push(
                h_flex()
                    .w_full()
                    .items_start()
                    .when_some(bg, |el, bg| el.bg(bg))
                    .child(number(old_no))
                    .child(number(new_no))
                    .child(
                        div()
                            .w(px(16.))
                            .flex_none()
                            .flex()
                            .justify_center()
                            .text_color(sign_color)
                            .child(match sign {
                                ' ' => String::new(),
                                sign => sign.to_string(),
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(10.))
                            .whitespace_normal()
                            .child(text.to_string()),
                    )
                    .into_any_element(),
            );
        }
    }
    let shown = MAX_LINES.min(total);
    v_flex()
        .w_full()
        .py(px(2.))
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(12.5))
        .line_height(fonts::chat_px(19.))
        .children(rows)
        .when(total > shown, |el| {
            el.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_size(fonts::chat_px(12.))
                    .text_color(muted)
                    .child(tf!("{n} 行未显示", n = (total - shown).to_string())),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::resume_time;

    #[test]
    fn 自动继续的时刻_今天的只写几点() {
        use chrono::TimeZone as _;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 12, 5, 9, 0, 0)
            .unwrap();
        let today = chrono::Local
            .with_ymd_and_hms(2026, 12, 5, 13, 10, 30)
            .unwrap();
        let later = chrono::Local
            .with_ymd_and_hms(2026, 12, 11, 19, 0, 30)
            .unwrap();
        assert_eq!(resume_time(today.timestamp() as u64, now), "13:10");
        assert_eq!(resume_time(later.timestamp() as u64, now), "12-11 19:00");
    }
}
