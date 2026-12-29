//! 几台主机之间的同步（[`fr_core::sync`]）：一台主机现在怎么样（[`HostSync`]），各页右上角的「已同步」按钮和它的
//! 弹层（[`pill`]）。「管理此主机 › 同步」页在 `fr-app`，和弹层用同样的几种行。
//!
//! 一台主机一个点：和窗口这台一样的实心，不一样（没连上、还没传到）的空心。

use std::collections::HashMap;
use std::time::Duration;

use chrono::{Local, TimeZone as _};
use fr_core::i18n::tr;
use fr_core::ledger::Class;
use fr_core::protocol::{CAP_SYNC, method};
use fr_core::store::{Store, now_ms};
use fr_core::sync::{Forget, Pick, Status, Trust};
use fr_core::sync_view::{self, Change, Odd, SyncRow};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use crate::app_state::AppState;
use crate::hooks::{self, HostPage};
use crate::lay::Look;
use crate::ui;

/// 点了「立即同步」最多等这么久，等不到也不再转
const PATIENCE: Duration = Duration::from_secs(8);

/// 一台主机上同步的情况。各窗口、各页共用一份（[`HostSync::of`]）。
pub struct HostSync {
    app: Entity<AppState>,
    key: String,
    status: Option<Status>,
    /// 按哪一版状态、第几次变过的情况问的
    asked: Option<(u64, u64)>,
    /// 点了「立即同步」的时刻（Unix 毫秒）
    poked: Option<u64>,
    _task: Option<Task<()>>,
    _watch: Subscription,
}

#[derive(Default)]
struct All(HashMap<String, Entity<HostSync>>);

impl Global for All {}

impl HostSync {
    /// 主机 `key` 的那一份；第一次用到时建。
    pub fn of(app: &Entity<AppState>, key: &str, cx: &mut App) -> Entity<HostSync> {
        if let Some(one) = cx.default_global::<All>().0.get(key) {
            return one.clone();
        }
        let one = cx.new(|cx| {
            let mut this = HostSync {
                app: app.clone(),
                key: key.to_string(),
                status: None,
                asked: None,
                poked: None,
                _task: None,
                _watch: cx.observe(app, |this: &mut HostSync, _, cx| this.refresh(false, cx)),
            };
            this.refresh(false, cx);
            this
        });
        let all = cx.default_global::<All>();
        all.0.insert(key.to_string(), one.clone());
        one
    }

    pub fn status(&self) -> Option<&Status> {
        self.status.as_ref()
    }

    /// 同步的情况和主机的状态文件；没读到、没连过的是 None。
    pub fn read<'a>(&'a self, cx: &'a App) -> Option<(&'a Store, &'a Status)> {
        let machine = self.app.read(cx).machine(&self.key)?;
        Some((&machine.store, self.status.as_ref()?))
    }

    /// 状态变了（或 `now`：打开了弹层、点了「立即同步」）就重问；`now` 还请 kuaid 马上同步一次。
    pub fn refresh(&mut self, now: bool, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(seen) =
            (app.machine(&self.key)).map(|machine| (machine.store.version, machine.store.sync))
        else {
            return;
        };
        if !now && self.asked == Some(seen) {
            return;
        }
        let Some(conn) = (app.live_conn(&self.key)).filter(|conn| conn.can(CAP_SYNC)) else {
            return;
        };
        self.asked = Some(seen);
        let call = conn.sync_status(now);
        self._task = Some(cx.spawn(async move |this, cx| {
            // 没问成的留着上次的，下次变了再问
            let status = call.await;
            (this.update(cx, |this, cx| {
                match status {
                    Ok(status) => this.status = Some(status),
                    Err(err) => log::warn!("Could not read sync status: {err:#}"),
                }
                cx.notify();
            }))
            .ok();
        }));
    }

    /// 「立即同步」。
    pub fn poke(&mut self, cx: &mut Context<Self>) {
        let at = now_ms();
        self.poked = Some(at);
        self.refresh(true, cx);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            this.update(cx, |this, cx| {
                if this.poked == Some(at) {
                    this.poked = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 和它一起同步 `class` 类的别的主机，见 [`sync_view::partners`]。
    pub fn partners(&self, class: Class, cx: &App) -> Vec<String> {
        let read = self.read(cx);
        read.map_or(Vec::new(), |(store, status)| {
            sync_view::partners(store, status, class)
        })
    }

    /// 和各台不一样的几条。
    pub fn odds(&self, class: Class, cx: &App) -> Vec<Odd> {
        let on = |store: &Store| store.replica.class_on(class);
        match self.read(cx) {
            Some((store, status)) if on(store) => sync_view::odds(store, status, class, when),
            _ => Vec::new(),
        }
    }

    /// 点了「立即同步」，还有主机没回来。
    pub fn busy(&self) -> bool {
        let Some(at) = self.poked else {
            return false;
        };
        let waits = |status: &Status| {
            (status.peers.iter())
                .any(|peer| peer.error.is_none() && peer.ok_at.unwrap_or_default() < at)
        };
        self.status.as_ref().is_some_and(waits)
    }

    /// 开、关一台主机（空的是整类）上 `class` 这一类的同步。
    fn switch(&mut self, class: Class, machine: &str, on: bool, cx: &mut Context<Self>) {
        let key = self.key.clone();
        self.app
            .update(cx, |app, cx| app.set_sync(&key, class, machine, on, cx));
    }

    /// 请主机做一件事（`sync.*`），没做成说一声；做完重读。
    fn act(
        &mut self,
        method: &'static str,
        params: impl serde::Serialize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let params = serde_json::to_value(params).unwrap_or(Value::Null);
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        let call = conn.sync_act(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let done = call.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(err) = done {
                    let err = format!("{err:#}");
                    window.push_notification(crate::failure::from_text(&err), cx);
                }
                this.asked = None;
                this.refresh(false, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 没换上的再换一次。
    pub fn retry(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.pick(key, false);
        self.act(method::SYNC_RETRY, pick, window, cx);
    }

    /// 用着自己的那一条重新参与：换成各台的，或者（`mine`）各台换成这台的。
    pub fn join(&mut self, key: &str, mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.pick(key, mine);
        self.act(method::SYNC_JOIN, pick, window, cx);
    }

    fn pick(&self, key: &str, mine: bool) -> Pick {
        let mut items = self.status.iter().flat_map(|status| &status.items);
        let seen = items.find(|item| item.key == key);
        Pick {
            key: key.to_string(),
            seen: seen.map(|item| item.at.clone()).unwrap_or_default(),
            mine,
        }
    }
}

/// 主机 `host` 上的 `class` 类和别的主机同步着。
pub fn shared(app: &Entity<AppState>, host: &str, class: Class, cx: &mut App) -> bool {
    let sync = HostSync::of(app, host, cx);
    !sync.read(cx).partners(class, cx).is_empty()
}

/// 删除 `key` 的确认框里写的话：`body`，别处跟着删的后面再写一句（[`sync_view::also_gone`]）。
pub fn with_also(
    app: &Entity<AppState>,
    host: &str,
    key: &str,
    body: String,
    cx: &mut App,
) -> String {
    let sync = HostSync::of(app, host, cx);
    let also = (sync.read(cx).read(cx)).map_or(String::new(), |(store, status)| {
        sync_view::also_gone(store, status, key)
    });
    let parts = [body, also].into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join("\n")
}

/// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」。
pub fn when(ms: u64) -> String {
    let now = Local::now();
    let Some(at) = Local.timestamp_millis_opt(ms as i64).single() else {
        return String::new();
    };
    let ago = now.signed_duration_since(at);
    if ago.num_seconds() < 60 && ago.num_seconds() > -60 {
        return tr("刚刚").to_string();
    }
    let time = at.format("%H:%M").to_string();
    let days = now
        .date_naive()
        .signed_duration_since(at.date_naive())
        .num_days();
    match days {
        0 => time,
        1 => tf!("昨天 {time}", time),
        _ => at.format("%m-%d %H:%M").to_string(),
    }
}

/// 一个点：实心是已同步，空心是没有。
fn dot(row: &SyncRow, muted: Hsla) -> Div {
    let dot = div().flex_none().size(px(6.)).rounded_full();
    match row.me || row.synced {
        true => dot.bg(muted),
        false => dot.border_1().border_color(muted),
    }
    .when(row.off, |dot| dot.opacity(0.4))
}

/// 开着的各台，一台一个点。
pub fn dots(rows: &[SyncRow], cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .flex_none()
        .gap(px(4.))
        .children((rows.iter().filter(|row| !row.off)).map(|row| dot(row, muted)))
}

/// 整类的开关。
pub fn class_switch(sync: &Entity<HostSync>, class: Class, on: bool, id: &'static str) -> Switch {
    let sync = sync.clone();
    Switch::new((id, class as usize))
        .small()
        .checked(on)
        .accessibility_label(tf!("同步{name}", name = sync_view::title(class)))
        .on_click(move |on: &bool, _, cx| {
            let on = *on;
            sync.update(cx, |sync, cx| sync.switch(class, "", on, cx));
        })
}

/// 一台主机的点占的宽：「同步」页里和上面那一类的图标对齐
const DOT: f32 = 16.;

/// 一台主机：点、名称和一行小字、开关；它改的要核对设备码的多一个按钮，不用了的能去掉。
///
/// `whole`：整类开着没有，关着的单独一台拨不动。
pub fn host_line(
    sync: &Entity<HostSync>,
    class: Class,
    ix: usize,
    row: &SyncRow,
    whole: bool,
    cx: &App,
) -> Div {
    let look = Look::of(cx);
    let name = row.name.clone();
    let machine = row.machine.clone();
    let text = sync_view::sub(row, when);
    let tone = match row.check > 0 && !row.off {
        true => look.warning,
        false => look.muted,
    };
    let why = SharedString::from(row.why.clone());
    let id = |what: &str| SharedString::from(format!("sync-{what}-{}-{ix}", class.id()));
    let small = div()
        .id(id("sub"))
        .text_size(ui::text_px(12.))
        .text_color(tone)
        .truncate()
        .child(text)
        .when(!why.is_empty() && !row.off, |el| {
            el.tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
        });
    let check = (row.check > 0 && !row.off).then(|| {
        let (sync, name, machine) = (sync.clone(), name.clone(), machine.clone());
        crate::prefs::button(id("check"), tr("核对…"))
            .on_click(move |_, window, cx| check_code(&sync, &machine, &name, window, cx))
    });
    let gone = sync.read(cx).read(cx).is_some_and(|(store, status)| {
        sync_view::forgettable(store, status, &row.machine) && !row.synced
    });
    let forget = gone.then(|| {
        let (sync, name, machine) = (sync.clone(), name.clone(), machine.clone());
        let tip = tr("从同步中移除…");
        ui::icon_button(id("forget"), IconName::X, false, (24., 14.), cx)
            .aria_label(tip)
            .tooltip(move |window, cx| ui::tip(tip, window, cx))
            .on_click(move |_, window, cx| {
                let (sync, machine) = (sync.clone(), machine.clone());
                ui::confirm_in(
                    tf!("从同步中移除「{name}」？", name),
                    tr("各台主机不再列出它，不影响已同步的内容。").to_string(),
                    tr("移除"),
                    false,
                    window,
                    cx,
                    move |window, cx| {
                        let machine = machine.clone();
                        sync.update(cx, |sync, cx| {
                            sync.act(method::SYNC_FORGET, Forget { machine }, window, cx)
                        });
                    },
                );
            })
    });
    let switch = {
        let (sync, machine) = (sync.clone(), machine.clone());
        Switch::new(id("on"))
            .small()
            .checked(!row.off)
            .disabled(machine.is_empty() || !whole)
            .accessibility_label(name.clone())
            .on_click(move |on: &bool, _, cx| {
                let on = *on;
                sync.update(cx, |sync, cx| sync.switch(class, &machine, on, cx));
            })
    };
    h_flex()
        .w_full()
        .gap(px(12.))
        .child(
            div()
                .w(px(DOT))
                .flex_none()
                .flex()
                .justify_center()
                .child(dot(row, look.muted)),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(ui::text_px(13.5))
                        .truncate()
                        .child(SharedString::from(name)),
                )
                .child(small),
        )
        .children(check)
        .children(forget)
        .child(switch)
}

/// 核对设备码：两台上看到的一样才点「一致」。
fn check_code(
    sync: &Entity<HostSync>,
    machine: &str,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let code = (sync.read(cx).read(cx))
        .and_then(|(store, _)| store.replica.members.get(machine))
        .map(|member| fr_core::sync::code(&member.key))
        .unwrap_or_default();
    if code.is_empty() {
        let note = crate::failure::from_text(tr("尚未收到该主机的设备码"));
        window.push_notification(note, cx);
        return;
    }
    let text = tf!(
        "在 {name} 上打开「管理此主机 › 同步」。底部的设备码与下面的一致时，它的更改直接生效。",
        name
    );
    let (sync, machine) = (sync.clone(), machine.to_string());
    ui::confirm_in(
        tf!("核对 {name} 的设备码", name),
        format!("{text}\n\n{code}"),
        tr("一致"),
        false,
        window,
        cx,
        move |window, cx| {
            let ask = Trust {
                machine: machine.clone(),
                on: true,
                code: code.clone(),
            };
            sync.update(cx, |sync, cx| sync.act(method::SYNC_TRUST, ask, window, cx));
        },
    );
}

/// 一处更改：时刻、改了什么、在哪台改的。
pub fn change_line(ix: usize, change: &Change, by: String, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .w_full()
        .gap(px(10.))
        .text_size(ui::text_px(12.5))
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .text_color(muted)
                .child(when(change.at)),
        )
        .child(
            ui::clipped(("sync-change", ix), change.text.clone())
                .aria_label(change.text.clone())
                .test_support()
                .flex_1(),
        )
        .child(div().flex_none().text_color(muted).child(by))
}

/// `class` 这一类的「已同步」按钮，点开是它的弹层。没有别的主机参与、还没读到的是 None。
pub fn pill(app: &Entity<AppState>, key: &str, class: Class, cx: &mut App) -> Option<AnyElement> {
    let sync = HostSync::of(app, key, cx);
    let (store, status) = sync.read(cx).read(cx)?;
    let rows = sync_view::rows(store, status, class);
    let label = sync_view::label(&rows)?;
    let (theme, off) = (cx.theme(), rows.iter().any(|row| row.me && row.off));
    let trigger = Pill {
        content: h_flex()
            .gap(px(8.))
            .when(!off, |row| row.child(dots(&rows, cx)))
            .child(label)
            .into_any_element(),
        id: SharedString::from(format!("sync-pill-{}", class.id())),
        label: label.into(),
        open: false,
        colors: [
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.list_active,
            theme.link,
        ],
    };
    let opened = sync.clone();
    let popover = Popover::new(SharedString::from(format!("sync-{}", class.id())))
        .anchor(Anchor::TopRight)
        .p_0()
        .on_open_change(move |open, _, cx| {
            if *open {
                opened.update(cx, |sync, cx| sync.refresh(true, cx));
            }
        })
        .trigger(trigger)
        .content(move |_, _, cx| {
            let state = cx.entity().downgrade();
            let close = move |window: &mut Window, cx: &mut App| {
                state.update(cx, |state, cx| state.dismiss(window, cx)).ok();
            };
            let page = match sync.read(cx).key == crate::machines::LOCAL {
                true => HostPage::LocalSync,
                false => HostPage::Sync,
            };
            card(&sync, class, page, close, cx)
        });
    Some(popover.into_any_element())
}

/// 弹层：整类的开关和数量、各台、最近的更改，最下面去「同步」页。
fn card(
    sync: &Entity<HostSync>,
    class: Class,
    page: HostPage,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let Some((store, status)) = sync.read(cx).read(cx) else {
        return div().into_any_element();
    };
    let rows = sync_view::rows(store, status, class);
    let whole = store.replica.class_on(class);
    let counts = sync_view::counts(store, status, class).join(" · ");
    let changes: Vec<(Change, String)> = (sync_view::changes(store, status, class, 4).into_iter())
        .map(|change| {
            let by = sync_view::host_name(store, status, &change.by);
            (change, by)
        })
        .collect();
    let odd = sync_view::odds(store, status, class, when).len();
    let head = h_flex()
        .px(px(14.))
        .pt(px(12.))
        .pb(px(8.))
        .gap(px(12.))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(ui::text_px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tf!("同步{name}", name = sync_view::title(class))),
                )
                .child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(counts),
                ),
        )
        .child(class_switch(sync, class, whole, "sync-card-class"));
    let list = whole.then(|| {
        v_flex().children((rows.iter().enumerate()).map(|(ix, row)| {
            div()
                .pl(px(9.))
                .pr(px(14.))
                .py(px(6.))
                .child(host_line(sync, class, ix, row, whole, cx))
        }))
    });
    let log = (whole && !changes.is_empty()).then(|| {
        v_flex()
            .px(px(14.))
            .pt(px(10.))
            .gap(px(6.))
            .child(
                div()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(tr("最近的更改")),
            )
            .children(
                (changes.iter().enumerate())
                    .map(|(ix, (change, by))| change_line(ix, change, by.clone(), cx)),
            )
    });
    let more = match odd {
        0 => tr("同步设置").to_string(),
        n => tf!("同步设置 · {n} 项与其他主机不同", n),
    };
    v_flex()
        .w(px(340.))
        .child(head)
        .children(list)
        .children(log)
        .child(h_flex().px(px(14.)).pt(px(10.)).pb(px(12.)).child(
            ui::note_button(Button::new("sync-settings").secondary(), more).on_click(
                move |_, window, cx| {
                    close(window, cx);
                    window.defer(cx, move |_, cx| hooks::host_page(page, cx));
                },
            ),
        ))
        .into_any_element()
}

/// 顶上的同步按钮（几个点加「已同步」）。
#[derive(IntoElement)]
struct Pill {
    content: AnyElement,
    id: SharedString,
    label: SharedString,
    open: bool,
    /// 悬停的字、平时的字、悬停的底、打开着的底和字
    colors: [Hsla; 5],
}

impl Selectable for Pill {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Pill {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let [fg, muted, hover, selected, act] = self.colors;
        h_flex()
            .id(self.id)
            .test_support()
            .aria_label(self.label)
            .flex_none()
            .h(px(30.))
            .px(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(ui::text_px(13.))
            .text_color(muted)
            .when(!self.open, |el| {
                el.hover(move |s| s.bg(hover).text_color(fg))
            })
            .when(self.open, |el| el.bg(selected).text_color(act))
            .child(self.content)
    }
}
