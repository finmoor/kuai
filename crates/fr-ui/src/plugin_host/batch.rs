//! 几个插件一起装、一起启用。勾着哪些、下一步做什么由 [`fr_front::batch::Batch`] 算，这里逐个发给主机、弹
//! 确认框。
//!
//! 在哪个窗口点的，就在哪个窗口问；那个窗口关了当没确认。

use std::rc::Rc;

use fr_core::library::Listing;
use fr_front::batch::{BatchConfirm, BatchItem, BatchPick};
use fr_front::store::StoreHere;
use gpui_kit::component::Icon;

use super::*;
use crate::ui::Faces as _;

/// 确认框里的清单最高多高，矮的窗口里再让出标题和按钮
const TALL: f32 = 330.;
const AROUND: f32 = 300.;

impl HostPlugins {
    pub fn batch(&self) -> &Batch {
        &self.batch
    }

    /// 勾上、取消一个；`source` 见 [`Batch::toggle`]。
    pub fn tick(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        self.forget_gone(cx);
        self.batch.toggle(name, source);
        cx.notify();
    }

    /// 「全选」。
    pub fn tick_rest(&mut self, rest: &[BatchPick], cx: &mut Context<Self>) {
        self.forget_gone(cx);
        self.batch.pick(rest);
        cx.notify();
    }

    /// 「取消选择」。
    pub fn tick_none(&mut self, cx: &mut Context<Self>) {
        self.forget_gone(cx);
        self.batch.clear();
        cx.notify();
    }

    /// 关掉做完以后的那一条。
    pub fn shut_batch(&mut self, cx: &mut Context<Self>) {
        self.batch.shut();
        cx.notify();
    }

    /// 做勾着的，见 [`Batch::start`]。上一回的还等着确认（在别的窗口问着）的，在这里接着问。
    pub fn start_batch(
        &mut self,
        enable: bool,
        listing: &Listing,
        here: &StoreHere,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.forget_gone(cx);
        let none = Plugins::default();
        let plugins = self.list.as_ref().map_or(&none, |(list, _)| list);
        (self.batch).start(enable, listing, plugins, &self.works, here);
        self.go_on(window, cx);
    }

    /// 一个接一个做，到没有了、要确认了为止。
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.running = true;
        cx.notify();
        let front = window.window_handle();
        // 照主机刚回的那一份，不看 `list`：断开以后它没有了，没做的会说成「未安装」
        let mut seen = self.plugins().cloned().unwrap_or_default();
        cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this, cx| {
                    let call = this.batch.next(&seen);
                    cx.notify();
                    call.map(|call| (call, this.app.read(cx).live_conn(&this.key)))
                });
                let Ok(Some((call, conn))) = next else {
                    break;
                };
                let (list, error) = match conn {
                    None => (None, tr("主机未连接").to_string()),
                    Some(conn) => match conn.plugins(call.method, call.params).await {
                        Ok(list) => (Some(list), String::new()),
                        Err(err) => {
                            log::warn!(
                                "Plugin {}, method {} failed: {err:#}",
                                call.name,
                                call.method
                            );
                            // 是不是因为又变了，重读一遍才知道
                            let now = conn.plugins(method::LIST, json!({})).await;
                            (now.ok(), format!("{err:#}"))
                        }
                    },
                };
                if let Some(list) = &list {
                    seen = list.clone();
                }
                let told = this.update(cx, |this, cx| {
                    if let Some(list) = list {
                        this.changed(list);
                    }
                    this.batch.done(&error);
                    cx.notify();
                });
                if told.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.running = false;
                cx.notify();
            })
            .ok();
            let asked = cx.update_window(front, |_, window, cx| {
                this.update(cx, |this, cx| this.batch_dialog(window, cx))
                    .ok();
            });
            if asked.is_err() {
                this.update(cx, |this, cx| {
                    this.batch.refuse();
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// 开着确认框的窗口关了：当没确认，不然一直等着它，别的窗口里勾选不动。
    fn forget_gone(&mut self, cx: &mut Context<Self>) {
        if (self.asking).is_some_and(|front| !cx.windows().contains(&front)) {
            self.asking = None;
            self.batch.refuse();
        }
    }

    /// 等着确认的还是框里写着的 `seen`：在别的窗口答过了、又开始了另一批的，不能拿这个框答。
    fn asks(&self, seen: &BatchConfirm) -> bool {
        self.batch.confirm() == Some(seen)
    }

    fn refuse_batch(&mut self, seen: &BatchConfirm, cx: &mut Context<Self>) {
        if self.asks(seen) {
            self.batch.refuse();
            cx.notify();
        }
    }

    fn agree_batch(&mut self, seen: &BatchConfirm, window: &mut Window, cx: &mut Context<Self>) {
        if self.asks(seen) {
            self.batch.agree();
            self.go_on(window, cx);
        }
    }

    /// 等着确认的问一句：逐个列出启用后能做什么。同单个的，回车不算，要点「启用」。
    fn batch_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.batch.confirm().cloned().map(Rc::new) else {
            return;
        };
        self.asking = Some(window.window_handle());
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, cx| {
            let refuse = {
                let (page, seen) = (page.clone(), confirm.clone());
                move |cx: &mut App| {
                    page.update(cx, |page, cx| page.refuse_batch(&seen, cx))
                        .ok();
                }
            };
            let (shut, page, seen) = (refuse.clone(), page.clone(), confirm.clone());
            dialog
                .title(confirm.title.clone())
                .w(px(560.))
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| shut(cx))
                .child(asked(&confirm, window, cx))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    refuse(cx);
                                }),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(confirm.button.clone())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    page.update(cx, |page, cx| page.agree_batch(&seen, window, cx))
                                        .ok();
                                }),
                        ),
                )
        });
    }
}

/// 确认框里的：共通的一句，下面一个插件一格。
fn asked(confirm: &BatchConfirm, window: &Window, cx: &App) -> Div {
    let border = cx.theme().border;
    let room = (window.viewport_size().height.as_f32() - AROUND).max(120.);
    let items = confirm.items.iter().enumerate().map(|(at, item)| {
        asked_one(at, item, cx).when(at > 0, |line| line.border_t_1().border_color(border))
    });
    v_flex()
        .gap(px(12.))
        .text_sm()
        .when(!confirm.lead.is_empty(), |body| {
            body.child(div().whitespace_normal().child(confirm.lead.clone()))
        })
        .child(
            v_flex()
                .id("batch-asked")
                .w_full()
                .max_h(px(room.min(TALL)))
                .overflow_y_scroll()
                .rounded(px(12.))
                .card_face(cx)
                .children(items),
        )
}

fn asked_one(at: usize, item: &BatchItem, cx: &App) -> impl Styled + ParentElement + IntoElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let small = || {
        div()
            .whitespace_normal()
            .text_size(ui::text_px(12.5))
            .line_height(relative(1.6))
            .text_color(muted)
    };
    let icon = Icon::empty().path(format!("icons/{}.svg", item.icon));
    let head = h_flex()
        .items_baseline()
        .gap(px(8.))
        .child(
            ui::clipped(("batch-name", at), item.name.clone())
                .flex_shrink(1.)
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(muted)
                .child(item.version.clone()),
        )
        .child(
            div().flex_1().min_w(px(60.)).flex().justify_end().child(
                ui::clipped(("batch-source", at), item.source.clone())
                    .text_size(ui::text_px(12.5))
                    .text_color(muted),
            ),
        );
    h_flex()
        .id(("batch-item", at))
        .test_support()
        .aria_label(item.name.clone())
        .flex_none()
        .w_full()
        .items_start()
        .gap(px(11.))
        .px(px(14.))
        .py(px(11.))
        .child(
            icon.flex_none()
                .size(px(16.))
                .mt(px(2.))
                .text_color(ui::tones(cx).icon),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(head)
                .when(!item.lead.is_empty(), |body| {
                    body.child(small().child(item.lead.clone()))
                })
                .when(!item.points.is_empty(), |body| {
                    body.child(small().child(points(&item.points, muted)))
                })
                .when(!item.run.is_empty(), |body| {
                    body.child(
                        small()
                            .mt(px(3.))
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .child(item.run.clone()),
                    )
                }),
        )
}
