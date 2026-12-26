//! 插件自动列出的主机（主机来源，如 Tailscale）：列表顶上什么时候更新的、「立即更新」「来源设置」，上次没更新成
//! 的原因，另存为我的主机。来源在窗口的那台主机上定时列一次（kuaid 的 `sources`），这里只看、请它马上再列。

use std::time::Duration;

use fr_core::plugins::HostSource;
use fr_front::remote::{self, RemoteSource};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::Input;

use super::hosts::Filter;
use super::ways::group_picker;
use super::*;

/// 看着的来源：读到的设置和什么时候列的。
#[derive(Default)]
pub(super) struct Sources {
    known: HashMap<String, HostSource>,
    /// 正在请它再列的
    busy: HashSet<String>,
    /// 上次读的时候名单上是什么样：变了（定时又列了一次）、连接换了再读
    seen: Option<(RemoteSource, usize)>,
    /// 每分钟再读一次；看着来源时才有
    beat: Option<Task<()>>,
}

impl SshPage {
    /// 分组树里选中的来源；搜索时没有。
    pub(super) fn shown_source(&self, cx: &App) -> Option<RemoteSource> {
        let Filter::Source(id) = &self.filter else {
            return None;
        };
        if !self.search.read(cx).value().trim().is_empty() {
            return None;
        }
        let sources = self.app.read(cx).ssh_sources(&self.home);
        sources.into_iter().find(|one| one.id == *id)
    }

    /// 来源正在列：还没列过，或者刚请它再列。
    pub(super) fn listing(&self, source: &RemoteSource) -> bool {
        source.pending || self.sources.busy.contains(&source.id)
    }

    /// 看着一个来源时：名单变了、连接换了、过了一分钟，都再读一次它的设置和时间。
    pub(super) fn follow_source(&mut self, cx: &mut Context<Self>) {
        let source = self.shown_source(cx).filter(|_| self.visible);
        let conn = self.app.read(cx).ssh_conn(&self.home);
        let (Some(source), Some(conn)) = (source, conn) else {
            (self.sources.seen, self.sources.beat) = (None, None);
            return;
        };
        let now = (source, std::sync::Arc::as_ptr(&conn) as usize);
        if self.sources.seen.as_ref() == Some(&now) {
            return;
        }
        let id = now.0.id.clone();
        self.sources.seen = Some(now);
        self.sources.beat = Some(cx.spawn(async move |this, cx| {
            loop {
                let got = conn.plugin_source(&id, false).await;
                let kept = this.update(cx, |this, cx| {
                    if let Ok(one) = got {
                        this.sources.known.insert(id.clone(), one);
                    }
                    cx.notify();
                });
                if kept.is_err() {
                    return;
                }
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
            }
        }));
    }

    /// 「立即更新」「重试」。
    fn refresh_source(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            return;
        };
        if !self.sources.busy.insert(id.to_string()) {
            return;
        }
        let (ask, id) = (conn.plugin_source(id, true), id.to_string());
        let home = self.home.clone();
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                // 窗口换了主机：两台的来源编号可能一样
                if this.home != home {
                    return;
                }
                this.sources.busy.remove(&id);
                match got {
                    Ok(one) => drop(this.sources.known.insert(id, one)),
                    Err(err) => {
                        window.push_notification(fr_ui::failure::from_text(&format!("{err:#}")), cx)
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 列表顶上选中来源时右边的：什么时候更新的、立即更新、来源设置。
    pub(super) fn source_tools(&self, source: &RemoteSource, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let busy = self.listing(source);
        let known = self.sources.known.get(&source.id);
        let when: SharedString = match (busy, known) {
            (true, _) => tr("正在更新…").into(),
            (false, Some(one)) => remote::source_when(one, hosts::now_secs()).into(),
            (false, None) => SharedString::default(),
        };
        let (id, raw) = (source.id.clone(), known.cloned());
        h_flex()
            .flex_none()
            .gap(px(4.))
            .child(
                h_flex()
                    .id("ssh-source-when")
                    .test_support()
                    .mr(px(4.))
                    .gap(px(7.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .when(busy, |row| row.child(fr_ui::marks::sticks(13.)))
                    .child(when),
            )
            .child(
                Button::new("ssh-source-refresh")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::RotateCw))
                    .tooltip(tr("立即更新"))
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.refresh_source(&id, window, cx)
                        }),
                    ),
            )
            .child(
                Button::new("ssh-source-settings")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Settings))
                    .tooltip(tr("来源设置"))
                    .disabled(raw.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(raw) = raw.clone() else { return };
                        let (page, id) = (cx.entity().downgrade(), raw.found.id.clone());
                        let home = this.home.clone();
                        crate::source_form::open(
                            &this.app,
                            &this.home,
                            raw,
                            move |one, _, cx| {
                                page.update(cx, |page, cx| {
                                    if page.home == home {
                                        page.sources.known.insert(id.clone(), one);
                                        cx.notify();
                                    }
                                })
                                .ok();
                            },
                            window,
                            cx,
                        );
                    })),
            )
    }

    /// 上次没更新成：写原因，下面列着的是之前的。
    pub(super) fn source_trouble(
        &self,
        source: &RemoteSource,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let known = self.sources.known.get(&source.id)?;
        let text = remote::source_trouble(known, hosts::now_secs());
        if text.is_empty() || self.listing(source) {
            return None;
        }
        let warning = cx.theme().warning;
        let id = source.id.clone();
        let bar =
            h_flex()
                .id("ssh-source-trouble")
                .test_support()
                .aria_label(text.clone())
                .w_full()
                .mb(px(12.))
                .pl(px(12.))
                .pr(px(10.))
                .py(px(8.))
                .gap(px(10.))
                .rounded(px(9.))
                .border_1()
                .border_color(warning.opacity(0.35))
                .bg(warning.opacity(0.08))
                .text_size(ui::text_px(13.))
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(15.))
                        .flex_none()
                        .text_color(warning),
                )
                .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                .child(
                    Button::new("ssh-source-retry")
                        .secondary()
                        .small()
                        .label(tr("重试"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.refresh_source(&id, window, cx)
                        })),
                );
        Some(bar.into_any_element())
    }

    /// 「另存为我的主机…」：以后自己改，来源的变化不再跟着。
    pub(super) fn keep_as(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let (Some(host), Some((_, source))) =
            (app.ssh_host(&self.home, id), app.ssh_found(&self.home, id))
        else {
            return;
        };
        let groups = app.ssh_groups(&self.home);
        let name = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            state.set_value(host.name.clone(), window, cx);
            state
        });
        let group = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
        let note = tf!(
            "将「{name}」另存一份，可修改名称、分组和登录方式。「{source}」中的变化不再同步到这一份。",
            name = host.name,
            source
        );
        let save = {
            let (page, name, group) = (cx.entity().downgrade(), name.clone(), group.clone());
            let id = host.id.clone();
            move |window: &mut Window, cx: &mut App| {
                let text = name.read(cx).value().trim().to_string();
                if text.is_empty() {
                    return;
                }
                let group = group.borrow().clone();
                let done = page.update(cx, |page, cx| page.keep_host(&id, text, group, window, cx));
                if done.unwrap_or(true) {
                    window.close_dialog(cx);
                }
            }
        };
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                name.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let label = |text: &'static str| {
                div()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(text)
            };
            let (now, picked) = (group.borrow().clone(), group.clone());
            let (enter, click) = (save.clone(), save.clone());
            let empty = name.read(cx).value().trim().is_empty();
            dialog
                .title(tr("另存为我的主机"))
                .w(px(440.))
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    false
                })
                .child(
                    v_flex()
                        .pt(px(4.))
                        .gap(px(14.))
                        .text_sm()
                        .child(div().whitespace_normal().child(note.clone()))
                        .child(
                            v_flex()
                                .gap(px(5.))
                                .child(label(tr("名称")))
                                .child(Input::new(&name)),
                        )
                        .child(
                            v_flex()
                                .gap(px(5.))
                                .child(label(tr("分组")))
                                .child(group_picker(
                                    "ssh-keep-group",
                                    groups.clone(),
                                    now,
                                    None,
                                    move |to, window, _| {
                                        *picked.borrow_mut() = to;
                                        window.refresh();
                                    },
                                )),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(tr("保存"))
                                .disabled(empty)
                                .on_click(move |_, window, cx| click(window, cx)),
                        ),
                )
        });
    }

    /// 存一份，到它所在的分组、选中它；没存成是 false。
    fn keep_host(
        &mut self,
        id: &str,
        name: String,
        group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let home = self.home.clone();
        let app = self.app.read(cx);
        let new = app.ssh_new_id(&home, 'h');
        let kept = remote::keep(
            app.ssh_store(&home),
            id,
            &new,
            &name,
            group.as_deref().unwrap_or_default(),
        );
        let Some(host) = kept else { return true };
        if !(self.app).update(cx, |app, cx| app.put_host(&home, host, cx)) {
            return false;
        }
        let node = group.map_or(Filter::Loose, Filter::Group);
        self.select_node(node, window, cx);
        self.pick(&new, cx);
        true
    }
}
