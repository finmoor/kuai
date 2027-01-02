//! 「设置 → MCP」（同网页 `ManageMcp.tsx`）：由 Kuai 启动的会话用的 MCP 服务。清单、单个服务在这里，添加页在
//! `add`，添加和编辑、接管、确认的对话框在 `dialogs`，登录的在 `login`，各台主机上怎样在 `places`。
//!
//! 写什么字、点了是什么都由 [`fr_front::mcp`] 定，这里只画、只调接口：改动都回改完以后的整份 [`Board`]，整个换掉。

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Weak;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::mcp::{Adopt, Adopted, Agree, Board, Check, Mend, Range, Switch as Turn, method};
use fr_core::protocol::CAP_MCP;
use fr_front::mcp::{
    self, McpAct, McpAsk, McpElse, McpLook, McpOne, McpOwn, McpPlace, McpRange, McpRow, McpSeat,
    McpSide, McpState, McpTone, McpVar,
};
use fr_front::pick::PickItem;
use fr_front::sync::Clock;
use fr_ui::app_state::AppState;
use fr_ui::hooks::{self, PluginPlace};
use fr_ui::lay::{self, Look};
use fr_ui::logo::{logo, tile};
use fr_ui::machines::own_entry;
use fr_ui::repo_pick::{self, Dropped, Names, RepoEvent, RepoGive, RepoPick};
use fr_ui::{prefs, ui};
use futures::lock::Mutex;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::by_host::{ByHost, HostPick, Part, Words};

mod add;
mod dialogs;
mod login;
mod places;

pub(crate) use add::find_field;
pub(crate) use dialogs::{bad_line, rolling};

/// 开着哪一页。
#[derive(Clone, Default, PartialEq, Eq)]
enum At {
    #[default]
    List,
    /// 哪个服务
    One(String),
    Add,
}

pub struct McpPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；读到之前留着上次的
    board: Option<Board>,
    /// 没读到的原因
    error: Option<String>,
    /// 正在检查哪几个
    checking: Vec<String>,
    /// 正在问去哪登录、退出登录的是哪个，在哪台上
    signing: Option<(String, String)>,
    /// 服务的页面开着以来，自己检查过的几台
    probed: HashSet<String>,
    /// 读和改一个一个来：后点的不会先到
    order: Rc<Mutex<()>>,
    /// 有一次读排着，还没开始
    queued: bool,
    /// 照哪条连接、同步的情况变过几次时读的：变了就再读
    seen: Option<(Weak<Connection>, u64)>,
    at: At,
    ranging: Ranging,
    adding: add::Adding,
    /// 各台主机；自己就是别的主机的那一份时没有
    by: Option<ByHost<McpPage>>,
    _watch: Subscription,
}

/// 单个服务那一页上的使用范围：改了就存，选了「仅所选项目」还一个没勾时先不存。
#[derive(Default)]
struct Ranging {
    /// 点了、主机还没回的（第几次点的）：接着点的照它算。选着「仅所选项目」、还一个没勾的也在这里
    now: Option<(usize, Option<Vec<String>>)>,
    turn: usize,
    /// 换回「所有项目」以前选着的：再换回来照旧
    last: Vec<String>,
    /// 选项目的对话框，和选好的小牌
    pick: Option<Choosing>,
}

struct Choosing {
    pick: Entity<RepoPick>,
    names: Entity<Names>,
    _heard: [Subscription; 2],
}

/// 点不动的几种：没装、不支持；用着自己的、又移不走的。
fn stuck(seat: &McpSeat) -> bool {
    match seat.look {
        McpLook::Absent | McpLook::Unsupported => true,
        McpLook::Own => !seat.movable,
        _ => false,
    }
}

impl McpPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        pick: Entity<HostPick>,
        cx: &mut Context<Self>,
    ) -> Self {
        let by = ByHost::new(&app, key, CAP_MCP, pick, cx);
        let mut page = Self::on(app, key, cx);
        page.by = Some(by);
        page
    }

    /// 只有主机 `key` 上的。
    fn on(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&app, |this: &mut Self, _, cx| this.follow(cx));
        let mut page = Self {
            app,
            key: key.to_string(),
            board: None,
            error: None,
            checking: Vec::new(),
            signing: None,
            probed: HashSet::new(),
            order: Rc::default(),
            queued: false,
            seen: None,
            at: At::List,
            ranging: Ranging::default(),
            adding: add::Adding::default(),
            by: None,
            _watch: watch,
        };
        page.follow(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 左栏写的：几个、要人处理的（写在点上）。
    pub fn side(&self) -> Option<McpSide> {
        self.board.as_ref().map(mcp::side)
    }

    /// 回到清单。
    pub fn home(&mut self, cx: &mut Context<Self>) {
        self.at = At::List;
        self.ranging = Ranging::default();
        self.adding = add::Adding::default();
        for peer in self.by.iter().flat_map(ByHost::peers) {
            peer.update(cx, |peer, cx| peer.home(cx));
        }
        cx.notify();
    }

    fn show(&mut self, id: &str, cx: &mut Context<Self>) {
        self.at = At::One(id.to_string());
        self.ranging = Ranging::default();
        self.probed.clear();
        cx.notify();
    }

    fn live(&self, cx: &App) -> bool {
        self.app.read(cx).live_conn(&self.key).is_some()
    }

    /// 重新连上了、同步过来新的（会话里的 AI 加的也算）：再读一遍。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let Some(conn) = app.live_conn(&self.key) else {
            // 上面的按钮要变灰
            return cx.notify();
        };
        let turn = app.machine(&self.key).map_or(0, |own| own.store.sync);
        let now = std::sync::Arc::downgrade(&conn);
        let same = |(old, at): &(Weak<Connection>, u64)| old.ptr_eq(&now) && *at == turn;
        if !self.seen.as_ref().is_some_and(same) {
            self.seen = Some((now, turn));
            self.load(cx);
        }
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.queued || !self.live(cx) {
            return;
        }
        self.queued = true;
        let order = self.order.clone();
        cx.spawn(async move |this, cx| {
            let one = order.lock().await;
            // 开始读了：这以后又变了的，另排一次
            let ask = this.update(cx, |this, cx| {
                this.queued = false;
                let conn = this.app.read(cx).live_conn(&this.key);
                conn.map(|conn| conn.mcp::<Board>(method::LIST, json!({})))
            });
            let Ok(Some(ask)) = ask else { return };
            let got = ask.await.map_err(|err| format!("{err:#}"));
            drop(one);
            this.update(cx, |this, cx| {
                match got {
                    Ok(board) => this.put(board),
                    Err(why) => this.error = Some(why),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 让主机做一件事。要连网的可能等很久，不排在里面。
    fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
        cx: &App,
    ) -> impl Future<Output = Result<T, String>> + 'static + use<T> {
        let conn = self.app.read(cx).live_conn(&self.key);
        let order = self.order.clone();
        async move {
            let conn = conn.ok_or_else(|| tr("主机未连接").to_string())?;
            let slow = matches!(method, method::CHECK | method::LOGOUT);
            let _one = match slow {
                true => None,
                false => Some(order.lock().await),
            };
            let got = conn.mcp(method, params).await;
            got.map_err(|err| format!("{err:#}"))
        }
    }

    /// 换上主机回的；看着的那个没了（在这里、别处删了）就回清单。
    fn put(&mut self, board: Board) {
        if let At::One(id) = &self.at
            && !board.servers.iter().any(|row| row.server.id == *id)
        {
            self.at = At::List;
        }
        self.board = Some(board);
        self.error = None;
    }

    /// 一个改动的结果：没成的说原因，再读一遍。
    fn took(
        &mut self,
        got: Result<Board, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        cx.notify();
        match got {
            Ok(board) => {
                self.put(board);
                true
            }
            Err(why) => {
                window.push_notification(fr_ui::failure::from_text(&why), cx);
                self.load(cx);
                false
            }
        }
    }

    /// 做一个改动，完了做 `then`（成没成）。
    fn change(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let ask = self.call(method, params, cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                let done = this.took(got, window, cx);
                then(this, done, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 连一次看通不通：等到检查完才回来，其间这几行写「正在检查…」。
    fn check(&mut self, ids: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut fresh = ids;
        fresh.retain(|id| !self.checking.contains(id));
        if fresh.is_empty() {
            return;
        }
        self.checking.extend(fresh.iter().cloned());
        let ask = json!(Check { ids: fresh.clone() });
        self.change(method::CHECK, ask, window, cx, move |this, _, _, _| {
            this.checking.retain(|id| !fresh.contains(id));
        });
        cx.notify();
    }

    /// 加好、改好以后回来的那一份：收下，检查新来的（`id` 是改的那个）。
    fn saved(&mut self, board: Board, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let ids = match (id.is_empty(), &self.board) {
            (true, Some(before)) => mcp::added(before, &board),
            (true, None) => Vec::new(),
            (false, _) => vec![id.to_string()],
        };
        self.put(board);
        self.check(ids, window, cx);
        cx.notify();
    }

    // ---------- 点了做什么 ----------

    /// 先确认，答应了做 `then`。
    fn ask(
        &self,
        ask: McpAsk,
        danger: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let page = cx.entity().downgrade();
        let parts = [ask.body, ask.lines.join("\n")];
        let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        let body = parts.join("\n\n");
        ui::confirm_in(
            ask.title,
            body,
            ask.action,
            danger,
            window,
            cx,
            move |window, cx| {
                page.update(cx, |page, cx| then(page, window, cx)).ok();
            },
        );
    }

    /// 点了程序的图标、开关。
    fn flip(&mut self, id: &str, seat: &McpSeat, window: &mut Window, cx: &mut Context<Self>) {
        match seat.look {
            McpLook::On | McpLook::Off => {
                self.turn(id, &seat.id, seat.look == McpLook::Off, window, cx)
            }
            McpLook::Agree => self.agree(id, seat, window, cx),
            McpLook::Own => self.take_over(id, &seat.id, window, cx),
            McpLook::Absent | McpLook::Unsupported => {}
        }
    }

    fn turn(
        &mut self,
        id: &str,
        program: &str,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = json!(Turn {
            id: id.to_string(),
            program: program.to_string(),
            on,
        });
        self.change(method::SWITCH, ask, window, cx, |_, _, _, _| {});
    }

    /// 只认自己配置文件的程序：先问能不能写。
    fn agree(&mut self, id: &str, seat: &McpSeat, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.board.as_ref();
        let Some(ask) = board.and_then(|board| mcp::agree(board, &seat.id, true)) else {
            return;
        };
        let (id, program, on) = (id.to_string(), seat.id.clone(), seat.on);
        self.ask(ask, false, window, cx, move |this, window, cx| {
            let (id, program) = (id.clone(), program.clone());
            let ask = json!(Agree {
                program: program.clone(),
                on: true,
            });
            this.change(
                method::AGREE,
                ask,
                window,
                cx,
                move |this, done, window, cx| {
                    if done && !on {
                        this.turn(&id, &program, true, window, cx);
                    }
                },
            );
        });
    }

    fn stop_writing(&mut self, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.board.as_ref();
        let Some(ask) = board.and_then(|board| mcp::agree(board, program, false)) else {
            return;
        };
        let program = program.to_string();
        self.ask(ask, true, window, cx, move |this, window, cx| {
            let ask = json!(Agree {
                program: program.clone(),
                on: false,
            });
            this.change(method::AGREE, ask, window, cx, |_, _, _, _| {});
        });
    }

    /// 程序自己配着同名的：移到 Kuai，之后照开关来。
    fn take_over(&mut self, id: &str, program: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = &self.board else {
            return;
        };
        let Some(ask) = mcp::takeover(board, id, program) else {
            return;
        };
        let items = mcp::takeover_items(board, id, program);
        let (id, program) = (id.to_string(), program.to_string());
        self.ask(ask, false, window, cx, move |this, window, cx| {
            let (id, program) = (id.clone(), program.clone());
            let then = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                let seat = this.seat(&id, &program);
                let shut = |seat: &McpSeat| matches!(seat.look, McpLook::Agree | McpLook::Off);
                if let Some(seat) = seat.filter(shut) {
                    this.flip(&id, &seat, window, cx);
                }
            };
            this.settle(method::ADOPT, &items, window, cx, then);
        });
    }

    /// 从各程序自己的配置里去掉一行。
    fn drop_own(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(board) = &self.board else {
            return;
        };
        let Some(ask) = mcp::dropping(board, key) else {
            return;
        };
        let items = mcp::drop_items(board, key);
        self.ask(ask, true, window, cx, move |this, window, cx| {
            this.settle(method::DROP, &items, window, cx, |_, _, _| {});
        });
    }

    /// 由 Kuai 接管一行：已有同名的是并过去。
    fn adopt_own(&mut self, own: &McpOwn, window: &mut Window, cx: &mut Context<Self>) {
        match own.twin.is_empty() {
            true => self.adopt_dialog(&own.key, window, cx),
            false => self.take_over(&own.twin, &own.program, window, cx),
        }
    }

    /// 动各程序自己的配置（`mcp.adopt`、`mcp.drop`）：没做成的写原因，都成了做 `then`。
    fn settle(
        &mut self,
        method: &'static str,
        items: &Adopt,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let ask = self.call::<Adopted>(method, json!(items), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                let got = match got {
                    Ok(got) => got,
                    Err(why) => {
                        this.took(Err(why), window, cx);
                        return;
                    }
                };
                let bad: Vec<String> = (mcp::took(&got).into_iter())
                    .filter(|one| one.bad)
                    .flat_map(|one| [one.text, one.backup])
                    .filter(|line| !line.is_empty())
                    .collect();
                this.took(Ok(got.board), window, cx);
                match bad.is_empty() {
                    true => then(this, window, cx),
                    false => {
                        let note = fr_ui::failure::from_text(&bad.join("\n"));
                        window.push_notification(note, cx)
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 移走以后又写回去了：再移一次，或者改成留在原处。
    fn mend(&mut self, id: &str, stay: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ask = json!(Mend {
            id: id.to_string(),
            stay,
        });
        self.change(method::MEND, ask, window, cx, |_, _, _, _| {});
    }

    fn seat(&self, id: &str, program: &str) -> Option<McpSeat> {
        let page = mcp::page(self.board.as_ref()?, &[]);
        let row = page.rows.into_iter().find(|row| row.id == id)?;
        row.seats.into_iter().find(|seat| seat.id == program)
    }

    fn remove(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let also = fr_ui::sync::with_also(&self.app, &self.key, String::new(), cx);
        let board = self.board.as_ref();
        let Some(ask) = board.and_then(|board| mcp::removal(board, id, &also)) else {
            return;
        };
        let id = id.to_string();
        self.ask(ask, true, window, cx, move |this, window, cx| {
            let ask = json!({ "id": id });
            this.change(method::REMOVE, ask, window, cx, |_, _, _, _| {});
        });
    }

    /// 使用范围改成 `only`。
    fn set_range(
        &mut self,
        id: &str,
        only: Option<Vec<String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ranging.turn += 1;
        let turn = self.ranging.turn;
        self.ranging.now = Some((turn, only.clone()));
        cx.notify();
        if only.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let ask = json!(Range {
            id: id.to_string(),
            only,
        });
        self.change(method::RANGE, ask, window, cx, move |this, _, _, _| {
            if (this.ranging.now.as_ref()).is_some_and(|(at, _)| *at == turn) {
                this.ranging.now = None;
            }
        });
    }

    // ---------- 小件 ----------

    /// 在主机 `key` 上登录、退出登录着 `id`。
    fn signing_is(&self, id: &str, key: &str) -> bool {
        let same = |(one, on): &(String, String)| one == id && on == key;
        self.signing.as_ref().is_some_and(same)
    }

    /// 状态旁边的按钮。
    fn act_button(
        &self,
        at: usize,
        row: &McpRow,
        act: McpAct,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let label = match act {
            McpAct::None => return None,
            McpAct::Allow => tr("确认…"),
            McpAct::Fill => tr("填写…"),
            McpAct::Retry => tr("重试"),
            McpAct::Login if !self.can_login(cx) => return None,
            McpAct::Login => tr("登录…"),
            McpAct::Update => tr("更新…"),
        };
        let id = row.id.clone();
        let signing = self.signing.as_ref().is_some_and(|(one, _)| *one == id);
        let busy = act == McpAct::Login && signing;
        Some(
            prefs::button(("mcp-act", at), label)
                .when(!matches!(act, McpAct::Retry | McpAct::Update), |button| {
                    button.primary()
                })
                .flex_none()
                .loading(busy)
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    match act {
                        McpAct::Allow => this.allow_dialog(&id, window, cx),
                        McpAct::Fill => this.edit(&id, window, cx),
                        McpAct::Login => this.login(&id, window, cx),
                        McpAct::Update => this.renew_dialog(&id, window, cx),
                        _ => this.check(vec![id.clone()], window, cx),
                    }
                })),
        )
    }

    /// 各家程序的图标，点一下开、关。
    fn seats(&self, at: usize, row: &McpRow, off: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (hover, dot) = (theme.list_hover, theme.link);
        let seats =
            row.seats.iter().map(|seat| {
                let shade = match seat.look {
                    McpLook::On | McpLook::Own => 1.,
                    McpLook::Off | McpLook::Agree => 0.24,
                    McpLook::Absent | McpLook::Unsupported => 0.1,
                };
                let tip = SharedString::from(seat.tip.clone());
                let (id, own) = (row.id.clone(), seat.clone());
                // 没给用的去掉颜色
                let icon = logo(seat.logo.clone(), None, 15.).plain(shade < 1.);
                div()
                    .id(SharedString::from(format!("mcp-seat-{at}-{}", seat.id)))
                    .test_support()
                    .aria_label(tip.clone())
                    .aria_selected(shade == 1.)
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(28.))
                    .rounded(px(7.))
                    .opacity(shade)
                    .child(icon)
                    .when(seat.look == McpLook::Own, |cell| {
                        let dot = div().absolute().right(px(3.)).top(px(3.)).bg(dot);
                        cell.child(dot.size(px(5.)).rounded_full())
                    })
                    .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    .when(!off && !stuck(seat), |cell| {
                        cell.cursor_pointer()
                            .hover(|s| s.bg(hover).opacity(shade.max(0.7)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.flip(&id, &own, window, cx)
                            }))
                    })
            });
        let seats: Vec<_> = seats.collect();
        h_flex()
            .id(("mcp-seats", at))
            .flex_none()
            .gap(px(2.))
            // 点在图标之间、点不动的图标上：不打开这一行
            .on_click(|_, _, cx| cx.stop_propagation())
            .children(seats)
    }

    // ---------- 清单 ----------

    /// 还没读到时写什么。
    fn waiting(&self, off: bool, cx: &App) -> AnyElement {
        let text = match &self.error {
            Some(error) => error.clone(),
            None if off => tr("主机未连接").to_string(),
            None => tr("正在读取…").to_string(),
        };
        prefs::nothing(text, cx)
    }

    /// 一行，`other` 是别的主机上的。
    fn server_row(
        &self,
        at: usize,
        row: &McpRow,
        other: McpElse,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let id = row.id.clone();
        let from = (!row.plugin.is_empty()).then(|| tr("插件").to_string());
        let range = Some(row.range.clone()).filter(|range| !range.is_empty());
        let stay = (!row.stay.is_empty()).then(|| tr("留在原处").to_string());
        let only = Some(row.only.clone()).filter(|only| !only.is_empty());
        let usable = Some(other.usable).filter(|usable| !usable.is_empty());
        let chips =
            (from.into_iter().chain(stay).chain(only)).chain(usable.into_iter().chain(range));
        let chips = chips.map(|text| chip(text, look));
        let back = (!row.back.is_empty()).then(|| {
            let (text, tip) = (tr("原配置中再次出现"), SharedString::from(row.back.clone()));
            lay::cell(look)
                .id(("mcp-back-at", at))
                .test_support()
                .aria_label(text)
                .text_color(look.warning)
                .child(text)
                .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        });
        let act = match row.state.act {
            McpAct::None if other.login => McpAct::Login,
            act => act,
        };
        let act = self.act_button(at, row, act, off, cx);
        let seats = (!row.asked).then(|| self.seats(at, row, off, cx));
        prefs::list_row(("mcp-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.show(&id, cx)))
            .child(tile(&row.mark, 28., cx))
            .child(named(
                ("mcp-name", at),
                &row.name,
                chips,
                &row.at,
                row.plugin.is_empty(),
                look,
            ))
            .children(back)
            .child(state_cell(at, &row.state, look))
            .children(act)
            .children(seats)
            .into_any_element()
    }

    fn render_list(&mut self, off: bool, cx: &mut Context<Self>) -> Div {
        let board = self.board.as_ref();
        let page = board.map(|board| mcp::page(board, &self.checking));
        let able = board.map(mcp::checkable).unwrap_or_default();
        let busy = !self.checking.is_empty();
        let idle = off || busy || able.is_empty();
        let mates = self.mates(cx);
        let many = !mates.is_empty();
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .child(
                lay::refresh("mcp-check", busy, cx)
                    .tooltip(tr("检查连接"))
                    .disabled(idle)
                    .on_click(cx.listener(move |this, _, window, cx| match many {
                        true => this.check_all(None, window, cx),
                        false => this.check(able.clone(), window, cx),
                    })),
            )
            .child(
                lay::create("mcp-add", tr("添加…"))
                    .disabled(off || page.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.open_add(window, cx))),
            );
        let note = tr("由 Kuai 启动的会话使用以下服务");
        let head = lay::page_head("MCP", note, buttons, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut parts: Vec<AnyElement> = Vec::new();
        match &page {
            None => rows.push(self.waiting(off, cx)),
            Some(page) => {
                rows.extend((self.error.iter()).map(|why| prefs::nothing(why.clone(), cx)));
                if page.rows.is_empty() {
                    rows.push(prefs::nothing(tr("暂无 MCP 服务"), cx));
                }
                let others: Vec<McpElse> = self.placed(&mates, cx, |places| {
                    (page.rows.iter())
                        .map(|row| mcp::elsewhere(row, places))
                        .collect()
                });
                let servers = page.rows.iter().zip(others).enumerate();
                rows.extend(
                    servers.map(|(at, (row, other))| self.server_row(at, row, other, off, cx)),
                );
            }
        }
        parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
        if let Some(page) = page {
            parts.extend(self.render_hosts(cx));
            parts.push(prefs::lead(page.tail, cx).into_any_element());
            if !page.writes.is_empty() {
                let rows: Vec<AnyElement> = (page.writes.into_iter().enumerate())
                    .map(|(at, one)| {
                        let program = one.program;
                        let stop = prefs::button(("mcp-stop", at), tr("停止写入…"))
                            .disabled(off)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.stop_writing(&program, window, cx)
                            }));
                        prefs::line(one.name, Some(one.path.into()), stop, cx).into_any_element()
                    })
                    .collect();
                let title = tr("由 Kuai 写入的配置").into();
                let card = prefs::card(rows, cx);
                parts.push(prefs::section(Some(title), card, cx).into_any_element());
            }
        }
        prefs::page("host-mcp", head, prefs::WIDE, None, parts)
    }

    /// 别的主机 `name` 上留在原处、只有它能用的。
    fn render_there(&self, name: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let page = mcp::there(self.board.as_ref()?, name, &self.checking);
        let off = !self.live(cx);
        let rows: Vec<AnyElement> = (page.rows.iter().enumerate())
            .map(|(at, row)| self.server_row(at, row, Default::default(), off, cx))
            .collect();
        (!rows.is_empty())
            .then(|| prefs::section(None, prefs::list(rows, cx), cx).into_any_element())
    }

    /// 别的主机上单有的，和各程序自行配置的。
    fn render_hosts(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // 窗口这台的那一份才有
        let Some(mut by) = self.by.take() else {
            return Vec::new();
        };
        let app = self.app.clone();
        let hosts = by.hosts(cx, |host, cx| Self::on(app.clone(), &host.key, cx));
        let mut parts: Vec<AnyElement> = Vec::new();
        for host in &hosts {
            let Some(peer) = by.peer(host) else { continue };
            let made = peer.update(cx, |peer, cx| peer.render_there(&host.name, cx));
            parts.extend(made.map(|made| {
                let id = SharedString::from(format!("there-{}", host.id));
                div().id(id).w_full().child(made).into_any_element()
            }));
        }
        let own = by.section(
            &hosts,
            Words {
                title: tr("各程序自行配置"),
                note: tr("照常生效，不受以上开关控制"),
                none: tr("此主机上没有自行配置的服务"),
                stays: false,
            },
            None,
            None,
            |peer, cx| match peer {
                Some(peer) => peer.update(cx, |peer, cx| peer.own_part(cx)),
                None => self.own_part(cx),
            },
            cx,
        );
        parts.extend(own);
        self.by = Some(by);
        parts
    }

    /// 各程序自己配的：接管，去掉。还没读到的是 None。
    fn own_part(&self, cx: &mut Context<Self>) -> Option<Part> {
        let (page, off) = (mcp::page(self.board.as_ref()?, &[]), !self.live(cx));
        let (own, look) = (&page.own, Look::of(cx));
        let all = (page.adoptable > 1).then(|| {
            prefs::button("mcp-adopt-all", tr("全部由 Kuai 管理…"))
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(|this, _, window, cx| this.adopt_dialog("", window, cx)))
        });
        let rows: Vec<AnyElement> = (own.iter().enumerate())
            .map(|(at, one)| {
                let tag = Some(one.tag.clone()).filter(|tag| !tag.is_empty());
                let chips = tag.into_iter().map(|text| chip(text, look));
                let paths = SharedString::from(one.paths.clone());
                let adopt =
                    (!one.adopt.is_empty()).then(|| {
                        let own = one.clone();
                        prefs::button(("mcp-adopt", at), one.adopt.clone())
                            .flex_none()
                            .disabled(off)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.adopt_own(&own, window, cx)
                            }))
                    });
                let more = (!one.drop.is_empty()).then(|| self.own_menu(at, one, off, cx));
                prefs::list_row(("mcp-own", at), cx)
                    .test_support()
                    .aria_label(one.name.clone())
                    .child(tile(&one.mark, 28., cx))
                    .child(named(
                        ("mcp-own-name", at),
                        &one.name,
                        chips,
                        &one.at,
                        true,
                        look,
                    ))
                    .child(
                        lay::cell(look)
                            .id(("mcp-own-by", at))
                            .flex_shrink(1.)
                            .max_w(px(260.))
                            .child(div().min_w_0().truncate().child(one.by.clone()))
                            .when(!paths.is_empty(), |cell| {
                                cell.tooltip(move |window, cx| ui::tip(paths.clone(), window, cx))
                            }),
                    )
                    .children(adopt)
                    .children(more)
                    .into_any_element()
            })
            .collect();
        Some(Part {
            count: own.len(),
            rows,
            side: all.map(IntoElement::into_any_element),
        })
    }

    fn own_menu(
        &self,
        at: usize,
        one: &McpOwn,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (page, key) = (cx.entity().downgrade(), one.key.clone());
        let text = SharedString::from(one.drop.clone());
        lay::more(("mcp-own-more", at))
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (page, key) = (page.clone(), key.clone());
                let drop = menu_item("mcp-own-drop", text.clone(), true);
                menu.min_w(px(150.))
                    .item(drop.on_click(move |_, window, cx| {
                        page.update(cx, |page, cx| page.drop_own(&key, window, cx))
                            .ok();
                    }))
            })
    }

    // ---------- 单个服务 ----------

    fn render_one(
        &mut self,
        one: McpOne,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = Look::of(cx);
        let row = &one.row;
        let id = row.id.clone();
        // 几台主机的：登录、重试在「主机」里，一台一行
        let mates = match row.everywhere {
            true => self.mates(cx),
            false => Vec::new(),
        };
        let many = !mates.is_empty();
        let checking = |place: &McpPlace| place.checking.contains(&id);
        let busy = row.state.tone == McpTone::Busy
            || self.placed(&mates, cx, |places| places.iter().any(checking));
        let again = id.clone();
        let buttons = (!row.asked).then(|| {
            h_flex()
                .flex_none()
                .gap(px(6.))
                .child(
                    lay::refresh("mcp-check", busy, cx)
                        .tooltip(tr("检查连接"))
                        .disabled(off || busy)
                        .on_click(cx.listener(move |this, _, window, cx| match many {
                            true => this.check_all(Some(&again), window, cx),
                            false => this.check(vec![again.clone()], window, cx),
                        })),
                )
                .child(match row.plugin.is_empty() {
                    true => self.more(&id, row.stay.is_empty(), off, cx),
                    false => lay::aside("mcp-plugins", tr("管理插件"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            hooks::plugin_place(&this.key, PluginPlace::Installed, window, cx)
                        }))
                        .into_any_element(),
                })
        });
        let head = lay::back_head(
            back(cx),
            row.name.clone(),
            one.note.clone(),
            h_flex().flex_none().children(buttons),
            cx,
        );
        let mut parts: Vec<AnyElement> = Vec::new();
        let below = many && matches!(row.state.act, McpAct::Login | McpAct::Retry);
        if !row.state.strip.is_empty() && !below {
            let icon = match (row.asked, row.state.tone) {
                (true, _) => IconName::ShieldAlert,
                (false, McpTone::Bad) => IconName::CircleX,
                _ => IconName::TriangleAlert,
            };
            let act = self.act_button(0, row, row.state.act, off, cx);
            parts.push(
                lay::strip(icon, shade(row.state.tone, look), cx)
                    .mb(px(16.))
                    .child(
                        div()
                            .id("mcp-strip")
                            .test_support()
                            .aria_label(row.state.strip.clone())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(row.state.strip.clone()),
                    )
                    .children(act)
                    .into_any_element(),
            );
        }
        if !row.back.is_empty() {
            parts.push(self.back_strip(row, off, cx));
        }
        let title = trc("标题", "连接").into();
        let card = self.render_link(&one, many, off, cx);
        parts.push(prefs::section(Some(title), card, cx).into_any_element());
        if many {
            parts.push(self.render_mates(&id, &mates, window, cx));
        }
        if !row.asked {
            let title = tr("由 Kuai 启动时使用").into();
            let seats = self.render_seats(row, off, cx);
            parts.push(prefs::section(Some(title), seats, cx).into_any_element());
            let title = tr("使用范围").into();
            let range = self.render_range(&id, one.only.clone(), off, window, cx);
            parts.push(prefs::section(Some(title), range, cx).into_any_element());
        }
        if !one.tools.is_empty() {
            let tools = (one.tools.iter()).map(|name| code_chip(name, look));
            let tools = h_flex().flex_wrap().gap(px(6.)).children(tools);
            let card = prefs::card([prefs::free(tools).into_any_element()], cx);
            let part = v_flex()
                .w_full()
                .mb(px(18.))
                .child(counted(trc("列表", "工具"), one.tools.len(), cx))
                .child(card);
            parts.push(part.into_any_element());
        }
        prefs::page("host-mcp-one", head, prefs::NARROW, None, parts)
    }

    /// 移走以后又写回去了：说清楚，给两个按钮。
    fn back_strip(&self, row: &McpRow, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let button = |id: &'static str, text: &'static str, stay: bool| {
            let own = row.id.clone();
            prefs::button(id, text)
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(move |this, _, window, cx| this.mend(&own, stay, window, cx)))
        };
        let text = div()
            .id("mcp-back-strip")
            .test_support()
            .aria_label(row.back.clone())
            .flex_1()
            .min_w_0()
            .whitespace_normal()
            .child(row.back.clone());
        lay::strip(IconName::TriangleAlert, look.warning, cx)
            .mb(px(16.))
            .child(text)
            .child(button("mcp-mend-again", tr("再次移除"), false))
            .child(button("mcp-mend-stay", tr("改为留在原处"), true).primary())
            .into_any_element()
    }

    /// 「⋯」：编辑、删除。留在原处的不能编辑。
    fn more(&self, id: &str, edits: bool, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let (page, id) = (cx.entity().downgrade(), id.to_string());
        lay::more("mcp-more")
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (edit, edited) = (page.clone(), id.clone());
                let (remove, removed) = (page.clone(), id.clone());
                let edit =
                    menu_item("mcp-edit", tr("编辑…"), false).on_click(move |_, window, cx| {
                        edit.update(cx, |page, cx| page.edit(&edited, window, cx))
                            .ok();
                    });
                let remove =
                    menu_item("mcp-remove", tr("删除…"), true).on_click(move |_, window, cx| {
                        remove
                            .update(cx, |page, cx| page.remove(&removed, window, cx))
                            .ok();
                    });
                menu.min_w(px(130.))
                    .when(edits, |menu| menu.item(edit).separator())
                    .item(remove)
            })
            .into_any_element()
    }

    /// 命令或网址，环境变量、请求头；登录着的，`many`（几台主机）时写在「主机」里。
    fn render_link(&self, one: &McpOne, many: bool, off: bool, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let row = &one.row;
        let mut rows: Vec<AnyElement> = vec![match row.plugin.is_empty() {
            false => prefs::line(tr("来源"), None, row.at.clone(), cx).into_any_element(),
            true => {
                let title = match one.cmd {
                    true => tr("命令"),
                    false => tr("网址"),
                };
                let note = (one.transport == "SSE").then(|| "SSE".into());
                let at = code_text("mcp-at", &row.at, look.muted).test_support();
                prefs::line(title, note, at, cx).into_any_element()
            }
        }];
        if !row.stay.is_empty() {
            let at = code_text("mcp-stay", &row.stay, look.muted).test_support();
            let note = Some(tr("仅此主机，改动自动生效").into());
            rows.push(prefs::line(tr("配置"), note, at, cx).into_any_element());
        }
        if !one.version.is_empty() {
            let id = row.id.clone();
            let update = one.fresh.then(|| {
                prefs::button("mcp-update", tr("更新…"))
                    .flex_none()
                    .disabled(off)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.renew_dialog(&id, window, cx)),
                    )
            });
            let text = div()
                .id("mcp-version")
                .test_support()
                .aria_label(one.version.clone())
                .text_color(look.muted)
                .child(one.version.clone());
            let control = h_flex().gap(px(8.)).child(text).children(update);
            rows.push(prefs::line(tr("版本"), None, control, cx).into_any_element());
        }
        let mine = row.plugin.is_empty() && !row.asked && row.stay.is_empty();
        rows.extend(one.vars.iter().enumerate().map(|(at, var)| {
            let color = match var.missing {
                true => look.warning,
                false => look.muted,
            };
            let change = (var.secret && mine).then(|| {
                let id = row.id.clone();
                let label = match var.missing {
                    true => tr("填写…"),
                    false => tr("更改…"),
                };
                prefs::button(("mcp-var", at), label)
                    .flex_none()
                    .disabled(off)
                    .on_click(cx.listener(move |this, _, window, cx| this.edit(&id, window, cx)))
            });
            let control = h_flex()
                .min_w_0()
                .gap(px(8.))
                .child(code_text(("mcp-var-value", at), &var.shown, color).test_support())
                .children(change);
            let name = div()
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(13.))
                .whitespace_normal()
                .child(var.name.clone());
            prefs::line_of(name, control).into_any_element()
        }));
        if !one.signed.is_empty() && !many {
            rows.push(self.login_line(one, off, cx));
        }
        prefs::card(rows, cx)
    }

    /// 由 Kuai 登录着的：「已登录」和「退出登录」，过期的给「登录…」。
    fn login_line(&self, one: &McpOne, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let (id, expired) = (one.row.id.clone(), one.expired);
        let busy = self.signing_is(&id, &self.key);
        let (name, label, color) = match expired {
            true => ("mcp-signin", tr("登录…"), look.warning),
            false => ("mcp-signout", tr("退出登录"), look.muted),
        };
        let act = self.can_login(cx).then(|| {
            prefs::button(name, label)
                .flex_none()
                .loading(busy)
                .disabled(off || busy)
                .on_click(cx.listener(move |this, _, window, cx| match expired {
                    true => this.login(&id, window, cx),
                    false => this.logout(&id, window, cx),
                }))
        });
        let said = div()
            .id("mcp-signed")
            .test_support()
            .aria_label(one.signed.clone())
            .text_size(ui::text_px(13.))
            .text_color(color)
            .child(one.signed.clone());
        let control = h_flex().gap(px(8.)).child(said).children(act);
        prefs::line(tr("登录"), None, control, cx).into_any_element()
    }

    /// 各家程序一行，右边开关；用着自己的能移到 Kuai。
    fn render_seats(&self, row: &McpRow, off: bool, cx: &mut Context<Self>) -> Div {
        let rows: Vec<AnyElement> = (row.seats.iter().enumerate())
            .map(|(at, seat)| {
                let (id, own) = (row.id.clone(), seat.clone());
                let flip = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.flip(&id, &own, window, cx)
                });
                let control = match (seat.look, seat.movable) {
                    (McpLook::Own, false) => None,
                    (McpLook::Own, true) => Some(
                        prefs::button(("mcp-take", at), tr("移到 Kuai…"))
                            .disabled(off)
                            .on_click(flip)
                            .into_any_element(),
                    ),
                    _ => {
                        let (id, own) = (row.id.clone(), seat.clone());
                        Some(
                            Switch::new(("mcp-program", at))
                                .small()
                                .accessibility_label(seat.name.clone())
                                .checked(seat.on && seat.look != McpLook::Agree)
                                .disabled(off || stuck(seat))
                                .on_click(cx.listener(move |this, _: &bool, window, cx| {
                                    this.flip(&id, &own, window, cx)
                                }))
                                .into_any_element(),
                        )
                    }
                };
                let used = seat.on || seat.look == McpLook::Own;
                let icon = logo(seat.logo.clone(), None, 16.).plain(!used);
                let left = h_flex()
                    .min_w_0()
                    .gap(px(12.))
                    .child(div().when(!used, |el| el.opacity(0.5)).child(icon))
                    .child(prefs::name(
                        seat.name.clone().into(),
                        Some(seat.note.clone().into()),
                        cx,
                    ));
                prefs::line_of(left, h_flex().children(control)).into_any_element()
            })
            .collect();
        prefs::card(rows, cx)
    }

    /// 使用范围：所有项目，或者勾几个。`saved` 是主机上存着的。
    fn render_range(
        &mut self,
        id: &str,
        saved: Option<Vec<String>>,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let look = Look::of(cx);
        let Some(board) = &self.board else {
            return div();
        };
        let only = match &self.ranging.now {
            Some((_, now)) => now.clone(),
            None => saved.clone(),
        };
        let range = mcp::range(board, only.as_deref());
        let ways = [false, true].map(|some| {
            let label = match some {
                true => tr("仅所选项目"),
                false => tr("所有项目"),
            };
            let (id, saved) = (id.to_string(), saved.clone());
            let on = some == range.some;
            ui::seg(("mcp-range", usize::from(some)), label, on, cx)
                .test_support()
                .aria_label(label)
                .aria_selected(on)
                .when(!on && !off, |seg| {
                    seg.on_click(cx.listener(move |this, _, window, cx| {
                        this.pick_range(&id, saved.clone(), some, window, cx)
                    }))
                })
        });
        let (title, note, warn) = match range.empty {
            true => (tr("仅所选项目").to_string(), range.text.clone(), true),
            false => (range.text.clone(), range.tail.clone(), false),
        };
        let left = v_flex()
            .min_w_0()
            .child(
                div()
                    .id("mcp-range-text")
                    .test_support()
                    .aria_label(title.clone())
                    .whitespace_normal()
                    .text_size(ui::text_px(13.5))
                    .line_height(px(20.))
                    .child(title),
            )
            .when(!note.is_empty(), |left| {
                left.child(
                    div()
                        .whitespace_normal()
                        .text_size(ui::text_px(12.5))
                        .line_height(px(18.))
                        .text_color(if warn { look.warning } else { look.muted })
                        .child(note),
                )
            });
        let line = prefs::line_of(left, ui::segs(cx).children(ways));
        let mut rows = vec![line.into_any_element()];
        if range.some {
            rows.push(self.render_projects(id, &range, off, window, cx));
        }
        prefs::card(rows, cx)
    }

    /// 「仅所选项目」下面的：选好的几个，点叉去掉；「选择项目…」开对话框。
    fn render_projects(
        &mut self,
        id: &str,
        range: &McpRange,
        off: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.ranging.pick.is_none() {
            self.ranging.pick = Some(self.choosing(id, window, cx));
        }
        let Some(Choosing { pick, names, .. }) = &self.ranging.pick else {
            return div().into_any_element();
        };
        let chosen = (range.projects.iter().filter(|one| one.on))
            .map(|one| (one.key.clone(), one.name.clone()))
            .collect();
        names.update(cx, |names, _| names.give(chosen, off));
        let (pick, page, own) = (pick.clone(), cx.entity(), id.to_string());
        let button = prefs::button("mcp-pick", tr("选择项目…"))
            .flex_none()
            .disabled(off)
            .on_click(move |_, window, cx| {
                let (page, own) = (page.clone(), own.clone());
                let give = move |cx: &mut App| page.read(cx).give_projects(&own, cx);
                RepoPick::dialog(&pick, tr("选择项目"), give, window, cx);
            });
        let row = h_flex()
            .w_full()
            .min_h(px(50.))
            .pl(px(16.))
            .pr(px(14.))
            .py(px(10.))
            .gap(px(12.))
            .child(div().flex_1().min_w_0().child(names.clone()))
            .child(button);
        row.into_any_element()
    }

    fn choosing(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> Choosing {
        let pick = cx.new(|cx| RepoPick::new("mcp-projects", window, cx));
        let names = cx.new(|_| Names::new(tr("未选择项目"), true));
        let (own, dropped) = (id.to_string(), id.to_string());
        let _heard = [
            cx.subscribe_in(
                &pick,
                window,
                move |this, _, event: &RepoEvent, window, cx| {
                    if let RepoEvent::Set(only) = event {
                        this.set_range(&own, Some(only.clone()), window, cx);
                    }
                },
            ),
            cx.subscribe_in(&names, window, move |this, _, Dropped(key), window, cx| {
                let mut only = this.only_now(&dropped).unwrap_or_default();
                only.retain(|one| one != key);
                this.set_range(&dropped, Some(only), window, cx);
            }),
        ];
        Choosing {
            pick,
            names,
            _heard,
        }
    }

    /// 服务 `id` 现在的使用范围：刚改了、主机还没回的照刚改的。
    fn only_now(&self, id: &str) -> Option<Vec<String>> {
        if let Some((_, now)) = &self.ranging.now {
            return now.clone();
        }
        let one = mcp::one(self.board.as_ref()?, id, &self.checking, clock())?;
        one.only
    }

    /// 对话框里列的：这台主机上的项目，照工作区分。
    fn give_projects(&self, id: &str, cx: &App) -> RepoGive {
        let Some(board) = &self.board else {
            return RepoGive::default();
        };
        let only = self.only_now(id).unwrap_or_default();
        let app = self.app.read(cx);
        let windows = app.machine(&self.key).is_some_and(|own| own.windows);
        let items = mcp::range(board, Some(&only)).projects.into_iter();
        let items = items.map(|one| PickItem {
            groups: match one.dir.is_empty() {
                true => Vec::new(),
                false => {
                    let entry = own_entry(&self.key, windows, &one.dir);
                    repo_pick::spaces_of(app, &self.key, &entry)
                }
            },
            id: one.key,
            name: one.name,
            note: one.dir,
            ..PickItem::default()
        });
        RepoGive {
            items: items.collect(),
            named: repo_pick::spaces(app, &self.key),
            chosen: only,
            ..RepoGive::default()
        }
    }

    /// 换「所有项目」「仅所选项目」；`saved` 是主机上存着的。
    fn pick_range(
        &mut self,
        id: &str,
        saved: Option<Vec<String>>,
        some: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if some {
            let last = self.ranging.last.clone();
            return self.set_range(id, Some(last), window, cx);
        }
        let now = match &self.ranging.now {
            Some((_, now)) => now.clone(),
            None => saved.clone(),
        };
        self.ranging.last = now.unwrap_or_default();
        // 一个没勾的没存过，主机上本来就是所有项目
        if saved.is_none() && self.ranging.last.is_empty() {
            self.ranging.now = None;
            return cx.notify();
        }
        self.set_range(id, None, window, cx);
    }
}

impl Render for McpPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = !self.live(cx);
        // 点开了别的主机上的一个
        let open = (self.by.as_ref()).and_then(|by| by.find(|page| page.at != At::List, cx));
        if let Some(peer) = open {
            return peer.into_any_element();
        }
        let page = match self.at.clone() {
            At::Add => self.render_add(off, cx),
            At::List => self.render_list(off, cx),
            At::One(id) => {
                let board = self.board.as_ref();
                let one = board.and_then(|board| mcp::one(board, &id, &self.checking, clock()));
                match one {
                    Some(one) => self.render_one(one, off, window, cx),
                    None => self.render_list(off, cx),
                }
            }
        };
        page.into_any_element()
    }
}

/// 这台电脑现在几点。
fn clock() -> Clock {
    let now = fr_ui::clock::now();
    Clock {
        now: now.timestamp_millis().max(0) as u64,
        offset: now.offset().local_minus_utc() / 60,
    }
}

/// 回清单。
fn back(cx: &mut Context<McpPage>) -> Button {
    Button::new("mcp-back")
        .ghost()
        .small()
        .icon(ui::icon(IconName::ArrowLeft))
        .tooltip(tr("返回"))
        .on_click(cx.listener(|this, _, _, cx| this.home(cx)))
}

/// 菜单里的一项。
pub(crate) fn menu_item(
    id: &'static str,
    text: impl Into<SharedString>,
    red: bool,
) -> PopupMenuItem {
    let text = text.into();
    PopupMenuItem::element(move |_, cx| {
        div()
            .id(id)
            .test_support()
            .when(red, |item| item.text_color(cx.theme().danger))
            .child(text.clone())
    })
}

/// 名称后面的小牌：「插件」「仅 mochi-web」。
pub(crate) fn chip(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .flex_none()
        .max_w(px(180.))
        .truncate()
        .px(px(7.))
        .rounded(px(6.))
        .bg(look.chip)
        .text_size(ui::text_px(12.))
        .line_height(px(20.))
        .font_weight(FontWeight::NORMAL)
        .text_color(look.muted)
        .child(text.into())
}

/// 一行里的名称、小牌，下面是命令、网址（`code` 是等宽的）。
fn named(
    (id, at): (&'static str, usize),
    name: &str,
    chips: impl Iterator<Item = Div>,
    below: &str,
    code: bool,
    look: Look,
) -> Div {
    let small = ElementId::NamedInteger(format!("{id}-at").into(), at as u64);
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            h_flex()
                .min_w_0()
                .gap(px(8.))
                .child(
                    ui::clipped((id, at), name.to_string())
                        .flex_shrink(1.)
                        .text_size(ui::text_px(13.5)),
                )
                .children(chips.collect::<Vec<_>>()),
        )
        .child(
            ui::clipped(small, below.to_string())
                .text_size(ui::text_px(12.))
                .text_color(look.muted)
                .when(code, |el| el.font_family(fr_ui::fonts::mono())),
        )
}

fn shade(tone: McpTone, look: Look) -> Hsla {
    match tone {
        McpTone::Plain | McpTone::Busy => look.muted,
        McpTone::Warn => look.warning,
        McpTone::Bad => look.danger,
    }
}

/// 一行右边的状态；悬停看怎么办。
fn state_cell(at: usize, state: &McpState, look: Look) -> AnyElement {
    let tip = SharedString::from(state.strip.clone());
    lay::cell(look)
        .id(("mcp-state", at))
        .test_support()
        .aria_label(state.text.clone())
        .flex_shrink(1.)
        .min_w(px(84.))
        .max_w(px(260.))
        .text_color(shade(state.tone, look))
        .when(state.tone == McpTone::Busy, |cell| {
            cell.child(fr_ui::marks::sticks(13.))
        })
        .child(div().min_w_0().truncate().child(state.text.clone()))
        .when(!tip.is_empty(), |cell| {
            cell.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
        })
        .into_any_element()
}

/// 命令、网址、变量的值：等宽，长的折行。
pub(crate) fn code_text(id: impl Into<ElementId>, text: &str, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .aria_label(text.to_string())
        .min_w_0()
        .max_w(px(420.))
        .whitespace_normal()
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.5))
        .line_height(px(19.))
        .text_color(color)
        .child(text.to_string())
}

fn code_chip(name: &str, look: Look) -> Div {
    div()
        .max_w_full()
        .truncate()
        .px(px(8.))
        .rounded(px(6.))
        .bg(look.hover)
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.))
        .line_height(px(20.))
        .child(name.to_string())
}

/// 变量一行一个：名称、写着的值（密钥是圆点）。
fn var_lines(vars: &[McpVar], look: Look) -> Vec<Div> {
    let line = |var: &McpVar| {
        h_flex()
            .items_start()
            .gap(px(8.))
            .font_family(fr_ui::fonts::mono())
            .text_size(ui::text_px(12.))
            .line_height(px(18.))
            .child(div().flex_none().child(var.name.clone()))
            .child(
                div()
                    .min_w_0()
                    .whitespace_normal()
                    .text_color(match var.missing {
                        true => look.warning,
                        false => look.muted,
                    })
                    .child(var.shown.clone()),
            )
    };
    vars.iter().map(line).collect()
}

/// 一组的标题，后面写几个；右边再接按钮。
pub(crate) fn counted(title: &'static str, count: usize, cx: &App) -> Div {
    prefs::heading(title, cx)
        .mb(px(4.))
        .child(count.to_string())
}
