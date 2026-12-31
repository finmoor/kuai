//! 右侧栏上会话的程序给的：指令、记忆、MCP 服务（`chat.about`），mod 开着的面板（`chat.pane`）。
//!
//! 打开右侧栏、换会话、一轮说完、程序报上下文的明细（mod 起来了）、重新连接以后各问一次；问的时候手上的
//! 留着。面板只在看着它的时候读。

use std::sync::Weak;

use fr_core::memory::Book;
use fr_front::mods::{AboutView, ModTree, PaneTab, ServerRow};

use super::*;
use crate::memory_page::{Host, Turn};

/// 会话所在项目的记忆。
#[derive(Default)]
struct Mind {
    /// 照哪条连接、哪一次变化，问的哪个目录
    seen: Option<(Turn, String)>,
    /// 还没问到是 None；不在仓库里的里层是 None
    got: Option<Option<Book>>,
    asking: Option<Task<()>>,
}

#[derive(Default)]
pub(super) struct About {
    /// 讲的是哪个会话
    at: Option<TermId>,
    /// 问过的那条连接；右侧栏收着时是 None，再打开就再问
    conn: Option<Weak<Connection>>,
    /// 问的时候会话在不在干活、mod 起来了没有
    stamp: (bool, bool),
    view: Option<AboutView>,
    asking: Option<Task<()>>,
    /// 看着哪个面板；空的是「详情」
    tab: String,
    pane: Option<Pane>,
    /// 正在读哪个面板的第几版
    reading: Option<(String, Task<()>)>,
    /// 正在关哪个面板
    closing: Option<(String, Task<()>)>,
    /// 正在重新连接的 MCP 服务
    joining: Option<(String, Task<()>)>,
    /// 正在重启会话
    restarting: bool,
    mind: Mind,
}

/// 读到的一个面板。
struct Pane {
    key: String,
    rev: u64,
    tree: ModTree,
}

impl TermOverview {
    /// 右侧栏讲的会话开着哪些面板：显示成对话的才有，显示成终端的面板就在终端里。
    pub(super) fn side_panes(&self, cx: &App) -> Vec<PaneTab> {
        let chat = (self.chat.as_ref()).filter(|chat| self.shown.as_ref() == Some(&chat.slot));
        chat.map_or(Vec::new(), |chat| chat.view.read(cx).panes())
    }

    /// 看着哪个面板；None 是「详情」。
    pub(super) fn side_pane(&self, panes: &[PaneTab]) -> Option<PaneTab> {
        panes
            .iter()
            .find(|pane| pane.key == self.about.tab)
            .cloned()
    }

    /// 看着的面板的画面；还没读到是 None。
    pub(super) fn pane_tree(&self) -> Option<&ModTree> {
        let pane = self.about.pane.as_ref()?;
        (pane.key == self.about.tab).then_some(&pane.tree)
    }

    pub(super) fn pick_pane(&mut self, key: &str, cx: &mut Context<Self>) {
        self.about.tab = key.to_string();
        cx.notify();
    }

    pub(super) fn closing_pane(&self, key: &str) -> bool {
        (self.about.closing.as_ref()).is_some_and(|(own, _)| own == key)
    }

    /// 会话 `id` 的指令、记忆、MCP 服务；没问到、主机不认是 None。
    pub(super) fn about_of(&self, id: &TermId) -> Option<&AboutView> {
        (self.about.at.as_ref() == Some(id)).then_some(self.about.view.as_ref())?
    }

    /// 会话 `id` 所在项目的记忆：主机不认、还没问到是 None，不在仓库里的里层是 None。
    pub(super) fn mind_of(&self, id: &TermId) -> Option<Option<&Book>> {
        let mind = (self.about.at.as_ref() == Some(id)).then_some(&self.about.mind)?;
        mind.got.as_ref().map(Option::as_ref)
    }

    /// 会话所在项目的记忆：换了会话、记忆变了（主机推来的）再问。
    fn sync_mind(&mut self, id: &TermId, dir: &str, cx: &mut Context<Self>) {
        let host = Host::new(self.app.clone(), &id.machine);
        let Some(turn) = host.turn(cx) else { return };
        let mind = &mut self.about.mind;
        if (mind.seen.as_ref()).is_some_and(|(old, at)| *old == turn && at == dir) {
            return;
        }
        mind.seen = Some((turn, dir.to_string()));
        let ask = serde_json::json!({ "dir": dir });
        let ask = host.call::<Book>(fr_core::memory::method::BOOK, ask, cx);
        mind.asking = Some(cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                let mind = &mut this.about.mind;
                match got {
                    Ok(book) => mind.got = Some(Some(book)),
                    Err(err) if err.code == fr_core::protocol::ErrorCode::NotFound => {
                        mind.got = Some(None)
                    }
                    // 没读到的留着上次的
                    Err(err) => log::info!("Could not read project memory: {}", err.message),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 画右侧栏之前调：换了会话、说完一轮的再问，看着的面板变了的再读。
    pub(super) fn sync_about(&mut self, hub: &[RepoGroup], cx: &mut Context<Self>) {
        let shown = self.details_shown(cx) && self.details_entry(hub, cx).is_some();
        let row = (self.shown.as_ref().filter(|_| shown))
            .and_then(|slot| row_in(hub, slot))
            .filter(|row| row.online);
        let found = row.and_then(|row| {
            let talk = row.talk.as_ref()?;
            let conn = self.board.read(cx).conn(&row.id.machine)?;
            let busy = talk.status.busy();
            let dir = match row.tree.is_empty() {
                true => row.entry.path.clone(),
                false => row.tree.clone(),
            };
            conn.can(fr_core::protocol::CAP_SIDE)
                .then(|| (row.id.clone(), conn, busy, dir))
        });
        let Some((id, conn, busy, dir)) = found else {
            self.about.conn = None;
            return;
        };
        if self.about.at.as_ref() != Some(&id) {
            self.about = About {
                at: Some(id.clone()),
                ..About::default()
            };
        }
        let chat = (self.chat.as_ref()).filter(|chat| chat.id == id);
        let ready = chat.is_some_and(|chat| chat.view.read(cx).has_parts());
        let about = &mut self.about;
        let same = (about.conn.as_ref()).is_some_and(|old| old.ptr_eq(&Arc::downgrade(&conn)));
        let old = std::mem::replace(&mut about.stamp, (busy, ready));
        about.conn = Some(Arc::downgrade(&conn));
        if !same || (old.0 && !busy) || (!old.1 && ready) {
            self.ask_about(&id, &conn, cx);
        }
        self.read_pane(&id, &conn, cx);
        if conn.can(fr_core::protocol::CAP_MEMORY) {
            self.sync_mind(&id, &dir, cx);
        }
    }

    fn ask_about(&mut self, id: &TermId, conn: &Arc<Connection>, cx: &mut Context<Self>) {
        let call = conn.chat_about(&id.term);
        self.about.asking = Some(cx.spawn(async move |this, cx| {
            let got = call.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(got) => this.about.view = Some(fr_front::mods::about(&got)),
                    Err(err) => {
                        log::info!("Could not read session instructions and memory: {err:#}")
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 看着的面板没读过、变了的去读。正在读的等它回来（画得勤的面板，读的工夫里又变了）。
    fn read_pane(&mut self, id: &TermId, conn: &Arc<Connection>, cx: &mut Context<Self>) {
        let panes = self.side_panes(cx);
        let Some(pane) = self.side_pane(&panes) else {
            let about = &mut self.about;
            about.tab.clear();
            (about.pane, about.reading, about.closing) = (None, None, None);
            return;
        };
        let about = &self.about;
        let have =
            (about.pane.as_ref()).is_some_and(|own| own.key == pane.key && own.rev == pane.rev);
        let reading = (about.reading.as_ref()).is_some_and(|(own, _)| *own == pane.key);
        if have || reading {
            return;
        }
        let call = conn.chat_pane(&id.term, &pane.key);
        let (key, rev) = (pane.key.clone(), pane.rev);
        let task = cx.spawn(async move |this, cx| {
            let got = call.await;
            this.update(cx, |this, cx| {
                let about = &mut this.about;
                about.reading = None;
                let old = about.pane.take().filter(|own| own.key == key);
                let tree = match got {
                    Ok(got) => ModTree::of(&got.tree),
                    // 没读到的留着上一版，等它再变
                    Err(err) => {
                        log::info!("Could not read panel {key}: {err:#}");
                        old.map_or(ModTree::default(), |own| own.tree)
                    }
                };
                about.pane = Some(Pane { key, rev, tree });
                cx.notify();
            })
            .ok();
        });
        self.about.reading = Some((pane.key, task));
    }

    /// 标签右边的 ×：替人在程序里关掉它，要一两秒。
    pub(super) fn close_pane(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, conn)) = self.about_conn(cx) else {
            return;
        };
        let call = conn.chat_pane_close(&id.term, key);
        let task = cx.spawn_in(window, async move |this, cx| {
            let done = call.await;
            this.update_in(cx, |this, window, cx| {
                this.about.closing = None;
                if let Err(err) = done {
                    let text = tf!("关闭面板失败：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
                cx.notify();
            })
            .ok();
        });
        self.about.closing = Some((key.to_string(), task));
        cx.notify();
    }

    /// 讲着的会话和它的主机的连接。
    pub(super) fn about_conn(&self, cx: &App) -> Option<(TermId, Arc<Connection>)> {
        let id = self.about.at.clone()?;
        let conn = self.board.read(cx).conn(&id.machine)?;
        Some((id, conn))
    }

    /// 右侧栏讲着的会话再问一次（存了指令、删了记忆以后）。
    pub(super) fn about_again(&mut self, cx: &mut Context<Self>) {
        if let Some((id, conn)) = self.about_conn(cx) {
            self.ask_about(&id, &conn, cx);
        }
    }

    /// 名叫 `name` 的 MCP 服务现在的样子，和是不是正在重新连接。
    pub(super) fn server(&self, name: &str) -> Option<(ServerRow, bool)> {
        let rows = &self.about.view.as_ref()?.servers;
        let row = rows.iter().find(|row| row.name == name)?.clone();
        let joining = (self.about.joining.as_ref()).is_some_and(|(own, _)| own == name);
        Some((row, joining))
    }

    /// 「重新连接」：替人在程序里做，完了再问一次。
    pub(super) fn reconnect_server(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((id, conn)) = self.about_conn(cx) else {
            return;
        };
        let call = conn.chat_reconnect(&id.term, name);
        let task = cx.spawn_in(window, async move |this, cx| {
            let done = call.await;
            this.update_in(cx, |this, window, cx| {
                this.about.joining = None;
                match done {
                    Ok(()) => this.about_again(cx),
                    Err(err) => {
                        let text = tf!("重新连接失败：{err}", err = format!("{err:#}"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        });
        self.about.joining = Some((name.to_string(), task));
        cx.notify();
    }

    /// 当成主机回的是 `about`（界面测试用）。
    #[cfg(test)]
    pub(crate) fn told(&mut self, about: &fr_core::about::About, cx: &mut Context<Self>) {
        self.about.view = Some(fr_front::mods::about(about));
        cx.notify();
    }

    pub(super) fn restarting(&self, id: &TermId) -> bool {
        self.about.at.as_ref() == Some(id) && self.about.restarting
    }

    /// 「重启会话」：休眠了马上接上。休眠不了的（在干活、有没发的字）说原因，会话不动。
    pub(super) fn restart_session(
        &mut self,
        id: &TermId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.board.read(cx).conn(&id.machine) else {
            return;
        };
        if self.restarting(id) {
            return;
        }
        let id = id.clone();
        self.about.restarting = true;
        cx.notify();
        // 换去看别的会话也要做完：停在一半的话，它就一直休眠着
        cx.spawn_in(window, async move |this, cx| {
            let done = match conn.session_sleep(&id.term).await {
                Ok(()) => conn.term_wake(&id.term).await,
                Err(err) => Err(err),
            };
            this.update_in(cx, |this, window, cx| {
                if this.about.at.as_ref() == Some(&id) {
                    this.about.restarting = false;
                }
                if let Err(err) = done {
                    let text = format!("{err:#}");
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 一个 MCP 服务：状态、写在哪、重新连接。
    pub(super) fn server_dialog(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (view, name) = (cx.entity(), name.to_string());
        window.open_dialog(cx, move |dialog, _, cx| {
            let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
            let dialog = dialog.title(name.clone()).w(px(460.));
            let Some((row, joining)) = view.read(cx).server(&name) else {
                return dialog;
            };
            let state = match row.connected {
                true => tf!("已连接 · {state}", state = row.state.as_str()),
                false => row.state.clone(),
            };
            let tones = ui::tones(cx);
            let dot = match row.connected {
                true => tones.add_fg,
                false => tones.dim,
            };
            let again = row.again.then(|| {
                let (view, name) = (view.clone(), name.clone());
                Button::new("mcp-again")
                    .secondary()
                    .small()
                    .label(tr("重新连接"))
                    .loading(joining)
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.reconnect_server(&name, window, cx))
                    })
            });
            dialog.child(
                v_flex()
                    .gap(px(10.))
                    .text_size(ui::text_px(13.))
                    .when(!state.is_empty() || row.again, |body| {
                        body.child(
                            h_flex()
                                .min_h(px(30.))
                                .gap(px(8.))
                                .when(!state.is_empty(), |line| {
                                    line.child(
                                        div().flex_none().size(px(7.)).rounded_full().bg(dot),
                                    )
                                    .child(
                                        div()
                                            .id("mcp-state")
                                            .test_support()
                                            .aria_label(state.clone())
                                            .min_w_0()
                                            .whitespace_normal()
                                            .when(row.warn, |el| el.text_color(warning))
                                            .child(state.clone()),
                                    )
                                })
                                .child(div().flex_1())
                                .children(again),
                        )
                    })
                    .child(
                        h_flex()
                            .gap(px(12.))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(muted)
                                    .child(trc("字段", "来源")),
                            )
                            .child(
                                ui::clipped("mcp-from", row.from.clone())
                                    .test_support()
                                    .aria_label(row.from.clone()),
                            ),
                    ),
            )
        });
    }
}
