//! 一个服务在各台主机上：单个服务那一页的「主机」，清单上的「仅 study 可用」，依次登录各台（规则在 [`fr_front::mcp`] 的
//! `places`）。每台各有一份页面（[`ByHost`]），检查、登录、退出登录都在那台上做。

use fr_front::mcp::McpHost;

use super::login::Turn;
use super::*;
use crate::by_host::Host;

/// 一台主机和它的那份页面；还没连上过的没有。
pub(super) struct Mate {
    host: Host,
    page: Option<Entity<McpPage>>,
}

impl McpPage {
    /// 共用服务的各台，窗口的这台在前；只有一台、自己是别的主机的那一份时是空的。
    pub(super) fn mates(&mut self, cx: &mut Context<Self>) -> Vec<Mate> {
        let Some(mut by) = self.by.take() else {
            return Vec::new();
        };
        let (app, me) = (self.app.clone(), cx.entity());
        let hosts = by.hosts(cx, |host, cx| Self::on(app.clone(), &host.key, cx));
        let mate = |host: Host| Mate {
            page: match host.me {
                true => Some(me.clone()),
                false => by.peer(&host).cloned(),
            },
            host,
        };
        let mates: Vec<Mate> = hosts.into_iter().map(mate).collect();
        self.by = Some(by);
        match mates.len() {
            1 => Vec::new(),
            _ => mates,
        }
    }

    fn place<'a>(&'a self, mate: &'a Mate, cx: &'a App) -> McpPlace<'a> {
        let Mate { host, page } = mate;
        // 自己正在用着，不能再读
        let page = match host.me {
            true => Some(self),
            false => page.as_ref().map(|page| page.read(cx)),
        };
        McpPlace {
            name: &host.name,
            board: page.and_then(|page| page.board.as_ref()),
            checking: page.map_or(&[], |page| &page.checking),
            note: &host.note,
        }
    }

    /// 各台的清单交给 `tell`。
    pub(super) fn placed<T>(
        &self,
        mates: &[Mate],
        cx: &App,
        tell: impl FnOnce(&[McpPlace]) -> T,
    ) -> T {
        let places: Vec<_> = mates.iter().map(|mate| self.place(mate, cx)).collect();
        tell(&places)
    }

    /// 在 `page` 那台上做；是自己的直接做。
    fn at<T>(
        &mut self,
        page: &Entity<Self>,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &mut Context<Self>) -> T,
    ) -> T {
        match *page == cx.entity() {
            true => act(self, cx),
            false => page.update(cx, act),
        }
    }

    /// 连着的各台都检查：`ids` 是哪几个，没给的是能检查的全部。
    pub(super) fn check_all(
        &mut self,
        ids: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for Mate { host, page } in self.mates(cx) {
            let Some(page) = page.filter(|_| host.live) else {
                continue;
            };
            self.at(&page, cx, |page, cx| {
                let able = page.board.as_ref().map(mcp::checkable);
                let mut able = able.unwrap_or_default();
                able.retain(|id| ids.is_none_or(|one| one == id));
                page.check(able, window, cx);
            });
        }
    }

    /// 服务的页面开着：连着、还没检查过的各台检查一次。
    fn probe(&mut self, id: &str, mates: &[Mate], window: &mut Window, cx: &mut Context<Self>) {
        let fresh: Vec<bool> = self.placed(mates, cx, |places| {
            let fresh = places.iter().map(|place| mcp::unchecked(id, place));
            fresh.collect()
        });
        let fresh = mates.iter().zip(fresh).filter(|(_, fresh)| *fresh);
        let pages: Vec<Entity<Self>> = fresh
            .filter(|(mate, _)| self.probed.insert(mate.host.key.clone()))
            .filter_map(|(mate, _)| mate.page.clone())
            .collect();
        if pages.is_empty() {
            return;
        }
        // 正在画：画完再问
        let id = id.to_string();
        cx.defer_in(window, move |this, window, cx| {
            for page in &pages {
                this.at(page, cx, |page, cx| {
                    page.check(vec![id.clone()], window, cx)
                });
            }
        });
    }

    /// 依次登录哪几台：各台都有的是要登录的几台，不然只有自己。
    pub(super) fn turns(&mut self, id: &str, cx: &mut Context<Self>) -> Vec<Turn> {
        let board = self.board.as_ref();
        let one = board.and_then(|board| mcp::one(board, id, &[], clock()));
        let mates = match one.is_some_and(|one| one.row.everywhere) {
            true => self.mates(cx),
            false => Vec::new(),
        };
        let at = self.placed(&mates, cx, |places| mcp::logins(id, places));
        let turns: Vec<Turn> = (at.into_iter())
            .filter_map(|at| {
                let Mate { host, page } = &mates[at as usize];
                let page = page.clone()?;
                let able = self.at(&page, cx, |page, cx| page.can_login(cx));
                able.then(|| Turn {
                    name: host.name.clone(),
                    key: host.key.clone(),
                    page,
                })
            })
            .collect();
        match turns.is_empty() {
            true => vec![Turn {
                name: SharedString::default(),
                key: self.key.clone(),
                page: cx.entity(),
            }],
            false => turns,
        }
    }

    // ---------- 单个服务那一页 ----------

    /// 「主机」一段。
    pub(super) fn render_mates(
        &mut self,
        id: &str,
        mates: &[Mate],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.probe(id, mates, window, cx);
        let list = self.placed(mates, cx, |places| mcp::hosts(id, places));
        let rows: Vec<AnyElement> = (mates.iter().zip(list).enumerate())
            .map(|(at, (mate, one))| self.mate_row(at, id, mate, one, cx))
            .collect();
        // 几台都要登录的一次点完
        let many = self.placed(mates, cx, |places| mcp::logins(id, places).len() > 1);
        let all = (many && self.can_login(cx)).then(|| {
            let busy = self.signing.is_some();
            let id = id.to_string();
            prefs::button("mcp-login-all", tr("全部登录…"))
                .flex_none()
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| this.login(&id, window, cx)))
        });
        let head = (prefs::heading(tr("主机"), cx).mb(px(4.)))
            .child(div().flex_1())
            .children(all);
        (v_flex().w_full().mb(px(18.)))
            .child(head)
            .child(prefs::card(rows, cx))
            .into_any_element()
    }

    fn mate_row(
        &mut self,
        at: usize,
        id: &str,
        mate: &Mate,
        one: McpHost,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let key = &mate.host.key;
        let text = SharedString::from(one.text);
        let said = h_flex()
            .id(("mcp-host-state", at))
            .test_support()
            .aria_label(text.clone())
            .min_w_0()
            .gap(px(6.))
            .text_size(ui::text_px(13.))
            .text_color(shade(one.tone, look))
            .when(one.tone == McpTone::Busy, |said| {
                said.child(fr_ui::marks::sticks(13.))
            })
            .child(div().min_w_0().whitespace_normal().child(text));
        let act = (mate.page.clone()).and_then(|page| {
            let (able, working) = self.at(&page, cx, |page, cx| {
                (page.can_login(cx), page.signing_is(id, key))
            });
            let busy = working || self.signing_is(id, key);
            let (id, host) = (id.to_string(), mate.host.clone());
            let button = |name: &'static str, label: &'static str| {
                prefs::button((name, at), label)
                    .flex_none()
                    .loading(busy)
                    .disabled(busy)
            };
            Some(match (one.act, one.signed) {
                (McpAct::Login, _) if able => button("mcp-host-login", tr("登录…")).on_click(
                    cx.listener(move |this, _, window, cx| {
                        let turn = Turn {
                            name: host.name.clone(),
                            key: host.key.clone(),
                            page: page.clone(),
                        };
                        this.sign(&id, vec![turn], window, cx)
                    }),
                ),
                (McpAct::Retry, _) => button("mcp-host-retry", tr("重试")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.at(&page, cx, |page, cx| {
                            page.check(vec![id.clone()], window, cx)
                        })
                    },
                )),
                (McpAct::None, true) if able => button("mcp-host-logout", tr("退出登录")).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.at(&page, cx, |page, cx| page.logout(&id, window, cx))
                    }),
                ),
                _ => return None,
            })
        });
        let note = Some(SharedString::from(one.note)).filter(|note| !note.is_empty());
        let control = h_flex().min_w_0().gap(px(8.)).child(said).children(act);
        prefs::line(one.name, note, control, cx)
            .id(("mcp-host", at))
            .when(!one.live, |line| line.opacity(0.55))
            .into_any_element()
    }
}
