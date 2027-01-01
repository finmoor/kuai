//! 各台主机共用的设置传到了没有（[`fr_core::sync`]）：一台主机现在怎么样（[`HostSync`]），「主机」页和各页还没换上的几条
//! 都读它；预设、插件用在哪几台的标签（[`host_cell`]）。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use fr_core::i18n::tr;
use fr_core::lack::Lack;
use fr_core::ledger::Class;
use fr_core::protocol::{CAP_SYNC, method};
use fr_core::span::Span;
use fr_core::store::{Store, now_ms};
use fr_core::sync::{Pick, Status};
use fr_core::sync_view::{self, Odd, SyncRow, Used};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use crate::app_state::AppState;
use crate::lay::Look;
use crate::machines::{LOCAL, relay_key};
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

/// `own` 的名单里的一行是这个程序里的哪台：窗口看着别的主机时，它的名单里可能有本机、有本机也直接连着的。
pub fn key_of(app: &AppState, own: &str, row: &SyncRow) -> String {
    if row.me {
        return own.to_string();
    }
    let known = |key: &String| !row.machine.is_empty() && app.machine_id(key) == row.machine;
    match app.machine_keys().into_iter().find(known) {
        Some(key) => key,
        None if own == LOCAL => row.server.clone(),
        None => relay_key(own, &row.server),
    }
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

    /// 还没换上的几条。
    pub fn odds(&self, class: Class, cx: &App) -> Vec<Odd> {
        let read = self.read(cx);
        read.map_or(Vec::new(), |(_, status)| sync_view::odds(status, class))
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
        let pick = Pick { key: key.into() };
        self.act(method::SYNC_RETRY, pick, window, cx);
    }
}

/// 和主机 `host` 共用一份设置的有几台，连它。
pub fn hosts(app: &Entity<AppState>, host: &str, cx: &App) -> usize {
    let app = app.read(cx);
    let store = app.machine(host).map(|machine| &machine.store);
    let me = app.machine_id(host);
    store.map_or(1, |store| {
        sync_view::tags(store, me, "", &Span::default()).len()
    })
}

/// 主机 `host` 和别的主机共用着设置：只有它一台时，和共用、主机有关的字都不写。
pub fn shared(app: &Entity<AppState>, host: &str, cx: &App) -> bool {
    hosts(app, host, cx) > 1
}

/// 删除的确认框里写的话：`body`，和别的主机共用着的后面再写一句。
pub fn with_also(app: &Entity<AppState>, host: &str, body: String, cx: &App) -> String {
    let also = shared(app, host, cx).then(|| tr("所有主机一起删除。").to_string());
    let parts = [Some(body), also].into_iter().flatten();
    let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
    parts.join("\n")
}

/// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」。
pub fn when(ms: u64) -> String {
    let now = crate::clock::now();
    let Some(at) = crate::clock::at_ms(ms as i64) else {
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

/// 标签最多写几台，再多的收成「+N」
const MOST: usize = 3;

/// 表单里选用在哪几台：一排小牌，点法同 [`host_cell`] 的菜单，去掉最后一台回到所有主机；选着的里面有用不了 `key`（账上的键，
/// 新加的是空的）的，下面写明。只有一台主机时没有。
pub fn host_chips(
    app: &Entity<AppState>,
    host: &str,
    (key, span): (&str, &Span),
    cx: &App,
    set: impl Fn(Span, &mut App) + 'static,
) -> Option<Div> {
    let state = app.read(cx);
    let me = state.machine_id(host).to_string();
    let tags = sync_view::tags(&state.machine(host)?.store, &me, key, span);
    if tags.len() < 2 {
        return None;
    }
    let lacking = sync_view::lacking(&tags, span);
    let machines: Vec<String> = tags.iter().map(|tag| tag.machine.clone()).collect();
    let all = span.hosts().is_none();
    let set = Rc::new(set);
    let chip = |id: usize, name: String, on: bool, next: Span| {
        let set = set.clone();
        let next = match next.is_none() {
            true => Span::every(),
            false => next,
        };
        ui::seg(("preset-host", id), name, on, cx).on_click(move |_, _, cx| set(next.clone(), cx))
    };
    let hosts: Vec<_> = (tags.iter().enumerate())
        .map(|(at, tag)| {
            let next = span.toggled(&tag.machine, &machines);
            chip(at + 1, tag.name.clone(), tag.on && !all, next)
        })
        .collect();
    let first = chip(0, tr("所有主机").to_string(), all, Span::every());
    let chips = ui::segs(cx).flex_wrap().child(first).children(hosts);
    let notes = lacking.into_iter().map(|line| {
        div()
            .text_size(ui::text_px(12.))
            .text_color(Look::of(cx).muted)
            .child(line)
    });
    Some(v_flex().gap(px(6.)).child(chips).children(notes))
}

/// 点了菜单里的一项，改成用在这几台。
pub type SetSpan = Rc<dyn Fn(Span, &mut Window, &mut App)>;

/// 预设、插件的一行右边那一格：用在哪几台的标签，点开是菜单；只有一台主机、`alone`（只在这台上有）时是开关。`none` 是一台都没有时写的字
/// （「不显示」「已停用」），`name` 是这一行的名称（读屏用），`key` 是它在账上的键：用不了的那几台照它写明缺什么。
pub fn host_cell(
    app: &Entity<AppState>,
    host: &str,
    (id, name): (SharedString, &str),
    (key, span): (&str, &Span),
    (none, alone): (&'static str, bool),
    set: Option<SetSpan>,
    cx: &App,
) -> AnyElement {
    let state = app.read(cx);
    let me = state.machine_id(host).to_string();
    let Some(machine) = state.machine(host) else {
        return div().into_any_element();
    };
    let tags = sync_view::tags(&machine.store, &me, key, span);
    let said = match span.is_none() {
        true => none.to_string(),
        false => sync_view::used_on(&tags, span),
    };
    let label = SharedString::from(format!("{name}{}{said}", tr("：")));
    if alone || tags.len() < 2 {
        // 这台上用不了的写缺什么；是少一个命令、没填设置的，开关留着：还能关掉
        let lack = (tags.iter().find(|tag| tag.machine == me)).and_then(|tag| tag.lack.as_ref());
        let lack = lack.filter(|_| span.on(&me));
        if let Some(lack) = lack.filter(|lack| lack.in_programs(key)) {
            // 去那里安装、登录
            return ui::link_text(id, lack.full(), cx)
                .on_click(|_, _, cx| crate::hooks::host_page(crate::hooks::HostPage::Programs, cx))
                .into_any_element();
        }
        let why = lack.map(Lack::aside).filter(|why| !why.is_empty());
        let why = why.map(|why| {
            div()
                .flex_none()
                .max_w(px(220.))
                .truncate()
                .text_size(ui::text_px(12.5))
                .text_color(Look::of(cx).muted)
                .child(why)
        });
        if lack.is_some_and(Lack::never) {
            return div().children(why).into_any_element();
        }
        let switch = Switch::new(id)
            .small()
            .checked(span.on(&me))
            .disabled(set.is_none())
            .accessibility_label(SharedString::from(name.to_string()))
            .on_click(move |on: &bool, window, cx| {
                let span = match on {
                    true => Span::every(),
                    false => Span::none(),
                };
                if let Some(set) = &set {
                    set(span, window, cx);
                }
            });
        return h_flex()
            .flex_none()
            .gap(px(8.))
            .children(why)
            .child(switch)
            .into_any_element();
    }
    let look = Look::of(cx);
    let used = sync_view::used(&tags, span);
    let lacking = sync_view::lacking(&tags, span);
    let chip = || {
        div()
            .flex_none()
            .h(px(22.))
            .px(px(8.))
            .rounded(px(7.))
            .line_height(px(22.))
            .text_size(ui::text_px(12.5))
            .whitespace_nowrap()
    };
    let tint = ui::pick_tint(cx);
    let plain = |text: &'static str| vec![chip().px_0().text_color(look.muted).child(text)];
    let many = matches!(&used, Used::Some(on) if on.len() > MOST);
    let chips: Vec<Div> = match &used {
        Used::All => vec![chip().bg(look.selected).child(tr("所有主机"))],
        Used::None => plain(none),
        Used::Nowhere => plain(tr("均不可用")),
        Used::Some(on) => {
            let one = |name: &str, dim: bool| {
                chip()
                    .bg(tint.picked)
                    .max_w(px(120.))
                    .truncate()
                    .when(dim, |chip| chip.opacity(0.5))
                    .child(SharedString::from(name.to_string()))
            };
            let mut chips: Vec<Div> = (on.iter().take(MOST))
                .map(|tag| one(&tag.name, tag.lack.is_some()))
                .collect();
            if on.len() > MOST {
                chips.push(one(&format!("+{}", on.len() - MOST), false));
            }
            chips
        }
    };
    // 写不下的全写出来，再是各台缺什么
    let whole: Vec<String> = (many.then_some(said).into_iter()).chain(lacking).collect();
    let whole = SharedString::from(whole.join("\n"));
    let trigger = Button::new(id.clone())
        .ghost()
        .small()
        .px(px(4.))
        .accessibility_label(label)
        .disabled(set.is_none())
        .child(
            h_flex().gap(px(4.)).children(chips).child(
                Icon::new(IconName::ChevronDown)
                    .size(px(12.))
                    .text_color(look.muted),
            ),
        )
        .when(!whole.is_empty(), |button| button.tooltip(whole));
    let Some(set) = set else {
        return trigger.into_any_element();
    };
    let machines: Rc<Vec<String>> = Rc::new(tags.iter().map(|tag| tag.machine.clone()).collect());
    let (span, tags) = (span.clone(), Rc::new(tags));
    let stem = id.clone();
    let popover = Popover::new(SharedString::from(format!("{id}-menu")))
        .anchor(Anchor::TopLeft)
        .p(px(4.))
        .trigger(trigger)
        .content(move |_, _, cx| {
            let state = cx.entity().downgrade();
            // 点一台不关，能接着点；点了头尾两项就关
            let row = |at: usize,
                       label: SharedString,
                       on: bool,
                       next: Span,
                       close: bool,
                       lack: Option<&Lack>| {
                let (set, state) = (set.clone(), state.clone());
                let never = lack.is_some_and(Lack::never) && !on;
                h_flex()
                    .id(SharedString::from(format!("{stem}-{at}")))
                    .test_support()
                    .aria_label(label.clone())
                    .aria_selected(on)
                    .h(px(28.))
                    .px(px(8.))
                    .gap(px(16.))
                    .rounded(px(6.))
                    .text_size(ui::text_px(13.))
                    .map(|el| match never {
                        true => el.text_color(look.muted),
                        false => el.cursor_pointer().hover(|el| el.bg(look.hover)),
                    })
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .children(lack.map(|lack| {
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted)
                            .child(lack.short())
                    }))
                    .child(div().w(px(14.)).flex_none().when(on, |el| {
                        el.child(
                            Icon::new(IconName::Check)
                                .size(px(14.))
                                .text_color(look.act),
                        )
                    }))
                    .on_click(move |_, window, cx| {
                        if never {
                            return;
                        }
                        set(next.clone(), window, cx);
                        if close {
                            state.update(cx, |state, cx| state.dismiss(window, cx)).ok();
                        }
                    })
            };
            let line_color = cx.theme().border;
            let line = || div().my(px(4.)).h(px(1.)).bg(line_color);
            let hosts = (tags.iter().enumerate()).map(|(at, tag)| {
                let next = span.toggled(&tag.machine, &machines);
                let lack = tag.lack.as_ref();
                row(at + 1, tag.name.clone().into(), tag.on, next, false, lack)
            });
            let all = span.hosts().is_none();
            v_flex()
                .min_w(px(200.))
                .max_w(px(320.))
                .child(row(
                    0,
                    tr("所有主机").into(),
                    all,
                    Span::every(),
                    true,
                    None,
                ))
                .child(line())
                // 主机多的在中间滚，头尾两项总看得见
                .child(
                    v_flex()
                        .id(SharedString::from(format!("{stem}-hosts")))
                        .max_h(px(28. * 10.5))
                        .overflow_y_scroll()
                        .children(hosts),
                )
                .child(line())
                .child(row(
                    tags.len() + 1,
                    none.into(),
                    span.is_none(),
                    Span::none(),
                    true,
                    None,
                ))
        });
    popover.into_any_element()
}
