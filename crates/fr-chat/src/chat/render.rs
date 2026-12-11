//! 对话页的画法（第六版，照 T3 Code）：一栏居中、最宽 736，正文 15 px；用户的话靠右放在气泡里。
//! 结束了的一轮，过程折成一行「用时 …」，下面是计划、最后的回答、复制和这一轮改了的文件（一张
//! 卡片）；进行中的一轮里，连着的几次工具调用只露最新的一步。工具调用是没有边框的一行，点开看细节
//! （对比的配色和 Git 页一样）。输入框见 [`super::composer`]。

use fr_core::agent::{
    Body, EditOp, Hunk, Image as AgentImage, Item, ItemStatus, TodoState, ToolClass,
};
use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner as Busy;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::model::{self, End, Step};
use super::{Banner, ChatView, ListRow, Picture, Role};

/// 一栏最宽（第六版 `.col` 784 减去两边的 24）
pub(super) const COLUMN: f32 = 736.;
/// 缩略图最高、最宽
const THUMB_HIGH: f32 = 190.;
const THUMB_WIDE: f32 = 360.;
/// 对比、命令输出最多显示这么多行
pub(super) const MAX_LINES: usize = 80;

/// 改动的底色：和 Git 页（`repo/changes.rs` 的 `colors`）一样
pub(super) fn added_bg() -> Hsla {
    hsla(135. / 360., 0.55, 0.45, 0.16)
}
pub(super) fn removed_bg() -> Hsla {
    hsla(0., 0.7, 0.55, 0.15)
}

/// 缩到框里的大小（不放大）。
fn fit(width: u32, height: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.);
    ((w * scale).max(24.), (h * scale).max(24.))
}

/// 过程里一步的一行：图标、做的事、对着什么，右边是加减了几行、小字、牌子。
pub(super) struct Line {
    pub(crate) icon: IconName,
    /// 正在跑：图标换成转圈
    pub(crate) busy: bool,
    /// 在等确认：图标和字用提醒的颜色
    pub(crate) waiting: bool,
    pub(crate) verb: SharedString,
    pub(crate) target: String,
    /// 对着的是路径、命令：等宽字
    pub(crate) mono: bool,
    /// 对着的是路径：放不下时省略开头，露出文件名
    pub(crate) path: bool,
    pub(crate) added: u32,
    pub(crate) removed: u32,
    /// 右边的小字：读了几行、用时、几步
    pub(crate) note: String,
    /// 拒绝了、出错了
    pub(crate) chip: Option<SharedString>,
}

impl Line {
    pub(crate) fn new(
        icon: IconName,
        verb: impl Into<SharedString>,
        target: impl Into<String>,
    ) -> Self {
        Line {
            icon,
            busy: false,
            waiting: false,
            verb: verb.into(),
            target: target.into(),
            mono: true,
            path: false,
            added: 0,
            removed: 0,
            note: String::new(),
            chip: None,
        }
    }
}

/// `mcp__server__tool` 写成 `server · tool`。
pub(super) fn tool_name(name: &str) -> String {
    match name.strip_prefix("mcp__") {
        Some(rest) => rest.replacen("__", " · ", 1),
        None => name.to_string(),
    }
}

/// 读取、搜索这类工具：图标、做的事。
fn read_verb(class: ToolClass, name: &str) -> (IconName, &'static str) {
    match class {
        ToolClass::Read => (IconName::FileText, tr("读取")),
        ToolClass::List if matches!(name, "Glob" | "glob") => (IconName::Search, tr("查找文件")),
        ToolClass::List => (IconName::FolderSearch, tr("列出")),
        ToolClass::Search => (IconName::Search, tr("搜索")),
        ToolClass::Web => (IconName::Globe, tr("搜索网页")),
        ToolClass::Fetch => (IconName::Globe, tr("打开网页")),
        _ => (IconName::Wrench, tr("调用")),
    }
}

/// 改文件的一个：图标、做的事。
fn edit_verb(op: EditOp) -> (IconName, &'static str) {
    match op {
        EditOp::Add => (IconName::FilePlus, tr("新建")),
        EditOp::Delete => (IconName::FileMinus, tr("删除")),
        EditOp::Move => (IconName::ArrowRightLeft, tr("移动")),
        EditOp::Update | EditOp::Other => (IconName::Pencil, tr("修改")),
    }
}

/// 行尾的牌子：拒绝了、出错了、命令的退出码。
fn chip_of(item: &Item) -> Option<SharedString> {
    match (item.status, &item.body) {
        (ItemStatus::Declined, _) => Some(tr("已拒绝").into()),
        (
            ItemStatus::Failed,
            Body::Command {
                exit: Some(code), ..
            },
        ) => Some(tf!("退出码 {code}", code = code.to_string()).into()),
        (ItemStatus::Failed, _) => Some(tr("出错").into()),
        _ => None,
    }
}

/// 一次工具调用的用时（命令行尾）。
fn took_note(item: &Item) -> String {
    match item.status {
        ItemStatus::Done => item.took().map(model::duration_label).unwrap_or_default(),
        _ => String::new(),
    }
}

/// 几次读取、搜索合起来怎么说。
fn reads_summary<'a>(items: impl IntoIterator<Item = &'a Item>) -> String {
    let (mut files, mut lists, mut searches, mut web) = (0, 0, 0, 0);
    for item in items {
        match &item.body {
            Body::Tool {
                class: ToolClass::Read,
                ..
            } => files += 1,
            // 按名字找文件（Glob）算搜索，列目录单算
            Body::Tool {
                class: ToolClass::List,
                name,
                ..
            } if !matches!(name.as_str(), "Glob" | "glob") => lists += 1,
            Body::Tool {
                class: ToolClass::Web | ToolClass::Fetch,
                ..
            } => web += 1,
            _ => searches += 1,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if files > 0 {
        parts.push(tf!("读取 {n} 个文件", n = files.to_string()));
    }
    if lists > 0 {
        parts.push(tf!("列出 {n} 个目录", n = lists.to_string()));
    }
    if searches > 0 {
        parts.push(tf!("搜索 {n} 次", n = searches.to_string()));
    }
    if web > 0 {
        parts.push(tf!("访问网页 {n} 次", n = web.to_string()));
    }
    parts.join(tr("，"))
}

/// 改了的文件：(路径, 新建/修改……, +, −)，同一个文件几次的合起来。
fn edited_files(items: &[&Item]) -> Vec<(String, EditOp, u32, u32)> {
    let mut out: Vec<(String, EditOp, u32, u32)> = Vec::new();
    for item in items {
        let Body::Edit { files, .. } = &item.body else {
            continue;
        };
        for file in files {
            match out.iter_mut().find(|(path, ..)| *path == file.path) {
                Some(found) => {
                    found.2 += file.added;
                    found.3 += file.removed;
                }
                None => out.push((file.path.clone(), file.op, file.added, file.removed)),
            }
        }
    }
    out
}

/// 一段里做了什么：「读取 2 个文件，修改 1 个文件，运行 2 条命令」。
fn run_summary(items: &[&Item]) -> String {
    let reads: Vec<&Item> = items
        .iter()
        .copied()
        .filter(|item| model::is_read(item))
        .collect();
    let edited = edited_files(items).len();
    let commands = items
        .iter()
        .filter(|item| matches!(item.body, Body::Command { .. }))
        .count();
    let others = items.len()
        - reads.len()
        - commands
        - items
            .iter()
            .filter(|item| matches!(item.body, Body::Edit { .. }))
            .count();
    let mut parts: Vec<String> = Vec::new();
    if !reads.is_empty() {
        parts.push(reads_summary(reads));
    }
    if edited > 0 {
        parts.push(tf!("修改 {n} 个文件", n = edited.to_string()));
    }
    if commands > 0 {
        parts.push(tf!("运行 {n} 条命令", n = commands.to_string()));
    }
    if others > 0 {
        parts.push(tf!("调用工具 {n} 次", n = others.to_string()));
    }
    parts.join(tr("，"))
}

impl ChatView {
    pub(super) fn cwd(&self) -> &str {
        match self.state.info.cwd.is_empty() {
            true => &self.entry.path,
            false => &self.state.info.cwd,
        }
    }

    /// 程序的名字（Claude、Codex、OpenCode）。
    pub(super) fn agent_name(&self) -> &'static str {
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
        let body = match row {
            ListRow::Older => self.render_older(cx),
            ListRow::Plain(at) => self.render_note(at, cx),
            ListRow::User(at) => self.render_user(at, cx),
            ListRow::Step(at, _) => self.render_step(at, cx),
            ListRow::Answer(at) => self.render_answer(at, cx),
            ListRow::Fold(t) => self.render_fold(t, cx),
            ListRow::Run(r) => self.render_run(r, cx),
            ListRow::Copy(t) => self.render_copy(t, cx),
            ListRow::Changes(t) => self.render_changes(t, cx),
            ListRow::Queued(at) => self.render_queued(at, cx),
            ListRow::Pending => self.render_pending(cx),
            ListRow::Working => self.render_working(cx),
            ListRow::Resume => self.render_resume(cx),
            ListRow::Banner(banner) => self.render_banner(banner, cx),
        };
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
        // 转交时从原会话搬过来的：淡着画
        let carried = self.row_carried(row);
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(px(24.))
            .when(carried, |row| row.opacity(0.6))
            .child(div().w_full().max_w(px(COLUMN)).child(body))
            .into_any_element()
    }

    /// 这一行是转交时从原会话搬过来的（[`fr_core::agent::Item::carried`]）。
    fn row_carried(&self, row: ListRow) -> bool {
        let items = &self.state.items;
        let item = |at: &usize| items.get(*at).is_some_and(|item| item.carried());
        let turn = |t: usize| {
            (self.layout.turns.get(t))
                .and_then(|turn| turn.first())
                .is_some_and(|at| item(&at))
        };
        match row {
            ListRow::Plain(at) | ListRow::User(at) | ListRow::Answer(at) => item(&at),
            ListRow::Step(at, _) => (self.layout.steps.get(at))
                .and_then(|step| step.items().first())
                .is_some_and(item),
            ListRow::Fold(t) | ListRow::Copy(t) | ListRow::Changes(t) => turn(t),
            _ => false,
        }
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
            ListRow::Changes(_) => 6.,
            ListRow::Queued(_) | ListRow::Pending => 16.,
            ListRow::Working | ListRow::Resume => 10.,
        };
        // 紧挨着用户的话的，和气泡隔开一点
        match before {
            Some(ListRow::User(_)) => space.max(10.),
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
                    .on_click(cx.listener(|this, _, _, cx| this.load_older(cx))),
            )
            .into_any_element()
    }

    // ---------- 用户的话、回答 ----------

    /// 用户的话：靠右的气泡，贴的图在上面。没交给程序的（程序退出、启动失败、被拒收）下面标「未送达」。
    fn render_user(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = self.state.items[at].clone();
        let Body::User { text, images } = &item.body else {
            return div().into_any_element();
        };
        let undelivered = item.status == ItemStatus::Failed;
        let danger = cx.theme().danger;
        let thumbs: Vec<AnyElement> = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let id = SharedString::from(format!("chat-img-{}-{index}", item.id));
                self.render_image(id, image, THUMB_HIGH, cx)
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
            .when(!text.is_empty(), |el| el.child(bubble(text, cx)))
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

    /// 会话里的一张图：缩略图，点了看大图。
    fn render_image(
        &mut self,
        id: SharedString,
        image: &AgentImage,
        max_h: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, primary) = (theme.border, theme.muted_foreground, theme.primary);
        match self.picture(image, cx) {
            Some((data, width, height)) => {
                let (w, h) = fit(width, height, THUMB_WIDE, max_h);
                let tip = format!("{width} × {height}");
                div()
                    .id(id)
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
                    .on_click(cx.listener(move |this, _, _, cx| this.show_image(data.clone(), cx)))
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
            Body::Assistant { text } => self.markdown(&item.id, text.clone(), cx),
            Body::Plan { text } => self.render_plan(&item.id, text, cx),
            _ => self.render_note(at, cx),
        }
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
        self.link_view(key, text, cx)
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
        let view = cx.entity().downgrade();
        TextView::markdown(SharedString::from(format!("chat-md-{key}")), text)
            .selectable(true)
            .w_full()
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
            ..Line::new(IconName::ListTodo, tr("计划"), "")
        };
        let head = self.draw_line(
            SharedString::from(format!("chat-plan-{key}")),
            line,
            Some((key.clone(), open)),
            cx,
        );
        let body = (open && !text.trim().is_empty()).then(|| {
            div().px(px(14.)).pb(px(10.)).child(self.markdown(
                &format!("{key}-plan"),
                text.to_string(),
                cx,
            ))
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
            Body::Error { text } => h_flex()
                .gap(px(6.))
                .items_start()
                .text_size(fonts::chat_px(13.))
                .text_color(danger)
                .child(div().pt(px(2.)).child(ui::icon(IconName::CircleAlert)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(self.plain_text(&key, &text, cx).text_color(danger)),
                )
                .into_any_element(),
            Body::Notice { text, warn } => {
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

    /// 在等确认的一行：图标和字用提醒的颜色。
    fn waiting_line(&self, at: usize) -> Line {
        let item = &self.state.items[at];
        let target = match &item.body {
            Body::Command { command, .. } => command.lines().next().unwrap_or_default().to_string(),
            Body::Edit { files, .. } => files
                .first()
                .map(|file| model::short_path(&file.path, self.cwd()))
                .unwrap_or_default(),
            Body::Tool { target, .. } => target.clone(),
            _ => String::new(),
        };
        Line {
            waiting: true,
            path: matches!(item.body, Body::Edit { .. }),
            ..Line::new(IconName::ShieldAlert, tr("等待确认"), target)
        }
    }

    fn reads_line(&self, list: &[usize]) -> Line {
        if let Some(at) = self.waiting_in(list) {
            return self.waiting_line(at);
        }
        let items = &self.state.items;
        let busy = list.iter().any(|&at| items[at].running());
        if let [one] = list {
            let item = &items[*one];
            if let Body::Tool {
                class,
                name,
                target,
                detail,
                ..
            } = &item.body
            {
                let (icon, verb) = read_verb(*class, name);
                let path = matches!(class, ToolClass::Read | ToolClass::List);
                let target = match path {
                    true => model::short_path(target, self.cwd()),
                    false => target.clone(),
                };
                return Line {
                    path,
                    busy,
                    chip: chip_of(item),
                    note: detail.clone(),
                    ..Line::new(icon, verb, target)
                };
            }
        }
        Line {
            mono: false,
            busy,
            ..Line::new(
                IconName::Search,
                "",
                reads_summary(list.iter().map(|&at| &items[at])),
            )
        }
    }

    /// 连着的几次读取、搜索：一行，点开列出每一次；只有一次的点开看结果。
    fn render_reads(&mut self, key: &str, list: &[usize], cx: &mut Context<Self>) -> AnyElement {
        let items = &self.state.items;
        let single = list.len() == 1;
        let output = match single {
            true => match &items[list[0]].body {
                Body::Tool { output, .. } => output.clone(),
                _ => String::new(),
            },
            false => String::new(),
        };
        let can_open = !single || !output.trim().is_empty();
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
                            .child(ui::icon(icon))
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
        let detail = (open && single).then(|| detail_box(cx).child(output_block(&output, cx)));
        v_flex()
            .w_full()
            .child(head)
            .children(sub)
            .children(detail)
            .into_any_element()
    }

    fn edits_line(&self, list: &[usize]) -> Line {
        if let Some(at) = self.waiting_in(list) {
            return self.waiting_line(at);
        }
        let items: Vec<&Item> = list.iter().map(|&at| &self.state.items[at]).collect();
        let files = edited_files(&items);
        let (added, removed) = files
            .iter()
            .fold((0, 0), |(a, r), file| (a + file.2, r + file.3));
        let busy = items.iter().any(|item| item.running());
        let chip = items.iter().find_map(|item| chip_of(item));
        match files.as_slice() {
            [(path, op, ..)] => {
                let (icon, verb) = edit_verb(*op);
                Line {
                    added,
                    removed,
                    busy,
                    chip,
                    path: true,
                    ..Line::new(icon, verb, model::short_path(path, self.cwd()))
                }
            }
            _ => Line {
                added,
                removed,
                busy,
                chip,
                mono: false,
                ..Line::new(
                    IconName::Pencil,
                    "",
                    tf!("修改 {n} 个文件", n = files.len().to_string()),
                )
            },
        }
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
        if self.waiting_in(&[at]).is_some() {
            return self.waiting_line(at);
        }
        let item = &self.state.items[at];
        let busy = item.running();
        let chip = chip_of(item);
        match &item.body {
            Body::Command {
                command,
                background,
                ..
            } => {
                let first = command.lines().next().unwrap_or_default();
                let verb = match (busy, background) {
                    (_, true) => tr("后台运行"),
                    (true, false) => tr("正在运行"),
                    (false, false) => tr("运行"),
                };
                Line {
                    busy,
                    note: took_note(item),
                    chip,
                    ..Line::new(IconName::SquareTerminal, verb, first)
                }
            }
            Body::Todo { todos } => {
                let done = todos
                    .iter()
                    .filter(|todo| todo.state == TodoState::Done)
                    .count();
                let mut target = format!("{done}/{}", todos.len());
                if let Some(current) = todos.iter().find(|todo| todo.state == TodoState::Active) {
                    target.push_str(" · ");
                    target.push_str(&current.text);
                }
                Line {
                    mono: false,
                    ..Line::new(IconName::ListTodo, tr("待办"), target)
                }
            }
            Body::Reasoning { .. } => Line {
                mono: false,
                busy,
                ..Line::new(
                    IconName::Brain,
                    match busy {
                        true => tr("正在思考"),
                        false => tr("思考"),
                    },
                    "",
                )
            },
            Body::Tool {
                class,
                name,
                target,
                ..
            } => {
                let (icon, verb): (IconName, SharedString) = match class {
                    ToolClass::Agent => (IconName::Bot, tr("子任务").into()),
                    ToolClass::Mcp => (IconName::Plug, tool_name(name).into()),
                    _ => (IconName::Wrench, tool_name(name).into()),
                };
                Line {
                    mono: false,
                    busy,
                    chip,
                    note: took_note(item),
                    ..Line::new(icon, verb, target.lines().next().unwrap_or_default())
                }
            }
            Body::Edit { .. } => self.edits_line(&[at]),
            _ => Line::new(IconName::Circle, "", ""),
        }
    }

    /// 过程里单独一条：命令、别的工具、待办、思考、中间说的话、计划、提示。
    fn render_item_step(&mut self, key: &str, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let item = self.state.items[at].clone();
        match &item.body {
            Body::Assistant { text } => self.markdown(&item.id, text.clone(), cx),
            Body::Plan { text } => self.render_plan(&item.id, text, cx),
            Body::Notice { .. } | Body::Error { .. } => self.render_note(at, cx),
            Body::User { .. } => self.render_user(at, cx),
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
            Body::Tool { input, output, .. } => {
                let has_body = !input.trim().is_empty() || !output.trim().is_empty();
                let open = has_body && self.is_open(key, false);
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
            false => ui::icon(line.icon)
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
        let label = model::fold_label(turn.end, turn.tools(&self.state.items));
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
        let steps: Vec<Step> = run
            .iter()
            .map(|&at| self.layout.steps[at].clone())
            .collect();
        let all: Vec<usize> = steps
            .iter()
            .flat_map(|step| step.items().to_vec())
            .collect();
        let waiting = self.waiting_in(&all);
        let active = self.layout.active_run == Some(r);
        let mut line = match (waiting, active, steps.last()) {
            (Some(at), ..) => self.waiting_line(at),
            (None, true, Some(step)) => match step {
                Step::Reads(list) => self.reads_line(list),
                Step::Edits(list) => self.edits_line(list),
                Step::One(at) => self.item_line(*at),
            },
            (None, ..) => {
                let items: Vec<&Item> = all.iter().map(|&at| &self.state.items[at]).collect();
                Line {
                    mono: false,
                    ..Line::new(IconName::Search, "", run_summary(&items))
                }
            }
        };
        let count = tf!("{n} 步", n = all.len().to_string());
        line.note = match line.note.is_empty() {
            true => count,
            false => format!("{} · {count}", line.note),
        };
        self.draw_line(
            SharedString::from(format!("chat-run-{key}")),
            line,
            Some((key, open)),
            cx,
        )
        .into_any_element()
    }

    /// 回答下面：复制这一轮的回答（靠右）。
    fn render_copy(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.layout.turns.get(t) else {
            return div().into_any_element();
        };
        let key = self.turn_key(turn, "copy");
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
            .into_any_element()
    }

    /// 这一轮改了的文件（一张卡片）：「N 个文件 +a −b」和「查看改动」，点开列出每个文件和对比（只有
    /// 一个文件时直接是对比）。
    fn render_changes(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.layout.turns.get(t) else {
            return div().into_any_element();
        };
        let changes = model::changes(&self.state.items, &turn.steps);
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
                    .child(ui::icon(icon))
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

    /// 排着队的话：虚线框的气泡，下面写「排队中」；还没交给程序的跟着「撤回」（放回输入框）。
    fn render_queued(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(queued) = self.state.info.queued.get(at) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, line, fg) = (
            theme.muted_foreground,
            ui::tones(cx).line_strong,
            theme.foreground,
        );
        let can_withdraw =
            !queued.sent && !self.archived && self.conn.can(fr_core::protocol::CAP_CHAT_UNQUEUE);
        let id = queued.id.clone();
        let text = match queued.images {
            0 => queued.text.clone(),
            n => tf!(
                "{text}（{n} 张图片）",
                text = queued.text.as_str(),
                n = n.to_string()
            ),
        };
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
                            .child(tr("排队中"))
                            .when(can_withdraw, |row| {
                                row.child(
                                    div()
                                        .id(("chat-unqueue", at))
                                        .text_color(fg)
                                        .cursor_pointer()
                                        .hover(|s| s.underline())
                                        .child(tr("撤回"))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.unqueue(&id, window, cx)
                                        })),
                                )
                            }),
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
            .when(!text.is_empty(), |el| el.child(bubble(&text, cx)))
            .into_any_element()
    }

    /// 进行中（第六版 `.live`）：转圈、在做什么、干了多久，后面「停止」；在等确认、等回答时写这个；
    /// 程序还没启动、在等主机的代理就绪时写等了多久，后面「代理设置…」「取消」。
    fn render_working(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, warning) = (theme.muted_foreground, theme.foreground, theme.warning);
        if let Some(wait) = self.state.info.wait.clone() {
            let waited = self.host_now().saturating_sub(wait.since) / 1000;
            let text = tf!(
                "等待代理就绪 · {proxy} · {time}",
                proxy = wait.proxy,
                time = fr_core::task_text::duration(waited)
            );
            let link = |id: &'static str, label: &'static str| {
                div()
                    .id(id)
                    .flex_none()
                    .ml(px(4.))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(label)
            };
            return h_flex()
                .gap(px(9.))
                .min_h(px(26.))
                .text_size(fonts::chat_px(14.))
                .text_color(muted)
                .child(Busy::new().xsmall().color(muted))
                .child(ui::clipped("chat-live-proxy", text).flex_shrink(1.))
                .child(
                    link("chat-proxy-settings", tr("代理设置…"))
                        .on_click(|_, _, cx| fr_ui::proxy::open_settings(cx)),
                )
                .child(
                    link("chat-proxy-cancel", tr("取消"))
                        .on_click(cx.listener(|this, _, window, cx| this.cancel_wait(window, cx))),
                )
                .into_any_element();
        }
        if let Some(ask) = self.current_ask() {
            let (icon, text) = match &ask.kind {
                fr_core::agent::AskKind::Question { .. } => {
                    (IconName::MessageSquare, tr("等待回答").to_string())
                }
                fr_core::agent::AskKind::Plan { .. } => {
                    (IconName::ListTodo, tr("等待确认计划").to_string())
                }
                _ => {
                    let what = self
                        .state
                        .item(&ask.item)
                        .and_then(|item| match &item.body {
                            Body::Command { command, .. } => Some(tf!(
                                "运行 {command}",
                                command = command.lines().next().unwrap_or_default()
                            )),
                            Body::Edit { files, .. } => files.first().map(|file| {
                                tf!(
                                    "修改 {path}",
                                    path = model::short_path(&file.path, self.cwd())
                                )
                            }),
                            _ => None,
                        });
                    let text = match what {
                        Some(what) => tf!("等待确认 · {what}", what),
                        None => tr("等待确认").to_string(),
                    };
                    (IconName::ShieldAlert, text)
                }
            };
            return h_flex()
                .gap(px(9.))
                .min_h(px(26.))
                .text_size(fonts::chat_px(14.))
                .text_color(warning)
                .child(Icon::new(icon).size(px(15.)))
                .child(ui::clipped("chat-live-wait", text).flex_1())
                .into_any_element();
        }
        let starting = self.state.info.status == fr_core::agent::Status::Starting;
        let text = match starting {
            true => tf!("正在启动 {name}", name = self.agent_name()),
            false => tf!("正在处理 · {n} 秒", n = self.turn_secs().to_string()),
        };
        h_flex()
            .gap(px(9.))
            .min_h(px(26.))
            .text_size(fonts::chat_px(14.))
            .text_color(muted)
            .child(Busy::new().xsmall().color(muted))
            .child(text)
            .when(!starting, |el| {
                el.child(
                    div()
                        .id("chat-live-stop")
                        .ml(px(4.))
                        .text_color(fg)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(tr("停止"))
                        .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
                )
            })
            .into_any_element()
    }

    /// 用量到上限停下的：什么时候自动继续，后面「取消」。
    fn render_resume(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let Some(at) = self.state.info.resume else {
            return div().into_any_element();
        };
        let time = resume_time(at, chrono::Local::now());
        h_flex()
            .gap(px(9.))
            .min_h(px(26.))
            .text_size(fonts::chat_px(14.))
            .text_color(muted)
            .child(Icon::new(IconName::Clock).size(px(15.)))
            .child(tf!("{time} 自动继续", time))
            .child(
                div()
                    .id("chat-resume-cancel")
                    .ml(px(4.))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_resume(cx))),
            )
            .into_any_element()
    }

    fn render_banner(&mut self, banner: Banner, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.secondary);
        let (icon, text): (Option<IconName>, SharedString) = match banner {
            Banner::Loading => (None, tr("正在读取会话…").into()),
            Banner::Empty => (Some(IconName::MessageSquare), tr("没有消息").into()),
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

    fn render_zoom(&self, image: ImageSource, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        super::attach::zoom("chat-zoom", image, move |_, cx| {
            view.update(cx, |this, cx| {
                this.zoom = None;
                cx.notify();
            })
            .ok();
        })
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_placeholder(window, cx);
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
        .pt(px(12.))
        .pb(px(8.));
        let composer = (!self.archived).then(|| self.render_composer(window, cx));
        let zoom = self.zoom.clone().map(|image| self.render_zoom(image, cx));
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
                if event.keystroke.key == "escape" && this.zoom.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::type_elsewhere))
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
pub(super) fn bubble(text: &str, cx: &App) -> Div {
    div()
        .max_w(relative(0.78))
        .px(px(16.))
        .py(px(10.))
        .rounded(px(18.))
        .bg(ui::tones(cx).bubble)
        .text_size(fonts::chat_px(15.))
        .line_height(relative(1.6))
        .whitespace_normal()
        .child(text.to_string())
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
    use super::{reads_summary, resume_time};
    use fr_core::agent::{Body, Item, ToolClass};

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

    fn tool(class: ToolClass, name: &str) -> Item {
        Item {
            body: Body::Tool {
                class,
                name: name.into(),
                target: String::new(),
                detail: String::new(),
                input: String::new(),
                output: String::new(),
            },
            ..Default::default()
        }
    }

    #[test]
    fn 连着的读取搜索写成一句() {
        let items = [
            tool(ToolClass::Read, "Read"),
            tool(ToolClass::List, "command"),
            tool(ToolClass::List, "Glob"),
            tool(ToolClass::Search, "Grep"),
        ];
        assert_eq!(
            reads_summary(&items),
            "读取 1 个文件，列出 1 个目录，搜索 2 次"
        );
    }
}
