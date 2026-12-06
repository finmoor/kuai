//! 会话页左栏底部的「额度」（原型 A，见 docs/design/quota）：窗口那台主机上登录的各个订阅已用多少。
//! 每个订阅一行：程序图标、名字、两根细条（上面是 5 小时这样短的档、下面是每周这样长的档）、本周的
//! 百分比；只算某个模型的档（本周（Fable））不进这一行。点一行在左栏右边弹出它的各档、重置时间和匀速
//! 竖线。点标题收起（记在设置里）：每个订阅矮一行，只写 5 小时、本周两个数。
//!
//! 由主机的 kuaid 去问各程序（协议 28，[`fr_core::quota`]）。问到的按主机记在全局（[`Book`]），同一台
//! 主机的几个窗口共用；窗口开着时每 [`POLL`] 问一次（kuaid 那边也存 5 分钟），点刷新立即重读。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use fr_core::quota::{self as q, QUOTA_SINCE};
use gpui_kit::component::skeleton::Skeleton;

use super::*;

/// 多久问一次 kuaid
const POLL: Duration = Duration::from_secs(300);
/// 问失败了过多久再问
const RETRY: Duration = Duration::from_secs(60);
/// 多久看一次该不该问
const TICK: Duration = Duration::from_secs(30);
/// 已用到这么多变黄（和输入框上方的额度提示一样），100 变红
const WARN: u8 = 75;
/// 详情浮层的宽度
const POP_WIDTH: f32 = 324.;
/// 一行的高度
const ROW: f32 = 32.;
/// 收起时一行的高度
const ROW_SHUT: f32 = 22.;
/// 收起时「5 小时」「本周」一列的宽度
const COLUMN: f32 = 40.;

/// 界面上认一个订阅用的：程序加名字（kuaid 合并以后第一个预设的名字）。
type Key = (q::Program, String);

/// 各台主机问到的额度（主机的键 → 那台的）。
#[derive(Default)]
struct Book(HashMap<String, Slot>);

impl Global for Book {}

#[derive(Default)]
struct Slot {
    /// 上一次问到的，和收到它的时刻
    quota: Option<(q::Quota, Instant)>,
    /// 上一次问的预设：变了（加了、改了预设）马上重问
    sources: Vec<q::Source>,
    /// 最近一次开始问的时刻
    asked: Option<Instant>,
    asking: bool,
    /// 最近一次问 kuaid 失败的原因（断线、超时）；上面留着之前问到的
    failed: Option<String>,
}

/// 这一块现在画成什么样。
enum View {
    /// 头一次问，还没回答：照预设的名字画几行空条
    Loading(Vec<Key>),
    /// 头一次问就失败了：只有标题和「更新失败」
    Failed(String),
    Ready(Ready),
}

struct Ready {
    accounts: Vec<q::Account>,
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

/// 主机 `host` 上能查额度的预设（Claude Code、Codex、Antigravity CLI），按排的先后；隐藏了的不算。
fn sources(host: &str, cx: &App) -> Vec<q::Source> {
    presets::all(host, cx)
        .into_iter()
        .filter(|preset| preset.shown)
        .filter_map(|preset| {
            let program = q::Program::of(&presets::program_of(&preset.command))?;
            Some(q::Source {
                name: preset.name,
                program,
                command: preset.command,
            })
        })
        .collect()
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
    let call = conn.agent_quota(&q::QuotaAsk { sources, refresh });
    cx.spawn(async move |cx| {
        let result = call.await;
        cx.update(|cx| {
            let slot = cx.default_global::<Book>().0.entry(host).or_default();
            slot.asking = false;
            match result {
                Ok(quota) => {
                    slot.quota = Some((quota, Instant::now()));
                    slot.failed = None;
                }
                Err(err) => {
                    log::info!("读不到额度：{err:#}");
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

/// 已用多少的颜色：75% 起黄，100% 红；不到是 None（用默认的）。
fn level(used: u8, cx: &App) -> Option<Hsla> {
    let theme = cx.theme();
    match used {
        100.. => Some(theme.danger),
        WARN.. => Some(theme.warning),
        _ => None,
    }
}

/// 短的一档（`long` 为假：5 小时这样不到一天的）或长的一档（本周这样一天以上的）已用多少，同类有几档
/// 取最高的。只算某个模型的（本周（Fable））不算，只在详情里列；同类全是分模型的（Antigravity CLI
/// 有几组模型时）才算它们。
fn span_used(account: &q::Account, long: bool) -> Option<u8> {
    let same = |window: &&q::Window| (window.minutes >= 1440) == long;
    let plain = (account.windows.iter())
        .filter(same)
        .filter(|window| window.scope.is_empty())
        .map(|window| window.used)
        .max();
    plain.or_else(|| account.windows.iter().filter(same).map(|w| w.used).max())
}

/// 一行写的数：本周的，没有长的一档时是短的。
fn headline(account: &q::Account) -> u8 {
    span_used(account, true)
        .or_else(|| span_used(account, false))
        .unwrap_or(0)
}

/// 条填到多宽（0～1）：用了一点的至少画 `min`%，看得出来。
fn fill(used: u8, min: f32) -> f32 {
    match used {
        0 => 0.,
        used => f32::from(used.min(100)).max(min) / 100.,
    }
}

/// 一档叫什么：「5 小时」「本周」「本周（Fable）」。
fn window_label(window: &q::Window) -> String {
    let span = match window.span.as_str() {
        "5h" => tr("5 小时").to_string(),
        "7d" => tr("本周").to_string(),
        "1d" => tr("今天").to_string(),
        other => other.to_string(),
    };
    match window.scope.is_empty() {
        true => span,
        false => tf!("{span}（{scope}）", span, scope = &window.scope),
    }
}

/// 多少秒以前 → 那时的钟点：今天的写「14:05」，更早的写「12 月 5 日 14:05」。
fn clock(age: u64) -> String {
    use chrono::{Datelike as _, Local};
    let now = Local::now();
    let at = now - chrono::Duration::seconds(i64::try_from(age).unwrap_or(i64::MAX / 2));
    let time = at.format("%H:%M").to_string();
    match at.date_naive() == now.date_naive() {
        true => time,
        false => tf!(
            "{month} 月 {day} 日 {time}",
            month = at.month().to_string(),
            day = at.day().to_string(),
            time
        ),
    }
}

/// 订阅前面的程序图标（15 见方）：用它的那个预设的图标和颜色，找不到用程序自己的。
fn mark(host: &str, key: &Key, size: f32, cx: &App) -> Div {
    let preset = presets::all(host, cx)
        .into_iter()
        .find(|preset| preset.name == key.1 && !preset.icon.is_empty());
    let (icon, hue) = match preset {
        Some(preset) => (preset.icon, preset.hue),
        None => {
            let icon = match key.0 {
                q::Program::Claude => "claude-code",
                q::Program::Codex => "openai",
                q::Program::Agy => "antigravity",
            };
            (icon.to_string(), None)
        }
    };
    h_flex().flex_none().size(px(15.)).justify_center().child(
        presets::icon(&icon)
            .size(px(size))
            .text_color(presets::color(&icon, hue, cx)),
    )
}

/// 会话页左栏底部的「额度」一块（一个窗口一个，数据在 [`Book`] 里共用）。
pub(super) struct QuotaPanel {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    /// 窗口那台主机（主机的键，本机是空串）
    host: String,
    /// 点开了详情的订阅
    open: Option<Key>,
    /// 打开详情前拿着焦点的（关上时还给它）
    back: Option<FocusHandle>,
    /// 这一块和各行上一次画在哪：详情浮层贴着左栏右边、底边对齐点的那一行
    block: Rc<Cell<Bounds<Pixels>>>,
    rows: Rc<RefCell<HashMap<Key, Bounds<Pixels>>>>,
    focus: FocusHandle,
    _tick: Task<()>,
    _watch: [Subscription; 2],
}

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
        ];
        Self {
            app,
            board,
            host,
            open: None,
            back: None,
            block: Rc::new(Cell::new(Bounds::default())),
            rows: Rc::default(),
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
        self.open = None;
        self.back = None;
        self.rows.borrow_mut().clear();
        self.poll(cx);
        cx.notify();
    }

    /// 连着主机、它的 kuaid 认 `agent_quota` 时的连接。
    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        self.board
            .read(cx)
            .conn(&self.host)
            .filter(|conn| conn.hello.protocol >= QUOTA_SINCE)
    }

    /// 该问了就去问：还没问过、预设变了、上次问过 [`POLL`]（失败的 [`RETRY`]）了。
    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else {
            return;
        };
        let sources = sources(&self.host, cx);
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
        let sources = sources(&self.host, cx);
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
        let sources = sources(&self.host, cx);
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
                failed: slot.failed.clone(),
                server_now: quota.now,
                received: *received,
            }));
        }
        if let Some(slot) = slot
            && !slot.asking
            && let Some(reason) = &slot.failed
        {
            return Some(View::Failed(reason.clone()));
        }
        let mut keys: Vec<Key> = Vec::new();
        for source in sources {
            if !keys.iter().any(|(_, name)| *name == source.name) {
                keys.push((source.program, source.name));
            }
        }
        Some(View::Loading(keys))
    }

    /// 点了一行：打开它的详情，开着的是它就关上。
    fn toggle(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref() == Some(&key) {
            self.close(window, cx);
            return;
        }
        if self.open.is_none() {
            self.back = window.focused(cx);
        }
        self.open = Some(key);
        // 拿到焦点才收得到 Esc
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.take().is_none() {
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

    /// 标题一行（`.qh`）：「额度」点了收起、展开；读失败了跟着「更新失败」；右边悬停才显示的刷新；
    /// 收起时最右边是「5 小时」「本周」两列的名字。
    fn render_head(&self, view: &View, shut: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, warning) = (theme.foreground, theme.warning);
        let dim = ui::tones(cx).dim;
        let reason: Option<String> = match view {
            View::Failed(reason) => Some(reason.clone()),
            View::Ready(ready) => ready
                .accounts
                .iter()
                .find_map(|account| ready.stale(account).map(str::to_string)),
            View::Loading(_) => None,
        };
        let failed = reason.map(|reason| {
            h_flex()
                .id("quota-failed")
                .flex_none()
                .gap(px(4.))
                .text_color(warning)
                .child(Icon::new(IconName::CircleAlert).size(px(12.)))
                .child(tr("更新失败"))
                .tooltip(move |window, cx| ui::full_text_tip(reason.clone().into(), window, cx))
        });
        // 和下面各行的数对齐：行的右边距是 10，标题是 4
        let columns = (shut && !matches!(view, View::Failed(_))).then(|| {
            h_flex()
                .flex_none()
                .mr(px(6.))
                .child(div().w(px(COLUMN)).text_right().child(tr("5 小时")))
                .child(div().w(px(COLUMN)).text_right().child(tr("本周")))
        });
        let asking = self.asking(cx);
        h_flex()
            .flex_none()
            .h(px(28.))
            .pl(px(10.))
            .pr(px(4.))
            .gap(px(6.))
            .text_size(ui::text_px(12.))
            .text_color(dim)
            .child(
                h_flex()
                    .id("quota-title")
                    .flex_none()
                    .gap(px(4.))
                    .cursor_pointer()
                    .hover(|s| s.text_color(fg))
                    .child(tr("额度"))
                    .child(
                        Icon::new(match shut {
                            true => IconName::ChevronRight,
                            false => IconName::ChevronDown,
                        })
                        .size(px(11.)),
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.close(window, cx);
                        this.app.update(cx, |app, cx| {
                            app.edit_layout(cx, |layout| {
                                layout.quota_collapsed = !layout.quota_collapsed
                            })
                        });
                    })),
            )
            .children(failed)
            .child(div().flex_1())
            .child(
                self.refresh_button("quota-refresh", 22., asking, cx)
                    // 读的时候一直显示，不读时悬停这一块才显示
                    .when(!asking, |el| {
                        el.invisible().group_hover("quota", |s| s.visible())
                    }),
            )
            .children(columns)
            .into_any_element()
    }

    /// 刷新按钮（`.ib`）。正在读时淡一档、点了没反应。
    fn refresh_button(
        &self,
        id: &'static str,
        size: f32,
        asking: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        div()
            .id(id)
            .flex_none()
            .size(px(size))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(muted)
            .child(Icon::new(IconName::RotateCw).size(px(13.)))
            .when(asking, |el| el.opacity(0.4))
            .when(!asking, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(hover).text_color(fg))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            })
            .tooltip(move |window, cx| match asking {
                true => ui::tip(tr("正在更新"), window, cx),
                false => ui::tip(tr("刷新"), window, cx),
            })
    }

    /// 行里的一根细条（`.bar`，3 高）：没有这一档的占着位置不画。
    fn thin_bar(used: Option<u8>, cx: &App) -> Div {
        let theme = cx.theme();
        let bar = div().w_full().h(px(3.)).rounded(px(2.));
        let Some(used) = used else {
            return bar.invisible();
        };
        let color = level(used, cx).unwrap_or(theme.primary);
        bar.bg(theme.border).child(
            div()
                .h_full()
                .rounded(px(2.))
                .bg(color)
                .w(relative(fill(used, 3.))),
        )
    }

    /// 一个订阅一行（`.qrow`）。展开时是两根条（上 5 小时、下本周）和本周的数；收起时（`shut`）矮一些，
    /// 只写 5 小时、本周两个数。
    fn render_row(
        &self,
        index: usize,
        account: &q::Account,
        stale: bool,
        shut: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key: Key = (account.program, account.name.clone());
        let on = self.open.as_ref() == Some(&key);
        let theme = cx.theme();
        let (fg, muted, hover, selected) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.sidebar_accent,
        );
        let (short, long) = (span_used(account, false), span_used(account, true));
        let week = headline(account);
        let measure = {
            let (rows, key) = (self.rows.clone(), key.clone());
            canvas(
                move |bounds, _, _| {
                    rows.borrow_mut().insert(key, bounds);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        let row = Self::row_shell(shut, cx)
            .id(("quota-row", index))
            .relative()
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_color(fg)
            .when(on, |row| row.bg(selected))
            .when(!on, |row| row.hover(|s| s.bg(hover)))
            .when(stale, |row| row.opacity(0.5))
            .child(measure)
            .child(mark(&self.host, &key, 13., cx))
            .child(ui::clipped(("quota-name", index), account.name.clone()).flex_1());
        let row = match shut {
            true => row
                .child(Self::number(short, ui::tones(cx).dim, cx))
                .child(Self::number(long, muted, cx)),
            false => row
                .child(
                    v_flex()
                        .flex_none()
                        .w(px(52.))
                        .gap(px(3.))
                        .child(Self::thin_bar(short, cx))
                        .child(Self::thin_bar(long, cx)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(36.))
                        .text_right()
                        .text_size(ui::text_px(12.))
                        .text_color(level(week, cx).unwrap_or(muted))
                        .child(format!("{week}%")),
                ),
        };
        row.on_click(cx.listener(move |this, _, window, cx| this.toggle(key.clone(), window, cx)))
            .into_any_element()
    }

    /// 一行的底子：高度、边距、字号（展开、收起不一样）。
    fn row_shell(shut: bool, _: &App) -> Div {
        let (high, size) = match shut {
            true => (ROW_SHUT, 12.5),
            false => (ROW, 13.),
        };
        h_flex()
            .flex_none()
            .h(px(high))
            .px(px(10.))
            .gap(px(9.))
            .text_size(ui::text_px(size))
    }

    /// 收起时一行里的一个数（宽 [`COLUMN`]、靠右，75% 起变色）；没有这一档、还在读写「—」。
    fn number(used: Option<u8>, base: Hsla, cx: &App) -> Div {
        div()
            .flex_none()
            .w(px(COLUMN))
            .text_right()
            .text_size(ui::text_px(12.))
            .text_color(used.and_then(|used| level(used, cx)).unwrap_or(base))
            .child(used.map_or_else(|| "—".to_string(), |used| format!("{used}%")))
    }

    /// 头一次读的时候（`.skel`）：照预设的名字一行，条是闪的，百分比是「—」（收起时两个「—」）。
    fn render_loading_row(&self, index: usize, key: &Key, shut: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let skeleton = |n: usize| {
            div()
                .id(("quota-skeleton", index * 2 + n))
                .w_full()
                .child(Skeleton::new().h(px(3.)).rounded(px(2.)))
        };
        let row = Self::row_shell(shut, cx)
            .text_color(fg)
            .child(mark(&self.host, key, 13., cx))
            .child(div().flex_1().min_w_0().truncate().child(key.1.clone()));
        match shut {
            true => row
                .child(Self::number(None, muted, cx))
                .child(Self::number(None, muted, cx)),
            false => row
                .child(
                    v_flex()
                        .flex_none()
                        .w(px(52.))
                        .gap(px(3.))
                        .child(skeleton(0))
                        .child(skeleton(1)),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(36.))
                        .text_right()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child("—"),
                ),
        }
        .into_any_element()
    }

    /// 详情里的一档（`.qw`）：名字和「已用 N%」、粗一点的条和匀速竖线、什么时候重置。
    fn render_window(index: usize, window: &q::Window, now: u64, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let tone = level(window.used, cx);
        let pace = window.elapsed(now).map(|pace| {
            let percent = (pace * 100.).round() as u32;
            // 看得见的是 2 宽的竖线，鼠标对准的范围宽一些
            div()
                .id(("quota-pace", index))
                .absolute()
                .top(px(-7.))
                .h(px(20.))
                .left(relative(pace))
                .ml(px(-6.))
                .w(px(12.))
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(2.)).h(px(12.)).rounded(px(1.)).bg(fg))
                .tooltip(move |window, cx| {
                    ui::tip(tf!("匀速使用到此刻：{n}%", n = percent), window, cx)
                })
        });
        v_flex()
            .mt(px(10.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .text_size(ui::text_px(13.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(window_label(window)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(tone.unwrap_or(muted))
                            .child(tf!("已用 {n}%", n = window.used)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .mt(px(6.))
                    .w_full()
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(theme.border)
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .bottom_0()
                            .rounded(px(3.))
                            .bg(tone.unwrap_or(theme.primary))
                            .w(relative(fill(window.used, 2.))),
                    )
                    .children(pace),
            )
            .children(window.resets.map(|at| {
                div()
                    .mt(px(5.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(crate::chat::reset_label(at))
            }))
            .into_any_element()
    }

    /// 点开一行弹出的详情（`.qpop`）：贴着左栏右边，底边对齐那一行。
    fn render_pop(&self, ready: &Ready, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.open.as_ref()?;
        let account = ready
            .accounts
            .iter()
            .find(|account| account.program == key.0 && account.name == key.1)?;
        let row = self.rows.borrow().get(key).copied()?;
        let at = point(self.block.get().right() + px(8.), row.bottom());
        let theme = cx.theme();
        let (fg, muted, warning, border, popover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.warning,
            theme.border,
            theme.popover,
        );
        let tones = ui::tones(cx);
        let now = unix_now();
        let extra = |label: &'static str, value: String| {
            h_flex()
                .mt(px(10.))
                .gap(px(8.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(label)
                .child(div().ml_auto().text_color(fg).child(value))
        };
        let section = v_flex()
            .px(px(14.))
            .pt(px(8.))
            .pb(px(10.))
            .child(
                h_flex()
                    .h(px(24.))
                    .gap(px(8.))
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(mark(&self.host, key, 13., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(account.name.clone()),
                    )
                    .when(!account.plan.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_size(ui::text_px(12.))
                                .font_weight(FontWeight::NORMAL)
                                .text_color(muted)
                                .child(account.plan.clone()),
                        )
                    }),
            )
            .when(!account.also.is_empty(), |el| {
                el.child(
                    div()
                        .mt(px(2.))
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tf!(
                            "与 {names} 是同一订阅",
                            names = account.also.join("、")
                        )),
                )
            })
            .children(
                account
                    .windows
                    .iter()
                    .enumerate()
                    .map(|(index, window)| Self::render_window(index, window, now, cx)),
            )
            .children(account.extra_usage.map(|on| {
                let value = match on {
                    true => tr("已开启"),
                    false => tr("未开启"),
                };
                extra(tr("额外用量"), value.to_string())
            }))
            .children(
                account
                    .resets_left
                    .map(|n| extra(tr("可用重置"), tf!("{n} 次", n))),
            );
        let age = ready.age(account);
        let stale = ready.stale(account).map(str::to_string);
        let asking = self.asking(cx);
        let foot = h_flex()
            .min_h(px(34.))
            .pl(px(14.))
            .pr(px(8.))
            .gap(px(8.))
            .border_t_1()
            .border_color(border)
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .child(match stale {
                Some(reason) => v_flex()
                    .flex_1()
                    .min_w_0()
                    .py(px(7.))
                    .gap(px(2.))
                    .child(
                        div()
                            .text_color(warning)
                            .child(tf!("更新失败：{reason}", reason)),
                    )
                    .child(tf!("数据更新于 {time}", time = clock(age))),
                None => v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(tf!("{when}更新", when = crate::tasks::text::ago(0, age))),
            })
            .child(self.refresh_button("quota-pop-refresh", 24., asking, cx));
        let card = v_flex()
            .id("quota-pop")
            .track_focus(&self.focus)
            .occlude()
            .w(px(POP_WIDTH))
            .max_h(px(640.))
            .overflow_y_scroll()
            .py(px(6.))
            .rounded(px(12.))
            .border_1()
            .border_color(tones.line_strong)
            .bg(popover)
            .shadow_lg()
            .text_color(fg)
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, window, cx| {
                // 点的是开着的那一行：交给那一行的单击（再点一次是关上）
                let on_row = this
                    .open
                    .as_ref()
                    .and_then(|key| this.rows.borrow().get(key).copied())
                    .is_some_and(|bounds| bounds.contains(&event.position));
                if !on_row {
                    this.close(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(section)
            .child(foot);
        Some(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(card),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY)
            .into_any_element(),
        )
    }
}

impl Render for QuotaPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view(cx) else {
            return div().into_any_element();
        };
        let shut = self.app.read(cx).settings.layout.quota_collapsed;
        let border = cx.theme().sidebar_border;
        let measure = {
            let block = self.block.clone();
            canvas(move |bounds, _, _| block.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0()
        };
        let head = self.render_head(&view, shut, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut pop = None;
        match &view {
            View::Loading(keys) => {
                for (index, key) in keys.iter().enumerate() {
                    rows.push(self.render_loading_row(index, key, shut, cx));
                }
            }
            View::Failed(_) => {}
            View::Ready(ready) => {
                for (index, account) in ready.accounts.iter().enumerate() {
                    let stale = ready.stale(account).is_some();
                    rows.push(self.render_row(index, account, stale, shut, cx));
                }
                pop = self.render_pop(ready, cx);
            }
        }
        v_flex()
            .group("quota")
            .relative()
            .flex_none()
            .border_t_1()
            .border_color(border)
            .px(px(8.))
            .pt(px(4.))
            .pb(px(8.))
            .child(measure)
            .child(head)
            .children(rows)
            .children(pop)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use std::time::Instant;

    use super::{Ready, fill, headline, q, span_used, window_label};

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
    fn 条至少画一点() {
        assert_eq!(fill(0, 3.), 0.);
        assert!((fill(1, 3.) - 0.03).abs() < 1e-6);
        assert!((fill(64, 3.) - 0.64).abs() < 1e-6);
        assert!((fill(100, 3.) - 1.).abs() < 1e-6);
    }

    #[test]
    fn 读到的是多久以前() {
        let ready = Ready {
            accounts: Vec::new(),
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

    /// 一行写本周的；只算某个模型的（本周（Fable））不算。同类全是分模型的（Antigravity CLI 有几组
    /// 模型）才算它们；没有长的一档写短的。
    #[test]
    fn 一行写本周的_不算分模型的档() {
        let window = |minutes: u32, scope: &str, used: u8| q::Window {
            minutes,
            scope: scope.into(),
            used,
            ..Default::default()
        };
        let account = |windows: Vec<q::Window>| q::Account {
            windows,
            ..Default::default()
        };
        let claude = account(vec![
            window(300, "", 0),
            window(10_080, "", 67),
            window(10_080, "Fable", 100),
        ]);
        assert_eq!(span_used(&claude, false), Some(0));
        assert_eq!(span_used(&claude, true), Some(67));
        assert_eq!(headline(&claude), 67);
        let agy = account(vec![window(300, "Gemini", 40), window(300, "Claude", 90)]);
        assert_eq!(span_used(&agy, false), Some(90));
        assert_eq!(span_used(&agy, true), None);
        assert_eq!(headline(&agy), 90);
        assert_eq!(headline(&account(Vec::new())), 0);
    }
}
