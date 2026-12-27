//! 「导出对话」对话框：选格式、文件名，在这台电脑上选存到哪。会话的右键菜单、归档页、结束了的运行都从这里开；
//! 内容由主机的 kuaid 写好（`chat.export`）。

use fr_channel::Connection;
use fr_core::export::{self, Format, MARKDOWN};
use fr_core::protocol::Archived;
use gpui_kit::component::dialog::DialogFooter;

use super::*;

struct ExportChat {
    conn: Arc<Connection>,
    /// 会话的编号；归档的带 [`fr_core::protocol::ARCHIVE_TERM`]，运行的带 [`fr_core::protocol::RUN_TERM`]
    term: String,
    formats: Vec<Format>,
    picked: usize,
    name: Entity<InputState>,
    exporting: bool,
    error: Option<SharedString>,
    _watch: Subscription,
}

impl TermOverview {
    /// 「导出对话…」：`title` 是会话的名字，当默认的文件名。
    pub(crate) fn export_chat(
        &mut self,
        machine: &str,
        term: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.app.read(cx).live_conn(machine) else {
            return;
        };
        let view = cx.new(|cx| ExportChat::new(conn, term.to_string(), title, window, cx));
        let first_build = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                let name = view.read(cx).name.clone();
                name.focus_handle(cx).focus(window, cx);
            }
            let (enter, submit) = (view.clone(), view.clone());
            let ready = view.read(cx).ready(cx);
            dialog
                .title(tr("导出对话"))
                .w(px(480.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |this, cx| this.export(window, cx));
                    false
                })
                .child(view.clone())
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("export-chat-ok")
                                .primary()
                                .label(tr("导出…"))
                                .disabled(!ready)
                                .on_click(move |_, window, cx| {
                                    submit.update(cx, |this, cx| this.export(window, cx));
                                }),
                        ),
                )
        });
    }

    /// 导出一条归档的对话。
    pub(super) fn export_archive(
        &mut self,
        machine: &str,
        info: &Archived,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = Self::archive_label(machine, info, cx);
        let term = format!("{}{}", fr_core::protocol::ARCHIVE_TERM, info.id);
        self.export_chat(machine, &term, &title, window, cx);
    }
}

impl ExportChat {
    fn new(
        conn: Arc<Connection>,
        term: String,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let formats = vec![Format::markdown()];
        let value = export::file_name(title, &formats[0].extension);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let watch = cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        // 插件带来的格式：问到了再加上
        let asked = conn.chat_formats();
        cx.spawn(async move |this, cx| {
            let formats = asked.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                if !formats.is_empty() {
                    this.formats = formats;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        ExportChat {
            conn,
            term,
            formats,
            picked: 0,
            name,
            exporting: false,
            error: None,
            _watch: watch,
        }
    }

    fn ready(&self, cx: &App) -> bool {
        !self.exporting && !self.name.read(cx).value().trim().is_empty()
    }

    /// 换格式：文件名的扩展名跟着换。
    fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(old), Some(new)) = (self.formats.get(self.picked), self.formats.get(index))
        else {
            return;
        };
        let name = self.name.read(cx).value().to_string();
        let name = export::with_extension(&name, &old.extension, &new.extension);
        self.name
            .update(cx, |state, cx| state.set_value(name, window, cx));
        self.picked = index;
        self.error = None;
        cx.notify();
    }

    /// 选好存到哪再写：取消了对话框还在。
    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let name = self.name.read(cx).value().trim().to_string();
        let format = (self.formats.get(self.picked))
            .map(|format| format.id.clone())
            .unwrap_or_default();
        let (conn, term) = (self.conn.clone(), self.term.clone());
        self.exporting = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = match fr_ui::shell::pick_save_path(name, cx).await {
                Some(path) => Some(save(&conn, &term, &format, path, cx).await),
                None => None,
            };
            this.update_in(cx, |this, window, cx| {
                this.exporting = false;
                match done {
                    Some(Ok(())) => window.close_dialog(cx),
                    Some(Err(text)) => this.error = Some(text.into()),
                    None => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

async fn save(
    conn: &Connection,
    term: &str,
    format: &str,
    path: std::path::PathBuf,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    let done = (conn.chat_export(term, format).await).map_err(|err| format!("{err:#}"))?;
    let shown = path.display().to_string();
    cx.background_spawn(async move { std::fs::write(&path, done.text) })
        .await
        .map_err(|err| tf!("无法写入 {path}：{err}", path = shown, err = err))
}

impl Render for ExportChat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let picked = self.picked;
        let labels: Vec<String> = self.formats.iter().map(Format::label).collect();
        let current = labels.get(picked).cloned().unwrap_or_default();
        let markdown = (self.formats.get(picked)).is_some_and(|format| format.id == MARKDOWN);
        let view = cx.entity().downgrade();
        let menu = move |mut menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            for (index, label) in labels.iter().enumerate() {
                let view = view.clone();
                menu = menu.item(
                    PopupMenuItem::new(label.clone())
                        .checked(index == picked)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| this.pick(index, window, cx))
                                .ok();
                        }),
                );
            }
            menu
        };
        let row = |name: &'static str, body: AnyElement| {
            h_flex()
                .gap(px(12.))
                .child(
                    div()
                        .w(px(64.))
                        .flex_none()
                        .text_size(ui::text_px(13.))
                        .text_color(muted)
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(body))
        };
        v_flex()
            .gap(px(10.))
            .child(row(
                tr("格式"),
                ui::field_button(Button::new("export-chat-format"), cx)
                    .label(current)
                    .dropdown_caret(true)
                    .dropdown_menu(menu)
                    .into_any_element(),
            ))
            .child(row(
                tr("文件名"),
                ui::input(&self.name, cx).into_any_element(),
            ))
            .when(markdown, |body| {
                body.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr("较长的命令输出仅保留开头和结尾。")),
                )
            })
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(ui::text_px(13.))
                        .text_color(danger)
                        .whitespace_normal()
                        .child(error),
                )
            })
    }
}
