//! 对话视图的画法（`docs/design/chat-view/` 第二版，结构照 T3 Code）：一栏居中、最宽 760；用户的消息
//! 靠右放在气泡里。结束了的一轮，过程（工具调用、中间说的话）折成一行「用时 … · N 步」，下面是最后的
//! 回答、复制和这一轮改了的文件；进行中的一轮里，连着的几次工具调用只露最新的一步。工具调用是没有
//! 边框的一行，点开看细节（对比的配色和 Git 页一样）。等确认固定在输入框上方，在输入框里写说明再
//! 发送就是拒绝。

use std::sync::Arc;

use fr_core::chat::ChatImage;
use fr_core::i18n::tr;
use fr_core::term_text::Prompt;
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Textarea;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner as Busy;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use super::model::{self, Call, End, Hunk, Row};
use super::{Banner, ChatEvent, ChatView, HINT_CLOSED, ListRow, Role, derived_key, prompt_id};
use crate::{fonts, presets, ui};

/// 一栏最宽
const COLUMN: f32 = 760.;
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
    let steps = (steps > 0).then(|| tf!("{n} 步", n = steps.to_string()));
    [state, steps]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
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
        let space: f32 = match row {
            ListRow::Head | ListRow::Banner(_) => 14.,
            ListRow::Item { at, role } => match role {
                Role::Head if matches!(before, Some(ListRow::Head)) => 14.,
                Role::Head => 28.,
                Role::Plain => 20.,
                Role::Step | Role::Inner if text(at) => 6.,
                Role::Step => 2.,
                Role::Inner => 0.,
                Role::Answer => 8.,
            },
            ListRow::Fold(_) => 6.,
            ListRow::Run(_) | ListRow::Copy(_) => 2.,
            ListRow::Changes(_) => 10.,
            ListRow::Pending => 20.,
            ListRow::Working => 6.,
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
                el.font_family(fonts::mono()).text_size(px(12.5))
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
            .text_size(px(13.))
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
                el.child(div().flex_none().text_xs().child(line.note))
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
                            .text_size(px(12.5))
                            .when(path, |el| el.text_ellipsis_start()),
                        )
                        .child(div().flex_none().text_xs().child(read_note(call)))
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
                            .text_xs()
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
                            self.terminal.downgrade(),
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
            // 别的会话（子 agent）发来的：一行，悬停看全文
            "peer" => {
                let (from, said) = text.split_once('\n').unwrap_or(("", text));
                let line = tf!("{from} 发来消息：{said}", from, said);
                h_flex()
                    .w_full()
                    .gap(px(6.))
                    .text_size(px(13.))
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
                    .text_size(px(13.))
                    .text_color(muted)
                    .child(line)
                    .into_any_element()
            }
        }
    }

    // ---------- 一轮里现算的 ----------

    /// 结束了的一轮折起来的过程：「用时 1 分 12 秒 · 2 步」，点开看过程。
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
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let fold = h_flex()
            .id(SharedString::from(format!("chat-fold-{key}")))
            .min_h(px(26.))
            .gap(px(4.))
            .px(px(6.))
            .mx(px(-6.))
            .rounded(px(ui::RADIUS))
            .text_size(px(13.))
            .text_color(muted)
            .child(label)
            .when(folded, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .child(ui::icon_small(match open {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
            });
        h_flex().w_full().child(fold).into_any_element()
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

    /// 回答下面：复制这一轮的回答。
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
            .ml(px(-4.))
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

    /// 这一轮改了的文件：一行「N 个文件 +a −b」，点开列出每个文件和对比（只有一个文件时直接是对比）。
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
        let (muted, fg, primary, hover, border, bg, panel, success, danger) = (
            theme.muted_foreground,
            theme.foreground,
            theme.primary,
            theme.list_hover,
            theme.border,
            theme.background,
            theme.secondary,
            theme.success,
            theme.danger,
        );
        let toggle_key = key.clone();
        let header = h_flex()
            .id(SharedString::from(format!("chat-chg-{key}")))
            .w_full()
            .min_h(px(36.))
            .gap(px(8.))
            .px(px(12.))
            .text_size(px(13.))
            .text_color(fg)
            .cursor_pointer()
            .hover(|s| s.bg(hover))
            .child(ui::icon(IconName::FileDiff).text_color(muted))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tf!("{n} 个文件", n = changes.len().to_string())),
            )
            .when(added > 0, |el| {
                el.child(count_text(format!("+{added}"), success))
            })
            .when(removed > 0, |el| {
                el.child(count_text(format!("−{removed}"), danger))
            })
            .child(div().flex_1())
            .when(!open, |el| {
                el.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(primary)
                        .child(tr("查看改动")),
                )
            })
            .child(
                ui::icon_small(match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                })
                .text_color(muted),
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
                    .px(px(12.))
                    .border_t_1()
                    .border_color(border)
                    .bg(bg)
                    .text_size(px(13.))
                    .child(
                        ui::clipped(
                            SharedString::from(format!("chat-chg-t-{key}-{index}")),
                            short_path(&change.path, &cwd),
                        )
                        .flex_1()
                        .font_family(fonts::mono())
                        .text_size(px(12.5))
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
                            .child(
                                ui::icon_small(match sub_open {
                                    true => IconName::ChevronDown,
                                    false => IconName::ChevronRight,
                                })
                                .text_color(muted),
                            )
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
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(border)
            .bg(panel.opacity(0.35))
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
            .child(div().text_xs().text_color(muted).child(match queued {
                true => tr("已排队，Claude Code 本轮结束后发送"),
                false => tr("正在发送…"),
            }))
            .into_any_element()
    }

    fn render_working(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (primary, muted) = (theme.primary, theme.muted_foreground);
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
            .min_h(px(26.))
            .text_size(px(13.))
            .text_color(muted)
            .child(Busy::new().xsmall().color(primary))
            .child(text)
            .into_any_element()
    }

    /// 等确认：固定在输入框上方。问的是什么、要做的事，下面是终端里的那几个选项（按钮发数字键）。
    fn render_confirm(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(prompt) = self.screen.prompt.clone() else {
            return div().into_any_element();
        };
        let call = self.confirm_call.clone();
        let theme = cx.theme();
        let (warning, muted, bg, border, primary, fg, hover) = (
            theme.warning,
            theme.muted_foreground,
            theme.background,
            theme.border,
            theme.primary,
            theme.foreground,
            theme.list_hover,
        );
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
        let buttons = prompt.options.iter().map(|option| {
            let key = option.key;
            let shown = prompt_id(&prompt);
            let label = option_label(&option.label);
            let original = option.label.clone();
            let first = key == 1;
            h_flex()
                .id(("chat-option", key as usize))
                .h(px(30.))
                .px(px(10.))
                .gap(px(8.))
                .rounded(px(ui::RADIUS))
                .text_size(px(13.))
                .cursor_pointer()
                .text_color(if first { white() } else { fg })
                .when(first, |el| {
                    el.bg(primary).hover(|s| s.bg(primary.opacity(0.9)))
                })
                .when(!first, |el| {
                    el.border_1()
                        .border_color(border)
                        .bg(bg)
                        .hover(|s| s.bg(hover))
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
                .on_click(cx.listener(move |this, _, _, cx| this.choose(key, Some(shown), cx)))
        });
        let card = v_flex()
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
            .child(h_flex().gap(px(8.)).flex_wrap().children(buttons));
        div()
            .w_full()
            .flex_none()
            .flex()
            .justify_center()
            .px(px(24.))
            .pb(px(8.))
            .child(div().w_full().max_w(px(COLUMN)).child(card))
            .into_any_element()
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
        let (border, bg, muted, primary, fg, panel, warning, danger) = (
            theme.input,
            theme.background,
            theme.muted_foreground,
            theme.primary,
            theme.foreground,
            theme.secondary,
            theme.warning,
            theme.danger,
        );
        let blocked = self.blocked(cx);
        let has = self.has_draft(cx);
        let busy = self.chat.status == "busy";
        let stop = busy && !has && self.chat.session.is_some();
        let can_send = has && blocked.is_none();
        // 弹着确认框：发出去就是拒绝并说明（只打了一个选项的数字时是选它）
        let reject = can_send && self.confirm_visible() && self.typed_option(cx).is_none();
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
            _ => tr("输入 / 查看命令").into(),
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
        let send = if stop {
            div()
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
                .tooltip(|window, cx| ui::tip(tr("停止"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else if reject {
            div()
                .id("chat-reject")
                .h(px(30.))
                .px(px(12.))
                .flex_none()
                .rounded(px(8.))
                .bg(danger)
                .text_color(white())
                .text_size(px(13.))
                .flex()
                .items_center()
                .cursor_pointer()
                .child(tr("拒绝并发送"))
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        } else {
            div()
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
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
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
                                        .tooltip(tr("添加图片或文件（拖放或 Ctrl+V 粘贴）"))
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
        // 弹着确认框时，输入框的占位字说明发出去就是拒绝
        let confirm = self.confirm_visible();
        if self.placeholder_reject != Some(confirm) {
            self.placeholder_reject = Some(confirm);
            let text = match confirm {
                true => tr("输入说明，发送即拒绝"),
                false => tr("输入消息，Enter 发送，Shift+Enter 换行"),
            };
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
        let bg = cx.theme().background;
        let rows = list(
            self.list.clone(),
            cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
        )
        .size_full()
        .pb(px(16.));
        let dock = confirm.then(|| self.render_confirm(cx));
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
            .children(dock)
            .child(composer)
            .children(zoom)
    }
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
    }
}

/// 确认框里要做的事，照屏幕上框里的字（见 [`Prompt::body`]）：命令照原样；对比、新文件的内容照终端里的
/// 样子带行号，加的、删的行带底色。没有虚线框的写框里的说明。
fn screen_what(prompt: &Prompt, command: bool, cx: &App) -> Option<AnyElement> {
    if prompt.body.is_empty() {
        let text = prompt.head.get(1..).unwrap_or_default().join("\n");
        return (!text.is_empty()).then(|| {
            div()
                .text_size(px(13.))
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
            .text_size(px(12.5))
            .line_height(px(19.))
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
        .text_size(px(13.))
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
        .text_size(px(14.))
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
                .text_size(px(13.))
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
        .text_size(px(13.))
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
        .text_size(px(11.5))
        .text_color(color)
        .whitespace_nowrap()
        .child(text.to_string())
        .into_any_element()
}

fn count_text(text: String, color: Hsla) -> AnyElement {
    div()
        .flex_none()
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
