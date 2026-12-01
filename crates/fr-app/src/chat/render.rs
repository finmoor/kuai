//! 对话视图的画法（照 `docs/design/chat-view/` 的原型 A）：一栏居中、最宽 760；用户的消息靠右放在
//! 气泡里；Claude Code 的回复、工具调用靠左，前面一列是它的图标（一段回复只在第一行画）。读取、搜索
//! 一行一件事，点开看细节；运行命令、改文件是卡片，改文件直接显示对比（配色和 Git 页一样）。

use std::sync::Arc;

use fr_core::chat::ChatImage;
use fr_core::i18n::tr;
use fr_core::term_text::Prompt;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner as Busy;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use super::model::{self, Approval, Call, Hunk, Row};
use super::{Banner, ChatEvent, ChatView, HINT_CLOSED, ListRow};
use crate::{fonts, presets, ui};

/// 一栏最宽
const COLUMN: f32 = 760.;
/// 回复、工具调用前面图标那一列（含右边的空）
const GUTTER: f32 = 32.;
/// 缩略图最高、最宽
const THUMB_HIGH: f32 = 190.;
const THUMB_WIDE: f32 = 360.;
/// 对比、命令输出最多显示这么多行
const MAX_LINES: usize = 80;

/// 改动的底色：和 Git 页（`repo/changes.rs` 的 `colors`）一样
fn added_bg() -> Hsla {
    hsla(135. / 360., 0.55, 0.45, 0.16)
}
fn removed_bg() -> Hsla {
    hsla(0., 0.7, 0.55, 0.15)
}

fn claude_icon(size: f32, cx: &App) -> Icon {
    presets::icon("claude-code")
        .size(px(size))
        .text_color(presets::color("claude-code", None, cx))
}

/// 权限模式怎么说（Claude Code 状态栏里写的是 `manual mode on` 这些）。
fn mode_label(mode: &str) -> String {
    match mode {
        "default" => tr("手动确认").into(),
        "acceptEdits" => tr("自动接受修改").into(),
        "plan" => tr("规划模式").into(),
        "auto" => tr("自动模式").into(),
        "bypassPermissions" => tr("跳过所有确认").into(),
        "dontAsk" => tr("不询问").into(),
        other => other.to_string(),
    }
}

/// 确认框的选项译成中文；认不出的原样（悬停看原文）。
fn option_label(label: &str) -> String {
    let lower = label.to_lowercase();
    let pick = if lower == "yes" {
        tr("允许")
    } else if lower.starts_with("yes, and switch to auto mode") {
        tr("允许，并切换到自动模式")
    } else if lower.starts_with("yes, and switch to accept edits")
        || lower.starts_with("yes, allow all edits")
        || lower.contains("auto-accept edits")
    {
        tr("允许，并自动接受修改")
    } else if lower.contains("manually approve edits") {
        tr("允许，逐个确认修改")
    } else if lower.starts_with("yes, and always allow")
        || lower.starts_with("yes, and don't ask again")
        || lower.starts_with("yes, don't ask again")
    {
        tr("允许，且不再询问")
    } else if lower == "no" || lower.starts_with("no, and tell claude") {
        tr("拒绝")
    } else if lower.starts_with("no, keep planning") {
        tr("拒绝，继续规划")
    } else {
        return label.to_string();
    };
    pick.to_string()
}

/// 路径在工作目录下面的只写相对的。
fn short_path(path: &str, cwd: &str) -> String {
    let cwd = cwd.trim_end_matches(['/', '\\']);
    if !cwd.is_empty()
        && path.len() > cwd.len()
        && path[..cwd.len()].eq_ignore_ascii_case(cwd)
        && path[cwd.len()..].starts_with(['/', '\\'])
    {
        return path[cwd.len() + 1..].to_string();
    }
    path.to_string()
}

/// 读取、搜索这类工具：图标、做的事、对着什么。
fn read_target(call: &Call, cwd: &str) -> (IconName, &'static str, String) {
    let path = |name: &str| short_path(call.arg(name), cwd);
    match call.name.as_str() {
        "Read" => (IconName::FileText, tr("读取"), path("file_path")),
        "NotebookRead" => (IconName::FileText, tr("读取"), path("notebook_path")),
        "Glob" => (IconName::Search, tr("查找文件"), call.arg("pattern").into()),
        "Grep" => (IconName::Search, tr("搜索"), call.arg("pattern").into()),
        "LS" => (IconName::FolderSearch, tr("列出"), path("path")),
        "WebSearch" => (IconName::Globe, tr("搜索网页"), call.arg("query").into()),
        "WebFetch" => (IconName::Globe, tr("打开网页"), call.arg("url").into()),
        "ToolSearch" => (IconName::Search, tr("查找工具"), call.arg("query").into()),
        _ => (IconName::Search, tr("读取"), String::new()),
    }
}

/// 读到了什么（行尾的小字）。
fn read_note(call: &Call) -> String {
    let Some(result) = &call.result else {
        return String::new();
    };
    if result.error {
        return tr("出错").into();
    }
    if !result.images.is_empty() {
        return tr("图片").into();
    }
    let detail = &result.detail;
    let count = |value: &Value| value.as_u64();
    match call.name.as_str() {
        "Read" | "NotebookRead" => count(&detail["file"]["numLines"])
            .map(|n| tf!("{n} 行", n = n.to_string()))
            .unwrap_or_default(),
        "Glob" | "Grep" => count(&detail["numFiles"])
            .map(|n| tf!("{n} 个文件", n = n.to_string()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// 几次读取、搜索合起来怎么说。
fn reads_summary(calls: &[Call]) -> String {
    let (mut files, mut searches, mut web) = (0, 0, 0);
    for call in calls {
        match call.name.as_str() {
            "Read" | "NotebookRead" => files += 1,
            "WebSearch" | "WebFetch" => web += 1,
            _ => searches += 1,
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if files > 0 {
        parts.push(tf!("读取 {n} 个文件", n = files.to_string()));
    }
    if searches > 0 {
        parts.push(tf!("搜索 {n} 次", n = searches.to_string()));
    }
    if web > 0 {
        parts.push(tf!("访问网页 {n} 次", n = web.to_string()));
    }
    parts.join(tr("，"))
}

/// `mcp__server__tool` 写成 `server · tool`。
fn tool_name(name: &str) -> String {
    match name.strip_prefix("mcp__") {
        Some(rest) => rest.replacen("__", " · ", 1),
        None => name.to_string(),
    }
}

/// 通用的工具卡片上写的参数：挑一个最能说明的。
fn tool_summary(call: &Call) -> String {
    for field in [
        "description",
        "command",
        "query",
        "url",
        "file_path",
        "path",
        "pattern",
        "prompt",
    ] {
        let value = call.arg(field);
        if !value.is_empty() {
            return value.lines().next().unwrap_or_default().to_string();
        }
    }
    String::new()
}

/// 缩到框里的大小（不放大）。
fn fit(width: u32, height: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.);
    ((w * scale).max(24.), (h * scale).max(24.))
}

impl Row {
    /// Claude Code 那边的（画在图标那一列后面）。
    fn assistant(&self) -> bool {
        !matches!(self, Row::User { .. } | Row::Command { .. })
    }
}

impl ChatView {
    fn is_assistant(&self, row: Option<ListRow>) -> bool {
        match row {
            Some(ListRow::Item(at)) => self
                .chat
                .shown()
                .get(at)
                .is_some_and(|item| item.row.assistant()),
            Some(ListRow::Working | ListRow::Confirm) => true,
            _ => false,
        }
    }

    /// 列表里的第 `ix` 行。
    pub(super) fn render_row(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let before = ix.checked_sub(1).and_then(|at| self.rows.get(at).copied());
        let here = self.is_assistant(Some(row));
        let joined = here && self.is_assistant(before);
        let body = match row {
            ListRow::Head => self.render_head(cx),
            ListRow::Item(at) => self.render_item(at, cx),
            ListRow::Pending => self.render_pending(cx),
            ListRow::Confirm => self.render_confirm(window, cx),
            ListRow::Working => self.render_working(cx),
            ListRow::Banner(banner) => self.render_banner(banner, cx),
        };
        let body = match here {
            true => h_flex()
                .w_full()
                .items_start()
                .child(
                    div()
                        .w(px(GUTTER))
                        .flex_none()
                        .pt(px(4.))
                        .when(!joined, |el| el.child(claude_icon(16., cx))),
                )
                .child(div().flex_1().min_w_0().child(body))
                .into_any_element(),
            false => body,
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .pt(px(if joined { 4. } else { 14. }))
            .px(px(24.))
            .child(div().w_full().max_w(px(COLUMN)).child(body))
            .into_any_element()
    }

    // ---------- 最上面 ----------

    fn render_head(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, fg) = (theme.muted_foreground, theme.primary, theme.foreground);
        let session = self.chat.session.as_ref();
        let mut parts = vec![match session.map(|s| s.version.as_str()) {
            Some(version) if !version.is_empty() => format!("Claude Code {version}"),
            _ => "Claude Code".to_string(),
        }];
        if !self.chat.model.is_empty() {
            parts.push(model::model_label(&self.chat.model));
        }
        if !self.chat.mode.is_empty() {
            parts.push(mode_label(&self.chat.mode));
        }
        let cwd = session.map(|s| s.cwd.clone()).filter(|cwd| !cwd.is_empty());
        let meta = h_flex()
            .w_full()
            .gap_2()
            .text_xs()
            .text_color(muted)
            .child(claude_icon(13., cx))
            .child(div().flex_none().child(parts.join(" · ")))
            .child(div().flex_1())
            .children(cwd.map(|cwd| {
                ui::clipped("chat-cwd", cwd)
                    .flex_shrink(1.)
                    .max_w(px(380.))
                    .font_family(fonts::mono())
                    .text_ellipsis_start()
            }));
        let hint = (!HINT_CLOSED.load(std::sync::atomic::Ordering::Relaxed)).then(|| {
            h_flex()
                .w_full()
                .gap_2()
                .px(px(10.))
                .py(px(5.))
                .rounded(px(8.))
                .text_size(px(12.5))
                .text_color(fg.opacity(0.8))
                .bg(primary.opacity(0.06))
                .border_1()
                .border_color(primary.opacity(0.22))
                .child(ui::icon(IconName::Info).text_color(primary))
                .child(div().flex_1().min_w_0().child(tr(
                    "试验功能。内容取自 Claude Code 的会话记录，与终端为同一会话。",
                )))
                .child(
                    Button::new("chat-hint-close")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::X))
                        .tooltip(tr("关闭"))
                        .on_click(cx.listener(|this, _, _, cx| this.close_hint(cx))),
                )
        });
        v_flex()
            .w_full()
            .gap_2()
            .child(meta)
            .children(hint)
            .into_any_element()
    }

    // ---------- 记录里的 ----------

    fn render_item(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(item) = self.chat.shown().get(at).cloned() else {
            return div().into_any_element();
        };
        let key = item.key;
        match item.row {
            Row::User { text, images } => self.render_user(&key, &text, &images, 1., cx),
            Row::Text { text } => render_markdown(&key, text, cx),
            Row::Reads { calls } => self.render_reads(&key, &calls, cx),
            // 正在等确认的那次不在列表里（画在确认框里，见 `layout_rows`）
            Row::Tool { call } => self.render_tool(&key, &call, cx),
            Row::Command { name, args, output } => render_command(&name, &args, &output, cx),
            Row::Note { tag, text } => self.render_note(&key, &tag, &text, cx),
            Row::Turn { ms } => div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tf!("用时 {time}", time = model::duration_label(ms)))
                .into_any_element(),
        }
    }

    /// 用户的消息：靠右的气泡，贴的图在上面。`fade` 是刚发出去、还没出现在记录里的（淡一些）。
    fn render_user(
        &mut self,
        key: &str,
        text: &str,
        images: &[ChatImage],
        fade: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thumbs: Vec<AnyElement> = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let id = SharedString::from(format!("chat-img-{key}-{index}"));
                self.render_image(id, image, THUMB_HIGH, cx)
            })
            .collect();
        v_flex()
            .w_full()
            .items_end()
            .gap(px(6.))
            .opacity(fade)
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
            .into_any_element()
    }

    /// 记录里的一张图：缩略图，点了看大图。
    fn render_image(
        &mut self,
        id: SharedString,
        image: &ChatImage,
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
                let failed = matches!(
                    self.pictures.get(&(image.at, image.index)),
                    Some(super::Picture::Failed)
                );
                h_flex()
                    .flex_none()
                    .w(px(140.))
                    .h(px(90.))
                    .justify_center()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(match failed {
                        true => div().child(tr("图片无法显示")).into_any_element(),
                        false => Busy::new().xsmall().color(muted).into_any_element(),
                    })
                    .into_any_element()
            }
        }
    }

    /// 连着的几次读取、搜索：一行，点开列出每一次；读到的图直接显示在下面。
    fn render_reads(&mut self, key: &str, calls: &[Call], cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.cwd();
        let open = self.is_open(key, false);
        let running = self.chat.status == "busy" && calls.iter().any(|c| c.result.is_none());
        let theme = cx.theme();
        let (muted, fg, hover, border) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.border,
        );
        // 只有一次：直接写读的是什么
        let (icon, verb, target) = match calls {
            [one] => read_target(one, &cwd),
            _ => (IconName::Search, "", reads_summary(calls)),
        };
        let single = calls.len() == 1;
        let note = match calls {
            [one] => read_note(one),
            _ => String::new(),
        };
        let toggle_key = key.to_string();
        let line = h_flex()
            .id(SharedString::from(format!("chat-reads-{key}")))
            .w_full()
            .min_h(px(28.))
            .gap(px(8.))
            .px(px(8.))
            .mx(px(-8.))
            .rounded(px(ui::RADIUS))
            .text_size(px(13.))
            .text_color(muted)
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .child(ui::icon_small(match open {
                true => IconName::ChevronDown,
                false => IconName::ChevronRight,
            }))
            .child(ui::icon(icon))
            .when(single, |el| {
                el.child(div().flex_none().text_color(fg).child(verb))
                    .child(
                        ui::clipped(
                            SharedString::from(format!("chat-reads-t-{key}")),
                            target.clone(),
                        )
                        .flex_1()
                        .font_family(fonts::mono())
                        .text_size(px(12.5)),
                    )
            })
            .when(!single, |el| {
                el.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(fg)
                        .child(target.clone()),
                )
            })
            .when(running, |el| el.child(Busy::new().xsmall().color(muted)))
            .when(!note.is_empty(), |el| {
                el.child(div().flex_none().text_xs().child(note.clone()))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx)));
        let sub = (open && !single).then(|| {
            v_flex()
                .ml(px(7.))
                .pl(px(15.))
                .border_l_1()
                .border_color(border)
                .children(calls.iter().enumerate().map(|(index, call)| {
                    let (icon, verb, target) = read_target(call, &cwd);
                    h_flex()
                        .min_h(px(26.))
                        .gap(px(8.))
                        .text_size(px(13.))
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
                            .text_size(px(12.5)),
                        )
                        .child(div().flex_none().text_xs().child(read_note(call)))
                }))
        });
        // 单独一次又点开了：写出给模型看的结果（截断过）
        let detail = (open && single)
            .then(|| calls[0].result.as_ref().map(|r| r.text.clone()))
            .flatten()
            .filter(|text| !text.trim().is_empty())
            .map(|text| output_block(&text, cx));
        let images: Vec<ChatImage> = calls
            .iter()
            .filter_map(|call| call.result.as_ref())
            .flat_map(|result| result.images.iter().cloned())
            .collect();
        let thumbs: Vec<AnyElement> = images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                let id = SharedString::from(format!("chat-readimg-{key}-{index}"));
                self.render_image(id, image, 230., cx)
            })
            .collect();
        v_flex()
            .w_full()
            .child(line)
            .children(sub)
            .children(detail)
            .when(!thumbs.is_empty(), |el| {
                el.child(
                    h_flex()
                        .pl(px(26.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .gap(px(6.))
                        .flex_wrap()
                        .children(thumbs),
                )
            })
            .into_any_element()
    }

    fn cwd(&self) -> String {
        self.chat
            .session
            .as_ref()
            .map(|s| s.cwd.clone())
            .unwrap_or_default()
    }

    fn render_tool(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        match call.name.as_str() {
            "Bash" | "PowerShell" => self.render_shell(key, call, cx),
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => self.render_edit(key, call, cx),
            "TodoWrite" => render_todos(call, cx),
            "ExitPlanMode" => self.render_plan(key, call, cx),
            _ => self.render_generic(key, call, cx),
        }
    }

    /// 卡片的头一行：图标、做的事、对着什么，右边是结果、批准方式和展开的箭头。`open` 是 None 的
    /// 不能点开。
    #[allow(clippy::too_many_arguments)]
    fn card_head(
        &self,
        key: &str,
        icon: IconName,
        verb: &str,
        target: &str,
        right: Vec<AnyElement>,
        open: Option<bool>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (muted, panel, border) = (theme.muted_foreground, theme.secondary, theme.border);
        let toggle_key = key.to_string();
        h_flex()
            .id(SharedString::from(format!("chat-card-{key}")))
            .w_full()
            .min_h(px(34.))
            .gap(px(8.))
            .pl(px(10.))
            .pr(px(8.))
            .py(px(4.))
            .bg(panel.opacity(0.55))
            .text_size(px(13.))
            .when(open == Some(true), |el| {
                el.border_b_1().border_color(border)
            })
            .child(ui::icon(icon).text_color(muted))
            .child(div().flex_none().child(verb.to_string()))
            .child(
                ui::clipped(
                    SharedString::from(format!("chat-card-t-{key}")),
                    target.to_string(),
                )
                .flex_1()
                .font_family(fonts::mono())
                .text_size(px(12.5)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .text_xs()
                    .text_color(muted)
                    .children(right)
                    .when_some(open, |el, open| {
                        el.child(ui::icon_small(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        }))
                    }),
            )
            .when(open.is_some(), |el| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx)))
            })
    }

    /// 卡片右上角：在跑、出错、怎么批准的。
    fn card_state(&self, call: &Call, cx: &App) -> Vec<AnyElement> {
        let mut right = Vec::new();
        match &call.result {
            None if self.chat.status == "busy" => right.push(
                Busy::new()
                    .xsmall()
                    .color(cx.theme().muted_foreground)
                    .into_any_element(),
            ),
            Some(result) if result.error && result.approval() != Some(Approval::Rejected) => {
                right.push(chip(tr("出错"), cx.theme().danger, cx))
            }
            _ => {}
        }
        if let Some(approval) = call.result.as_ref().and_then(|r| r.approval()) {
            let (text, color) = match approval {
                Approval::Auto => (tr("已自动批准"), cx.theme().muted_foreground),
                Approval::Once => (tr("已允许"), cx.theme().success),
                Approval::Always => (tr("已允许，不再询问"), cx.theme().success),
                Approval::Rejected => (tr("已拒绝"), cx.theme().danger),
            };
            right.push(chip(text, color, cx));
        }
        right
    }

    /// 运行命令：头一行是命令，点开看输出。
    fn render_shell(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let command = call.arg("command").to_string();
        let first = command.lines().next().unwrap_or_default().to_string();
        let output = model::command_output(call);
        let rejected = call
            .result
            .as_ref()
            .is_some_and(|r| r.approval() == Some(Approval::Rejected));
        let has_body = !rejected && (!output.is_empty() || command.lines().count() > 1);
        let open = has_body && self.is_open(key, false);
        let right = self.card_state(call, cx);
        let head = self.card_head(
            key,
            IconName::SquareTerminal,
            tr("运行"),
            &first,
            right,
            has_body.then_some(open),
            cx,
        );
        let description = call.arg("description").to_string();
        card(cx)
            .child(head)
            .when(open && command.lines().count() > 1, |el| {
                el.child(code_block(&command, cx))
            })
            .when(open && !output.is_empty(), |el| {
                el.child(output_block(&output, cx))
            })
            .when(open && !description.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(12.))
                        .py(px(6.))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(description.clone()),
                )
            })
            .into_any_element()
    }

    /// 改文件：头一行是文件和加减了几行，下面直接是对比。
    fn render_edit(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let path = match call.arg("file_path") {
            "" => call.arg("notebook_path"),
            path => path,
        };
        let path = short_path(path, &self.cwd());
        // 新建还是修改看结果里写的；还在写、拒绝了、出错了的看不出来，写文件的说「写入」
        let kind = call.result.as_ref().and_then(|r| r.detail["type"].as_str());
        let (icon, verb) = match kind {
            Some("create") => (IconName::FilePlus, tr("新建")),
            None if call.name == "Write" => (IconName::FilePlus, tr("写入")),
            _ => (IconName::Pencil, tr("修改")),
        };
        let hunks = model::edit_hunks(call).unwrap_or_default();
        let (plus, minus) = model::counts(&hunks);
        let error = call
            .result
            .as_ref()
            .filter(|r| r.error && r.approval() != Some(Approval::Rejected))
            .map(|r| r.text.clone());
        let rejected = call
            .result
            .as_ref()
            .is_some_and(|r| r.approval() == Some(Approval::Rejected));
        // 拒绝了的默认收着
        let open = self.is_open(key, !rejected);
        let mut right = Vec::new();
        if plus > 0 {
            right.push(count_text(format!("+{plus}"), cx.theme().success));
        }
        if minus > 0 {
            right.push(count_text(format!("−{minus}"), cx.theme().danger));
        }
        right.extend(self.card_state(call, cx));
        let head = self.card_head(key, icon, verb, &path, right, Some(open), cx);
        card(cx)
            .child(head)
            .when(open && !hunks.is_empty(), |el| {
                el.child(diff_view(&hunks, cx))
            })
            .when_some(error.filter(|_| open), |el, error| {
                el.child(output_block(&error, cx))
            })
            .into_any_element()
    }

    /// 计划（ExitPlanMode）：Markdown，默认展开。
    fn render_plan(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let open = self.is_open(key, true);
        let right = self.card_state(call, cx);
        let head = self.card_head(
            key,
            IconName::ListTodo,
            tr("计划"),
            "",
            right,
            Some(open),
            cx,
        );
        let plan = call.arg("plan").to_string();
        card(cx)
            .child(head)
            .when(open && !plan.is_empty(), |el| {
                el.child(div().px(px(12.)).py(px(8.)).child(render_markdown(
                    &format!("{key}-plan"),
                    plan,
                    cx,
                )))
            })
            .into_any_element()
    }

    /// 别的工具（子任务、MCP……）：一行，点开看参数和结果。
    fn render_generic(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let open = self.is_open(key, false);
        let (icon, verb) = match call.name.as_str() {
            "Task" | "Agent" => (IconName::Bot, tr("子任务").to_string()),
            "AskUserQuestion" => (IconName::MessageSquare, tr("提问").to_string()),
            name => (IconName::Wrench, tool_name(name)),
        };
        let right = self.card_state(call, cx);
        let head = self.card_head(key, icon, &verb, &tool_summary(call), right, Some(open), cx);
        let input = match &call.input {
            Value::Null => String::new(),
            value => serde_json::to_string_pretty(value).unwrap_or_default(),
        };
        let result = call
            .result
            .as_ref()
            .map(|r| r.text.clone())
            .filter(|text| !text.trim().is_empty());
        card(cx)
            .child(head)
            .when(open && !input.is_empty(), |el| {
                el.child(code_block(&input, cx))
            })
            .when_some(result.filter(|_| open), |el, text| {
                el.child(output_block(&text, cx))
            })
            .into_any_element()
    }

    fn render_note(
        &mut self,
        key: &str,
        tag: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        match tag {
            "interrupt" => h_flex()
                .gap(px(6.))
                .text_xs()
                .text_color(muted)
                .child(ui::icon_small(IconName::CircleStop))
                .child(tr("已中断"))
                .into_any_element(),
            "compact" => {
                let open = self.is_open(key, false);
                let toggle_key = key.to_string();
                v_flex()
                    .w_full()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("chat-compact-{key}")))
                            .w_full()
                            .gap(px(10.))
                            .text_xs()
                            .text_color(muted)
                            .cursor_pointer()
                            .child(div().flex_1().h(px(1.)).bg(border))
                            .child(tr("已压缩对话"))
                            .child(ui::icon_small(match open {
                                true => IconName::ChevronDown,
                                false => IconName::ChevronRight,
                            }))
                            .child(div().flex_1().h(px(1.)).bg(border))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.toggle(&toggle_key, cx)),
                            ),
                    )
                    .when(open && !text.is_empty(), |el| {
                        el.child(render_markdown(
                            &format!("{key}-compact"),
                            text.to_string(),
                            cx,
                        ))
                    })
                    .into_any_element()
            }
            "error" => h_flex()
                .gap(px(6.))
                .items_start()
                .text_size(px(13.))
                .text_color(danger)
                .child(ui::icon(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(text.to_string()))
                .into_any_element(),
            "output" => output_block(text, cx),
            tag => {
                let text = text.to_string();
                let line: String = match tag {
                    // 末尾 Claude Code 自己的「在 /config 里关掉」不要
                    "recap" => {
                        let text = text
                            .trim_end()
                            .trim_end_matches("(turn off recaps in /config)")
                            .trim_end();
                        tf!("回顾：{text}", text)
                    }
                    "task" => tf!("后台任务：{text}", text),
                    _ => text,
                };
                div()
                    .text_size(px(13.))
                    .text_color(muted)
                    .child(line)
                    .into_any_element()
            }
        }
    }

    // ---------- 现算的 ----------

    fn render_pending(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(pending) = &self.pending else {
            return div().into_any_element();
        };
        let (text, images, queued) = (pending.text.clone(), pending.images.clone(), pending.queued);
        let muted = cx.theme().muted_foreground;
        let border = cx.theme().border;
        v_flex()
            .w_full()
            .items_end()
            .gap(px(4.))
            .child(
                // 要占满宽：气泡的最大宽度按它算，不然字一个一个地折行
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
                    .when(!text.is_empty(), |el| el.child(bubble(&text, cx))),
            )
            .child(div().text_xs().text_color(muted).child(match queued {
                true => tr("已加入队列，将在 Claude Code 完成当前一轮后发送"),
                false => tr("正在发送…"),
            }))
            .into_any_element()
    }

    fn render_working(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let primary = cx.theme().primary;
        let secs = match &self.screen.spinner {
            Some(spinner) => spinner.secs,
            None => self.busy_since.map_or(0, |at| at.elapsed().as_secs()),
        };
        let mut text = tf!("正在处理 · {n} 秒", n = secs.to_string()).to_string();
        if let Some(tokens) = self.screen.spinner.and_then(|s| s.tokens) {
            let tokens = match tokens {
                0..=999 => tokens.to_string(),
                _ => format!("{:.1}k", tokens as f64 / 1000.),
            };
            text.push_str(&format!(" · ↓ {tokens} tokens"));
        }
        h_flex()
            .gap(px(8.))
            .h(px(24.))
            .text_size(px(12.5))
            .text_color(primary)
            .child(Busy::new().xsmall().color(primary))
            .child(text)
            .into_any_element()
    }

    /// 等确认：问的是什么、要做的事，下面是终端里的那几个选项。
    fn render_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.screen.prompt.clone() else {
            return div().into_any_element();
        };
        let call = self.confirm_call.clone();
        let theme = cx.theme();
        let (warning, muted, bg, border, primary) = (
            theme.warning,
            theme.muted_foreground,
            theme.background,
            theme.border,
            theme.primary,
        );
        let cwd = self.cwd();
        let title = confirm_title(call.as_ref(), &prompt, &cwd);
        // 要做的事：命令、对比、网址
        let what: Option<AnyElement> = call.as_ref().and_then(|call| match call.name.as_str() {
            "Bash" | "PowerShell" => Some(
                div()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .font_family(fonts::mono())
                    .text_size(px(13.))
                    .whitespace_normal()
                    .child(call.arg("command").to_string())
                    .into_any_element(),
            ),
            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => model::edit_hunks(call)
                .filter(|hunks| !hunks.is_empty())
                .map(|hunks| {
                    div()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(border)
                        .bg(bg)
                        .child(diff_view(&hunks, cx))
                        .into_any_element()
                }),
            "WebFetch" => Some(
                div()
                    .font_family(fonts::mono())
                    .text_size(px(13.))
                    .child(call.arg("url").to_string())
                    .into_any_element(),
            ),
            _ => {
                let summary = tool_summary(call);
                (!summary.is_empty()).then(|| {
                    div()
                        .text_size(px(13.))
                        .child(format!("{} · {summary}", tool_name(&call.name)))
                        .into_any_element()
                })
            }
        });
        let why = call
            .as_ref()
            .map(|call| call.arg("description").to_string())
            .filter(|text| !text.is_empty());
        let buttons = prompt.options.iter().map(|option| {
            let key = option.key;
            let label = option_label(&option.label);
            let original = option.label.clone();
            let first = key == 1;
            let fg = if first {
                white()
            } else {
                cx.theme().foreground
            };
            h_flex()
                .id(("chat-option", key as usize))
                .h(px(30.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(ui::RADIUS))
                .text_size(px(13.))
                .cursor_pointer()
                .text_color(fg)
                .when(first, |el| {
                    el.bg(primary).hover(|s| s.bg(primary.opacity(0.9)))
                })
                .when(!first, |el| {
                    el.border_1()
                        .border_color(border)
                        .bg(bg)
                        .hover(|s| s.bg(cx.theme().list_hover))
                })
                .child(label)
                .child(
                    div()
                        .px(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(match first {
                            true => white().opacity(0.45),
                            false => border,
                        })
                        .font_family(fonts::mono())
                        .text_size(px(11.))
                        .text_color(match first {
                            true => white().opacity(0.85),
                            false => muted,
                        })
                        .child(key.to_string()),
                )
                .tooltip(move |window, cx| ui::tip(original.clone(), window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.choose(key, cx)))
        });
        let amend = self.amend.as_ref().map(|(input, _)| {
            h_flex()
                .gap(px(8.))
                .child(div().flex_1().child(Input::new(input).small()))
                .child(
                    Button::new("chat-amend-send")
                        .small()
                        .label(tr("拒绝并发送"))
                        .on_click(cx.listener(|this, _, window, cx| this.send_amend(window, cx))),
                )
        });
        let link = |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .text_color(primary)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(text)
        };
        let alt = h_flex()
            .gap(px(12.))
            .flex_wrap()
            .text_xs()
            .text_color(muted)
            .when(self.amend.is_none(), |el| {
                el.child(
                    link("chat-amend", tr("拒绝并说明…"))
                        .on_click(cx.listener(|this, _, window, cx| this.start_amend(window, cx))),
                )
            })
            .child(tr("也可以在终端中回答"))
            .child(
                link("chat-to-terminal", tr("切换到终端"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::ShowTerminal))),
            );
        let _ = window;
        v_flex()
            .w_full()
            .gap(px(8.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(warning.opacity(0.6))
            .bg(warning.opacity(0.07))
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(ui::icon(IconName::ShieldAlert).text_color(warning))
                    .child(div().flex_1().min_w_0().child(title))
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(muted)
                            .child(tr("Claude Code 正在等待")),
                    ),
            )
            .children(what)
            .children(why.map(|why| div().text_size(px(12.5)).text_color(muted).child(why)))
            .child(h_flex().gap(px(8.)).flex_wrap().children(buttons))
            .children(amend)
            .child(alt)
            .into_any_element()
    }

    fn render_banner(&mut self, banner: Banner, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.secondary);
        let (icon, text, button): (Option<IconName>, SharedString, bool) = match banner {
            Banner::Loading => (None, tr("正在读取会话记录…").into(), false),
            Banner::NoSession => (
                Some(IconName::SquareTerminal),
                tr("终端中未运行 Claude Code。如果终端中正在询问是否信任此目录，请切换到终端回答。")
                    .into(),
                true,
            ),
            Banner::Empty => (
                Some(IconName::MessageSquare),
                tr("暂无消息。发送第一条消息后，对话显示在此处。").into(),
                false,
            ),
            Banner::Menu => (
                Some(IconName::SquareTerminal),
                tr("终端中有需要操作的界面（例如选择菜单），请切换到终端操作。").into(),
                true,
            ),
            Banner::Ended => (
                Some(IconName::CircleAlert),
                self.ended.clone().unwrap_or_default(),
                true,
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
            .text_size(px(13.))
            .text_color(muted)
            .child(match icon {
                Some(icon) => ui::icon(icon).into_any_element(),
                None => Busy::new().xsmall().color(muted).into_any_element(),
            })
            .child(div().flex_1().min_w_0().child(text))
            .when(button, |el| {
                el.child(
                    Button::new("chat-banner-terminal")
                        .small()
                        .icon(ui::icon(IconName::SquareTerminal))
                        .label(tr("切换到终端"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::ShowTerminal))),
                )
            })
            .into_any_element()
    }

    // ---------- 输入框 ----------

    fn render_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, bg, muted, primary, fg, panel, warning) = (
            theme.input,
            theme.background,
            theme.muted_foreground,
            theme.primary,
            theme.foreground,
            theme.secondary,
            theme.warning,
        );
        let blocked = self.blocked();
        let has = self.has_draft(cx);
        let busy = self.chat.status == "busy";
        let stop = busy && !has && self.chat.session.is_some();
        let can_send = has && blocked.is_none();
        let focused = self.input.focus_handle(cx).is_focused(window);
        let view = cx.entity().downgrade();
        let drafts: Vec<(SharedString, Option<ImageSource>)> = self
            .drafts
            .read(cx)
            .0
            .iter()
            .map(|draft| (draft.name.clone(), draft.preview.clone()))
            .collect();
        let drafts: Vec<AnyElement> = drafts
            .into_iter()
            .enumerate()
            .map(|(at, (name, preview))| {
                let remove = div()
                    .id(("chat-draft-remove", at))
                    .absolute()
                    .top(px(-6.))
                    .right(px(-6.))
                    .size(px(18.))
                    .rounded_full()
                    .bg(fg)
                    .text_color(bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .child(Icon::new(IconName::X).size(px(10.)))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_draft(at, cx)));
                let body = match preview {
                    Some(source) => div()
                        .size(px(56.))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(border)
                        .child(img(source).size_full().object_fit(ObjectFit::Cover))
                        .into_any_element(),
                    None => h_flex()
                        .h(px(56.))
                        .max_w(px(220.))
                        .px(px(10.))
                        .gap(px(6.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(border)
                        .text_xs()
                        .child(ui::icon(IconName::FileText).text_color(muted))
                        .child(ui::clipped(("chat-draft-name", at), name).flex_1())
                        .into_any_element(),
                };
                div()
                    .relative()
                    .flex_none()
                    .child(body)
                    .child(remove)
                    .into_any_element()
            })
            .collect();
        let textarea = Textarea::new(&self.input)
            .appearance(false)
            .bordered(false)
            .w_full()
            .px(px(12.))
            .pt(px(10.))
            .pb(px(2.))
            .text_size(px(14.))
            .on_paste(move |item, _, cx| {
                view.update(cx, |this, cx| this.paste(item, cx))
                    .unwrap_or(false)
            });
        let hint: SharedString = match &blocked {
            Some(why) if has => why.clone(),
            _ => tr("输入 / 使用 Claude Code 命令").into(),
        };
        let chip_el = |text: String| {
            div()
                .h(px(22.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .text_xs()
                .text_color(muted)
                .whitespace_nowrap()
                .child(text)
        };
        let model =
            (!self.chat.model.is_empty()).then(|| chip_el(model::model_label(&self.chat.model)));
        let mode = (!self.chat.mode.is_empty()).then(|| chip_el(mode_label(&self.chat.mode)));
        let send = match stop {
            true => div()
                .id("chat-stop")
                .size(px(30.))
                .flex_none()
                .rounded(px(8.))
                .bg(fg)
                .text_color(bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(Icon::new(IconName::Square).size(px(13.)))
                .tooltip(|window, cx| ui::tip(tr("停止（向终端发送 Esc）"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            false => div()
                .id("chat-send")
                .size(px(30.))
                .flex_none()
                .rounded(px(8.))
                .bg(primary)
                .text_color(white())
                .flex()
                .items_center()
                .justify_center()
                .when(!can_send, |el| el.opacity(0.4))
                .when(can_send, |el| el.cursor_pointer())
                .child(Icon::new(IconName::ArrowUp).size(px(16.)))
                .tooltip(|window, cx| ui::tip(tr("发送（Enter）"), window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
        };
        let notice = self.notice.clone().map(|text| {
            h_flex()
                .gap(px(6.))
                .pb(px(6.))
                .text_xs()
                .text_color(warning)
                .child(ui::icon_small(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(text))
                .child(
                    Button::new("chat-notice-close")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::X))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        })),
                )
        });
        div()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(px(24.))
            .pb(px(12.))
            .child(
                v_flex().w_full().max_w(px(COLUMN)).children(notice).child(
                    v_flex()
                        .w_full()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(if focused { primary } else { border })
                        .bg(if blocked.is_some() && !has {
                            panel.opacity(0.4)
                        } else {
                            bg
                        })
                        .when(!drafts.is_empty(), |el| {
                            el.child(
                                h_flex()
                                    .gap(px(8.))
                                    .flex_wrap()
                                    .px(px(12.))
                                    .pt(px(10.))
                                    .children(drafts),
                            )
                        })
                        .child(textarea)
                        .child(
                            h_flex()
                                .gap(px(4.))
                                .px(px(8.))
                                .pt(px(2.))
                                .pb(px(8.))
                                .child(
                                    Button::new("chat-attach")
                                        .ghost()
                                        .small()
                                        .icon(ui::icon(IconName::Paperclip))
                                        .tooltip(tr("添加图片或文件（也可拖放，或按 Ctrl+V 粘贴）"))
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.pick_files(cx)),
                                        ),
                                )
                                .child(
                                    ui::clipped("chat-hint", hint)
                                        .flex_1()
                                        .ml(px(4.))
                                        .text_xs()
                                        .text_color(muted),
                                )
                                .children(model)
                                .children(mode)
                                .child(div().w(px(2.)))
                                .child(send),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_zoom(&self, image: Arc<Image>, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("chat-zoom")
            .absolute()
            .inset_0()
            .bg(black().opacity(0.72))
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.zoom = None;
                cx.notify();
            }))
            .child(
                img(image)
                    .max_w_full()
                    .max_h_full()
                    .object_fit(ObjectFit::ScaleDown),
            )
            .into_any_element()
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 「拒绝并说明」的输入框收起了，光标原来在它里面：回到下面的输入框
        if let Some(amend) = self.refocus.take()
            && amend.is_focused(window)
        {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
        let bg = cx.theme().background;
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
        )
        .size_full()
        .pb(px(16.));
        let composer = self.render_composer(window, cx);
        let zoom = self.zoom.clone().map(|image| self.render_zoom(image, cx));
        v_flex()
            .id("chat-view")
            .size_full()
            .relative()
            .bg(bg)
            .track_focus(&self.focus)
            // 点在空白处、确认框的选项、停止按钮这类不拿焦点的地方：按下时就把焦点给输入框（里面的
            // 输入框、按钮先处理，拿了焦点或不让拿的都已 prevent_default）。不能只靠根节点拿到焦点
            // 以后 on_focus 再转：窗口不在前台时没有焦点事件，要等两帧，其间打的字也会丢
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !window.default_prevented() {
                        window.prevent_default();
                        this.focus_input(window, cx);
                    }
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx)
            }))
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
            .child(composer)
            .children(zoom)
    }
}

/// 确认框的标题：按要做的事说；看不出是什么事时用终端里的问话（几句常见的译成中文）。
fn confirm_title(call: Option<&Call>, prompt: &Prompt, cwd: &str) -> String {
    if let Some(call) = call {
        let path = short_path(
            match call.arg("file_path") {
                "" => call.arg("notebook_path"),
                path => path,
            },
            cwd,
        );
        match call.name.as_str() {
            "Bash" | "PowerShell" => return tr("允许运行以下命令？").into(),
            "Write" => return tf!("允许新建 {path}？", path),
            "Edit" | "MultiEdit" | "NotebookEdit" => return tf!("允许修改 {path}？", path),
            "WebFetch" => return tr("允许访问以下网址？").into(),
            "ExitPlanMode" => return tr("执行此计划？").into(),
            _ => {}
        }
    }
    match prompt.question.as_str() {
        "Do you want to proceed?" => tr("是否继续？").into(),
        "Would you like to proceed?" => tr("是否继续？").into(),
        question => question.to_string(),
    }
}

/// 用户消息的气泡（字里的换行照原样）。
fn bubble(text: &str, cx: &App) -> Div {
    div()
        .max_w(relative(0.8))
        .px(px(12.))
        .py(px(8.))
        .rounded_tl(px(14.))
        .rounded_tr(px(14.))
        .rounded_bl(px(14.))
        .rounded_br(px(4.))
        .bg(cx.theme().secondary)
        .text_size(px(14.))
        .line_height(relative(1.65))
        .whitespace_normal()
        .child(text.to_string())
}

fn render_markdown(key: &str, text: String, cx: &App) -> AnyElement {
    let _ = cx;
    TextView::markdown(SharedString::from(format!("chat-md-{key}")), text)
        .selectable(true)
        .w_full()
        .text_size(px(14.))
        .on_link_click(|url, _, window, cx| {
            let lower = url.trim().to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                crate::shell::report(crate::shell::open_link(url), window, cx);
            }
        })
        .into_any_element()
}

/// 斜杠命令、`!` 命令：靠右一小块（前面就是 `/`、`!`，不另加图标），下面是输出。
fn render_command(name: &str, args: &str, output: &[String], cx: &App) -> AnyElement {
    let line = match name {
        "!" => format!("! {args}"),
        _ if args.is_empty() => name.to_string(),
        _ => format!("{name} {args}"),
    };
    v_flex()
        .w_full()
        .items_end()
        .gap(px(4.))
        .child(
            div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(cx.theme().secondary)
                .text_size(px(13.))
                .font_family(fonts::mono())
                .child(line),
        )
        .when(!output.is_empty(), |el| {
            el.child(div().w_full().child(output_block(&output.join("\n"), cx)))
        })
        .into_any_element()
}

fn render_todos(call: &Call, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, primary) = (theme.muted_foreground, theme.success, theme.primary);
    let todos = call.input["todos"].as_array().cloned().unwrap_or_default();
    v_flex()
        .w_full()
        .gap(px(2.))
        .text_size(px(13.))
        .child(
            h_flex()
                .gap(px(8.))
                .text_color(muted)
                .child(ui::icon(IconName::ListTodo))
                .child(tr("待办")),
        )
        .children(todos.iter().map(|todo| {
            let status = todo["status"].as_str().unwrap_or_default();
            let text = todo["content"].as_str().unwrap_or_default().to_string();
            let (icon, color) = match status {
                "completed" => (IconName::CircleCheck, success),
                "in_progress" => (IconName::CircleDashed, primary),
                _ => (IconName::Circle, muted),
            };
            h_flex()
                .gap(px(8.))
                .pl(px(2.))
                .child(ui::icon(icon).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(status == "completed", |el| {
                            el.text_color(muted).line_through()
                        })
                        .child(text),
                )
        }))
        .into_any_element()
}

/// 卡片的外框。
fn card(cx: &App) -> Div {
    v_flex()
        .w_full()
        .rounded(px(8.))
        .overflow_hidden()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// 小牌子（已允许、出错……）。
fn chip(text: &str, color: Hsla, _: &App) -> AnyElement {
    div()
        .px(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(color.opacity(0.5))
        .text_size(px(11.5))
        .text_color(color)
        .whitespace_nowrap()
        .child(text.to_string())
        .into_any_element()
}

fn count_text(text: String, color: Hsla) -> AnyElement {
    div()
        .font_family(fonts::mono())
        .text_xs()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// 等宽的一段（多行的命令、参数）。
fn code_block(text: &str, cx: &App) -> AnyElement {
    let (shown, cut) = head_lines(text, MAX_LINES);
    div()
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .font_family(fonts::mono())
        .text_size(px(12.5))
        .line_height(relative(1.55))
        .whitespace_normal()
        .child(shown)
        .when(cut > 0, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tf!("还有 {n} 行未显示", n = cut.to_string())),
            )
        })
        .into_any_element()
}

/// 命令的输出、工具的结果：等宽，只留最后几行（命令的输出要紧的多在后面）。
fn output_block(text: &str, cx: &App) -> AnyElement {
    let lines: Vec<&str> = text.lines().collect();
    let cut = lines.len().saturating_sub(MAX_LINES);
    let shown = lines[cut..].join("\n");
    let theme = cx.theme();
    div()
        .w_full()
        .px(px(12.))
        .py(px(8.))
        .bg(theme.secondary.opacity(0.5))
        .font_family(fonts::mono())
        .text_size(px(12.5))
        .line_height(relative(1.55))
        .whitespace_normal()
        .when(cut > 0, |el| {
            el.child(
                div()
                    .text_xs()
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
fn diff_view(hunks: &[Hunk], cx: &App) -> AnyElement {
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
                    .text_xs()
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
                    .text_size(px(11.5))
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
        .text_size(px(12.5))
        .line_height(px(19.))
        .children(rows)
        .when(total > shown, |el| {
            el.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .text_xs()
                    .text_color(muted)
                    .child(tf!("还有 {n} 行未显示", n = (total - shown).to_string())),
            )
        })
        .into_any_element()
}
