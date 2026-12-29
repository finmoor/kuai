//! 会话页左栏底部的额度（原型 `docs/design/visual-refresh/`）：看着的会话用的那个订阅画成双圈，外圈 5 小时、
//! 内圈本周，中间是哪家程序；看着的会话没有额度（shell、别的程序）时留着上一个。没读到、更新失败的右下角带
//! 感叹号。点开是这个订阅的明细，再点「全部账号」列出主机上登录的全部订阅，正在用的在最前。
//!
//! 由主机的 kuaid 去问各程序（[`fr_core::quota`]）。问到的按主机记在全局（[`Book`]），同一台
//! 主机的几个窗口共用；窗口开着时每 [`POLL`] 问一次（kuaid 那边也存 5 分钟），点刷新立即重读。

use std::cell::Cell;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use fr_core::program::Program;
use fr_core::quota as q;
use fr_ui::marks;
use fr_ui::quota_state::Book;

use super::*;

/// 多久问一次 kuaid
const POLL: Duration = Duration::from_secs(300);
/// 问失败了过多久再问
const RETRY: Duration = Duration::from_secs(60);
/// 多久看一次该不该问
const TICK: Duration = Duration::from_secs(30);
/// 弹层的宽度、圆角
const POP_WIDTH: f32 = 400.;
const POP_RADIUS: f32 = 13.;

/// 界面上认一个订阅用的：程序加名字（kuaid 合并以后第一个预设的名字）。
type Key = (Program, String);

/// 这一块现在画成什么样。
enum View {
    /// 头一次问，还没回答：照预设的名字画空圈
    Loading(Vec<Key>),
    /// 头一次问就失败了：照预设的名字画，各个标失败；后面是原因
    Failed(Vec<Key>, String),
    Ready(Ready),
}

struct Ready {
    accounts: Vec<q::Account>,
    /// 从没读到过的（[`q::Quota::missed`]）
    missed: Vec<q::Account>,
    /// 问 kuaid 失败的原因（断线、超时）：数字是上一次的
    failed: Option<String>,
    /// kuaid 回答时它的时刻，和客户端收到回答的时刻
    server_now: u64,
    received: Instant,
}

impl Ready {
    /// 这个订阅的数字是多少秒以前读到的
    fn age(&self, account: &q::Account) -> u64 {
        self.server_now.saturating_sub(account.read) + self.received.elapsed().as_secs()
    }

    /// 这个订阅的数字不是最新的：读失败的原因
    fn stale<'a>(&'a self, account: &'a q::Account) -> Option<&'a str> {
        match account.error.is_empty() {
            false => Some(&account.error),
            true => self.failed.as_deref(),
        }
    }
}

/// 去问主机 `host` 的 kuaid（`refresh`：kuaid 存着的也不用，都重新读）。正在问的不再问。
fn load(conn: Arc<Connection>, host: String, sources: Vec<q::Source>, refresh: bool, cx: &mut App) {
    let slot = cx
        .default_global::<Book>()
        .0
        .entry(host.clone())
        .or_default();
    if slot.asking {
        return;
    }
    slot.asking = true;
    slot.asked = Some(Instant::now());
    slot.sources = sources.clone();
    let ticket = fr_ui::quota_state::next_ticket();
    slot.ticket = ticket;
    let call = conn.agent_quota(&q::QuotaAsk { sources, refresh });
    cx.spawn(async move |cx| {
        let result = call.await;
        cx.update(|cx| {
            // 期间主机改了地址、移除了（`quota_state::forget`）：问到的是原来那台的，不要
            let book = &mut cx.default_global::<Book>().0;
            let Some(slot) = book.get_mut(&host).filter(|slot| slot.ticket == ticket) else {
                return;
            };
            slot.asking = false;
            match result {
                Ok(quota) => {
                    slot.quota = Some((quota, Instant::now()));
                    slot.failed = None;
                }
                Err(err) => {
                    log::info!("Could not read quota: {err:#}");
                    slot.failed = Some(format!("{err:#}"));
                }
            }
        });
    })
    .detach();
}

/// 现在是 1970 年以来的第几秒。
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

use q::window_label;

/// 一个订阅的图标、颜色：用它的那个预设的，找不到用程序自己的。圈也是这个颜色。
fn mark(host: &str, key: &Key, cx: &App) -> (String, Hsla) {
    let preset = presets::all(host, cx)
        .into_iter()
        .find(|preset| preset.name == key.1 && !preset.icon.is_empty());
    let (icon, hue) = match preset {
        Some(preset) => (preset.icon, preset.hue),
        None => (key.0.spec().logo.unwrap_or("bot").to_string(), None),
    };
    let color = presets::color(&icon, hue, cx);
    (icon, color)
}

/// 一个订阅画成什么样。
struct Look<'a> {
    key: Key,
    /// 还没有数的是 None：圈是空的
    account: Option<&'a q::Account>,
    /// 没读到、更新失败的原因
    failed: Option<String>,
}

impl Look<'_> {
    /// 双圈，中间是程序图标。
    fn rings(&self, host: &str, size: f32, glyph: f32, cx: &App) -> Div {
        let (icon, color) = mark(host, &self.key, cx);
        let empty = Some((0, color));
        let arcs = match self.account {
            Some(account) => marks::quota_arcs(account, color, cx),
            None => [empty, empty],
        };
        let icon = presets::icon(&icon).size(px(glyph)).text_color(color);
        marks::rings(size, 3.6, &arcs, cx).child(icon)
    }

    /// 一句话：名字、各档用了多少、没读到的原因。
    fn said(&self) -> String {
        let used = self.account.map(|account| {
            (account.windows.iter())
                .map(|window| format!("{} {}%", window_label(window), window.used))
                .collect::<Vec<_>>()
                .join("　")
        });
        let line = [Some(self.key.1.clone()), used].into_iter().flatten();
        let mut said = line.collect::<Vec<_>>().join("　");
        if let Some(reason) = &self.failed {
            said.push('\n');
            said.push_str(&tf!("更新失败：{reason}", reason));
        }
        said
    }
}

/// 会话页左栏底部的额度（一个窗口一个，数据在 [`Book`] 里共用）。
pub(super) struct QuotaPanel {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    /// 看着的会话用的哪个登录
    using: Option<q::Using>,
    open: bool,
    /// 弹层里列出全部订阅
    all: bool,
    /// 正在用哪个登录的重置卡
    resetting: Option<q::Source>,
    /// 打开弹层前拿着焦点的（关上时还给它）
    back: Option<FocusHandle>,
    /// 双圈上一次画在哪：弹层在它上面
    at: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    _tick: Task<()>,
    _watch: [Subscription; 3],
}

impl EventEmitter<Go> for QuotaPanel {}

impl QuotaPanel {
    pub(super) fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        host: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let tick = cx.spawn(async move |this, cx| {
            loop {
                if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(TICK).await;
            }
        });
        let watch = [
            cx.observe_global::<Book>(|_, cx| cx.notify()),
            // 连上了、换了连接：不用等下一次
            cx.observe(&board, |this, _, cx| this.poll(cx)),
            // 主机上开、关了查询
            cx.observe(&app, {
                let mut was = false;
                move |this: &mut Self, _, cx| {
                    let off = this.off(cx);
                    if std::mem::replace(&mut was, off) != off {
                        this.poll(cx);
                        cx.notify();
                    }
                }
            }),
        ];
        Self {
            app,
            board,
            host,
            using: None,
            open: false,
            all: false,
            resetting: None,
            back: None,
            at: Rc::new(Cell::new(Bounds::default())),
            focus: cx.focus_handle(),
            _tick: tick,
            _watch: watch,
        }
    }

    /// 窗口换到另一台主机。
    pub(super) fn set_host(&mut self, host: String, cx: &mut Context<Self>) {
        if self.host == host {
            return;
        }
        self.host = host;
        self.using = None;
        self.open = false;
        self.back = None;
        self.poll(cx);
        cx.notify();
    }

    /// 看着的会话换了。`using` 是 None（不用额度的）：留着上一个。
    pub(super) fn follow(&mut self, using: Option<q::Using>, cx: &mut Context<Self>) {
        if using.is_some() && self.using != using {
            self.using = using;
            cx.notify();
        }
    }

    /// 连着主机时的连接。
    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        self.board.read(cx).conn(&self.host)
    }

    /// 主机的标识；没连着是空的。
    pub(super) fn machine(&self, cx: &App) -> String {
        (self.conn(cx)).map_or(String::new(), |conn| conn.hello.machine.clone())
    }

    /// 主机上能查额度的预设，按排的先后；隐藏了的不算。
    fn sources(&self, cx: &App) -> Vec<q::Source> {
        q::sources(&self.machine(cx), &presets::all(&self.host, cx))
    }

    /// 主机上关了查询额度：不问，也不画。
    fn off(&self, cx: &App) -> bool {
        (self.app.read(cx).machine(&self.host)).is_some_and(|loaded| loaded.store.quota_off)
    }

    /// 该问了就去问：还没问过、预设变了、上次问过 [`POLL`]（失败的 [`RETRY`]）了。
    fn poll(&mut self, cx: &mut Context<Self>) {
        if self.off(cx) {
            return;
        }
        let Some(conn) = self.conn(cx) else {
            return;
        };
        let sources = self.sources(cx);
        if sources.is_empty() {
            return;
        }
        let due = match cx
            .try_global::<Book>()
            .and_then(|book| book.0.get(&self.host))
        {
            None => true,
            Some(slot) if slot.asking => false,
            Some(slot) if slot.sources != sources => true,
            Some(slot) => {
                let wait = match slot.failed.is_some() || slot.quota.is_none() {
                    true => RETRY,
                    false => POLL,
                };
                slot.asked.is_none_or(|at| at.elapsed() >= wait)
            }
        };
        if due {
            load(conn, self.host.clone(), sources, false, cx);
        }
    }

    /// 点了刷新：kuaid 存着的也重新读。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else {
            return;
        };
        let sources = self.sources(cx);
        if !sources.is_empty() {
            load(conn, self.host.clone(), sources, true, cx);
        }
    }

    fn asking(&self, cx: &App) -> bool {
        cx.try_global::<Book>()
            .and_then(|book| book.0.get(&self.host))
            .is_some_and(|slot| slot.asking)
    }

    /// 这一块画成什么样；不画（主机没连着、kuaid 太旧、没有这几个程序的预设、都没装没登录）是 None。
    fn view(&self, cx: &App) -> Option<View> {
        self.conn(cx)?;
        if self.off(cx) {
            return None;
        }
        let sources = self.sources(cx);
        if sources.is_empty() {
            return None;
        }
        let slot = cx
            .try_global::<Book>()
            .and_then(|book| book.0.get(&self.host));
        if let Some(slot) = slot
            && let Some((quota, received)) = &slot.quota
        {
            if quota.accounts.is_empty() {
                return None;
            }
            return Some(View::Ready(Ready {
                accounts: quota.accounts.clone(),
                missed: quota.missed.clone(),
                failed: slot.failed.clone(),
                server_now: quota.now,
                received: *received,
            }));
        }
        let mut keys: Vec<Key> = Vec::new();
        for source in sources {
            if !keys.iter().any(|(_, name)| *name == source.name) {
                keys.push((source.program, source.name));
            }
        }
        match slot
            .filter(|slot| !slot.asking)
            .and_then(|slot| slot.failed.clone())
        {
            Some(reason) => Some(View::Failed(keys, reason)),
            None => Some(View::Loading(keys)),
        }
    }

    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            return self.close(window, cx);
        }
        self.back = window.focused(cx);
        self.open = true;
        self.all = false;
        // 拿到焦点才收得到 Esc
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.open) {
            return;
        }
        let back = self.back.take();
        if self.focus.is_focused(window)
            && let Some(back) = back
        {
            back.focus(window, cx);
        }
        cx.notify();
    }

    /// 弹层里列的，正在用的在最前。
    fn looks<'a>(&self, view: &'a View) -> Vec<Look<'a>> {
        match view {
            View::Loading(keys) | View::Failed(keys, _) => {
                let failed = match view {
                    View::Failed(_, reason) => Some(reason.clone()),
                    _ => None,
                };
                let named = |(program, name): &Key| q::Account {
                    program: *program,
                    name: name.clone(),
                    ..Default::default()
                };
                let named: Vec<q::Account> = keys.iter().map(named).collect();
                let on = (self.using.as_ref())
                    .and_then(|using| q::account_of(&named, using))
                    .unwrap_or(0);
                let mut looks: Vec<Look> = (keys.iter().cloned())
                    .map(|key| Look {
                        key,
                        account: None,
                        failed: failed.clone(),
                    })
                    .collect();
                looks[..=on.min(keys.len() - 1)].rotate_right(1);
                looks
            }
            View::Ready(ready) => {
                let mut looks: Vec<Look> = (ready.accounts.iter())
                    .map(|account| Look {
                        key: (account.program, account.name.clone()),
                        account: Some(account),
                        failed: ready.stale(account).map(str::to_string),
                    })
                    .collect();
                match q::line(&ready.accounts, &ready.missed, self.using.as_ref()) {
                    q::Line::Read(on) => looks[..=on].rotate_right(1),
                    // 正在用的那个没读到：排在最前，写它自己的名字和原因
                    q::Line::Missed(account) => looks.insert(
                        0,
                        Look {
                            key: (account.program, account.name),
                            account: None,
                            failed: Some(account.error),
                        },
                    ),
                }
                looks
            }
        }
    }

    /// 弹层里的一档：前面的小圈说明它是哪一圈，再是名字、用了多少、什么时候重置。只算某组模型的几档上面写组名。
    /// `color` 是这一家的颜色。
    fn render_window(
        id: (usize, usize),
        row: &q::Row,
        color: Hsla,
        now: u64,
        cx: &App,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let ring = |size: f32, color: Hsla| {
            div()
                .size(px(size))
                .rounded_full()
                .border_2()
                .border_color(color)
        };
        let which = row.ring.map(|on| match on {
            q::Ring::Outer => ring(11., color),
            q::Ring::Inner => ring(7., marks::inner(color)),
        });
        let window = row.window;
        let passed = (window.elapsed(now)).map(|part| (part * 100.).round() as u32);
        let head = (!row.head.is_empty()).then(|| {
            div()
                .pt(px(5.))
                .pb(px(1.))
                .pl(px(19.))
                .truncate()
                .text_size(ui::text_px(12.5))
                .child(row.head.to_string())
        });
        let line = h_flex()
            .min_h(px(23.))
            .text_size(ui::text_px(12.5))
            .child(
                h_flex()
                    .flex_none()
                    .w(px(11.))
                    .mr(px(8.))
                    .justify_center()
                    .children(which),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(row.label.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(ui::text_px(40.))
                    .text_right()
                    .text_color(marks::used_color(window.used, fg, cx))
                    .child(format!("{}%", window.used)),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(ui::text_px(138.))
                    .pl(px(8.))
                    .text_right()
                    .whitespace_nowrap()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .children(window.resets.map(fr_chat::chat::reset_label)),
            );
        v_flex()
            .id(("quota-window", id.0 * 100 + id.1))
            .children(head)
            .child(line)
            .when_some(passed, |row, n| {
                row.tooltip(move |window, cx| ui::tip(tf!("本周期已过 {n}%", n), window, cx))
            })
            .into_any_element()
    }

    /// 点了「使用」：确认后用掉 `account` 的一张重置卡，再读一次额度。
    fn use_reset(&mut self, account: &q::Account, window: &mut Window, cx: &mut Context<Self>) {
        let sources = self.sources(cx);
        let (Some(conn), Some(body), Some(ask)) =
            (self.conn(cx), account.reset_ask(), account.reset())
        else {
            return;
        };
        self.close(window, cx);
        let (host, this) = (self.host.clone(), cx.weak_entity());
        let title = tr("使用重置卡").to_string();
        ui::confirm_in(
            title,
            body,
            tr("使用"),
            false,
            window,
            cx,
            move |window, cx| {
                let call = conn.quota_reset(&ask);
                let (conn, host, sources) = (conn.clone(), host.clone(), sources.clone());
                let (window, this) = (window.window_handle(), this.clone());
                let going = |using: Option<q::Source>| {
                    move |panel: &mut Self, cx: &mut Context<Self>| {
                        panel.resetting = using;
                        cx.notify();
                    }
                };
                let _ = this.update(cx, going(Some(ask.source.clone())));
                cx.spawn(async move |cx| {
                    let result = call.await;
                    let _ = this.update(cx, going(None));
                    let _ = window.update(cx, |_, window, cx| {
                        match result {
                            Ok(reset) if reset.done => {}
                            Ok(reset) => {
                                window.push_notification(Notification::warning(reset.note), cx);
                            }
                            Err(err) => {
                                let text = format!("{err:#}");
                                window.push_notification(fr_ui::failure::from_text(&text), cx);
                            }
                        }
                        // kuaid 用完已经重新读过
                        load(conn, host, sources, false, cx);
                    });
                })
                .detach();
            },
        );
    }

    /// 弹层里的一个订阅。
    fn render_account(
        &self,
        index: usize,
        look: &Look,
        now: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, warning) = (theme.foreground, theme.muted_foreground, theme.warning);
        let note = |label: String, value: String| {
            h_flex()
                .min_h(px(23.))
                .pl(px(19.))
                .gap(px(8.))
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(div().flex_none().text_color(fg).child(value))
        };
        let more: Vec<Div> = (look.account.iter())
            .flat_map(|account| {
                let also = (!account.also.is_empty()).then(|| {
                    let names = account.also.join("、");
                    note(tf!("与 {names} 是同一订阅", names), String::new())
                });
                let extra = (account.more.extra()).map(|value| note(tr("额外用量").into(), value));
                let left = account.more.resets_left.map(|n| {
                    let using = account.reset_ask().is_some().then(|| {
                        if self.resetting.is_some() && self.resetting == account.resets_from {
                            return div().child(tr("正在使用…")).into_any_element();
                        }
                        let account = (*account).clone();
                        ui::link_text(("quota-use", index), tr("使用"), cx)
                            .test_support()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.use_reset(&account, window, cx);
                            }))
                            .into_any_element()
                    });
                    note(
                        tr("重置卡").into(),
                        fr_chat::chat::cards_label(n, account.more.resets_until),
                    )
                    .children(using)
                });
                let hint = (account.more.resets_hint()).map(|text| note(text, String::new()));
                [also, extra, left, hint]
            })
            .flatten()
            .collect();
        let plan = look.account.map_or("", |account| account.plan.as_str());
        let windows = look.account.map(q::rows).unwrap_or_default();
        let color = mark(&self.host, &look.key, cx).1;
        h_flex()
            .id(("quota-account", index))
            .test_support()
            .aria_label(look.said())
            .items_start()
            .gap(px(14.))
            .child(look.rings(&self.host, 44., 16., cx).mt(px(2.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .min_h(px(22.))
                            .gap(px(8.))
                            .text_size(ui::text_px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(ui::clipped(("quota-name", index), look.key.1.clone()).flex_1())
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(ui::text_px(12.))
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(muted)
                                    .child(plan.to_string()),
                            ),
                    )
                    .children(
                        (windows.iter().enumerate())
                            .map(|(at, row)| Self::render_window((index, at), row, color, now, cx)),
                    )
                    .children(more)
                    .children(look.failed.as_ref().map(|reason| {
                        h_flex()
                            .items_start()
                            .gap(px(6.))
                            .text_size(ui::text_px(12.))
                            .text_color(warning)
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .size(px(13.))
                                    .mt(px(3.))
                                    .flex_none(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(tf!("更新失败：{reason}", reason)),
                            )
                    })),
            )
            .into_any_element()
    }

    /// 正在用的那个订阅，点了「全部账号」是全部的；底下是什么时候更新的和刷新。
    fn render_pop(&self, view: &View, looks: &[Look], cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, popover) = (theme.foreground, theme.muted_foreground, theme.popover);
        let line = ui::tones(cx).line_strong;
        let now = unix_now();
        let shown = match self.all {
            true => looks,
            false => &looks[..1],
        };
        let every = (looks.len() > 1).then(|| {
            let label = match self.all {
                true => tr("收起").to_string(),
                false => tf!("全部账号（{n}）", n = looks.len()),
            };
            ui::link_text("quota-all", label, cx)
                .test_support()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.all = !this.all;
                    cx.notify();
                }))
        });
        let sections: Vec<AnyElement> = (shown.iter().enumerate())
            .map(|(index, look)| self.render_account(index, look, now, cx))
            .collect();
        let asking = self.asking(cx);
        let when: SharedString = match view {
            _ if asking => tr("正在更新…").into(),
            View::Ready(ready) => {
                let newest = (shown.iter())
                    .filter_map(|look| look.account)
                    .map(|account| ready.age(account))
                    .min();
                newest.map_or(SharedString::default(), |age| {
                    tf!("{when}更新", when = fr_core::task_text::ago(0, age)).into()
                })
            }
            _ => SharedString::default(),
        };
        let refresh = ui::head_button("quota-refresh", IconName::RotateCw, false, cx)
            .test_support()
            .when(asking, |el| el.opacity(0.4))
            .when(!asking, |el| {
                el.on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            })
            .tooltip(|window, cx| ui::tip(tr("刷新"), window, cx));
        // 旧的常驻进程没有这个设置
        let can = (self.conn(cx)).is_some_and(|conn| conn.can(fr_core::protocol::CAP_QUOTA_SET));
        let settings = can.then(|| {
            ui::head_button("quota-settings", IconName::Settings, false, cx)
                .test_support()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close(window, cx);
                    cx.emit(Go::Quota);
                }))
                .tooltip(|window, cx| ui::tip(tr("额度设置"), window, cx))
        });
        let card = v_flex()
            .id("quota-pop")
            .track_focus(&self.focus)
            .occlude()
            .w(px(POP_WIDTH))
            .max_h(px(640.))
            .overflow_y_scroll()
            .px(px(16.))
            .pt(px(14.))
            .pb(px(8.))
            .gap(px(16.))
            .rounded(px(POP_RADIUS))
            .border_1()
            .border_color(line)
            .bg(popover)
            .shadow_lg()
            .text_color(fg)
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // 点的是双圈：交给它的单击（再点一次是关上）
                if !this.at.get().contains(&event.position) {
                    this.close(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .children(sections)
            .child(
                h_flex()
                    .mr(px(-6.))
                    .gap(px(6.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .children(every)
                    .child(div().flex_1().min_w_0().text_right().child(when))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(2.))
                            .child(refresh)
                            .children(settings),
                    ),
            );
        let at = self.at.get();
        deferred(
            anchored()
                .anchor(Anchor::BottomLeft)
                .position(point(at.left(), at.top() - px(6.)))
                .snap_to_window_with_margin(px(8.))
                .child(
                    div()
                        .relative()
                        .child(card)
                        .child(fr_ui::floating::mark(px(POP_RADIUS))),
                ),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY)
        .into_any_element()
    }
}

impl Render for QuotaPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view(cx) else {
            return div().into_any_element();
        };
        let looks = self.looks(&view);
        let Some(first) = looks.first() else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (panel, warning, hover, active) = (
            theme.sidebar,
            theme.warning,
            theme.list_hover,
            theme.list_active,
        );
        let measure = {
            let at = self.at.clone();
            canvas(move |bounds, _, _| at.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0()
        };
        let said: SharedString = first.said().into();
        let tip = said.clone();
        let failed = first.failed.is_some().then(|| {
            h_flex()
                .absolute()
                .right(px(-4.))
                .bottom(px(-3.))
                .size(px(16.))
                .justify_center()
                .rounded_full()
                .bg(panel)
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .size(px(13.))
                        .text_color(warning),
                )
        });
        div()
            .id("quota-ring")
            .test_support()
            .aria_label(tf!("额度　{said}", said))
            .relative()
            .flex_none()
            .size(px(36.))
            .rounded_full()
            .cursor_pointer()
            .map(|el| match self.open {
                true => el.bg(active),
                false => el.hover(|s| s.bg(hover)),
            })
            .child(measure)
            .child(first.rings(&self.host, 36., 14., cx))
            .children(failed)
            .when(!self.open, |el| {
                el.tooltip(move |window, cx| ui::full_text_tip(tip.clone(), window, cx))
            })
            .children(self.open.then(|| self.render_pop(&view, &looks, cx)))
            .on_click(cx.listener(|this, _, window, cx| this.toggle(window, cx)))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use std::time::Instant;

    use super::{Ready, q, window_label};

    #[test]
    fn 档的名字() {
        let window = |span: &str, scope: &str| q::Window {
            span: span.into(),
            scope: scope.into(),
            ..Default::default()
        };
        assert_eq!(window_label(&window("5h", "")), "5 小时");
        assert_eq!(window_label(&window("7d", "")), "本周");
        assert_eq!(window_label(&window("7d", "Fable")), "本周（Fable）");
        assert_eq!(window_label(&window("90m", "")), "90m");
    }

    #[test]
    fn 读到的是多久以前() {
        let ready = Ready {
            accounts: Vec::new(),
            missed: Vec::new(),
            failed: None,
            server_now: 1_000,
            received: Instant::now(),
        };
        let account = q::Account {
            read: 880,
            ..Default::default()
        };
        // 按 kuaid 的钟算：两边的钟对不上也不差
        assert_eq!(ready.age(&account), 120);
        // 比 kuaid 回答时还晚（不该有）按刚读到算
        let later = q::Account {
            read: 1_100,
            ..Default::default()
        };
        assert_eq!(ready.age(&later), 0);
        assert_eq!(ready.stale(&account), None);
        let failed = q::Account {
            error: "无法连接".into(),
            ..account
        };
        assert_eq!(ready.stale(&failed), Some("无法连接"));
    }
}
