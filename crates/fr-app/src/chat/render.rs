//! 对话视图的画法（`docs/design/chat-view/` 第五版，照 T3 Code）：一栏居中、最宽 736，正文 15 px；用户的
//! 消息靠右放在气泡里。结束了的一轮，过程（工具调用、中间说的话）折成一行「用时 …」，下面是最后的
//! 回答、复制和这一轮改了的文件（一张卡片）；进行中的一轮里，连着的几次工具调用只露最新的一步。
//! 工具调用是没有边框的一行，点开看细节（对比的配色和 Git 页一样）。
//!
//! 输入框是一张圆角卡片：底下回形针，右边模式（不是默认时才有）、模型和思考深度的按钮（点开发
//! `/model`、`/effort`，模式按 Shift+Tab 换）、圆形的发送键。等确认时要做的事放在卡片最上面，右下角
//! 「批准」「拒绝」「⋯」，写上原因再发送就是拒绝。终端里开着面板（`/usage` 这类）时面板原样放在输入框
//! 上方，按键都发给它。

use std::rc::Rc;
use std::sync::Arc;

use fr_core::chat::ChatImage;
use fr_core::i18n::{tr, tr_key, trc};
use fr_core::term_text::Prompt;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner as Busy;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use super::model::{self, Call, End, Hunk, Row};
use super::{
    Banner, ChatEvent, ChatView, HINT_CLOSED, Hint, ListRow, Role, derived_key, prompt_id,
};
use crate::{fonts, presets, ui};

/// 一栏最宽（第五版 `.col` 784 减去两边的 24）
const COLUMN: f32 = 736.;
/// 终端面板最多照搬最下面这么多行，最高这么高（再多在面板里滚）
const PANEL_LINES: usize = 18;
const PANEL_HIGH: f32 = 300.;
/// 缩略图最高、最宽
const THUMB_HIGH: f32 = 190.;
const THUMB_WIDE: f32 = 360.;
/// 对比、命令输出最多显示这么多行
const MAX_LINES: usize = 80;
/// 确认框里要做的事（命令、对比）最高这么高，再多在框里滚
const CONFIRM_WHAT_HIGH: f32 = 220.;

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
        "default" => tr("每次询问").into(),
        "acceptEdits" => tr("自动接受修改").into(),
        "plan" => tr("规划").into(),
        "auto" => tr("自动").into(),
        "bypassPermissions" => tr("跳过所有确认").into(),
        "dontAsk" => tr("不询问").into(),
        other => other.to_string(),
    }
}

/// 确认框的选项译成中文；认不出的原样（悬停看原文）。
fn option_label(label: &str) -> String {
    // 2.1.334 起写成弯引号（don’t）
    let lower = label.to_lowercase().replace('’', "'");
    let pick = if lower == "yes" {
        tr("允许")
    } else if lower.starts_with("yes, and switch to auto mode") {
        tr("允许并启用自动模式")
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
        // 持久授权：范围（目录、命令前缀）要在按钮上看得到
        return match persistent_scope(label) {
            Some(Scope::Dir(dir)) => tf!("允许，且始终允许访问 {dir}", dir = middle_cut(&dir, 40)),
            Some(Scope::Command(command)) => {
                tf!(
                    "允许，且不再询问：{command}",
                    command = middle_cut(&command, 40)
                )
            }
            None => tr("允许，且不再询问").to_string(),
        };
    } else if lower == "no" || lower.starts_with("no, and tell claude") {
        tr("拒绝")
    } else if lower.starts_with("no, keep planning") {
        tr("拒绝，继续规划")
    } else {
        return label.to_string();
    };
    pick.to_string()
}

/// 永久授权的范围。
enum Scope {
    Dir(String),
    Command(String),
}

/// 从「Yes, and always allow access to <目录> from this project」「Yes, and don't ask again for: <命令>」
/// 这类选项里取出范围；认不出是 None。
fn persistent_scope(label: &str) -> Option<Scope> {
    let label = label.replace('’', "'");
    let lower = label.to_lowercase();
    // 小写化不改变 ASCII 前缀的字节长度，范围部分取原文
    let after = |marker: &str| {
        let at = lower.find(marker)? + marker.len();
        label.get(at..).map(|rest| rest.trim().to_string())
    };
    if let Some(rest) = after("always allow access to ") {
        let rest_lower = rest.to_lowercase();
        let dir = match rest_lower.rfind(" from this project") {
            Some(end) => rest.get(..end).unwrap_or(&rest).trim().to_string(),
            None => rest,
        };
        return (!dir.is_empty()).then_some(Scope::Dir(dir));
    }
    let command = after("ask again for:").or_else(|| after("ask again for "))?;
    (!command.is_empty()).then_some(Scope::Command(command))
}

/// 太长的把中间换成「…」，留下开头和结尾。
fn middle_cut(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head = max / 3;
    let tail = max - head - 1;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

/// 路径在工作目录下面的只写相对的。
fn short_path(path: &str, cwd: &str) -> String {
    let cwd = cwd.trim_end_matches(['/', '\\']);
    // get 按字符边界取，路径里有多字节字符时不 panic
    if !cwd.is_empty()
        && let (Some(head), Some(rest)) = (path.get(..cwd.len()), path.get(cwd.len()..))
        && head.eq_ignore_ascii_case(cwd)
        && rest.starts_with(['/', '\\'])
    {
        return rest[1..].to_string();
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
fn reads_summary<'a>(calls: impl IntoIterator<Item = &'a Call>) -> String {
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

/// 进行中的一轮里已经做完的一段怎么说：「读取 2 个文件，修改 1 个文件，运行 2 条命令」。
fn run_summary(rows: &[&Row]) -> String {
    let mut reads: Vec<&Call> = Vec::new();
    let mut edited: Vec<&str> = Vec::new();
    let (mut commands, mut others) = (0, 0);
    for row in rows {
        for call in row.calls() {
            match call.name.as_str() {
                _ if matches!(row, Row::Reads { .. }) => reads.push(call),
                name if model::EDITS.contains(&name) => {
                    if !edited.contains(&call.path()) {
                        edited.push(call.path());
                    }
                }
                "Bash" | "PowerShell" => commands += 1,
                _ => others += 1,
            }
        }
    }
    let mut parts: Vec<String> = Vec::new();
    if !reads.is_empty() {
        parts.push(reads_summary(reads));
    }
    if !edited.is_empty() {
        parts.push(tf!("修改 {n} 个文件", n = edited.len().to_string()));
    }
    if commands > 0 {
        parts.push(tf!("运行 {n} 条命令", n = commands.to_string()));
    }
    if others > 0 {
        parts.push(tf!("调用工具 {n} 次", n = others.to_string()));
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

/// 通用的工具上写的参数：挑一个最能说明的。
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

/// 一次工具调用对着什么（等确认的那一行写的）。
fn call_target(call: &Call, cwd: &str) -> String {
    match call.name.as_str() {
        "Bash" | "PowerShell" => call
            .arg("command")
            .lines()
            .next()
            .unwrap_or_default()
            .to_string(),
        "WebFetch" => call.arg("url").to_string(),
        name if model::EDITS.contains(&name) => short_path(call.path(), cwd),
        "Read" | "NotebookRead" | "Glob" | "Grep" | "LS" | "WebSearch" | "ToolSearch" => {
            read_target(call, cwd).2
        }
        name => match tool_summary(call) {
            summary if summary.is_empty() => tool_name(name),
            summary => summary,
        },
    }
}

/// 对着的是一个路径的工具（读、改文件，列目录）：一行里放不下时省略路径的开头。
fn is_path_tool(name: &str) -> bool {
    matches!(name, "Read" | "NotebookRead" | "LS") || model::EDITS.contains(&name)
}

/// 改文件的一次：图标、做的事。新建还是修改看结果里写的；还在写、拒绝了、出错了的看不出来，写文件的
/// 说「写入」。
fn edit_verb(call: &Call) -> (IconName, &'static str) {
    match call.result.as_ref().and_then(|r| r.detail["type"].as_str()) {
        Some("create") => (IconName::FilePlus, tr("新建")),
        None if call.name == "Write" => (IconName::FilePlus, tr("写入")),
        _ => (IconName::Pencil, tr("修改")),
    }
}

/// 行尾的牌子：拒绝了、出错了。
fn call_chip(call: &Call) -> Option<SharedString> {
    let result = call.result.as_ref()?;
    if call.rejected() {
        return Some(tr("已拒绝").into());
    }
    result.error.then(|| tr("出错").into())
}

/// 出错时给模型看的话（拒绝的不算）。
fn error_text(call: &Call) -> Option<String> {
    call.result
        .as_ref()
        .filter(|result| result.error && !call.rejected())
        .map(|result| result.text.clone())
}

/// 结束了的一轮折起来的那一行怎么写：「用时 1 分 12 秒 · 2 步」「已中断 · 3 步」。
fn fold_label(end: End, steps: usize) -> String {
    let state: Option<String> = match end {
        End::Done(Some(ms)) => Some(tf!("用时 {time}", time = model::duration_label(ms))),
        End::Interrupted => Some(tr("已中断").into()),
        End::Rejected => Some(tr("已拒绝").into()),
        End::Done(None) | End::Running => None,
    };
    // 第五版只写用时（中断、拒绝写状态）；读不出用时才写几步
    state.unwrap_or_else(|| match steps {
        0 => String::new(),
        n => tf!("{n} 步", n = n.to_string()),
    })
}

/// 缩到框里的大小（不放大）。
fn fit(width: u32, height: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max_w / w).min(max_h / h).min(1.);
    ((w * scale).max(24.), (h * scale).max(24.))
}

/// 过程里一步的一行：图标、做的事、对着什么，右边是加减了几行、小字、牌子。
struct Line {
    icon: IconName,
    /// 正在跑：图标换成转圈
    busy: bool,
    /// 在等确认：图标和字用提醒的颜色
    waiting: bool,
    verb: SharedString,
    target: String,
    /// 对着的是路径、命令：等宽字
    mono: bool,
    /// 对着的是路径：放不下时省略开头，露出文件名
    path: bool,
    added: usize,
    removed: usize,
    /// 右边的小字：读了几行、用时、几步
    note: String,
    /// 拒绝了、出错了
    chip: Option<SharedString>,
}

impl Line {
    fn new(icon: IconName, verb: impl Into<SharedString>, target: impl Into<String>) -> Self {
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

impl ChatView {
    /// 列表里的第 `ix` 行。
    pub(super) fn render_row(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let top = self.top_space(ix, row);
        let body = match row {
            ListRow::Head => self.render_head(cx),
            ListRow::Older => self.render_older(cx),
            ListRow::Item { at, .. } => self.render_item(at, cx),
            ListRow::Fold(t) => self.render_fold(t, cx),
            ListRow::Run(r) => self.render_run(r, cx),
            ListRow::Copy(t) => self.render_copy(t, cx),
            ListRow::Changes(t) => self.render_changes(t, cx),
            ListRow::Pending => self.render_pending(cx),
            ListRow::Working => self.render_working(cx),
            ListRow::Banner(banner) => self.render_banner(banner, cx),
        };
        let body = match row {
            // 点开的过程：缩进，左边一道竖线（上面空的也在竖线里，几行连成一道）
            ListRow::Item {
                role: Role::Inner, ..
            } => div()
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
        let before = ix.checked_sub(1).and_then(|at| self.rows.get(at).copied());
        let text = |at: usize| {
            matches!(
                self.chat.shown().get(at).map(|item| &item.row),
                Some(Row::Text { .. } | Row::Note { .. })
            )
        };
        let after_fold = matches!(before, Some(ListRow::Fold(_)));
        let after_steps = matches!(
            before,
            Some(ListRow::Item {
                role: Role::Inner,
                ..
            })
        );
        // 照第五版：气泡下面空 22，折叠行下面 16，点开的过程下面 14，改动卡片上面 6
        let space: f32 = match row {
            ListRow::Head | ListRow::Older | ListRow::Banner(_) => 14.,
            ListRow::Item { at, role } => match role {
                Role::Head if matches!(before, Some(ListRow::Head)) => 6.,
                Role::Head => 24.,
                Role::Plain => 20.,
                Role::Inner if after_fold => 8.,
                Role::Step | Role::Inner if text(at) => 6.,
                Role::Step => 2.,
                Role::Inner => 0.,
                Role::Answer if after_fold => 16.,
                Role::Answer if after_steps => 14.,
                Role::Answer => 8.,
            },
            ListRow::Fold(_) => 22.,
            ListRow::Run(_) | ListRow::Copy(_) => 2.,
            ListRow::Changes(_) => 6.,
            ListRow::Pending => 20.,
            ListRow::Working => 10.,
        };
        // 紧挨着用户消息的，和气泡隔开一点
        match before {
            Some(ListRow::Item {
                role: Role::Head, ..
            }) => space.max(10.),
            _ => space,
        }
    }

    // ---------- 最上面 ----------

    fn render_head(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // 第五版对话上面什么都不写（模型、模式在输入框上）；试验功能的提示关掉以前留着
        if HINT_CLOSED.load(std::sync::atomic::Ordering::Relaxed) {
            return div().into_any_element();
        }
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        h_flex()
            .w_full()
            .gap_2()
            .pl(px(12.))
            .pr(px(6.))
            .py(px(4.))
            .rounded(px(12.))
            .border_1()
            .border_color(border)
            .bg(ui::tones(cx).card)
            .text_size(fonts::chat_px(12.5))
            .text_color(muted)
            .child(claude_icon(13., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(tr("试验功能。与终端共用 Claude Code 会话。")),
            )
            .child(
                Button::new("chat-hint-close")
                    .ghost()
                    .xsmall()
                    .icon(ui::icon_small(IconName::X))
                    .tooltip(tr("关闭"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_hint(cx))),
            )
            .into_any_element()
    }

    /// 打开时只读了最近一段：点了整份重读（[`ChatView::load_all`]）。
    fn render_older(&mut self, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .w_full()
            .justify_center()
            .child(
                Button::new("chat-older")
                    .ghost()
                    .small()
                    .icon(ui::icon_small(IconName::ChevronUp))
                    .label(tr("显示更早的对话"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_all(cx))),
            )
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
            Row::Text { text } => render_markdown(&key, text, self.terminal.downgrade()),
            Row::Reads { calls } => self.render_reads(&key, &calls, cx),
            Row::Edits { calls } => self.render_edits(&key, &calls, cx),
            Row::Tool { call } => self.render_tool(&key, &call, cx),
            Row::Command { name, args, output } => render_command(&name, &args, &output, cx),
            Row::Note { tag, text } => self.render_note(&key, &tag, &text, cx),
            // 算在折叠行里（见 `model::blocks`），不单独画
            Row::Turn { .. } => div().into_any_element(),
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

    fn cwd(&self) -> String {
        self.chat
            .session
            .as_ref()
            .map(|s| s.cwd.clone())
            .unwrap_or_default()
    }

    // ---------- 过程里的一步 ----------

    /// 这几次调用里在等确认的那一次。
    fn waiting<'a>(&self, calls: &'a [Call]) -> Option<&'a Call> {
        let id = &self.confirm_call.as_ref()?.id;
        calls.iter().find(|call| call.id == *id)
    }

    /// 还没有结果、Claude Code 正在干活：这次调用正在跑。
    fn running(&self, call: &Call) -> bool {
        call.result.is_none() && self.chat.status == "busy"
    }

    fn waiting_line(&self, call: &Call) -> Line {
        Line {
            waiting: true,
            path: is_path_tool(&call.name),
            ..Line::new(
                IconName::ShieldAlert,
                tr("等待确认"),
                call_target(call, &self.cwd()),
            )
        }
    }

    fn reads_line(&self, calls: &[Call]) -> Line {
        if let Some(call) = self.waiting(calls) {
            return self.waiting_line(call);
        }
        match calls {
            [one] => {
                let (icon, verb, target) = read_target(one, &self.cwd());
                Line {
                    path: is_path_tool(&one.name),
                    busy: self.running(one),
                    note: read_note(one),
                    ..Line::new(icon, verb, target)
                }
            }
            _ => Line {
                mono: false,
                busy: calls.iter().any(|call| self.running(call)),
                ..Line::new(IconName::Search, "", reads_summary(calls))
            },
        }
    }

    fn edits_line(&self, calls: &[Call]) -> Line {
        if let Some(call) = self.waiting(calls) {
            return self.waiting_line(call);
        }
        let (added, removed) = calls
            .iter()
            .filter_map(model::edit_hunks)
            .map(|hunks| model::counts(&hunks))
            .fold((0, 0), |(a, r), (x, y)| (a + x, r + y));
        let busy = calls.iter().any(|call| self.running(call));
        let chip = calls.iter().find_map(call_chip);
        match calls {
            [one] => {
                let (icon, verb) = edit_verb(one);
                Line {
                    added,
                    removed,
                    busy,
                    chip,
                    path: true,
                    ..Line::new(icon, verb, short_path(one.path(), &self.cwd()))
                }
            }
            _ => {
                let mut paths: Vec<&str> = calls.iter().map(Call::path).collect();
                paths.sort_unstable();
                paths.dedup();
                Line {
                    added,
                    removed,
                    busy,
                    chip,
                    mono: false,
                    ..Line::new(
                        IconName::Pencil,
                        "",
                        tf!("修改 {n} 个文件", n = paths.len().to_string()),
                    )
                }
            }
        }
    }

    fn tool_line(&self, call: &Call) -> Line {
        if self.waiting(std::slice::from_ref(call)).is_some() {
            return self.waiting_line(call);
        }
        let busy = self.running(call);
        let chip = call_chip(call);
        match call.name.as_str() {
            "Bash" | "PowerShell" => {
                let first = call.arg("command").lines().next().unwrap_or_default();
                // 用时：调用和结果都是主机上 Claude Code 记的时间
                let note = call
                    .took()
                    .filter(|_| chip.is_none())
                    .map(model::duration_label)
                    .unwrap_or_default();
                let verb = match busy {
                    true => tr("正在运行"),
                    false => tr("运行"),
                };
                Line {
                    busy,
                    chip,
                    note,
                    ..Line::new(IconName::SquareTerminal, verb, first)
                }
            }
            "TodoWrite" => {
                let todos = call.input["todos"].as_array();
                let todos = todos.map(Vec::as_slice).unwrap_or_default();
                let done = todos
                    .iter()
                    .filter(|todo| todo["status"] == "completed")
                    .count();
                let mut target = format!("{done}/{}", todos.len());
                if let Some(current) = todos
                    .iter()
                    .find(|todo| todo["status"] == "in_progress")
                    .and_then(|todo| todo["content"].as_str())
                {
                    target.push_str(" · ");
                    target.push_str(current);
                }
                Line {
                    mono: false,
                    busy,
                    chip,
                    ..Line::new(IconName::ListTodo, tr("待办"), target)
                }
            }
            name if model::EDITS.contains(&name) => self.edits_line(std::slice::from_ref(call)),
            name => {
                let (icon, verb): (IconName, SharedString) = match name {
                    "Task" | "Agent" => (IconName::Bot, tr("子任务").into()),
                    "AskUserQuestion" => (IconName::MessageSquare, tr("提问").into()),
                    "ExitPlanMode" => (IconName::ListTodo, tr("计划").into()),
                    name => (IconName::Wrench, tool_name(name).into()),
                };
                Line {
                    mono: false,
                    busy,
                    chip,
                    ..Line::new(icon, verb, tool_summary(call))
                }
            }
        }
    }

    /// 一行（读取、改文件、别的工具）自己那一行怎么写：进行中的一段露出最新一步时也用它。
    fn row_line(&self, row: &Row) -> Line {
        match row {
            Row::Reads { calls } => self.reads_line(calls),
            Row::Edits { calls } => self.edits_line(calls),
            Row::Tool { call } => self.tool_line(call),
            _ => Line::new(IconName::Circle, "", ""),
        }
    }

    /// 画一步的那一行。`toggle` 是点它展开、收起的 key 和现在开没开；None 的不能点。
    fn draw_line(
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

    /// 连着的几次读取、搜索：一行，点开列出每一次；读到的图直接显示在下面。
    fn render_reads(&mut self, key: &str, calls: &[Call], cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.cwd();
        let open = self.is_open(key, false);
        let single = calls.len() == 1;
        let line = self.reads_line(calls);
        let head = self.draw_line(
            SharedString::from(format!("chat-reads-{key}")),
            line,
            Some((key.to_string(), open)),
            cx,
        );
        let theme = cx.theme();
        let (muted, fg, border) = (theme.muted_foreground, theme.foreground, theme.border);
        let sub = (open && !single).then(|| {
            v_flex()
                .ml(px(7.))
                .pl(px(15.))
                .border_l_1()
                .border_color(border)
                .children(calls.iter().enumerate().map(|(index, call)| {
                    let (icon, verb, target) = read_target(call, &cwd);
                    let path = is_path_tool(&call.name);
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
                        .child(
                            div()
                                .flex_none()
                                .text_size(fonts::chat_px(12.))
                                .child(read_note(call)),
                        )
                }))
        });
        // 单独一次又点开了：写出给模型看的结果（截断过）
        let detail = (open && single)
            .then(|| calls[0].result.as_ref().map(|r| r.text.clone()))
            .flatten()
            .filter(|text| !text.trim().is_empty())
            .map(|text| detail_box(cx).child(output_block(&text, cx)));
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
            .child(head)
            .children(sub)
            .children(detail)
            .when(!thumbs.is_empty(), |el| {
                el.child(
                    h_flex()
                        .pl(px(22.))
                        .pt(px(2.))
                        .pb(px(4.))
                        .gap(px(6.))
                        .flex_wrap()
                        .children(thumbs),
                )
            })
            .into_any_element()
    }

    /// 改文件：一行写文件和加减了几行，点开看对比。连着的几次合成一行，点开列出每个文件，再点看对比。
    fn render_edits(&mut self, key: &str, calls: &[Call], cx: &mut Context<Self>) -> AnyElement {
        let cwd = self.cwd();
        let open = self.is_open(key, false);
        let line = self.edits_line(calls);
        if let [call] = calls {
            let hunks = model::edit_hunks(call).unwrap_or_default();
            let error = error_text(call);
            let body = !hunks.is_empty() || error.is_some();
            let head = self.draw_line(
                SharedString::from(format!("chat-edit-{key}")),
                line,
                body.then(|| (key.to_string(), open)),
                cx,
            );
            let detail = (open && body).then(|| {
                detail_box(cx)
                    .when(!hunks.is_empty(), |el| el.child(diff_view(&hunks, cx)))
                    .when_some(error, |el, error| el.child(output_block(&error, cx)))
            });
            return v_flex()
                .w_full()
                .child(head)
                .children(detail)
                .into_any_element();
        }
        let head = self.draw_line(
            SharedString::from(format!("chat-edit-{key}")),
            line,
            Some((key.to_string(), open)),
            cx,
        );
        let mut sub = Vec::new();
        if open {
            for (index, call) in calls.iter().enumerate() {
                let sub_key = format!("{key}/{index}");
                let sub_open = self.is_open(&sub_key, false);
                let hunks = model::edit_hunks(call).unwrap_or_default();
                let (added, removed) = model::counts(&hunks);
                let (icon, verb) = edit_verb(call);
                let error = error_text(call);
                let body = !hunks.is_empty() || error.is_some();
                let line = Line {
                    added,
                    removed,
                    busy: self.running(call),
                    chip: call_chip(call),
                    path: true,
                    ..Line::new(icon, verb, short_path(call.path(), &cwd))
                };
                let row = self.draw_line(
                    SharedString::from(format!("chat-edit-{key}-{index}")),
                    line,
                    body.then_some((sub_key, sub_open)),
                    cx,
                );
                let detail = (sub_open && body).then(|| {
                    detail_box(cx)
                        .when(!hunks.is_empty(), |el| el.child(diff_view(&hunks, cx)))
                        .when_some(error, |el, error| el.child(output_block(&error, cx)))
                });
                sub.push(v_flex().w_full().child(row).children(detail));
            }
        }
        let border = cx.theme().border;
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
            .into_any_element()
    }

    fn render_tool(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        match call.name.as_str() {
            "Bash" | "PowerShell" => self.render_shell(key, call, cx),
            "TodoWrite" => self.render_todos(key, call, cx),
            "ExitPlanMode" => self.render_plan(key, call, cx),
            name if model::EDITS.contains(&name) => {
                self.render_edits(key, std::slice::from_ref(call), cx)
            }
            _ => self.render_generic(key, call, cx),
        }
    }

    /// 运行命令：一行是命令，点开看完整的命令和输出。
    fn render_shell(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let command = call.arg("command").to_string();
        let multi = command.lines().count() > 1;
        let output = model::command_output(call);
        let description = call.arg("description").to_string();
        let body = !call.rejected() && (!output.is_empty() || multi);
        let open = body && self.is_open(key, false);
        let line = self.tool_line(call);
        let head = self.draw_line(
            SharedString::from(format!("chat-shell-{key}")),
            line,
            body.then(|| (key.to_string(), open)),
            cx,
        );
        let muted = cx.theme().muted_foreground;
        let detail = open.then(|| {
            detail_box(cx)
                .when(multi, |el| el.child(code_block(&command, cx)))
                .when(!output.is_empty(), |el| el.child(output_block(&output, cx)))
                .when(!description.is_empty(), |el| {
                    el.child(
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .text_size(fonts::chat_px(12.))
                            .text_color(muted)
                            .child(description.clone()),
                    )
                })
        });
        v_flex()
            .w_full()
            .child(head)
            .children(detail)
            .into_any_element()
    }

    /// 待办：一行写做完几项、正在做哪一项，点开看全部。
    fn render_todos(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let any = call.input["todos"]
            .as_array()
            .is_some_and(|todos| !todos.is_empty());
        let open = any && self.is_open(key, false);
        let line = self.tool_line(call);
        let head = self.draw_line(
            SharedString::from(format!("chat-todo-{key}")),
            line,
            any.then(|| (key.to_string(), open)),
            cx,
        );
        let detail = open.then(|| {
            detail_box(cx)
                .px(px(12.))
                .py(px(8.))
                .child(todo_list(call, cx))
        });
        v_flex()
            .w_full()
            .child(head)
            .children(detail)
            .into_any_element()
    }

    /// 计划（ExitPlanMode）：是回答一样的内容，卡片里的 Markdown，默认展开。
    fn render_plan(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let open = self.is_open(key, true);
        let line = Line {
            mono: false,
            chip: call_chip(call),
            ..Line::new(IconName::ListTodo, tr("计划"), "")
        };
        let head = self.draw_line(
            SharedString::from(format!("chat-plan-{key}")),
            line,
            Some((key.to_string(), open)),
            cx,
        );
        let plan = call.arg("plan").to_string();
        card(cx)
            .child(div().px(px(10.)).py(px(2.)).child(head))
            .when(open && !plan.is_empty(), |el| {
                el.child(div().px(px(14.)).pb(px(10.)).child(render_markdown(
                    &format!("{key}-plan"),
                    plan,
                    self.terminal.downgrade(),
                )))
            })
            .into_any_element()
    }

    /// 别的工具（子任务、MCP……）：一行，点开看参数和结果。
    fn render_generic(&mut self, key: &str, call: &Call, cx: &mut Context<Self>) -> AnyElement {
        let input = match &call.input {
            Value::Null => String::new(),
            value => serde_json::to_string_pretty(value).unwrap_or_default(),
        };
        let result = call
            .result
            .as_ref()
            .map(|r| r.text.clone())
            .filter(|text| !text.trim().is_empty());
        let body = !input.is_empty() || result.is_some();
        let open = body && self.is_open(key, false);
        let line = self.tool_line(call);
        let head = self.draw_line(
            SharedString::from(format!("chat-tool-{key}")),
            line,
            body.then(|| (key.to_string(), open)),
            cx,
        );
        let detail = open.then(|| {
            detail_box(cx)
                .when(!input.is_empty(), |el| el.child(code_block(&input, cx)))
                .when_some(result, |el, text| el.child(output_block(&text, cx)))
        });
        v_flex()
            .w_full()
            .child(head)
            .children(detail)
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
                .text_size(fonts::chat_px(12.))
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
                            .text_size(fonts::chat_px(12.))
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
                            self.terminal.downgrade(),
                        ))
                    })
                    .into_any_element()
            }
            "error" => h_flex()
                .gap(px(6.))
                .items_start()
                .text_size(fonts::chat_px(13.))
                .text_color(danger)
                .child(ui::icon(IconName::CircleAlert))
                .child(div().flex_1().min_w_0().child(text.to_string()))
                .into_any_element(),
            "output" => output_block(text, cx),
            // 别的会话（子 agent）发来的：一行，悬停看全文
            "peer" => {
                let (from, said) = text.split_once('\n').unwrap_or(("", text));
                let line = tf!("{from} 发来消息：{said}", from, said);
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .text_size(fonts::chat_px(13.))
                    .text_color(muted)
                    .child(ui::icon_small(IconName::MessageSquare))
                    .child(
                        ui::clipped(SharedString::from(format!("chat-peer-{key}")), line)
                            .flex_1()
                            .min_w_0(),
                    )
                    .into_any_element()
            }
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
                    .text_size(fonts::chat_px(13.))
                    .text_color(muted)
                    .child(line)
                    .into_any_element()
            }
        }
    }

    // ---------- 一轮里现算的 ----------

    /// 结束了的一轮折起来的过程（第五版 `.fold`）：「用时 2 分 14 秒 ›」，下面一条细线；点开看过程。
    fn render_fold(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.turns.get(t) else {
            return div().into_any_element();
        };
        let items = self.chat.shown();
        let folded = turn.steps.iter().any(|&at| !items[at].row.is_plan());
        let label = fold_label(turn.end, model::step_count(items, &turn.steps));
        let key = derived_key(items, turn.first(), "fold");
        let open = self.is_open(&key, false);
        let theme = cx.theme();
        let (muted, fg, border) = (theme.muted_foreground, theme.foreground, theme.border);
        h_flex()
            .id(SharedString::from(format!("chat-fold-{key}")))
            .w_full()
            .gap(px(4.))
            .pb(px(12.))
            .border_b_1()
            .border_color(border)
            .text_size(fonts::chat_px(14.))
            .text_color(muted)
            .child(label)
            .when(folded, |el| {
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
        let Some(run) = self.runs.get(r) else {
            return div().into_any_element();
        };
        let items = self.chat.shown();
        let rows: Vec<&Row> = run.iter().map(|&at| &items[at].row).collect();
        let key = derived_key(items, run.first().copied(), "run");
        let open = self.is_open(&key, false);
        let waiting = self.confirm_call.as_ref().and_then(|waiting| {
            rows.iter()
                .flat_map(|row| row.calls())
                .find(|call| call.id == waiting.id)
        });
        let last = rows.last().copied();
        let mut line = match (waiting, self.active_run == Some(r), last) {
            (Some(call), ..) => self.waiting_line(call),
            (None, true, Some(row)) => self.row_line(row),
            (None, ..) => Line {
                mono: false,
                busy: false,
                ..Line::new(
                    last.map_or(IconName::Search, |row| self.row_line(row).icon),
                    "",
                    run_summary(&rows),
                )
            },
        };
        let steps = tf!("{n} 步", n = run.len().to_string());
        line.note = match line.note.is_empty() {
            true => steps,
            false => format!("{} · {steps}", line.note),
        };
        self.draw_line(
            SharedString::from(format!("chat-run-{key}")),
            line,
            Some((key, open)),
            cx,
        )
        .into_any_element()
    }

    /// 回答下面：复制这一轮的回答（第五版 `.meta`，靠右）。
    fn render_copy(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.turns.get(t) else {
            return div().into_any_element();
        };
        let key = derived_key(self.chat.shown(), turn.first(), "copy");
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
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_answer(&key, cx))),
            )
            .into_any_element()
    }

    /// 这一轮改了的文件（第五版 `.changes`，一张卡片）：「N 个文件 +a −b」和「查看改动」，点开列出每个
    /// 文件和对比（只有一个文件时直接是对比）。
    fn render_changes(&mut self, t: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(turn) = self.turns.get(t) else {
            return div().into_any_element();
        };
        let items = self.chat.shown();
        let changes = model::changes(items, &turn.steps);
        if changes.is_empty() {
            return div().into_any_element();
        }
        let key = derived_key(items, turn.first(), "chg");
        let open = self.is_open(&key, false);
        let cwd = self.cwd();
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
        let card = ui::tones(cx).card;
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
                let row = h_flex()
                    .id(SharedString::from(format!("chat-chg-{key}-{index}")))
                    .w_full()
                    .min_h(px(32.))
                    .gap(px(8.))
                    .px(px(16.))
                    .border_t_1()
                    .border_color(border)
                    .text_color(muted)
                    .child(ui::icon(IconName::File))
                    .child(
                        ui::clipped(
                            SharedString::from(format!("chat-chg-t-{key}-{index}")),
                            short_path(&change.path, &cwd),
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
                if sub_open {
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
            .bg(card)
            .child(header)
            .children(files)
            .into_any_element()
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
            .child(
                div()
                    .text_size(fonts::chat_px(12.))
                    .text_color(muted)
                    .child(match queued {
                        true => tr("已排队，Claude Code 本轮结束后发送"),
                        false => tr("正在发送…"),
                    }),
            )
            .into_any_element()
    }

    /// 进行中（第五版 `.live`）：转圈、干了多久，后面「停止」。
    fn render_working(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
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
            .gap(px(9.))
            .min_h(px(26.))
            .text_size(fonts::chat_px(14.))
            .text_color(muted)
            .child(Busy::new().xsmall().color(muted))
            .child(text)
            .child(
                div()
                    .id("chat-live-stop")
                    .ml(px(4.))
                    .text_color(fg)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(tr("停止"))
                    .on_click(cx.listener(|this, _, _, cx| this.stop(cx))),
            )
            .into_any_element()
    }

    /// 等确认（第五版 `.ask`，放在输入框卡片的最上面）：「需要确认」、要做的事（命令、对比），下面一句
    /// 说明。按钮在输入框底下（「批准」「拒绝」「⋯」，见 [`Self::confirm_buttons`]）。
    fn render_ask(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.confirm_visible() {
            return None;
        }
        let prompt = self.screen.prompt.clone()?;
        let call = self.confirm_call.clone();
        let theme = cx.theme();
        let (warning, muted, border) = (theme.warning, theme.muted_foreground, theme.border);
        let cwd = self.cwd();
        let title = confirm_title(call.as_ref(), &prompt, &cwd);
        let command = is_command(&prompt);
        // 要做的事：记录里有这次调用就照它画（命令、对比、网址）；还没写进记录的（一条回复里几次调用，
        // 问第一次时记录里还没有）照屏幕上框里的字
        let what: Option<AnyElement> = match call.as_ref() {
            Some(call) => call_what(call, cx),
            None => screen_what(&prompt, command, cx),
        };
        // 很长的命令、对比在框里滚，不把对话挤没了
        let what = what.map(|what| {
            div()
                .id("chat-confirm-what")
                .max_h(px(CONFIRM_WHAT_HIGH))
                .overflow_y_scroll()
                .child(what)
        });
        let why = match call.as_ref() {
            Some(call) => call.arg("description").to_string(),
            // 命令下面那句说明
            None if command => prompt.head[1..].join(" "),
            None => String::new(),
        };
        let why = (!why.is_empty()).then_some(why);
        Some(
            v_flex()
                .w_full()
                .gap(px(6.))
                .pb(px(12.))
                .mb(px(10.))
                .border_b_1()
                .border_color(border)
                .child(
                    h_flex()
                        .gap(px(6.))
                        .text_size(fonts::chat_px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(warning)
                        .child(Icon::new(IconName::ShieldAlert).size(px(14.)))
                        .child(tr("需要确认")),
                )
                .child(div().text_size(fonts::chat_px(14.)).child(title))
                .children(what)
                .children(why.map(|why| {
                    div()
                        .text_size(fonts::chat_px(12.5))
                        .text_color(muted)
                        .child(why)
                }))
                .into_any_element(),
        )
    }

    /// 确认时输入框右下角（第五版）：「⋯」（别的选项）、「拒绝」（描边）、「批准」（主色）。输入框里写了
    /// 原因时「拒绝」就是拒绝并说明（和按回车一样）。
    fn confirm_buttons(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(prompt) = self.screen.prompt.clone() else {
            return Vec::new();
        };
        let shown = prompt_id(&prompt);
        let decline = Self::decline_key(&prompt);
        let first = prompt.options.first().map(|option| option.key);
        let others: Vec<(u32, String)> = prompt
            .options
            .iter()
            .filter(|option| Some(option.key) != first && Some(option.key) != decline)
            .map(|option| (option.key, option_label(&option.label)))
            .collect();
        let mut buttons = Vec::new();
        if !others.is_empty() {
            let view = cx.entity().downgrade();
            buttons.push(
                Button::new("chat-confirm-more")
                    .outline()
                    .icon(ui::icon(IconName::Ellipsis))
                    .tooltip(tr("更多"))
                    .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
                        menu = menu.min_w(px(260.)).max_w(px(480.));
                        for (key, label) in &others {
                            let (view, key) = (view.clone(), *key);
                            menu = menu.item(PopupMenuItem::new(label.clone()).on_click(
                                move |_, _, cx| {
                                    view.update(cx, |this, cx| this.choose(key, Some(shown), cx))
                                        .ok();
                                },
                            ));
                        }
                        menu
                    })
                    .into_any_element(),
            );
        }
        if decline.is_some() {
            buttons.push(
                Button::new("chat-confirm-decline")
                    .outline()
                    .label(tr("拒绝"))
                    .on_click(cx.listener(|this, _, window, cx| match this.has_draft(cx) {
                        true => this.submit(window, cx),
                        false => this.decline(cx),
                    }))
                    .into_any_element(),
            );
        }
        if first.is_some() {
            buttons.push(
                Button::new("chat-confirm-approve")
                    .primary()
                    .label(tr("批准"))
                    .on_click(cx.listener(|this, _, _, cx| this.approve(cx)))
                    .into_any_element(),
            );
        }
        buttons
    }

    /// 终端面板（第五版 `.banner`，做法 1）：终端里面板那几行原样放在输入框上方，跟着终端变；按键都发给
    /// 它（见 `ChatView::panel_key`），右上角 × 发 Esc 关掉。
    fn render_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.panel_open() {
            return None;
        }
        let theme = cx.theme();
        let (muted, fg, border, bg) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.background,
        );
        let tones = ui::tones(cx);
        let rows = self.terminal.read(cx).screen_rows();
        // 面板在屏幕最下面：去掉下面空着的行，留最后 PANEL_LINES 行（上面空着的也去掉）
        let end = rows
            .iter()
            .rposition(|row| !row.text.trim().is_empty())
            .map_or(0, |last| last + 1);
        let start = end.saturating_sub(PANEL_LINES);
        // 面板上面那条横线（Claude Code 的面板从它下面开始）以上是之前的输出，不要
        let is_rule = |text: &str| {
            let text = text.trim();
            text.chars().count() >= 20 && text.chars().all(|c| c == '─')
        };
        let start = (start..end)
            .rev()
            .find(|&at| is_rule(&rows[at].text) && end - at > 2)
            .map_or(start, |at| at + 1);
        let lines: Vec<String> = rows[start..end]
            .iter()
            .map(|row| row.text.trim_end().to_string())
            .skip_while(|line| line.trim().is_empty())
            .collect();
        let key = |text: &'static str| {
            div()
                .px(px(4.))
                .rounded(px(4.))
                .border_1()
                .border_color(tones.line_strong)
                .font_family(fonts::mono())
                .text_size(fonts::chat_px(11.))
                .text_color(tones.dim)
                .child(text)
        };
        let header = h_flex()
            .gap(px(8.))
            .pl(px(14.))
            .pr(px(6.))
            .py(px(6.))
            .text_size(fonts::chat_px(13.))
            .text_color(muted)
            .child(ui::icon(IconName::SquareTerminal))
            .child(div().text_color(fg).child(tr("终端面板")))
            .child(div().flex_1())
            .child(key("Esc"))
            .child(tr("关闭"))
            .child(
                Button::new("chat-panel-close")
                    .ghost()
                    .xsmall()
                    .icon(ui::icon_small(IconName::X))
                    .tooltip(tr("关闭"))
                    .on_click(cx.listener(|this, _, _, cx| this.close_panel(cx))),
            );
        let body = div()
            .id("chat-panel-body")
            .max_h(px(PANEL_HIGH))
            .overflow_y_scroll()
            .px(px(16.))
            .pt(px(10.))
            .pb(px(12.))
            .border_t_1()
            .border_color(border)
            .bg(bg)
            .font_family(fonts::mono())
            .text_size(fonts::chat_px(12.5))
            .line_height(relative(1.55))
            .text_color(fg)
            .children(lines.into_iter().map(|line| {
                div()
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .min_h(px(4.))
                    .child(if line.is_empty() {
                        " ".to_string()
                    } else {
                        line
                    })
            }));
        Some(
            v_flex()
                .w_full()
                .mb(px(8.))
                .rounded(px(16.))
                .overflow_hidden()
                .border_1()
                .border_color(border)
                .bg(tones.card)
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_banner(&mut self, banner: Banner, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.secondary);
        let (icon, text, button): (Option<IconName>, SharedString, bool) = match banner {
            Banner::Loading => (None, tr("正在读取会话记录…").into(), false),
            Banner::NoSession => (
                Some(IconName::SquareTerminal),
                tr("终端中未运行 Claude Code。如有目录信任提示，请在终端处理。").into(),
                true,
            ),
            Banner::Empty => (Some(IconName::MessageSquare), tr("暂无消息").into(), false),
            Banner::Menu => (
                Some(IconName::SquareTerminal),
                tr("终端等待操作").into(),
                true,
            ),
            Banner::Ended => (
                Some(IconName::CircleAlert),
                self.ended.clone().unwrap_or_default(),
                true,
            ),
            Banner::Missing => (
                Some(IconName::MessageSquare),
                tr("未找到对话记录").into(),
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
            .text_size(fonts::chat_px(13.))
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
        let (border, bg, muted, fg, warning, hover) = (
            theme.border,
            theme.background,
            theme.muted_foreground,
            theme.foreground,
            theme.warning,
            theme.list_hover,
        );
        let tones = ui::tones(cx);
        // 终端面板开着：输入框灰掉，按键都发给面板
        let panel = self.panel_open();
        let blocked = self.blocked(cx);
        let has = self.has_draft(cx);
        let busy = self.chat.status == "busy";
        let stop = busy && !has && self.chat.session.is_some();
        let can_send = has && blocked.is_none();
        let confirm = self.confirm_visible() && !panel;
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
                        .text_size(fonts::chat_px(12.))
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
        let field = match panel {
            true => div()
                .w_full()
                .min_h(px(48.))
                .text_size(fonts::chat_px(15.))
                .line_height(relative(1.6))
                .text_color(muted)
                .opacity(0.45)
                .child(tr("面板已打开，按键将发送到面板"))
                .into_any_element(),
            false => Textarea::new(&self.input)
                .appearance(false)
                .bordered(false)
                .w_full()
                .p_0()
                .text_size(fonts::chat_px(15.))
                .on_paste(move |item, _, cx| {
                    view.update(cx, |this, cx| this.paste(item, cx))
                        .unwrap_or(false)
                })
                .into_any_element(),
        };
        let ask = match confirm {
            true => self.render_ask(cx),
            false => None,
        };
        // 发不了的原因（有字要发时才说）
        let hint = blocked.clone().filter(|_| has && !panel).map(|why| {
            ui::clipped("chat-hint", why)
                .flex_1()
                .ml(px(4.))
                .text_size(fonts::chat_px(12.))
                .text_color(muted)
        });
        let attach = div()
            .id("chat-attach")
            .flex_none()
            .size(px(28.))
            .rounded(px(7.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .child(Icon::new(IconName::Paperclip).size(px(16.)))
            .when(panel, |el| el.opacity(0.45))
            .when(!panel, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(fg))
                    .tooltip(|window, cx| {
                        ui::tip(tr("添加图片或文件（拖放或 Ctrl+V 粘贴）"), window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
            });
        let send = if stop {
            div()
                .id("chat-stop")
                .size(px(32.))
                .flex_none()
                .ml(px(4.))
                .rounded_full()
                .bg(fg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .child(div().size(px(10.)).rounded(px(2.)).bg(bg))
                .tooltip(|window, cx| ui::tip(tr("停止"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            div()
                .id("chat-send")
                .size(px(32.))
                .flex_none()
                .ml(px(4.))
                .rounded_full()
                .bg(tones.send)
                .text_color(fg)
                .flex()
                .items_center()
                .justify_center()
                .when(!can_send || panel, |el| el.opacity(0.45))
                .when(can_send && !panel, |el| el.cursor_pointer())
                .child(Icon::new(IconName::ArrowUp).size(px(16.)))
                .tooltip(|window, cx| ui::tip(tr("发送（Enter）"), window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        };
        let right: Vec<AnyElement> = match confirm {
            true => self.confirm_buttons(cx),
            false => {
                let mut right = Vec::new();
                right.extend(self.mode_chip(panel, cx));
                right.push(self.model_trigger(panel, cx));
                right.push(send.into_any_element());
                right
            }
        };
        let notice = self.notice.clone().map(|text| {
            h_flex()
                .gap(px(6.))
                .pb(px(6.))
                .text_size(fonts::chat_px(12.))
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
        let panel_card = self.render_panel(cx);
        div()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(px(24.))
            .pt(px(4.))
            .pb(px(14.))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(COLUMN))
                    .children(panel_card)
                    .children(notice)
                    .child(
                        v_flex()
                            .w_full()
                            .pt(px(14.))
                            .px(px(16.))
                            .pb(px(10.))
                            .rounded(px(18.))
                            .border_1()
                            .border_color(if focused { tones.line_strong } else { border })
                            .bg(tones.card)
                            .children(ask)
                            .when(!drafts.is_empty(), |el| {
                                el.child(
                                    h_flex()
                                        .gap(px(8.))
                                        .flex_wrap()
                                        .pb(px(10.))
                                        .children(drafts),
                                )
                            })
                            .child(field)
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .mt(px(4.))
                                    .child(attach)
                                    .children(hint)
                                    .child(div().flex_1())
                                    .children(right),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// 模型和思考深度的按钮（第五版 `.ctlb`）：「Opus 5.5 高」，读不出思考深度时只写模型。这一轮没结束、
    /// 终端面板开着时灰掉。点开是 [`model_picker`]。
    fn model_trigger(&mut self, locked: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let name = self.model_name();
        let effort = self
            .effort(cx)
            .filter(|_| name.as_deref().is_none_or(takes_effort))
            .map(|level| effort_label(&level));
        let model: SharedString = match name {
            Some(name) => name.into(),
            None => tr("模型").into(),
        };
        let enabled = !locked && self.can_switch(cx);
        // 灰掉时悬停说明原因
        let why: SharedString = match () {
            _ if locked => tr("请先关闭终端面板").into(),
            _ if self.chat.status == "busy" => tr("本轮结束后可更换").into(),
            _ => self
                .blocked(cx)
                .unwrap_or_else(|| tr("本轮结束后可更换").into()),
        };
        let content = h_flex()
            .gap(px(7.))
            .text_size(fonts::chat_px(14.))
            .whitespace_nowrap()
            .child(claude_icon(13., cx))
            .child(model)
            .children(effort.map(|effort| div().text_color(muted).child(effort)));
        if !enabled {
            return h_flex()
                .id("chat-model-off")
                .h(px(32.))
                .px(px(10.))
                .opacity(0.45)
                .child(content)
                .tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
                .into_any_element();
        }
        let view = cx.entity().downgrade();
        Popover::new("chat-model-pick")
            .anchor(Anchor::BottomRight)
            .p_0()
            .trigger(Trigger::new("chat-model", content.into_any_element()))
            .content(move |_, window, cx| {
                let popover = cx.entity();
                model_picker(&view, &popover, window, cx)
            })
            .into_any_element()
    }

    /// 模式不是默认的「每次询问」时，模型按钮左边的模式按钮（第五版 `.ctlb.mode`），点开换模式。
    fn mode_chip(&mut self, locked: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let mode = self.current_mode();
        if mode.is_empty() || mode == "default" {
            return None;
        }
        let (icon, name) = match MODES.iter().find(|(id, ..)| *id == mode) {
            Some((_, icon, name, _)) => (*icon, tr(name).to_string()),
            None => (IconName::Shield, mode_label(mode)),
        };
        let content = h_flex()
            .gap(px(7.))
            .text_size(fonts::chat_px(13.5))
            .whitespace_nowrap()
            .child(Icon::new(icon).size(px(16.)))
            .child(name);
        if locked || !self.can_switch(cx) {
            return Some(
                h_flex()
                    .id("chat-mode-off")
                    .h(px(32.))
                    .px(px(10.))
                    .text_color(cx.theme().muted_foreground)
                    .opacity(0.45)
                    .child(content)
                    .into_any_element(),
            );
        }
        let view = cx.entity().downgrade();
        Some(
            Popover::new("chat-mode-pick")
                .anchor(Anchor::BottomLeft)
                .p_0()
                .trigger(Trigger::new("chat-mode", content.into_any_element()).muted())
                .content(move |_, _, cx| {
                    let Some(this) = view.upgrade() else {
                        return div().into_any_element();
                    };
                    let mode = this.read(cx).current_mode().to_string();
                    div()
                        .w(px(300.))
                        .px(px(12.))
                        .pt(px(10.))
                        .pb(px(12.))
                        .child(modes_section(&view, &mode, true, cx))
                        .into_any_element()
                })
                .into_any_element(),
        )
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
        // 弹着确认框时，输入框的占位字说明写上原因发出去就是拒绝
        let hint = match self.confirm_visible() {
            true => Hint::Reject,
            false => Hint::Message,
        };
        if self.placeholder != Some(hint) {
            self.placeholder = Some(hint);
            let text = match hint {
                Hint::Reject => tr("输入原因并发送，即拒绝"),
                Hint::Message => tr("输入消息，/ 查看命令"),
            };
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
        // 终端面板开着：焦点从输入框挪到这一页上，按键转给终端（`panel_key`）；面板关了还给输入框
        let panel = self.panel_open();
        if panel && self.input.focus_handle(cx).is_focused(window) {
            self.panel_focus = true;
            self.focus.focus(window, cx);
        } else if !panel && self.panel_focus {
            self.panel_focus = false;
            if self.focus.is_focused(window) {
                self.focus_input(window, cx);
            }
        }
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
            // 点在空白处、确认框的选项、停止按钮这类不拿焦点的地方：按下时就把焦点给输入框（里面的
            // 输入框、按钮先处理，拿了焦点或不让拿的都已 prevent_default）。不能只靠根节点拿到焦点
            // 以后 on_focus 再转：窗口不在前台时没有焦点事件，要等两帧，其间打的字也会丢。终端面板开着
            // 时焦点留在这一页上（按键给面板）
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if !window.default_prevented() {
                        window.prevent_default();
                        match this.panel_open() {
                            true => this.focus.focus(window, cx),
                            false => this.focus_input(window, cx),
                        }
                    }
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx)
            }))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.zoom.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                this.panel_key(event, window, cx);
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
    }
}

/// 输入框底下点开弹层的按钮（模型、模式，第五版 `.ctlb`）：字和图标由外面给，悬停、点开时有底色。
#[derive(IntoElement)]
struct Trigger {
    id: ElementId,
    content: AnyElement,
    open: bool,
    /// 平时是次要文字的颜色（模式按钮）
    muted: bool,
}

impl Trigger {
    fn new(id: impl Into<ElementId>, content: AnyElement) -> Self {
        Self {
            id: id.into(),
            content,
            open: false,
            muted: false,
        }
    }

    fn muted(mut self) -> Self {
        self.muted = true;
        self
    }
}

impl Selectable for Trigger {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Trigger {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        h_flex()
            .id(self.id)
            .h(px(32.))
            .px(px(10.))
            .rounded(px(9.))
            .cursor_pointer()
            .text_color(if self.muted && !self.open { muted } else { fg })
            .when(self.open, |el| el.bg(hover))
            .hover(|s| s.bg(hover).text_color(fg))
            .child(self.content)
    }
}

/// 模型弹层里列的（Claude Code 的别名，`/model <别名>`）。
const MODEL_ROWS: [(&str, &str); 4] = [
    ("fable", "Fable"),
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
];

/// 思考深度的档（`/effort <档>`），`auto` 是默认。
const EFFORT_ROWS: [&str; 6] = ["auto", "low", "medium", "high", "xhigh", "max"];

/// 权限模式：会话记录、状态行里的写法，图标，名字，说明（第五版的四档）。
const MODES: [(&str, IconName, &str, &str); 4] = [
    (
        "default",
        IconName::Lock,
        tr_key("每次询问"),
        tr_key("运行命令、修改文件前先询问。"),
    ),
    (
        "acceptEdits",
        IconName::Pen,
        tr_key("自动接受修改"),
        tr_key("修改文件时不询问，其他操作先询问。"),
    ),
    (
        "plan",
        IconName::List,
        tr_key("规划"),
        tr_key("只读取代码并给出方案，不修改文件。"),
    ),
    (
        "auto",
        IconName::Shield,
        tr_key("自动"),
        tr_key("常规操作由 Claude Code 自行放行，其余先询问。"),
    ),
];

/// 模型是哪一家（`claude-opus-5-5`、`opus[1m]` 都是 opus）；认不出是空的。
fn model_family(model: &str) -> &'static str {
    let lower = model.to_lowercase();
    MODEL_ROWS
        .iter()
        .map(|(id, _)| *id)
        .find(|id| lower.contains(id))
        .unwrap_or("")
}

/// 这个模型有没有思考深度（Haiku 没有）。
fn takes_effort(model: &str) -> bool {
    model_family(model) != "haiku"
}

/// 思考深度的档写成字。
fn effort_label(level: &str) -> String {
    match level {
        "auto" | "" => trc("思考深度", "自动").to_string(),
        other => crate::tasks::text::effort(other),
    }
}

/// 弹层里点了一项以后对对话视图做的事。
type Pick = Rc<dyn Fn(&mut ChatView, &mut Window, &mut Context<ChatView>)>;

/// 模型和思考深度的弹层（第五版 `.pick`）：左边模型（「其他…」发 `/model`，出 Claude Code 自己的
/// 选择面板），右边思考深度（档位随模型），底下模式。这一轮没结束时只能看。
fn model_picker(
    view: &WeakEntity<ChatView>,
    popover: &Entity<PopoverState>,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let this = entity.read(cx);
    let enabled = this.can_switch(cx);
    let name = this.model_name().unwrap_or_default();
    let family = model_family(&name);
    let effortful = takes_effort(&name);
    let model_name: SharedString = name.into();
    let effort = this.effort(cx);
    let mode = this.current_mode().to_string();
    let modes_open = this.modes_open;
    let theme = cx.theme();
    let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.list_hover);
    let tones = ui::tones(cx);
    let colh = |text: &'static str, small: Option<SharedString>| {
        h_flex()
            .h(px(38.))
            .mx(px(12.))
            .border_b_1()
            .border_color(border)
            .text_size(fonts::chat_px(13.))
            .text_color(muted)
            .child(text)
            .children(small.map(|small| {
                div()
                    .ml_auto()
                    .text_size(fonts::chat_px(12.))
                    .text_color(tones.dim)
                    .child(small)
            }))
    };
    let row = |id: ElementId| {
        h_flex()
            .id(id)
            .w_full()
            .min_h(px(34.))
            .px(px(10.))
            .py(px(7.))
            .gap(px(8.))
            .rounded(px(8.))
            .text_size(fonts::chat_px(14.))
            .when(enabled, |el| el.cursor_pointer().hover(|s| s.bg(hover)))
            .when(!enabled, |el| el.opacity(0.45))
    };
    let check = || Icon::new(IconName::Check).size(px(14.)).ml_auto();
    let tag = |text: &'static str| {
        div()
            .ml_auto()
            .text_size(fonts::chat_px(12.))
            .text_color(tones.dim)
            .child(text)
    };
    // 点了以后发命令、关掉弹层
    let pick = |action: Pick| {
        let (view, popover) = (view.clone(), popover.downgrade());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            popover
                .update(cx, |popover, cx| popover.dismiss(window, cx))
                .ok();
            view.update(cx, |this, cx| action(this, window, cx)).ok();
        }
    };
    let mut models = v_flex().p(px(6.));
    for (alias, name) in MODEL_ROWS {
        models = models.child(
            row(SharedString::from(format!("chat-pick-{alias}")).into())
                .child(claude_icon(13., cx))
                .child(name)
                .when(family == alias, |el| el.child(check()))
                .when(enabled, |el| {
                    el.on_click(pick(Rc::new(move |this, window, cx| {
                        this.pick_model(alias, window, cx)
                    })))
                }),
        );
    }
    models = models.child(
        row("chat-pick-more".into())
            .text_color(muted)
            .child(tr("其他…"))
            .child(tag("/model"))
            .when(enabled, |el| {
                el.on_click(pick(Rc::new(|this, window, cx| {
                    this.pick_model("", window, cx)
                })))
            }),
    );
    let mut efforts = v_flex().p(px(6.));
    if effortful {
        for level in EFFORT_ROWS {
            let checked = effort.as_deref() == Some(level);
            efforts = efforts.child(
                row(SharedString::from(format!("chat-effort-{level}")).into())
                    .child(effort_label(level))
                    .when(checked, |el| el.child(check()))
                    .when(!checked && level == "auto", |el| el.child(tag(tr("默认"))))
                    .when(enabled, |el| {
                        el.on_click(pick(Rc::new(move |this, window, cx| {
                            this.pick_effort(level, window, cx)
                        })))
                    }),
            );
        }
    } else {
        efforts = efforts.child(
            div()
                .px(px(10.))
                .py(px(7.))
                .text_size(fonts::chat_px(13.))
                .text_color(tones.dim)
                .child(tr("该模型无思考深度")),
        );
    }
    let (mode_icon, mode_name) = match MODES.iter().find(|(id, ..)| *id == mode) {
        Some((_, icon, name, _)) => (*icon, tr(name).to_string()),
        None => (IconName::Lock, mode_label(&mode)),
    };
    let toggle_modes = {
        let view = view.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| {
                this.modes_open = !this.modes_open;
                cx.notify();
            })
            .ok();
        }
    };
    let foot = h_flex()
        .gap(px(8.))
        .pl(px(12.))
        .pr(px(8.))
        .py(px(6.))
        .border_t_1()
        .border_color(border)
        .bg(hover)
        .children((!enabled).then(|| {
            div()
                .text_size(fonts::chat_px(12.))
                .text_color(tones.dim)
                .child(tr("本轮结束后才能更换模型和思考深度"))
        }))
        .child(
            h_flex()
                .id("chat-pick-mode")
                .ml_auto()
                .h(px(28.))
                .px(px(10.))
                .gap(px(7.))
                .rounded(px(9.))
                .text_size(fonts::chat_px(13.))
                .text_color(muted)
                .cursor_pointer()
                .hover(|s| s.bg(tones.line_strong.opacity(0.4)))
                .child(Icon::new(mode_icon).size(px(16.)))
                .child(mode_name)
                .child(
                    Icon::new(match modes_open {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronUp,
                    })
                    .size(px(14.)),
                )
                .on_click(toggle_modes),
        );
    v_flex()
        .w(px(480.))
        .child(
            h_flex()
                .items_start()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(colh(tr("模型"), None))
                        .child(models),
                )
                .child(
                    v_flex()
                        .w(px(190.))
                        .flex_none()
                        .border_l_1()
                        .border_color(border)
                        .child(colh(tr("思考深度"), Some(model_name)))
                        .child(efforts),
                ),
        )
        .children(modes_open.then(|| {
            div()
                .px(px(12.))
                .pt(px(10.))
                .pb(px(12.))
                .border_t_1()
                .border_color(border)
                .child(modes_section(view, &mode, enabled, cx))
        }))
        .child(foot)
        .into_any_element()
}

/// 模式那一块（第五版 `.modes`）：一排四个图标（悬停看名字），下面现在的模式和说明。点了按 Shift+Tab
/// 换过去（[`ChatView::pick_mode`]）。
fn modes_section(view: &WeakEntity<ChatView>, current: &str, enabled: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted) = (theme.foreground, theme.muted_foreground);
    // 叠在弹层底色上的深浅（第五版 `.segs` 是白 5%、选中的白 7.5%）：弹层和侧栏底色不一样，不用实色
    let (track, on) = (fg.opacity(0.06), fg.opacity(0.1));
    let (name, about) = match MODES.iter().find(|(id, ..)| *id == current) {
        Some((_, _, name, about)) => (tr(name).to_string(), tr(about).to_string()),
        None => (mode_label(current), String::new()),
    };
    let segs = h_flex()
        .p(px(2.))
        .rounded(px(9.))
        .bg(track)
        .children(MODES.iter().map(|(id, icon, name, _)| {
            let picked = *id == current;
            let (view, id, name) = (view.clone(), *id, tr(name));
            h_flex()
                .id(SharedString::from(format!("chat-mode-{id}")))
                .flex_1()
                .h(px(28.))
                .justify_center()
                .rounded(px(7.))
                .text_color(if picked { fg } else { muted })
                .when(picked, |el| el.bg(on))
                .when(!picked && enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.text_color(fg))
                        .on_click(move |_, _, cx| {
                            view.update(cx, |this, cx| this.pick_mode(id, cx)).ok();
                        })
                })
                .child(Icon::new(*icon).size(px(16.)))
                .tooltip(move |window, cx| ui::tip(name, window, cx))
        }));
    v_flex()
        .w_full()
        .child(
            div()
                .mb(px(7.))
                .text_size(fonts::chat_px(12.5))
                .text_color(muted)
                .child(tr("模式")),
        )
        .child(segs)
        .child(div().mt(px(9.)).text_size(fonts::chat_px(14.)).child(name))
        .child(
            div()
                .min_h(px(38.))
                .text_size(fonts::chat_px(12.5))
                .line_height(relative(1.5))
                .text_color(muted)
                .child(about),
        )
}

/// 确认框的标题：按要做的事说；记录里还没有这次调用时照终端里的问话和框里的字；都看不出时用问话
/// （几句常见的译成中文）。
fn confirm_title(call: Option<&Call>, prompt: &Prompt, cwd: &str) -> String {
    if let Some(call) = call {
        let path = short_path(call.path(), cwd);
        match call.name.as_str() {
            "Bash" | "PowerShell" => return tr("允许运行命令？").into(),
            "Write" => return tf!("允许新建 {path}？", path),
            "Edit" | "MultiEdit" | "NotebookEdit" => return tf!("允许修改 {path}？", path),
            "WebFetch" => return tr("允许访问网址？").into(),
            "ExitPlanMode" => return tr("执行此计划？").into(),
            _ => {}
        }
    }
    let question = prompt.question.as_str();
    let about = |prefix: &str| question.strip_prefix(prefix)?.strip_suffix('?');
    if call.is_none() {
        if let Some(path) = about("Do you want to make this edit to ") {
            return tf!("允许修改 {path}？", path);
        }
        if let Some(path) = about("Do you want to create ") {
            return tf!("允许新建 {path}？", path);
        }
        if is_command(prompt) {
            return tr("允许运行命令？").into();
        }
    }
    match question {
        "Do you want to proceed?" => tr("是否继续？").into(),
        "Would you like to proceed?" => tr("是否继续？").into(),
        question => question.to_string(),
    }
}

/// 终端里问的是不是运行命令（框里第一行）。
fn is_command(prompt: &Prompt) -> bool {
    matches!(
        prompt.head.first().map(String::as_str),
        Some("Bash command" | "PowerShell command")
    )
}

/// 确认框里要做的事，照记录里的这次调用：命令、对比、网址，别的写工具名和摘要。
fn call_what(call: &Call, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let (border, bg) = (theme.border, theme.background);
    match call.name.as_str() {
        "Bash" | "PowerShell" => Some(command_block(call.arg("command").to_string(), cx)),
        name if model::EDITS.contains(&name) => model::edit_hunks(call)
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
                .text_size(fonts::chat_px(13.))
                .child(call.arg("url").to_string())
                .into_any_element(),
        ),
        _ => {
            let summary = tool_summary(call);
            (!summary.is_empty()).then(|| {
                div()
                    .text_size(fonts::chat_px(13.))
                    .child(format!("{} · {summary}", tool_name(&call.name)))
                    .into_any_element()
            })
        }
    }
}

/// 确认框里要做的事，照屏幕上框里的字（见 [`Prompt::body`]）：命令照原样；对比、新文件的内容照终端里的
/// 样子带行号，加的、删的行带底色。没有虚线框的写框里的说明。
fn screen_what(prompt: &Prompt, command: bool, cx: &App) -> Option<AnyElement> {
    if prompt.body.is_empty() {
        let text = prompt.head.get(1..).unwrap_or_default().join("\n");
        return (!text.is_empty()).then(|| {
            div()
                .text_size(fonts::chat_px(13.))
                .whitespace_normal()
                .child(text)
                .into_any_element()
        });
    }
    if command {
        return Some(command_block(prompt.body.join("\n"), cx));
    }
    let theme = cx.theme();
    let (border, bg) = (theme.border, theme.background);
    let lines = prompt.body.iter().map(|line| {
        div()
            .px(px(10.))
            .min_h(px(19.))
            .whitespace_normal()
            .when_some(diff_mark(line), |el, mark| {
                el.bg(match mark {
                    '+' => added_bg(),
                    _ => removed_bg(),
                })
            })
            .child(line.clone())
    });
    Some(
        v_flex()
            .py(px(2.))
            .rounded(px(6.))
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .bg(bg)
            .font_family(fonts::mono())
            .text_size(fonts::chat_px(12.5))
            .line_height(fonts::chat_px(19.))
            .children(lines)
            .into_any_element(),
    )
}

/// 要运行的命令（等确认时）。
fn command_block(command: String, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .px(px(10.))
        .py(px(7.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border)
        .bg(theme.background)
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(13.))
        .whitespace_normal()
        .child(command)
        .into_any_element()
}

/// 终端里对比的一行（`12 -    旧的`、`12 +    新的`）是加的（`+`）还是删的（`-`）。
fn diff_mark(line: &str) -> Option<char> {
    let rest = line.trim_start();
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let mut after = rest[digits..].chars();
    match (digits > 0, after.next(), after.next()) {
        (true, Some(' '), Some(mark @ ('+' | '-'))) => Some(mark),
        _ => None,
    }
}

/// 用户消息的气泡（第五版 `.u`，字里的换行照原样）。
fn bubble(text: &str, cx: &App) -> Div {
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

/// 回复里的 Markdown。点链接交给终端（[`TerminalView::open_link`]）：网址在浏览器里打开，文件路径
/// 和终端里按住 Ctrl 单击的一样打开。
fn render_markdown(
    key: &str,
    text: String,
    terminal: WeakEntity<crate::terminal::TerminalView>,
) -> AnyElement {
    TextView::markdown(SharedString::from(format!("chat-md-{key}")), text)
        .selectable(true)
        .w_full()
        .text_size(fonts::chat_px(15.))
        .line_height(relative(1.7))
        .on_link_click(move |url, _, window, cx| {
            terminal
                .update(cx, |terminal, cx| terminal.open_link(url, window, cx))
                .ok();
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
                .text_size(fonts::chat_px(13.))
                .font_family(fonts::mono())
                .child(line),
        )
        .when(!output.is_empty(), |el| {
            el.child(div().w_full().child(output_block(&output.join("\n"), cx)))
        })
        .into_any_element()
}

/// 待办的每一项。
fn todo_list(call: &Call, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, primary) = (theme.muted_foreground, theme.success, theme.primary);
    let todos = call.input["todos"].as_array().cloned().unwrap_or_default();
    v_flex()
        .w_full()
        .gap(px(2.))
        .text_size(fonts::chat_px(13.))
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

/// 计划的卡片外框。
fn card(cx: &App) -> Div {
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

fn count_text(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_none()
        .font_family(fonts::mono())
        .text_size(fonts::chat_px(12.))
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
    #[test]
    fn short_path_不在字符中间切() {
        // cwd 的字节数落在「中」中间
        assert_eq!(
            super::short_path("D:\\中文\\a.rs", "C:\\a"),
            "D:\\中文\\a.rs"
        );
        assert_eq!(super::short_path("/项目/src/a.rs", "/项目"), "src/a.rs");
        assert_eq!(super::short_path("/项目/src/a.rs", "/项"), "/项目/src/a.rs");
    }

    // 不能 `use super::*`：会把 gpui 的 `test` 宏引进来，盖住 `#[test]`
    use super::{diff_mark, option_label};

    #[test]
    fn 终端里对比的一行() {
        assert_eq!(diff_mark("2 -    return a - b"), Some('-'));
        assert_eq!(diff_mark(" 12 +    return a + b"), Some('+'));
        assert_eq!(diff_mark("1  def add(a, b):"), None);
        assert_eq!(diff_mark("3"), None);
        // 新文件的内容、命令
        assert_eq!(diff_mark("1 alpha"), None);
        assert_eq!(diff_mark("- 不是对比"), None);
    }

    #[test]
    fn 选项的弯引号() {
        let curly = option_label("Yes, and don’t ask again for: python calc.py");
        assert_eq!(
            curly,
            option_label("Yes, and don't ask again for: python calc.py")
        );
        assert_ne!(curly, "Yes, and don’t ask again for: python calc.py");
    }

    #[test]
    fn 永久授权的选项带着范围() {
        let dir = option_label("Yes, and always allow access to 中文目录/ from this project");
        assert!(dir.contains("中文目录/"), "{dir}");
        let command = option_label("Yes, and don’t ask again for: git status:*");
        assert!(command.contains("git status:*"), "{command}");
        // 认不出范围的退回通用说法
        assert!(!option_label("Yes, don't ask again").contains("Yes"));
    }
}
