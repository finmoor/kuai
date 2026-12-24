//! 「插件源」对话框（原型 plugin-sources.html）：插件库里的插件来自哪些 git 仓库。官方的内置，别人的在这里
//! 添加、移除。一行一行由 [`fr_front::store::source_rows`] 算。

use std::cell::Cell;

use fr_core::i18n::tr;
use fr_front::store::SourceRow;
use fr_ui::{failure, leave, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::store::{KEPT, message, tile};
use super::{PluginsPage, chip};

pub(super) struct Sources {
    page: WeakEntity<PluginsPage>,
    /// 填着的地址；关掉再打开还在
    url: Entity<InputState>,
    /// 对话框开着
    open: bool,
    adding: bool,
    removing: bool,
    /// 没加成的原因
    bad: String,
    scroll: ScrollHandle,
    _watch: [Subscription; 2],
}

impl PluginsPage {
    pub(super) fn sources_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        let sources = (self.sources)
            .get_or_insert_with(|| cx.new(|cx| Sources::new(&page, window, cx)))
            .clone();
        sources.update(cx, |this, _| {
            this.open = true;
            this.bad.clear();
        });
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                (sources.read(cx).url.focus_handle(cx)).focus(window, cx);
            }
            let (enter, closing, shut) = (sources.clone(), sources.clone(), sources.clone());
            dialog
                .title(tr("插件源"))
                .w(px(580.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |this, cx| this.add(window, cx));
                    false
                })
                .on_close(move |_, _, cx| closing.update(cx, |this, _| this.open = false))
                .child(sources.clone())
                .footer(DialogFooter::new().child(
                    Button::new("sources-close").label(tr("关闭")).on_click(
                        move |_, window, cx| {
                            shut.update(cx, |this, _| this.open = false);
                            window.close_dialog(cx);
                        },
                    ),
                ))
        });
    }
}

impl Sources {
    fn new(page: &Entity<PluginsPage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let hint = tr("git 地址，例如 https://github.com/acme/kuai-plugins");
        let url = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        Self {
            _watch: [
                cx.observe(page, |_, _, cx| cx.notify()),
                cx.subscribe(&url, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.bad.clear();
                        cx.notify();
                    }
                }),
            ],
            page: page.downgrade(),
            url,
            open: false,
            adding: false,
            removing: false,
            bad: String::new(),
            scroll: ScrollHandle::new(),
        }
    }

    fn typed(&self, cx: &App) -> String {
        self.url.read(cx).value().trim().to_string()
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.typed(cx);
        let conn = (self.page.upgrade()).and_then(|page| page.read(cx).live(cx));
        let Some(conn) = conn.filter(|_| !self.adding && !url.is_empty()) else {
            return;
        };
        self.adding = true;
        self.bad.clear();
        cx.notify();
        let asking = async move {
            let added = conn.add_plugin_source(&url).await;
            added.map_err(|err| format!("{err:#}"))?;
            Ok(conn.plugin_store(&KEPT).await)
        };
        leave::wait(asking, window, cx, |this, got, window, cx| {
            this.adding = false;
            cx.notify();
            match got {
                Ok(listing) => {
                    this.url.update(cx, |url, cx| url.set_value("", window, cx));
                    // 新加的在最后
                    this.scroll.scroll_to_bottom();
                    this.page
                        .update(cx, |page, cx| page.moved(listing, cx))
                        .ok();
                }
                Err(err) if this.open => this.bad = err,
                // 读一个仓库可能要一阵：等的时候关掉了，就弹出来说
                Err(err) => window.push_notification(failure::from_text(&err), cx),
            }
        });
    }

    fn ask_remove(&mut self, row: &SourceRow, window: &mut Window, cx: &mut Context<Self>) {
        let url = row.url.clone();
        let Some(ask) = row.ask.clone() else {
            return self.remove(url, window, cx);
        };
        let this = cx.entity().downgrade();
        let go = move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.remove(url.clone(), window, cx))
                .ok();
        };
        ui::confirm_in(ask.title, ask.body, ask.button, true, window, cx, go);
    }

    fn remove(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let conn = (self.page.upgrade()).and_then(|page| page.read(cx).live(cx));
        let Some(conn) = conn.filter(|_| !self.removing) else {
            return;
        };
        self.removing = true;
        cx.notify();
        let asking = async move {
            let removed = conn.remove_plugin_source(&url).await;
            removed.map_err(|err| format!("{err:#}"))?;
            Ok(conn.plugin_store(&KEPT).await)
        };
        leave::wait(asking, window, cx, |this, got, window, cx| {
            this.removing = false;
            cx.notify();
            match got {
                Ok(listing) => {
                    this.page
                        .update(cx, |page, cx| page.moved(listing, cx))
                        .ok();
                }
                Err(err) => window.push_notification(failure::from_text(&err), cx),
            }
        });
    }

    /// `live` 是连着主机，`reading` 是正在读插件库。
    fn row(
        &self,
        at: usize,
        row: SourceRow,
        (live, reading): (bool, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let icon = match row.removable {
            true => "folder-git-2",
            false => "package",
        };
        let note = ui::text_px(12.5);
        h_flex()
            .id(("source-row", at))
            .test_support()
            .aria_label(row.label.clone())
            .flex_none()
            .gap(px(12.))
            .min_h(px(60.))
            .py(px(9.))
            .pl(px(14.))
            .pr(px(12.))
            .when(at > 0, |line| line.border_t_1().border_color(border))
            .child(tile(icon, 32., 16., 8., cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(8.))
                            .child(
                                ui::clipped(("source-name", at), row.label.clone())
                                    .text_size(ui::text_px(14.))
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .when(!row.chip.is_empty(), |line| {
                                line.child(chip(row.chip.clone(), "", cx))
                            }),
                    )
                    .when(!row.address.is_empty(), |text| {
                        let (id, address) = (("source-address", at), row.address.clone());
                        text.child(
                            ui::clipped_with_tip(id, address, row.url.clone())
                                .text_xs()
                                .font_family(fr_ui::fonts::mono())
                                .text_color(muted),
                        )
                    })
                    .child(match row.bad {
                        true => div()
                            .id(("source-note", at))
                            .test_support()
                            .aria_label(row.note.clone())
                            .text_size(note)
                            .text_color(danger)
                            .whitespace_normal()
                            .child(row.note.clone()),
                        false => ui::clipped(("source-note", at), row.note.clone())
                            .test_support()
                            .aria_label(row.note.clone())
                            .text_size(note)
                            .text_color(muted),
                    }),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .when(row.bad, |tools| {
                        tools.child(
                            Button::new(("source-retry", at))
                                .small()
                                .outline()
                                .label(tr("重试"))
                                .disabled(!live || reading)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.page
                                        .update(cx, |page, cx| page.load_store(true, cx))
                                        .ok();
                                })),
                        )
                    })
                    .when(row.removable, |tools| {
                        tools.child(
                            Button::new(("source-remove", at))
                                .small()
                                .outline()
                                .label(tr("移除"))
                                .disabled(!live || self.removing)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.ask_remove(&row, window, cx)
                                })),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for Sources {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(page) = self.page.upgrade() else {
            return div().into_any_element();
        };
        let page = page.read(cx);
        let (rows, live, reading) = (page.origins(cx), page.live(cx).is_some(), page.reading);
        let theme = cx.theme();
        let (muted, danger, border, card) = (
            theme.muted_foreground,
            theme.danger,
            theme.border,
            theme.sidebar,
        );
        let empty = rows.is_empty().then(|| {
            let text = match live {
                true => tr("正在读取…"),
                false => tr("主机未连接"),
            };
            message(text.to_string(), muted)
        });
        let rows: Vec<_> = (rows.into_iter().enumerate())
            .map(|(at, row)| self.row(at, row, (live, reading), cx))
            .collect();
        // 窗口矮时只有列表在里面滚：对话框的上边空一成，列表以外的约 220 高
        let room = (window.viewport_size().height * 0.9 - px(220.)).max(px(130.));
        let ready = live && !self.adding && !self.typed(cx).is_empty();
        let tip = match self.bad.is_empty() {
            true => tr("插件以您的身份在此主机上运行，Kuai 不审查第三方插件。").to_string(),
            false => self.bad.clone(),
        };
        v_flex()
            .text_sm()
            .child(
                div()
                    .relative()
                    .border_1()
                    .border_color(border)
                    .rounded(px(8.))
                    .bg(card)
                    .child(
                        v_flex()
                            .id("source-list")
                            .max_h(px(330.).min(room))
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .children(empty)
                            .children(rows),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .child(
                h_flex()
                    .mt(px(16.))
                    .gap(px(8.))
                    .child(
                        div()
                            .id("source-url")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.url)
                                    .aria_label(tr("git 地址"))
                                    .readonly(self.adding),
                            ),
                    )
                    .child(
                        Button::new("source-add")
                            .primary()
                            .label(match self.adding {
                                true => tr("正在读取…"),
                                false => tr("添加"),
                            })
                            // 有图标的才画得出转圈
                            .when(self.adding, |button| {
                                button.icon(ui::icon(IconName::LoaderCircle))
                            })
                            .loading(self.adding)
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
            .child(
                div()
                    .id("source-tip")
                    .test_support()
                    .aria_label(tip.clone())
                    .mt(px(7.))
                    .text_size(ui::text_px(12.5))
                    .text_color(if self.bad.is_empty() { muted } else { danger })
                    .whitespace_normal()
                    .child(tip),
            )
            .into_any_element()
    }
}
