//! 「恢复会话」弹框：在对话里输入 `/resume` 打开（不发给程序）。左边是这家程序以前的会话，按日子分；右边看
//! 选着的那个停在哪。列什么由 [`fr_front::past`] 定，这里管问主机、键盘和滚动。
//!
//! 恢复：已经打开的切过去，归档的照归档页的「继续」，任务的运行打开它的对话，不在 Kuai 里的开一个新会话
//! 接着它。原来那个会话不动。

use std::cell::Cell;

use fr_core::program::Program;
use fr_front::past::{PAGE, PastFinder, PastPage, PastRow, PastScope};
use fr_front::talks::{Outside, TalkOpen};

use super::*;

/// 停下打字多久再找
const PAUSE: Duration = Duration::from_millis(200);
/// 停在一个上多久才读它的对话：按着方向键走过去的不读
const REST: Duration = Duration::from_millis(180);
/// 离列表底下不到这么远就再要一些
const AHEAD: f32 = 300.;
/// 选着的那一行离列表上下边至少这么远
const FOLLOW_GAP: f32 = 6.;
/// 左边列表的宽度
const LIST: f32 = 430.;

pub(super) struct Past {
    overview: WeakEntity<TermOverview>,
    window: AnyWindowHandle,
    /// 会话在哪台主机上
    machine: String,
    conn: Arc<Connection>,
    finder: PastFinder,
    page: PastPage,
    input: Entity<InputState>,
    /// 选着的那个；没动过的是头一个
    on: Option<String>,
    /// 要够几个
    want: usize,
    asking: Option<Task<()>>,
    typing: Option<Task<()>>,
    /// 右边看着哪个的对话
    look: Option<(String, Entity<ChatView>)>,
    resting: Option<Task<()>>,
    /// 方向键刚换了一个：画的时候滚进视野
    follow: Rc<Cell<bool>>,
    scroll: ScrollHandle,
    _typed: Subscription,
}

impl TermOverview {
    /// 对话 `chat` 里输入了恢复会话的命令，后面带着 `query`：弹框。
    pub(crate) fn open_past(
        &mut self,
        chat: &Entity<ChatView>,
        query: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (machine, finder) = {
            let chat = chat.read(cx);
            (chat.id().machine.clone(), chat.past(query, cx))
        };
        let Some(conn) = self.app.read(cx).live_conn(&machine) else {
            let host = self.app.read(cx).machine_name(&machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        log::info!("Sessions: resuming session");
        let overview = cx.entity().downgrade();
        let board = self.front_board(cx);
        let view = cx.new(|cx| {
            let mut past = Past::new(overview, machine, conn, finder, window, cx);
            past.turned(&board, cx);
            past
        });
        ui::cancel_pending_tip(window, cx);
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let input = view.read(cx).input.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let size = window.viewport_size();
            let high = (size.height - px(210.)).clamp(px(240.), px(540.));
            let enter = view.clone();
            dialog
                .title(trc("对话", "恢复会话"))
                .w((size.width - px(48.)).min(px(980.)))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |this, cx| this.resume(window, cx));
                    false
                })
                .child(div().h(high).child(view.clone()))
        });
    }

    /// 恢复弹框里选的那个。
    fn resume_past(
        &mut self,
        machine: &str,
        open: TalkOpen,
        talk: Outside,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 弹框开着时窗口换了主机
        if machine != self.host {
            return;
        }
        match open {
            TalkOpen::Outside => {
                // 从任务页里恢复的：换回会话
                self.leave_aside(cx);
                let entry = self.board.read(cx).place_of(machine, &talk.cwd, cx);
                self.start_outside(entry, &talk, window, cx);
            }
            open => {
                let archived = matches!(open, TalkOpen::Archive { .. });
                self.open_spot(open, "", "", window, cx);
                // 不是从搜索结果来的：后退不回搜索页
                self.from_search = false;
                self.find_next = None;
                if archived {
                    self.continue_archive(window, cx);
                }
            }
        }
        cx.notify();
    }
}

impl Past {
    fn new(
        overview: WeakEntity<TermOverview>,
        machine: String,
        conn: Arc<Connection>,
        finder: PastFinder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = finder.query().to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("搜索标题、目录、分支"))
                .default_value(query)
        });
        let typed = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.typed(cx)
            }
        });
        Self {
            overview,
            window: window.window_handle(),
            machine,
            conn,
            finder,
            page: PastPage::default(),
            input,
            on: None,
            want: PAGE,
            asking: None,
            typing: None,
            look: None,
            resting: None,
            follow: Rc::default(),
            scroll: ScrollHandle::new(),
            _typed: typed,
        }
    }

    // ---------- 找 ----------

    /// 改了字：停一会儿再找；清空了的马上。
    fn typed(&mut self, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(PAUSE);
        self.typing = Some(cx.spawn(async move |this, cx| {
            wait.await;
            this.update(cx, |this, cx| this.find(None, cx)).ok();
        }));
    }

    /// 照框里的字、选的范围找。
    fn find(&mut self, scope: Option<PastScope>, cx: &mut Context<Self>) {
        self.typing = None;
        let query = self.input.read(cx).value().to_string();
        if self
            .finder
            .set(&query, scope.unwrap_or(self.finder.scope()))
        {
            self.want = PAGE;
            self.on = None;
            self.scroll.set_offset(Point::default());
        }
        self.turn(cx);
    }

    /// 「重试」。
    fn again(&mut self, cx: &mut Context<Self>) {
        self.finder.again();
        self.asking = None;
        self.turn(cx);
    }

    fn turn(&mut self, cx: &mut Context<Self>) {
        let board = (self.overview.upgrade()).map(|view| view.read(cx).front_board(cx));
        if let Some(board) = board {
            self.turned(&board, cx);
        }
    }

    /// 找的、读到的变了：接着读，重新算画什么。
    fn turned(&mut self, board: &fr_front::board::Board, cx: &mut Context<Self>) {
        self.ask(cx);
        let now = fr_ui::clock::now();
        let zone = now.offset().local_minus_utc();
        self.page = self.finder.page(board, now.timestamp().max(0) as u64, zone);
        self.rest(cx);
        cx.notify();
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.finder.next(self.want) else {
            return;
        };
        let call = self.conn.session_past(&next.ask);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let found = call.await;
            this.update(cx, |this, cx| {
                this.asking = None;
                match found {
                    Ok(found) => this.finder.came(next.turn, found),
                    Err(err) => this.finder.broke(next.turn, &format!("{err:#}")),
                }
                this.turn(cx);
            })
            .ok();
        }));
    }

    /// 快到底了：再要一些。
    fn more(&mut self, cx: &mut Context<Self>) {
        if self.page.more {
            self.want = self.page.rows.len() + PAGE;
            self.turn(cx);
        }
    }

    // ---------- 选 ----------

    /// 选着的是第几行。
    fn at(&self) -> usize {
        let on = self.on.as_ref();
        on.and_then(|key| self.page.rows.iter().position(|row| row.key == *key))
            .unwrap_or(0)
    }

    fn picked(&self) -> Option<&PastRow> {
        self.page.rows.get(self.at())
    }

    fn pick(&mut self, key: String, cx: &mut Context<Self>) {
        self.on = Some(key);
        self.rest(cx);
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let at = match down {
            true => (self.at() + 1).min(self.page.rows.len().saturating_sub(1)),
            false => self.at().saturating_sub(1),
        };
        if let Some(key) = self.page.rows.get(at).map(|row| row.key.clone()) {
            self.follow.set(true);
            self.pick(key, cx);
        }
    }

    /// 选着的换了：停住了再读它的对话。
    fn rest(&mut self, cx: &mut Context<Self>) {
        let key = self.picked().map(|row| row.key.clone());
        if self.look.as_ref().map(|(own, _)| own) == key.as_ref() {
            self.resting = None;
            return;
        }
        let Some(key) = key else {
            (self.look, self.resting) = (None, None);
            return;
        };
        let wait = cx.background_executor().timer(REST);
        let window = self.window;
        self.resting = Some(cx.spawn(async move |this, cx| {
            wait.await;
            cx.update_window(window, |_, window, cx| {
                this.update(cx, |this, cx| this.show(&key, window, cx)).ok();
            })
            .ok();
        }));
    }

    /// 右边换成 `key` 的对话。
    fn show(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.picked().is_none_or(|row| row.key != key) {
            return;
        }
        let Some(talk) = self.finder.outside(key) else {
            return;
        };
        let id = TermId {
            machine: self.machine.clone(),
            term: format!("past:{key}"),
        };
        let Some(overview) = self.overview.upgrade() else {
            return;
        };
        let place = {
            let overview = overview.read(cx);
            (overview.board.read(cx)).place_of(&self.machine, &talk.cwd, cx)
        };
        let agent = Program::by_id(&talk.program).unwrap_or(Program::OTHER);
        let conn = self.conn.clone();
        let view =
            cx.new(|cx| ChatView::outside(conn, id, place, agent, talk.reference, window, cx));
        self.look = Some((key.to_string(), view));
        cx.notify();
    }

    /// 选着的能不能恢复：不知道怎么起的不能。
    fn can_resume(&self) -> bool {
        self.picked().is_some_and(|row| {
            row.open != TalkOpen::Outside
                || (self.finder.outside(&row.key)).is_some_and(|talk| talk.start.is_some())
        })
    }

    /// Enter、双击、「恢复」。刚输入、还没找的先找。
    fn resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing.is_some() {
            return self.find(None, cx);
        }
        if !self.can_resume() {
            return;
        }
        let Some((open, key)) = self.picked().map(|row| (row.open.clone(), row.key.clone())) else {
            return;
        };
        let Some(talk) = self.finder.outside(&key) else {
            return;
        };
        let (overview, machine) = (self.overview.clone(), self.machine.clone());
        window.close_dialog(cx);
        // 等弹框关了再换右边：焦点落在新开的上面
        window.defer(cx, move |window, cx| {
            overview
                .update(cx, |this, cx| {
                    this.resume_past(&machine, open, talk, window, cx)
                })
                .ok();
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.shift {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step(true, cx),
            "up" => self.step(false, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---------- 画 ----------

    fn render_row(&self, at: usize, row: &PastRow, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, selected) =
            (theme.muted_foreground, theme.list_hover, theme.list_active);
        let small = |text: SharedString| {
            div()
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(text)
        };
        let chip = |text: String| {
            (small(text.into()).flex_none())
                .max_w(px(150.))
                .truncate()
                .px(px(7.))
                .py(px(1.))
                .rounded(px(6.))
                .bg(hover)
        };
        let folder = row.away.then(|| {
            let name = row.dir.rsplit(['/', '\\']).next().unwrap_or(&row.dir);
            chip(name.to_string())
        });
        let key = row.key.clone();
        let on_host = fr_ui::clock::of(&self.machine, cx).host_said(row.updated as i64);
        let line = h_flex()
            .id(("past-row", at))
            .test_support()
            .aria_label(row.title.clone())
            .aria_selected(on)
            .relative()
            .flex_none()
            .h(px(36.))
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .map(|el| match on {
                true => el.bg(selected),
                false => el.hover(|s| s.bg(hover)),
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    // 放不下时先截分支，main 这样短的要看得全
                    .child(div().min_w_0().truncate().child(row.title.clone()))
                    .when(!row.branch.is_empty(), |line| {
                        line.child(
                            h_flex()
                                .min_w(px(64.))
                                .flex_shrink(9.)
                                .gap(px(3.))
                                .child(
                                    Icon::new(IconName::GitBranch)
                                        .size(px(12.))
                                        .flex_none()
                                        .text_color(muted),
                                )
                                .child(small(row.branch.clone().into()).min_w_0().truncate()),
                        )
                    }),
            )
            .children(folder)
            .when(!row.tag.is_empty(), |el| el.child(chip(row.tag.clone())))
            .child(
                small(when(row.updated).into())
                    .id("when")
                    .when_some(on_host, |el, host| {
                        el.tooltip(move |window, cx| ui::tip(host.clone(), window, cx))
                    })
                    .flex_none()
                    .min_w(px(40.))
                    .text_right(),
            )
            .when(on, |el| el.children(self.follow_mark()))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick(key.clone(), cx);
                if event.click_count() > 1 {
                    this.resume(window, cx);
                }
            }));
        v_flex()
            .flex_none()
            .when(!row.day.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(10.))
                        .pt(px(10.))
                        .pb(px(4.))
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(row.day.clone()),
                )
            })
            .child(line)
            .into_any_element()
    }

    /// 方向键刚换到这一行：画的时候看它在不在露出来的范围里，不在就滚过去。
    fn follow_mark(&self) -> Option<AnyElement> {
        if !self.follow.get() {
            return None;
        }
        let (follow, scroll) = (self.follow.clone(), self.scroll.clone());
        Some(
            canvas(
                move |bounds, window, _| {
                    follow.set(false);
                    let view = scroll.bounds();
                    let gap = px(FOLLOW_GAP);
                    let over = bounds.bottom() + gap - view.bottom();
                    let under = view.top() + gap - bounds.top();
                    let by = match (over > px(0.), under > px(0.)) {
                        (_, true) => under,
                        (true, _) => -over,
                        _ => return,
                    };
                    let at = scroll.offset();
                    scroll.set_offset(point(at.x, (at.y + by).min(px(0.))));
                    window.refresh();
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = &self.page;
        let muted = cx.theme().muted_foreground;
        let scopes = page.scopes.iter().enumerate().map(|(at, one)| {
            let scope = one.scope;
            ui::seg(("past-scope", at), one.name.clone(), one.on, cx)
                .test_support()
                .aria_label(one.name.clone())
                .aria_selected(one.on)
                .when(!one.on, |seg| {
                    seg.on_click(cx.listener(move |this, _, _, cx| this.find(Some(scope), cx)))
                })
        });
        let scopes: Vec<_> = scopes.collect();
        let at = self.at();
        let rows: Vec<AnyElement> = (page.rows.iter().enumerate())
            .map(|(ix, row)| self.render_row(ix, row, ix == at, cx))
            .collect();
        let failed = (!page.failed.is_empty()).then(|| {
            h_flex()
                .px(px(10.))
                .py(px(8.))
                .gap(px(8.))
                .child(
                    ui::clipped("past-failed", page.failed.clone())
                        .test_support()
                        .aria_label(page.failed.clone())
                        .flex_1(),
                )
                .child(
                    Button::new("past-again")
                        .secondary()
                        .small()
                        .label(tr("重试"))
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                )
        });
        let end = (!page.end.is_empty()).then(|| {
            h_flex()
                .id("past-end")
                .test_support()
                .aria_label(page.end.clone())
                .justify_center()
                .py(px(if page.rows.is_empty() { 40. } else { 10. }))
                .gap(px(8.))
                .text_color(muted)
                .when(page.busy, |line| line.child(fr_ui::marks::sticks(13.)))
                .child(page.end.clone())
        });
        // 画到列表末尾时看离视野底下多远：近了再要一些
        let more = page.more.then(|| {
            let (view, scroll) = (cx.entity().downgrade(), self.scroll.clone());
            canvas(
                move |bounds, window, cx| {
                    if bounds.top() - scroll.bounds().bottom() < px(AHEAD) {
                        window.defer(cx, move |_, cx| {
                            view.update(cx, |this, cx| this.more(cx)).ok();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .flex_none()
            .h(px(0.))
        });
        v_flex()
            .w(px(LIST))
            .flex_none()
            .h_full()
            .pr(px(14.))
            .gap(px(10.))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(ui::search_field(&self.input, cx).h(px(34.)))
            .child(h_flex().child(ui::segs(cx).children(scopes)))
            .child(
                v_flex()
                    .id("past-list")
                    .flex_1()
                    .min_h_0()
                    .mx(px(-6.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(failed)
                    .children(rows)
                    .children(end)
                    .children(more),
            )
            .into_any_element()
    }

    fn render_look(&self, row: &PastRow, cx: &App) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let fact = |id: &'static str, name: &'static str, value: String| {
            h_flex()
                .gap(px(12.))
                .child(div().flex_none().w(px(52.)).text_color(muted).child(name))
                .child(ui::clipped(id, value).flex_1())
        };
        let look = (self.look.as_ref())
            .filter(|(key, _)| *key == row.key)
            .map(|(_, view)| view.clone());
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(20.))
            .gap(px(4.))
            .child(
                ui::clipped("past-title", row.title.clone())
                    .test_support()
                    .aria_label(row.title.clone())
                    .text_size(ui::text_px(15.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(fact("past-dir", tr("目录"), row.dir.clone()))
            .when(!row.branch.is_empty(), |el| {
                el.child(fact("past-branch", tr("分支"), row.branch.clone()))
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mt(px(8.))
                    .border_t_1()
                    .border_color(border)
                    .children(look),
            )
            .into_any_element()
    }
}

/// 列表右边写的时间：今天、昨天的写几点，更早的写几月几日。
fn when(secs: u64) -> String {
    let Some(at) = fr_ui::clock::at(secs as i64) else {
        return String::new();
    };
    let days = (fr_ui::clock::now().date_naive() - at.date_naive()).num_days();
    let form = match days {
        ..=1 => "%H:%M",
        2..=300 => "%m-%d",
        _ => "%Y-%m-%d",
    };
    at.format(form).to_string()
}

impl Render for Past {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, hover) = (cx.theme().muted_foreground, cx.theme().list_hover);
        let key = |name: &'static str| {
            div()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(5.))
                .bg(hover)
                .text_size(ui::text_px(12.))
                .child(name)
        };
        let keys = h_flex()
            .flex_1()
            .gap(px(5.))
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .child(key("↑"))
            .child(key("↓"))
            .child(tr("选择"))
            .child(key("Enter").ml(px(12.)))
            .child(trc("会话", "恢复"))
            .child(key("Esc").ml(px(12.)))
            .child(tr("关闭"));
        let look = (self.picked().cloned()).map(|row| self.render_look(&row, cx));
        v_flex()
            .id("past-page")
            .size_full()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .capture_key_down(cx.listener(|this, event, _, cx| this.on_key(event, cx)))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_list(cx))
                    .children(look),
            )
            .child(
                h_flex().flex_none().child(keys).child(
                    Button::new("past-resume")
                        .primary()
                        .label(trc("会话", "恢复"))
                        .disabled(!self.can_resume())
                        .on_click(cx.listener(|this, _, window, cx| this.resume(window, cx))),
                ),
            )
    }
}
