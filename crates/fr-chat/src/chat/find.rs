//! 在此对话中搜索（同网页 `ChatFind.tsx`）：对话上方一条查找条，Ctrl+F 或从「搜索对话」来的打开，输入就找，
//! Enter 下一处、Shift+Enter 上一处，Esc 关掉。
//!
//! 一共几处、停在哪一处由 [`TalkFind`] 算；这里管三件事：更早的问主机（`chat.find`）；停的那一处没读到的先
//! 读、在收起的过程里的先展开，滚到中间；把匹配的字标出来。回答由文字组件自己标、自己滚
//! （[`TextViewState::reveal_range`]），[`Centered`] 把「滚进视野」改成滚到中间。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::talk_search::FindAsk;
use fr_front::find::{TalkFind, drawn};
use fr_ui::find_bar::{FindAct, FindLook, find_bar};
use fr_ui::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::text::{RangeHighlight, RenderedText, TextViewState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::*;

use super::*;

/// 停下打字多久开始找
const PAUSE: Duration = Duration::from_millis(150);
/// 对话在变时，隔这么久重新数一次
const RECOUNT: Duration = Duration::from_millis(80);
/// 为了停的那一处往前读时，一次读几条
const REACH: usize = 500;
/// 离上下边不到这么远的也滚到中间
const EDGE: f32 = 48.;

/// 打开着的查找条。
pub(super) struct FindBar {
    find: TalkFind,
    input: Entity<InputState>,
    /// 停下打字以后开始找、过一会儿重新数、问更早的有几处
    typing: Option<Task<()>>,
    counting: Option<Task<()>>,
    asking: Option<Task<()>>,
    /// 过去过的是第几次停（[`fr_front::find::FindLook::turn`]）
    jumped: u32,
    /// 为第几次停往前读没读成：再停一次才再读
    failed: Option<u32>,
    /// 要滚过去的那一条；滚过了的置真
    aim: Option<(String, Rc<Cell<bool>>)>,
    /// 有匹配的回答各自的文字，按条目的编号
    said: HashMap<String, Said>,
    _typed: Subscription,
}

/// 一条有匹配的回答。
struct Said {
    state: Entity<TextViewState>,
    /// 照哪一份标的：排出来的字、要找的字、停在它的第几处（没停在它是 None）
    marked: Option<(RenderedText, String, Option<(u32, u32)>)>,
    _watch: Subscription,
}

impl ChatView {
    /// 打开查找条；开着的光标进去、选中里面的字。对话还没读到、读不出时不开，是 false。
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(side) = &self.side {
            let view = side.view.clone();
            return view.update(cx, |view, cx| view.open_find(window, cx));
        }
        if !self.findable() {
            return false;
        }
        if self.find.is_none() {
            self.start_find("", "", window, cx);
        }
        self.focus_find(window, cx);
        true
    }

    /// 光标进查找框，选中里面的字：接着打就换掉。
    fn focus_find(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = &self.find else { return };
        bar.input.clone().update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// 从搜索结果来的：找 `query`，停在 `item` 那一条。还没读到的读到了再找。
    pub fn find_at(
        &mut self,
        query: &str,
        item: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_find(query, item, window, cx);
        self.focus_find(window, cx);
        self.recount(cx);
    }

    /// 光标在查找框里。
    pub(super) fn in_find(&self, window: &Window, cx: &App) -> bool {
        (self.find.as_ref()).is_some_and(|bar| bar.input.focus_handle(cx).is_focused(window))
    }

    /// 能不能查找：有读到的对话。
    pub fn findable(&self) -> bool {
        // 先画着上次看到的也能找
        (self.loaded || !self.state.items.is_empty())
            && (self.transcript.is_none() || self.transcript_ready())
    }

    /// 在找什么、停在哪一条；没打开是 None。
    pub fn finding(&self) -> Option<(String, String)> {
        let look = self.find.as_ref()?.find.look();
        Some((look.query, look.item))
    }

    /// 查找条里写的「第几处 / 共几处」；没打开是 None（界面测试核对用）。
    #[cfg(feature = "test-support")]
    pub fn found(&self) -> Option<fr_front::find::FindLook> {
        self.find.as_ref().map(|bar| bar.find.look())
    }

    fn start_find(&mut self, query: &str, item: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(TalkFind::hint())
                .default_value(query.to_string())
        });
        let typed = cx.subscribe_in(
            &input,
            window,
            |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.find_typed(cx),
                // Shift+Enter 由查找条先收走
                InputEvent::PressEnter { shift: false, .. } => this.find_step(1, cx),
                _ => {}
            },
        );
        self.find = Some(FindBar {
            find: TalkFind::at(query, item),
            input,
            typing: None,
            counting: None,
            asking: None,
            jumped: 0,
            failed: None,
            aim: None,
            said: HashMap::new(),
            _typed: typed,
        });
        cx.notify();
    }

    /// 关掉：标的颜色去掉，焦点还给输入框。
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        match self.writes(cx) {
            true => self.focus_input(window, cx),
            false => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    fn find_typed(&mut self, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(PAUSE);
        let Some(bar) = &mut self.find else { return };
        bar.typing = Some(cx.spawn(async move |this, cx| {
            wait.await;
            this.update(cx, |this, cx| this.find_now(cx)).ok();
        }));
    }

    /// 照框里的字找。
    fn find_now(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.find else { return };
        bar.typing = None;
        bar.find.set(&bar.input.read(cx).value());
        self.recount(cx);
    }

    fn find_step(&mut self, by: i32, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.find else { return };
        // 刚输入、还没开始找的：先找
        if bar.typing.is_some() {
            return self.find_now(cx);
        }
        bar.find.step(by);
        self.find_moved(cx);
    }

    fn find_act(&mut self, act: FindAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            FindAct::Step(by) => self.find_step(by.signum() as i32, cx),
            FindAct::Close => self.close_find(window, cx),
            FindAct::Case => {}
        }
    }

    /// 没问成、没往前读成的再来一次（「重试」、重新连上了）。
    pub(super) fn find_again(&mut self, cx: &mut Context<Self>) {
        if let Some(bar) = &mut self.find {
            bar.find.again();
            bar.failed = None;
        }
        self.recount(cx);
    }

    /// 对话变了：过一会儿重新数。已经排着的不重排（一直在变时也轮得到）。
    pub(super) fn recount_soon(&mut self, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(RECOUNT);
        let Some(bar) = &mut self.find else { return };
        if bar.counting.is_some() {
            return;
        }
        bar.counting = Some(cx.spawn(async move |this, cx| {
            wait.await;
            this.update(cx, |this, cx| this.recount(cx)).ok();
        }));
    }

    /// 重新数手上的，更早的去问。
    pub(super) fn recount(&mut self, cx: &mut Context<Self>) {
        let from = self.first_shown();
        let findable = self.findable();
        let Some(bar) = &mut self.find else { return };
        bar.counting = None;
        if !findable {
            return;
        }
        bar.find.sync(&self.state, &from);
        if let Some(next) = bar.find.next() {
            let ask = FindAsk {
                id: match self.talk {
                    Some(_) => String::new(),
                    None => self.id.term.clone(),
                },
                reference: self.talk.clone(),
                sub: self.sub.clone(),
                query: next.query,
                before: next.before,
            };
            let call = self.conn.chat_find(&ask);
            bar.asking = Some(cx.spawn(async move |this, cx| {
                let found = call.await;
                this.update(cx, |this, cx| {
                    let Some(bar) = &mut this.find else { return };
                    match found {
                        Ok(found) => bar.find.came(next.turn, found),
                        Err(err) => {
                            bar.find.broke(next.turn, &format!("{err:#}"));
                            this.reread(cx);
                        }
                    }
                    this.recount(cx);
                })
                .ok();
            }));
        }
        self.find_moved(cx);
    }

    /// 视野里头一条；下面没有了是最后一条。
    fn first_shown(&self) -> String {
        let top = self.list.viewport_bounds().top();
        let below =
            |ix: usize| (self.list.bounds_for_item(ix)).is_some_and(|bounds| bounds.bottom() > top);
        let items = |row: &ListRow| match row {
            ListRow::User(at) | ListRow::Answer(at) | ListRow::Plain(at) => Some(*at),
            ListRow::Step(at, _) => Some(self.layout.steps[*at].first()),
            _ => None,
        };
        let shown = (self.layout.rows.iter().enumerate())
            .filter_map(|(ix, row)| Some((ix, items(row)?)))
            .find(|(ix, _)| below(*ix));
        let at = shown.map_or(self.state.items.len().checked_sub(1), |(_, at)| Some(at));
        at.map_or(String::new(), |at| self.state.items[at].id.clone())
    }

    /// 停的那一处、匹配的各条可能换了：重新标，换了一处的过去。
    fn find_moved(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.find else { return };
        let look = bar.find.look();
        let hits: HashSet<String> = bar.find.items().into_iter().collect();
        bar.said.retain(|item, _| hits.contains(item));
        if !look.item.is_empty() && bar.jumped != look.turn {
            match look.reach {
                true if bar.failed != Some(look.turn) => {
                    if self.older.is_none() {
                        self.load_older(REACH, cx);
                    }
                }
                true => {}
                false => {
                    bar.jumped = look.turn;
                    self.jump(&look.item, cx);
                }
            }
        }
        let items: Vec<String> = (self.find.iter())
            .flat_map(|bar| bar.said.keys().cloned())
            .collect();
        for item in items {
            self.mark_said(&item, cx);
        }
        cx.notify();
    }

    /// 更早的读完了一页（`read`：读到了）：接着数、接着过去。
    pub(super) fn older_done(&mut self, read: bool, cx: &mut Context<Self>) {
        let Some(bar) = &mut self.find else { return };
        if !read {
            bar.failed = Some(bar.find.look().turn);
        }
        self.recount(cx);
    }

    /// 条目 `item` 在列表的第几行。
    fn row_of(&self, item: &str) -> Option<usize> {
        let is = |at: &usize| self.state.items[*at].id == item;
        self.layout.rows.iter().position(|row| match row {
            ListRow::User(at) | ListRow::Answer(at) | ListRow::Plain(at) => is(at),
            ListRow::Step(at, _) => self.layout.steps[*at].items().iter().any(is),
            _ => false,
        })
    }

    /// 过去条目 `item`：在收起的过程里的先展开；不在视野里的先滚到它，再由 [`Centered`] 滚到中间。
    fn jump(&mut self, item: &str, cx: &mut Context<Self>) {
        self.list.pause_following_tail();
        if self.row_of(item).is_none() {
            let is = |at: &usize| self.state.items[*at].id == item;
            let holds = |step: &model::Step| step.items().iter().any(is);
            let turn = (self.layout.turns.iter()).find(|turn| turn.steps.iter().any(holds));
            let run = (self.layout.runs.iter())
                .find(|run| run.iter().any(|&at| holds(&self.layout.steps[at])));
            let key = match (run, turn) {
                (Some(run), _) => Some((self.run_key(&self.layout.steps, run), false)),
                (None, Some(turn)) => Some((self.fold_key(turn), turn.fresh)),
                (None, None) => None,
            };
            if let Some((key, _)) = key.filter(|(key, fresh)| !self.is_open(key, *fresh)) {
                self.toggle(&key, cx);
            }
        }
        let Some(row) = self.row_of(item) else { return };
        let view = self.list.viewport_bounds();
        let shown = (self.list.bounds_for_item(row))
            .is_some_and(|at| at.bottom() > view.top() && at.top() < view.bottom());
        if !shown {
            self.list.scroll_to(ListOffset {
                item_ix: row,
                offset_in_item: px(0.),
            });
        }
        if let Some(bar) = &mut self.find {
            bar.aim = Some((item.to_string(), Rc::default()));
        }
    }

    /// 要滚过去的是条目 `item`，还没滚的。
    fn aimed(&self, item: &str) -> Option<Rc<Cell<bool>>> {
        let (aim, done) = self.find.as_ref()?.aim.as_ref()?;
        (aim == item && !done.get()).then(|| done.clone())
    }

    // ---------- 画 ----------

    pub(super) fn render_find(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.find.as_ref().filter(|_| self.findable())?;
        let look = bar.find.look();
        let danger = cx.theme().danger;
        let mut more: Vec<AnyElement> = Vec::new();
        if look.busy || (look.reach && bar.failed != Some(look.turn)) {
            more.push(fr_ui::marks::sticks(13.).into_any_element());
        }
        if !look.failed.is_empty() {
            more.push(
                ui::clipped("chat-find-bad", look.failed.clone())
                    .flex_shrink(1.)
                    .pl(px(6.))
                    .text_xs()
                    .text_color(danger)
                    .into_any_element(),
            );
            more.push(
                Button::new("chat-find-again")
                    .xsmall()
                    .link()
                    .label(tr("重试"))
                    .on_click(cx.listener(|this, _, _, cx| this.find_again(cx)))
                    .into_any_element(),
            );
        }
        let look = FindLook {
            id: "chat-find",
            input: &bar.input,
            count: look.count,
            any: look.any,
            case: None,
            more,
            scope: "",
        };
        Some(find_bar(look, Self::find_act, cx))
    }

    /// 回答 `item` 的文字 `text`（改写过链接的）：查找条开着、里面有匹配的，用自己存的这一份画，好标色。
    pub(super) fn said_state(
        &mut self,
        item: &str,
        text: &SharedString,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextViewState>> {
        let bar = self.find.as_mut()?;
        if let Some(said) = bar.said.get(item) {
            let state = said.state.clone();
            state.update(cx, |state, cx| state.set_text(text, cx));
            return Some(state);
        }
        if !bar.find.items().iter().any(|one| one == item) {
            return None;
        }
        let state = cx.new(|cx| TextViewState::markdown(text, cx));
        let key = item.to_string();
        let said = Said {
            state: state.clone(),
            marked: None,
            // 字长的在后台排：排好了、重新排过的重新标
            _watch: cx.observe(&state, move |this, _, cx| this.mark_said(&key, cx)),
        };
        bar.said.insert(item.to_string(), said);
        self.mark_said(item, cx);
        Some(state)
    }

    /// 标出回答 `item` 里匹配的字；要滚过去的就是它的，滚到停的那一处。
    fn mark_said(&mut self, item: &str, cx: &mut Context<Self>) {
        let aim = self.aimed(item);
        let Some(bar) = &mut self.find else { return };
        let look = bar.find.look();
        let at = (look.item == item).then_some((look.nth, look.of));
        let Some(said) = bar.said.get_mut(item) else {
            return;
        };
        let text = said.state.read(cx).rendered_text();
        let same = (said.marked.as_ref())
            .is_some_and(|(old, query, was)| *old == text && *query == look.query && *was == at);
        if text.is_empty() || (same && aim.is_none()) {
            return;
        }
        let marks = bar.find.marks(text.as_str());
        let now = at.and_then(|_| drawn(&look, &[text.as_str().to_string()]));
        let now = now.map(|spot| marks[spot.nth as usize]);
        let (strong, weak) = (ui::found(true, cx), ui::found(false, cx));
        said.marked = Some((text, look.query, at));
        said.state.update(cx, |state, cx| {
            let ranges = marks.iter().map(|&(start, end)| {
                let color = if now == Some((start, end)) {
                    strong
                } else {
                    weak
                };
                RangeHighlight::new(start..end, color)
            });
            if let Err(err) = state.set_range_highlights(ranges, cx) {
                log::warn!("Could not highlight matches in chat: {err:?}");
            }
            // 网址、标记里的画出来没有：滚到这一条，见 [`Self::centered`]
            if let (Some((start, end)), Some(done)) = (now, aim) {
                done.set(state.reveal_range(start..end, cx).is_ok());
            }
        });
    }

    /// 用户的话 `text`，匹配的字标着色；停的那一处在里面、要滚过去的，另给它排在哪。
    pub(super) fn marked_text(
        &self,
        item: &str,
        text: &str,
        cx: &App,
    ) -> (StyledText, Option<Target>) {
        let whole = StyledText::new(text.to_string());
        let Some(bar) = &self.find else {
            return (whole, None);
        };
        let marks = bar.find.marks(text);
        if marks.is_empty() {
            return (whole, None);
        }
        let look = bar.find.look();
        let now = (look.item == item)
            .then(|| drawn(&look, &[text.to_string()]))
            .flatten()
            .map(|spot| marks[spot.nth as usize]);
        let text = whole.with_highlights(marks.into_iter().map(|(start, end)| {
            let style = HighlightStyle {
                background_color: Some(ui::found(now == Some((start, end)), cx)),
                ..Default::default()
            };
            (start..end, style)
        }));
        let target = now.map(|(start, _)| Target(text.layout().clone(), start));
        (text, target)
    }

    /// 查找条开着时包着一行：里面要滚过去的那一处滚到中间。`target` 是用户的话里的那一处；回答的由文字组件
    /// 自己要；都没有（那一处在网址里，没画出来）的是整行。
    pub(super) fn centered(
        &self,
        item: Option<&str>,
        target: Option<Target>,
        child: AnyElement,
    ) -> AnyElement {
        if self.find.is_none() {
            return child;
        }
        let aim = item.and_then(|item| self.aimed(item)).filter(|_| {
            // 回答还没排好的等排好
            let said = (self.find.as_ref()).and_then(|bar| bar.said.get(item.unwrap_or_default()));
            target.is_some() || said.is_none_or(|said| said.marked.is_some())
        });
        Centered { child, target, aim }.into_any_element()
    }
}

/// 用户的话里的一处：排好的字，和从第几个字节起。
pub(super) struct Target(TextLayout, usize);

/// 列表里的一行。里面要滚进视野的那一处（[`Window::request_autoscroll`]）改成滚到中间：要的范围撑成视野那么高。
/// 已经在视野里的不动。
struct Centered {
    child: AnyElement,
    target: Option<Target>,
    /// 这一行就是要过去的；滚了置真
    aim: Option<Rc<Cell<bool>>>,
}

/// 列表上下留的空，同 [`ChatView`] 的 `render`。
pub(super) const LIST_TOP: f32 = 12.;
pub(super) const LIST_BOTTOM: f32 = 8.;

impl IntoElement for Centered {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Centered {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
        let asked = window.take_autoscroll();
        let aimed = self.aim.take().map(|done| {
            done.set(true);
            match &self.target {
                Some(Target(layout, at)) => {
                    let line = layout.line_height();
                    let at = layout.position_for_index(*at).unwrap_or(bounds.origin);
                    Bounds::new(at, size(px(1.), line))
                }
                None => bounds,
            }
        });
        let Some(at) = asked.or(aimed) else { return };
        let view = window.content_mask().bounds;
        if at.top() >= view.top() + px(EDGE) && at.bottom() <= view.bottom() - px(EDGE) {
            return;
        }
        let tall = view.size.height - px(LIST_TOP + LIST_BOTTOM);
        let top = at.center().y - tall / 2.;
        window.request_autoscroll(Bounds::new(
            point(at.left(), top),
            size(at.size.width, tall),
        ));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
