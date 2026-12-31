//! 「管理此主机 › 同步」：各类内容在各台主机之间同步得怎么样，一类一行，点开是各台主机和这一类最近的更改；
//! 最下面是设备码。各页右上角的「已同步」是同一份（[`fr_ui::sync`]）。

use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::store::Store;
use fr_core::sync::Status;
use fr_core::sync_view::{self, Act, Odd};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::lay::Look;
use fr_ui::sync::{self, HostSync};
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Disableable as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 「最近的更改」写几条
const RECENT: usize = 8;

/// 点了「添加主机…」。
pub struct AddHost;

pub struct SyncPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    sync: Entity<HostSync>,
    /// 点开的那一类
    open: Option<Class>,
}

impl EventEmitter<AddHost> for SyncPage {}

fn icon_of(class: Class) -> IconName {
    match class {
        Class::Hosts => IconName::Monitor,
        Class::Ssh => IconName::Server,
        Class::Plugins => IconName::Plug,
        Class::Presets => IconName::Rocket,
        Class::Notify => IconName::Bell,
        Class::Forges => IconName::GitPullRequest,
        Class::Mcp => IconName::Wrench,
        Class::Skills => IconName::Layers,
        Class::Memory => IconName::Brain,
        Class::Look => IconName::Palette,
    }
}

impl SyncPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let sync = HostSync::of(&app, key, cx);
        cx.observe(&sync, |_, _, cx| cx.notify()).detach();
        Self {
            app,
            key: key.to_string(),
            sync,
            open: None,
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 一类：图标、名称和数量、各台的点、整类的开关。
    fn class_row(
        &self,
        class: Class,
        store: &Store,
        status: &Status,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let (on, open) = (store.replica.class_on(class), self.open == Some(class));
        let rows = sync_view::rows(store, status, class);
        let checks: usize = rows
            .iter()
            .filter(|row| !row.off)
            .map(|row| row.check)
            .sum();
        let odds = sync_view::odds(store, status, class, sync::when);
        let failed = odds.iter().any(|odd| odd.act == Act::Retry);
        // 右边只写最要紧的一样
        let state = match (on, checks > 0, failed) {
            (false, ..) => lay::cell(look).child(tr("已关闭")),
            (_, true, _) => lay::cell(look)
                .text_color(look.warning)
                .child(tr("待核对设备码")),
            (_, _, true) => lay::cell(look)
                .text_color(look.danger)
                .child(tr("未能同步")),
            _ => sync::dots(&rows, cx),
        };
        let chevron = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let head = prefs::list_row(("sync-class", class as usize), cx)
            .cursor_pointer()
            .aria_label(sync_view::title(class))
            .aria_expanded(open)
            .test_support()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open = (this.open != Some(class)).then_some(class);
                cx.notify();
            }))
            .child(
                Icon::new(chevron)
                    .size(px(14.))
                    .flex_none()
                    .text_color(look.muted),
            )
            .child(
                Icon::new(icon_of(class))
                    .size(px(16.))
                    .flex_none()
                    .text_color(look.muted),
            )
            .child(lay::words(
                ("sync-class-name", class as usize),
                sync_view::title(class),
                sync_view::counts(store, status, class).join(" · "),
                look,
            ))
            .child(state)
            // 开关自己点，不跟着展开
            .child(
                div()
                    .id(("sync-class-on", class as usize))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(sync::class_switch(&self.sync, class, on, "sync-page-class")),
            );
        if !open {
            return head.into_any_element();
        }
        let hosts: Vec<Div> = (rows.iter().enumerate())
            .map(|(ix, row)| sync::host_line(&self.sync, class, ix, row, on, cx))
            .collect();
        let odds: Vec<AnyElement> = (odds.iter().enumerate())
            .map(|(ix, odd)| self.odd_row(class, ix, odd, cx))
            .collect();
        let changes = match on {
            true => sync_view::changes(store, status, class, 4),
            false => Vec::new(),
        };
        let log = (changes.iter().enumerate()).map(|(ix, change)| {
            let by = sync_view::host_name(store, status, &change.by);
            sync::change_line(100 * (class as usize + 1) + ix, change, by, cx)
        });
        v_flex()
            .w_full()
            .child(head)
            .child(
                v_flex()
                    .pl(px(42.))
                    .pr(px(16.))
                    .pt(px(4.))
                    .pb(px(14.))
                    .gap(px(10.))
                    .children(hosts)
                    .children(odds)
                    .when(!changes.is_empty(), |part| {
                        part.child(
                            v_flex()
                                .pl(px(28.))
                                .pt(px(4.))
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(ui::text_px(12.))
                                        .text_color(look.muted)
                                        .child(tr("最近的更改")),
                                )
                                .children(log),
                        )
                    }),
            )
            .into_any_element()
    }

    /// 和别的主机不一样的一条：没换上的能重试，用着自己的选换成哪边的。
    fn odd_row(&self, class: Class, ix: usize, odd: &Odd, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let at = 100 * class as usize + ix;
        let act = |id: &'static str, label: &'static str, mine: Option<bool>| {
            let key = odd.key.clone();
            prefs::button((id, at), label).on_click(cx.listener(move |this, _, window, cx| {
                this.sync.update(cx, |sync, cx| match mine {
                    None => sync.retry(&key, window, cx),
                    Some(mine) => sync.join(&key, mine, window, cx),
                })
            }))
        };
        let acts = match odd.act {
            Act::Wait => vec![],
            Act::Retry => vec![act("sync-retry", tr("重试"), None)],
            Act::Join => vec![
                act("sync-theirs", tr("使用其他主机的"), Some(false)),
                act("sync-mine", tr("应用到其他主机"), Some(true)),
            ],
        };
        h_flex()
            .w_full()
            .pl(px(28.))
            .gap(px(10.))
            .child(
                lay::words(("sync-odd", at), odd.name.clone(), odd.text.clone(), look)
                    .when(odd.act == Act::Retry, |words| words.text_color(look.danger)),
            )
            .children(acts)
            .into_any_element()
    }
}

impl Render for SyncPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        let shared = self.sync.clone();
        let read =
            (shared.read(cx).read(cx)).map(|(store, status)| (store.clone(), status.clone()));
        let hosts = (read.as_ref())
            .map(|(store, status)| sync_view::rows(store, status, Class::Plugins).len());
        let alone = hosts.is_some_and(|hosts| hosts < 2);
        let busy = shared.read(cx).busy();
        let note = match hosts {
            Some(hosts) if !alone => tf!("{n} 台主机", n = hosts),
            _ => String::new(),
        };
        let button =
            match alone {
                true if self.key == fr_ui::machines::LOCAL => {
                    lay::create("sync-join", tr("加入已有主机…")).on_click(cx.listener(
                        |this, _, window, cx| crate::join_dialog::show(&this.app, window, cx),
                    ))
                }
                true => lay::create("sync-add", tr("添加主机…"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(AddHost))),
                false => {
                    let label = match busy {
                        true => tr("正在同步…"),
                        false => tr("立即同步"),
                    };
                    lay::aside("sync-now", label)
                        .disabled(!live || busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sync.update(cx, |sync, cx| sync.poke(cx))
                        }))
                }
            };
        let head = lay::page_head(tr("同步"), note, button, cx);
        let muted = Look::of(cx).muted;
        let mut parts: Vec<AnyElement> = Vec::new();
        // 克隆出来的机器可能还没加入，暂无其他主机时也要说
        let roll = (read.as_ref()).map(|(store, status)| fr_front::roll::roll(store, status));
        if let Some(roll) = roll.filter(|roll| !roll.twin.is_empty()) {
            let warning = Look::of(cx).warning;
            let own = !roll.renew.is_empty() && self.key == fr_ui::machines::LOCAL;
            let renew = cx.listener(move |this, _, window, cx| {
                fr_ui::roll::renew(&this.app, roll.renew.clone(), window, cx)
            });
            parts.push(
                lay::strip(IconName::TriangleAlert, warning, cx)
                    .child(div().flex_1().whitespace_normal().child(roll.twin))
                    .when(own, |strip| {
                        strip.child(lay::aside("sync-renew", tr("更换标识…")).on_click(renew))
                    })
                    .into_any_element(),
            );
        }
        match read {
            None => {
                let said = if live {
                    tr("正在读取…")
                } else {
                    tr("主机未连接")
                };
                parts.push(prefs::list([prefs::nothing(said, cx)], cx).into_any_element());
            }
            Some(_) if alone => {
                let said = tr("暂无其他主机。添加后，配置在各台主机之间保持一致。");
                parts.push(prefs::list([prefs::nothing(said, cx)], cx).into_any_element());
            }
            Some((store, status)) => {
                let waiting = fr_front::roll::roll(&store, &status).waiting;
                if !waiting.is_empty() && self.key == fr_ui::machines::LOCAL {
                    let warning = Look::of(cx).warning;
                    let write = cx.listener(|this, _, window, cx| {
                        fr_ui::roll::write_keys(&this.app, window, cx)
                    });
                    parts.push(
                        lay::strip(IconName::TriangleAlert, warning, cx)
                            .child(div().flex_1().whitespace_normal().child(waiting))
                            .child(lay::aside("sync-keys", tr("完成设置…")).on_click(write))
                            .into_any_element(),
                    );
                }
                let rows: Vec<AnyElement> = (Class::ALL.into_iter())
                    .map(|class| self.class_row(class, &store, &status, cx))
                    .collect();
                parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
                let recent = sync_view::recent(&store, &status, RECENT);
                if !recent.is_empty() {
                    let lines = (recent.iter().enumerate()).map(|(ix, (class, change))| {
                        let by = sync_view::host_name(&store, &status, &change.by);
                        let title = sync_view::title(*class);
                        let mut change = change.clone();
                        change.text = format!("{title} · {}", change.text);
                        let line = sync::change_line(ix, &change, by, cx);
                        div().px(px(16.)).py(px(6.)).child(line).into_any_element()
                    });
                    let lines: Vec<AnyElement> = lines.collect();
                    let log = prefs::list(lines, cx).py(px(6.));
                    let title = Some(tr("最近的更改").into());
                    parts.push(prefs::section(title, log, cx).into_any_element());
                }
                let small = |text: SharedString| {
                    div()
                        .whitespace_normal()
                        .text_size(ui::text_px(12.5))
                        .line_height(px(20.))
                        .text_color(muted)
                        .child(text)
                };
                parts.push(
                    v_flex()
                        .pb(px(20.))
                        .when(!status.code.is_empty(), |foot| {
                            let code = tf!("此主机的设备码：{code}", code = status.code.as_str());
                            foot.child(
                                small(code.into())
                                    .id("sync-code")
                                    .test_support()
                                    .aria_label(status.code.clone()),
                            )
                        })
                        .child(small(sync_view::apart().into()))
                        .into_any_element(),
                );
            }
        }
        prefs::page("host-sync", head, prefs::WIDE, None, parts)
    }
}
