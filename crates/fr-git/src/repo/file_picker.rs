//! 选一个已跟踪的文件：看它的历史或逐行追溯。
//!
//! 没有改动的文件不在「本地修改」里，右键菜单够不着；这里列出 `git ls-files` 的全部文件，
//! 输入几个字筛选，上下键选，回车看文件历史，也可以点右边的「逐行追溯」。

use fr_core::i18n::tr;
use fr_core::tf;
use futures::future::BoxFuture;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use fr_core::file_pick::{filter as filter_files, with_dirs as core_dirs};

/// 选中了一个文件。`blame` 为真是要看逐行追溯，否则看文件历史。
pub(super) struct Picked {
    pub(crate) path: String,
    pub(crate) blame: bool,
}

enum Files {
    Loading,
    Ready(Vec<SharedString>),
    Failed(SharedString),
}

pub(super) struct FilePicker {
    input: Entity<InputState>,
    files: Files,
    selected: usize,
    _load: Task<()>,
    _subscription: Subscription,
}

impl EventEmitter<Picked> for FilePicker {}

impl FilePicker {
    pub(super) fn new(
        list: BoxFuture<'static, anyhow::Result<Vec<String>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("文件名或路径关键字")));
        let subscription = cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.selected = 0;
                cx.notify();
            }
        });
        let load = cx.spawn(async move |this, cx| {
            let files = match list.await {
                Ok(list) => Files::Ready(with_dirs(list)),
                Err(err) => Files::Failed(tf!("无法读取文件列表：{err}", err).into()),
            };
            this.update(cx, |this, cx| {
                this.files = files;
                cx.notify();
            })
            .ok();
        });
        Self {
            input,
            files: Files::Loading,
            selected: 0,
            _load: load,
            _subscription: subscription,
        }
    }

    /// 匹配的文件（最多 `MAX_ROWS` 个）和匹配的总数。
    fn matches(&self, cx: &App) -> (Vec<SharedString>, usize) {
        let Files::Ready(files) = &self.files else {
            return (Vec::new(), 0);
        };
        let needle = self.input.read(cx).value().trim().to_lowercase();
        filter_files(files, &needle)
    }

    fn pick_selected(&mut self, blame: bool, cx: &mut Context<Self>) {
        let (rows, _) = self.matches(cx);
        if let Some(path) = rows.get(self.selected.min(rows.len().saturating_sub(1))) {
            cx.emit(Picked {
                path: path.to_string(),
                blame,
            });
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.matches(cx).0.len();
        if count == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.selected = (self.selected + 1) % count,
            "up" => self.selected = (self.selected + count - 1) % count,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// 跟踪着的文件（`repo.files`）加上各级目录（[`fr_core::file_pick::with_dirs`]）。
fn with_dirs(list: Vec<String>) -> Vec<SharedString> {
    core_dirs(list)
        .into_iter()
        .map(SharedString::from)
        .collect()
}

impl Render for FilePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list_height = (window.viewport_size().height - px(280.)).clamp(px(120.), px(380.));
        let theme = cx.theme();
        let (muted, hover, active, danger) = (
            theme.muted_foreground,
            theme.list_hover,
            fr_ui::ui::tones(cx).select_pop,
            theme.danger,
        );
        let (matches, total) = self.matches(cx);
        let selected = self.selected.min(matches.len().saturating_sub(1));
        let shown = matches.len();
        let rows: Vec<AnyElement> = matches
            .into_iter()
            .enumerate()
            .map(|(ix, path)| {
                let (for_history, for_blame) = (path.to_string(), path.to_string());
                let is_dir = path.ends_with('/');
                h_flex()
                    .id(ix)
                    .px_2()
                    .h(px(26.))
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(ix == selected, |row| row.bg(active))
                    .hover(|s| s.bg(hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(Picked {
                            path: for_history.clone(),
                            blame: false,
                        })
                    }))
                    .when(is_dir, |row| {
                        row.child(
                            fr_ui::ui::icon_small(gpui_kit::assets::IconName::Folder)
                                .flex_none()
                                .text_color(muted),
                        )
                    })
                    .child(fr_ui::ui::clipped("path", path).flex_1().text_sm())
                    // 目录没有逐行追溯
                    .when(!is_dir, |row| {
                        row.child(
                            Button::new(("blame", ix))
                                .xsmall()
                                .ghost()
                                .label(tr("逐行追溯"))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(Picked {
                                        path: for_blame.clone(),
                                        blame: true,
                                    })
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect();
        let note: Option<(SharedString, Hsla)> = match &self.files {
            Files::Loading => Some((tr("正在读取文件列表…").into(), muted)),
            Files::Failed(err) => Some((err.clone(), danger)),
            Files::Ready(_) if total == 0 => Some((tr("没有匹配的文件").into(), muted)),
            Files::Ready(_) if total > shown => Some((
                tf!("{total} 个匹配项 · 显示前 {shown} 个", total, shown).into(),
                muted,
            )),
            Files::Ready(_) => None,
        };
        v_flex()
            .gap_2()
            .capture_key_down(cx.listener(Self::on_key))
            .child(fr_ui::ui::input(&self.input, cx))
            .child(
                div()
                    .id("file-picker-list")
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .child(v_flex().gap_0p5().children(rows)),
            )
            .children(
                note.map(|(text, color)| div().px_2().text_xs().text_color(color).child(text)),
            )
    }
}

/// 把选文件的对话框弹出来。
pub(super) fn open(picker: Entity<FilePicker>, window: &mut Window, cx: &mut App) {
    let first_build = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        // 对话框打开的那一刻焦点会被它拿走，打开后再放到输入框
        if first_build.replace(false) {
            let input = picker.read(cx).input.clone();
            input.focus_handle(cx).focus(window, cx);
        }
        let on_enter = picker.clone();
        dialog
            .title(tr("选择文件"))
            .w(px(640.))
            .on_ok(move |_, _, cx| {
                on_enter.update(cx, |picker, cx| picker.pick_selected(false, cx));
                false
            })
            .child(picker.clone())
    });
}
