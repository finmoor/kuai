//! 「设置 › 主机」：共用这份设置的各台主机，一台一行，没有开关；点一行去那台的「连接」。还没换上的几条、要人处理的（标识相同、
//! 公钥待写入）写在上面。

use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::sync_view::{self, Odd, SyncRow};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::lay::Look;
use fr_ui::machines::LOCAL;
use fr_ui::sync::{self, HostSync};
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub enum HostsEvent {
    /// 点了「添加主机…」
    Add,
    /// 点了一行：去这台的「连接」
    Open(String),
}

pub struct HostsPage {
    app: Entity<AppState>,
    /// 读的是哪台主机上的那份
    key: String,
    sync: Entity<HostSync>,
    /// 正在更新公钥（[`fr_ui::roll::write_keys`]）
    writing: bool,
}

impl EventEmitter<HostsEvent> for HostsPage {}

impl HostsPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let sync = HostSync::of(&app, key, cx);
        cx.observe(&sync, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            key: key.to_string(),
            sync,
            writing: false,
        }
    }

    fn write_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = true;
        cx.notify();
        let done = fr_ui::roll::write_keys(&self.app, window, cx);
        (cx.spawn(async move |this, cx| {
            done.await;
            this.update(cx, |this, cx| {
                this.writing = false;
                cx.notify();
            })
            .ok();
        }))
        .detach();
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    fn host_row(&self, ix: usize, row: &SyncRow, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let key = sync::key_of(self.app.read(cx), &self.key, row);
        let name = SharedString::from(row.name.clone());
        // 名单是窗口那台的：它自己不一定是眼前这台电脑
        let sub = match key == LOCAL {
            true if !row.old => tr("本机").to_string(),
            false if row.me => tr("已连接").to_string(),
            _ => sync_view::sub(row, sync::when),
        };
        let why = SharedString::from(row.why.clone());
        let dot = div().flex_none().size(px(6.)).rounded_full();
        let dot = match row.synced {
            true => dot.bg(look.muted),
            false => dot.border_1().border_color(look.muted),
        };
        prefs::list_row(("shared-host", ix), cx)
            .cursor_pointer()
            .aria_label(name.clone())
            .test_support()
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(HostsEvent::Open(key.clone()))))
            .child(dot)
            .child(lay::words(
                ("shared-host-name", ix),
                name,
                String::new(),
                look,
            ))
            .child(
                div()
                    .id(("shared-host-sub", ix))
                    .flex_none()
                    .text_size(ui::text_px(12.5))
                    .text_color(match row.old {
                        true => look.warning,
                        false => look.muted,
                    })
                    .child(sub)
                    .when(!why.is_empty(), |el| {
                        el.tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
                    }),
            )
            .child(
                Icon::new(IconName::ChevronRight)
                    .size(px(14.))
                    .flex_none()
                    .text_color(look.muted),
            )
            .into_any_element()
    }

    /// 还没换上的一条：没换成的能重试。
    fn odd_row(&self, ix: usize, odd: &Odd, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let key = odd.key.clone();
        prefs::list_row(("sync-odd-row", ix), cx)
            .child(
                lay::words(("sync-odd", ix), odd.name.clone(), odd.text.clone(), look)
                    .when(odd.failed, |words| words.text_color(look.danger)),
            )
            .when(odd.failed, |row| {
                row.child(
                    prefs::button(("sync-retry", ix), tr("重试")).on_click(cx.listener(
                        move |this, _, window, cx| {
                            (this.sync).update(cx, |sync, cx| sync.retry(&key, window, cx))
                        },
                    )),
                )
            })
            .into_any_element()
    }
}

impl Render for HostsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let shared = self.sync.clone();
        let read =
            (shared.read(cx).read(cx)).map(|(store, status)| (store.clone(), status.clone()));
        let rows = (read.as_ref()).map(|(store, status)| sync_view::rows(store, status));
        let alone = rows.as_ref().is_none_or(|rows| rows.len() < 2);
        let note = match &rows {
            Some(rows) if !alone => tf!("{n} 台主机", n = rows.len()),
            _ => String::new(),
        };
        let join = (alone && self.key == LOCAL).then(|| {
            lay::aside("hosts-join", tr("加入已有主机…")).on_click(
                cx.listener(|this, _, window, cx| crate::join_dialog::show(&this.app, window, cx)),
            )
        });
        let buttons = h_flex().flex_none().gap(px(6.)).children(join).child(
            lay::create("hosts-add", tr("添加主机…"))
                .disabled(!live)
                .on_click(cx.listener(|_, _, _, cx| cx.emit(HostsEvent::Add))),
        );
        let head = lay::page_head(tr("主机"), note, buttons, cx);
        let look = Look::of(cx);
        let mut parts: Vec<AnyElement> = Vec::new();
        let roll = (read.as_ref()).map(|(store, status)| fr_front::roll::roll(store, status));
        if let Some(roll) = roll {
            // 克隆出来的机器可能还没加入，只有一台时也要说
            if !roll.twin.is_empty() {
                let own = !roll.renew.is_empty() && self.key == LOCAL;
                let ask = roll.renew.clone();
                let renew = cx.listener(move |this, _, window, cx| {
                    fr_ui::roll::renew(&this.app, ask.clone(), window, cx)
                });
                parts.push(
                    lay::strip(IconName::TriangleAlert, look.warning, cx)
                        .child(div().flex_1().whitespace_normal().child(roll.twin))
                        .when(own, |strip| {
                            strip.child(lay::aside("hosts-renew", tr("更换标识…")).on_click(renew))
                        })
                        .into_any_element(),
                );
            }
            if !roll.waiting.is_empty() && self.key == LOCAL {
                let write = cx.listener(|this, _, window, cx| this.write_keys(window, cx));
                parts.push(
                    lay::strip(IconName::TriangleAlert, look.warning, cx)
                        .child(div().flex_1().whitespace_normal().child(roll.waiting))
                        .child(
                            lay::aside("hosts-keys", tr("更新公钥"))
                                .loading(self.writing)
                                .on_click(write),
                        )
                        .into_any_element(),
                );
            }
        }
        let rows = match (rows, live) {
            (Some(rows), _) => (rows.iter().enumerate())
                .map(|(ix, row)| self.host_row(ix, row, cx))
                .collect(),
            (None, true) => vec![prefs::nothing(tr("正在读取…"), cx).into_any_element()],
            (None, false) => vec![prefs::nothing(tr("主机未连接"), cx).into_any_element()],
        };
        parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
        let odds: Vec<Odd> = (Class::ALL.into_iter())
            .flat_map(|class| shared.read(cx).odds(class, cx))
            .collect();
        if !odds.is_empty() {
            let rows: Vec<AnyElement> = (odds.iter().enumerate())
                .map(|(ix, odd)| self.odd_row(ix, odd, cx))
                .collect();
            let title = Some(tr("尚未生效").into());
            parts.push(prefs::section(title, prefs::list(rows, cx), cx).into_any_element());
        }
        let said = match alone {
            true => tr("添加的主机与此主机共用一份设置，包括密码和令牌。"),
            false => tr(
                "各台共用一份设置，在哪台修改都一样。会话、仓库、定时任务和各程序的登录留在各台主机上。",
            ),
        };
        parts.push(
            v_flex()
                .pb(px(20.))
                .child(prefs::lead(said, cx))
                .into_any_element(),
        );
        prefs::page("shared-hosts", head, prefs::WIDE, None, parts)
    }
}
