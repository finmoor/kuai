//! 一个插件的日志（`plugin.log`）：和它收发的消息、它写到标准错误输出的。开着时新的跟着来，停在最底下的
//! 跟着滚。一条只给前面一段（[`LogAsk::cut`]），点「共 N KB」再要长的。

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use fr_channel::Connection;
use fr_core::i18n::{tr, tr_key};
use fr_core::plugins::{LogAsk, LogKind, LogLine};
use fr_core::protocol::ApiError;
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::text::human_size;
use fr_ui::ui;
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 开着的时候最多留几条，多了去掉最早的
const MOST: usize = 5000;
/// 点开以后一条最多画多少字节：再多画起来慢，复制的是全部
const WHOLE: usize = 64 * 1024;

struct PluginLog {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    name: String,
    /// 跟着看的是哪条连接：断了重连上再看一遍
    conn: Weak<Connection>,
    /// 还没来第一块的是 None
    lines: Option<Vec<LogLine>>,
    /// 点开过的那几条
    whole: HashMap<u64, SharedString>,
    error: Option<SharedString>,
    list: ListState,
    follow: Option<Task<()>>,
    _watch: Subscription,
}

/// 打开主机 `key` 上插件 `name` 的日志。
pub fn open(app: &Entity<AppState>, key: &str, name: &str, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let mut view = PluginLog {
            app: app.clone(),
            key: key.to_string(),
            name: name.to_string(),
            conn: Weak::new(),
            lines: None,
            whole: HashMap::new(),
            error: None,
            list,
            follow: None,
            _watch: cx.observe(app, |this: &mut PluginLog, _, cx| this.start(cx)),
        };
        view.start(cx);
        view
    });
    let size = window.viewport_size();
    let height = (size.height - px(220.)).clamp(px(200.), px(560.));
    let title = tf!("日志 · {name}", name = name);
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(title.clone())
            .w((size.width - px(48.)).min(px(860.)))
            .child(div().h(height).child(view.clone()))
    });
}

fn time(line: &LogLine) -> String {
    chrono::DateTime::from_timestamp_millis(line.at as i64)
        .map(|at| {
            at.with_timezone(&chrono::Local)
                .format("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}

fn written(line: &LogLine) -> String {
    format!("{} {} {}", time(line), line.kind.mark(), line.text)
}

impl PluginLog {
    /// 跟着看；换了一条连接的从头来。
    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        if self.conn.ptr_eq(&Arc::downgrade(&conn)) {
            return;
        }
        self.conn = Arc::downgrade(&conn);
        let mut log = conn.plugin_log(&self.name, 0);
        self.follow = Some(cx.spawn(async move |this, cx| {
            let mut first = true;
            while let Some(got) = log.next().await {
                let alive = this.update(cx, |this, cx| {
                    match got {
                        Ok(got) => this.take(got.lines, std::mem::take(&mut first)),
                        Err(err) => {
                            let err = ApiError::from_anyhow(&err).message;
                            this.error = Some(tf!("读取失败：{err}", err).into());
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    fn take(&mut self, new: Vec<LogLine>, first: bool) {
        self.error = None;
        let lines = self.lines.get_or_insert_default();
        if first {
            self.list.splice(0..lines.len(), 0);
            lines.clear();
        }
        let (at, count) = (lines.len(), new.len());
        lines.extend(new);
        self.list.splice(at..at, count);
        let over = lines.len().saturating_sub(MOST);
        if over > 0 {
            lines.drain(..over);
            self.list.splice(0..over, 0);
        }
    }

    /// 第 `seq` 条要全文，最多 `cut` 字节。
    fn whole(
        &self,
        seq: u64,
        cut: usize,
        cx: &App,
    ) -> Option<impl Future<Output = Option<String>> + use<>> {
        let ask = self
            .app
            .read(cx)
            .live_conn(&self.key)?
            .plugin_log_now(&LogAsk {
                name: self.name.clone(),
                cut,
                ..LogAsk::default()
            });
        Some(async move {
            let lines = ask.await.ok()?.lines;
            lines
                .into_iter()
                .find(|line| line.seq == seq)
                .map(|line| line.text)
        })
    }

    fn unfold(&mut self, at: usize, seq: u64, cx: &mut Context<Self>) {
        let Some(ask) = self.whole(seq, WHOLE, cx) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Some(text) = ask.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.whole.insert(seq, text.into());
                this.list.remeasure_items(at..at + 1);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 复制一条，截断了的要到全文再复制。
    fn copy(&mut self, line: LogLine, cx: &mut Context<Self>) {
        let ask = match line.size {
            0 => None,
            _ => self.whole(line.seq, usize::MAX, cx),
        };
        let Some(ask) = ask else {
            return cx.write_to_clipboard(ClipboardItem::new_string(line.text));
        };
        cx.spawn(async move |_, cx| {
            let text = ask.await.unwrap_or(line.text);
            cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text)));
        })
        .detach();
    }

    fn copy_all(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<String> = self.lines.iter().flatten().map(written).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
    }

    fn render_line(&mut self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(line) = self.lines.as_ref().and_then(|lines| lines.get(at)).cloned() else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let color = match line.kind {
            LogKind::Sent => theme.info,
            LogKind::Received => theme.success,
            LogKind::Stderr => theme.danger,
            LogKind::Kuai => muted,
        };
        let whole = self.whole.get(&line.seq).cloned();
        let text = whole.clone().unwrap_or_else(|| line.text.clone().into());
        let (seq, kind) = (line.seq, line.kind);
        let more = (line.size > 0).then(|| {
            div()
                .id(("plugin-log-more", at))
                .test_support()
                .flex_none()
                .text_color(muted)
                .child(tf!("共 {size}", size = human_size(line.size)))
                // 点开过了：剩下的靠复制
                .when(whole.is_none(), |more| {
                    more.cursor_pointer()
                        .hover(|more| more.underline())
                        .on_click(cx.listener(move |this, _, _, cx| this.unfold(at, seq, cx)))
                })
        });
        let view = cx.entity().downgrade();
        h_flex()
            .id(("plugin-log-line", at))
            .test_support()
            .aria_label(written(&line))
            .w_full()
            .items_start()
            .gap(px(8.))
            .px(px(12.))
            .py(px(1.))
            .hover(|row| row.bg(hover))
            .child(div().flex_none().text_color(muted).child(time(&line)))
            .child(
                div()
                    .id("mark")
                    .flex_none()
                    .w(px(10.))
                    .text_color(color)
                    .child(kind.mark())
                    .tooltip(move |window, cx| ui::tip(kind.label(), window, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .when(kind == LogKind::Kuai, |text| text.text_color(muted))
                    .child(text),
            )
            .children(more)
            .context_menu(move |menu, _, _| {
                let (view, line) = (view.clone(), line.clone());
                menu.item(PopupMenuItem::new(tr("复制")).on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.copy(line.clone(), cx)).ok();
                }))
            })
            .into_any_element()
    }
}

impl Render for PluginLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, danger) = (theme.border, theme.muted_foreground, theme.danger);
        let empty = self.lines.as_ref().is_none_or(|lines| lines.is_empty());
        let note = match (&self.error, &self.lines) {
            (Some(_), _) => None,
            (None, None) => Some(tr_key("正在读取…")),
            (None, Some(_)) => empty.then(|| tr_key("暂无记录：插件尚未运行")),
        };
        let body = match note {
            Some(note) => div()
                .id("plugin-log-none")
                .test_support()
                .p(px(12.))
                .text_color(muted)
                .child(tr(note))
                .into_any_element(),
            None => list(
                self.list.clone(),
                cx.processor(|this, at, _, cx| this.render_line(at, cx)),
            )
            .size_full()
            .into_any_element(),
        };
        v_flex()
            .size_full()
            .gap(px(10.))
            .child(
                div()
                    .id("plugin-log")
                    .test_support()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .py(px(6.))
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .line_height(relative(1.5))
                    .child(body)
                    .vertical_scrollbar(&self.list),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(danger)
                            .children(self.error.clone()),
                    )
                    .child(
                        Button::new("plugin-log-copy")
                            .secondary()
                            .icon(ui::icon(IconName::Copy))
                            .label(tr("复制全部"))
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, _, cx| this.copy_all(cx))),
                    )
                    .child(
                        Button::new("plugin-log-close")
                            .secondary()
                            .label(tr("关闭"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    }
}
