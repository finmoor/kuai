//! 一个项目的记忆：左边一列，右边是看着的那一条，上面是要留意的几句（正在整理、索引已满、疑似含有密钥）。管理页和会话
//! 右侧栏点开的对话框共用。

use std::time::Duration;

use fr_core::memory::{Act, Ask, Book, Change, Item, Opened, Pick, Place, Settle};
use fr_front::memory::{MemBook, MemBy, MemGroup, MemItem, MemNote};
use fr_ui::ui::Faces as _;
use gpui_kit::component::text::TextView;

use super::*;

/// 左边一列多宽
const LIST: f32 = 300.;
/// 停下打字这么久才搜
const PAUSE: Duration = Duration::from_millis(250);

/// 哪个项目：键，或者主机上的目录（会话开在的）。
#[derive(Clone)]
pub(super) enum At {
    Key(String),
    Dir(String),
}

impl At {
    /// `on` 是看哪台上的（[`Host::on`]），`query` 是搜什么。
    pub(super) fn ask(&self, on: &str, query: &str) -> Value {
        let ask = match self {
            At::Key(key) => Ask {
                key: key.clone(),
                ..Ask::default()
            },
            At::Dir(dir) => Ask {
                dir: dir.clone(),
                ..Ask::default()
            },
        };
        json!(Ask {
            on: on.to_string(),
            query: query.to_string(),
            ..ask
        })
    }
}

/// 页头写的。
pub(super) struct Head {
    pub name: String,
    pub note: String,
    pub view: Option<MemBook>,
}

pub(super) struct Pane {
    host: Host,
    at: At,
    /// 还没读到时先写着的名称
    name: String,
    /// 从哪个会话点开的：编号、标题
    session: Option<(String, String)>,
    book: Option<Book>,
    error: Option<SharedString>,
    order: Rc<Mutex<()>>,
    queued: bool,
    seen: Option<Turn>,
    query: Entity<InputState>,
    /// 搜出来的，和搜的是什么；没在搜是 None
    found: Option<(String, Book)>,
    searching: Option<Task<()>>,
    /// 看着归档的
    kept: bool,
    /// 看着哪一条
    on: String,
    /// 刚存的，清单里还没有：到了就看它
    coming: Option<String>,
    /// 看着的那条的正文，和它是哪一条
    note: Option<(String, Result<Opened, SharedString>)>,
    /// 看着的是被别的主机较新的取代了的哪一份
    other: Option<String>,
    reading: Option<Task<()>>,
    /// 疑似含有密钥的几个展开着
    holds: bool,
    /// 正在整理的每秒重画
    tick: Option<Task<()>>,
    _heard: [Subscription; 2],
}

impl Pane {
    pub(super) fn new(
        host: Host,
        at: At,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索")));
        let heard = [
            cx.observe(&host.app, |this: &mut Self, _, cx| this.follow(cx)),
            cx.subscribe(&query, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.search(PAUSE, cx);
                }
            }),
        ];
        let mut pane = Self {
            host,
            at,
            name,
            session: None,
            book: None,
            error: None,
            order: Rc::default(),
            queued: false,
            seen: None,
            query,
            found: None,
            searching: None,
            kept: false,
            on: String::new(),
            coming: None,
            note: None,
            other: None,
            reading: None,
            holds: false,
            tick: None,
            _heard: heard,
        };
        pane.follow(cx);
        pane
    }

    /// 从会话 `term` 点开的：整理时能只看它。
    pub(super) fn of_session(mut self, term: String, title: String) -> Self {
        self.session = Some((term, title));
        self
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(turn) = self.host.turn(cx) else {
            return cx.notify();
        };
        if self.seen.as_ref() == Some(&turn) {
            return;
        }
        self.seen = Some(turn);
        self.load(cx);
    }

    pub(super) fn load(&mut self, cx: &mut Context<Self>) {
        if self.queued || !self.host.live(cx) {
            return;
        }
        self.queued = true;
        let order = self.order.clone();
        cx.spawn(async move |this, cx| {
            let one = order.lock().await;
            let ask = this.update(cx, |this, cx| {
                this.queued = false;
                let ask = this.at.ask(&this.host.on, "");
                this.host.call::<Book>(method::BOOK, ask, cx)
            });
            let Ok(ask) = ask else { return };
            let got = ask.await;
            drop(one);
            this.update(cx, |this, cx| {
                match got {
                    Ok(book) => this.came(book, cx),
                    Err(why) => this.error = Some(why.message.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn came(&mut self, book: Book, cx: &mut Context<Self>) {
        let item = |name: &str| book.items.iter().find(|item| item.name == name);
        if let Some(item) = self.coming.as_deref().and_then(item) {
            (self.on, self.kept) = (item.name.clone(), item.archived);
            self.coming = None;
        }
        let going = memory::progress(&book, clock()).is_some();
        match (going, self.tick.is_some()) {
            (true, false) => self.tick = Some(dialogs::ticking(cx)),
            (false, true) => self.tick = None,
            _ => {}
        }
        self.book = Some(book);
        self.error = None;
        // 正搜着的照新的再搜一遍
        if self.found.is_some() {
            self.search(Duration::ZERO, cx);
        }
        self.settle(cx);
    }

    /// 搜索框里的字变了。
    fn search(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_string();
        if query.is_empty() {
            (self.found, self.searching) = (None, None);
            return self.settle(cx);
        }
        self.searching = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(pause).await;
            let ask = this.update(cx, |this, cx| {
                let ask = this.at.ask(&this.host.on, &query);
                this.host.call::<Book>(method::BOOK, ask, cx)
            });
            let Ok(ask) = ask else { return };
            let got = ask.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(book) => this.found = Some((query, book)),
                    Err(why) => this.error = Some(why.message.into()),
                }
                this.settle(cx);
            })
            .ok();
        }));
    }

    /// 列表里现在有哪几条：名称、哪一版。
    fn listed(&self) -> Vec<(String, String)> {
        let (book, searching) = match (&self.found, &self.book) {
            (Some((_, book)), _) => (book, true),
            (None, Some(book)) => (book, false),
            (None, None) => return Vec::new(),
        };
        (book.items.iter())
            .filter(|item| searching || item.archived == self.kept)
            .map(|item| (item.name.clone(), item.rev.clone()))
            .collect()
    }

    /// 看着的不在列表里了，换到头一条；没读过、变了的读正文。
    fn settle(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let listed = self.listed();
        let now = listed.iter().find(|(name, _)| *name == self.on);
        let Some((name, rev)) = now.or(listed.first()) else {
            self.on.clear();
            (self.note, self.reading) = (None, None);
            return;
        };
        self.on = name.clone();
        let have = self.note.as_ref().is_some_and(|(own, note)| {
            own == name && note.as_ref().is_ok_and(|one| one.note.rev() == *rev)
        });
        if !have {
            self.other = None;
            self.read(cx);
        }
    }

    /// 看着的那一条，在清单里的样子。
    fn item(&self) -> Option<&Item> {
        let found = self.found.as_ref().map(|(_, book)| book);
        let book = found.or(self.book.as_ref())?;
        book.items.iter().find(|item| item.name == self.on)
    }

    fn key(&self) -> String {
        self.book
            .as_ref()
            .map_or(String::new(), |book| book.place.key.clone())
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let name = self.on.clone();
        let pick = Pick {
            key: self.key(),
            name: name.clone(),
        };
        let ask = self.host.call::<Opened>(method::READ, json!(pick), cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.note = Some((name, got.map_err(|err| err.message.into())));
                cx.notify();
            })
            .ok();
        }));
    }

    fn pick(&mut self, name: &str, cx: &mut Context<Self>) {
        self.coming = None;
        self.on = name.to_string();
        self.settle(cx);
    }

    /// 看名叫 `name` 的（刚存的、正文里的链接指的）：不在这个标签里的换过去。
    pub(super) fn go(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.book.iter().flat_map(|book| &book.items);
        let kept = (items.into_iter().find(|item| item.name == name)).map(|item| item.archived);
        self.kept = kept.unwrap_or_default();
        if self.found.take().is_some() {
            self.searching = None;
            self.query
                .update(cx, |query, cx| query.set_value("", window, cx));
        }
        self.pick(name, cx);
        self.coming = kept.is_none().then(|| name.to_string());
    }

    // ---------- 点了做什么 ----------

    pub(super) fn head(&self, _: &App) -> Head {
        let view = self.view();
        Head {
            name: match &self.book {
                Some(book) => book.place.name.clone(),
                None => self.name.clone(),
            },
            note: view
                .as_ref()
                .map_or(String::new(), |view| view.note.clone()),
            view,
        }
    }

    pub(super) fn view(&self) -> Option<MemBook> {
        (self.book.as_ref()).map(|book| memory::book(book, clock()))
    }

    pub(super) fn place(&self) -> Option<&Place> {
        self.book.as_ref().map(|book| &book.place)
    }

    pub(super) fn tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(place) = self.place().cloned() {
            let host = self.host.clone();
            dialogs::tidy(host, place, self.session.clone(), window, cx);
        }
    }

    /// 主机没连着：什么都改不了。
    pub(super) fn is_off(&self, cx: &App) -> bool {
        !self.host.live(cx)
    }

    /// 「新建…」：存好了看它。
    pub(super) fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::edit(self.host.clone(), self.key(), None, cx.entity(), window, cx);
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, Ok(note))) = &self.note {
            let note = memory::note(note, None, clock());
            let host = self.host.clone();
            dialogs::edit(host, self.key(), Some(note), cx.entity(), window, cx);
        }
    }

    /// 对 `name` 这一条做：问过人、开着菜单的时候，看着的可能已经换了。
    fn act(&mut self, name: &str, act: Act, window: &mut Window, cx: &mut Context<Self>) {
        let change = Change {
            key: self.key(),
            names: vec![name.to_string()],
            act,
            ..Change::default()
        };
        self.host
            .clone()
            .send(method::CHANGE, json!(change), window, cx);
    }

    /// 名叫 `name` 的被取代的那一份 `id`：换回来（`take`），或者不要了。
    fn settle_other(
        &mut self,
        (name, id): (String, String),
        take: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = Settle {
            key: self.key(),
            name: name.clone(),
            id,
            take,
        };
        let ask = self.host.call::<Opened>(method::SETTLE, json!(ask), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(opened) if this.on == name => {
                        (this.note, this.other) = (Some((name, Ok(opened))), None)
                    }
                    Ok(_) => {}
                    Err(err) => {
                        window.push_notification(fr_ui::failure::from_text(&err.message), cx)
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 不要被取代的那一份：先问一句。
    fn drop_other(&mut self, which: (String, String), window: &mut Window, cx: &mut Context<Self>) {
        let pane = cx.entity().downgrade();
        let run = move |window: &mut Window, cx: &mut App| {
            pane.update(cx, |pane, cx| {
                pane.settle_other(which.clone(), false, window, cx)
            })
            .ok();
        };
        let (title, body) = (tr("删除此版本？").into(), tr("当前版本不受影响。").into());
        ui::confirm_in(title, body, tr("删除"), true, window, cx, run);
    }

    /// `name` 换成只用于主机 `host`（机器标识），空着是各台都用。
    fn keep_to(&mut self, name: &str, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let change = Change {
            key: self.key(),
            names: vec![name.to_string()],
            act: Act::Only,
            host: host.to_string(),
        };
        (self.host.clone()).send(method::CHANGE, json!(change), window, cx);
    }

    fn remove(&mut self, about: &str, window: &mut Window, cx: &mut Context<Self>) {
        let sync = self.item().map(|item| item.sync.clone());
        // 同步着的才问别的主机跟不跟着删
        let also = match sync.filter(|sync| !sync.is_empty()) {
            None => String::new(),
            Some(_) => fr_ui::sync::with_also(&self.host.app, &self.host.key, String::new(), cx),
        };
        let ask = memory::removal(about, &also);
        let (pane, name) = (cx.entity().downgrade(), self.on.clone());
        let run = move |window: &mut Window, cx: &mut App| {
            pane.update(cx, |pane, cx| pane.act(&name, Act::Remove, window, cx))
                .ok();
        };
        ui::confirm_in(ask.title, ask.body, ask.action, true, window, cx, run);
    }

    // ---------- 画 ----------

    /// 上面要留意的一条。
    fn strip(
        &self,
        id: &'static str,
        icon: impl IntoElement,
        text: &str,
        buttons: impl IntoIterator<Item = Button>,
        cx: &App,
    ) -> Div {
        h_flex()
            .flex_none()
            .w_full()
            .min_h(px(38.))
            .pl(px(14.))
            .pr(px(8.))
            .py(px(6.))
            .gap(px(10.))
            .rounded(px(11.))
            .card_face(cx)
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(icon)
            .child(
                div()
                    .id(id)
                    .test_support()
                    .aria_label(text.to_string())
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(text.to_string()),
            )
            .children(buttons)
    }

    fn strips(&self, view: &MemBook, off: bool, cx: &mut Context<Self>) -> Vec<Div> {
        let look = Look::of(cx);
        let mark = |icon: IconName, color: Hsla| {
            gpui_kit::component::Icon::new(icon)
                .size(px(16.))
                .flex_none()
                .text_color(color)
                .into_any_element()
        };
        let warn = || mark(IconName::TriangleAlert, look.warning);
        let mut made = Vec::new();
        let project = &view.project;
        if let Some(book) = self.book.as_ref().filter(|_| !project.on) {
            let (label, text) = match book.main {
                true => (tr("使用"), tr("未在此项目中使用，内容仅供查看。")),
                false => (tr("开启…"), tr("记忆未开启，内容仅供查看。")),
            };
            let button = prefs::button("mem-pane-on", label)
                .disabled(off)
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(book) = &this.book {
                        dialogs::put_to_use(this.host.clone(), book, window, cx);
                    }
                }));
            let icon = mark(IconName::Info, look.muted);
            made.push(self.strip("mem-off", icon, text, Some(button), cx));
        }
        let result = |id: &'static str, label: &'static str, cx: &mut Context<Self>| {
            prefs::button(id, label)
                .disabled(off)
                .on_click(cx.listener(|this, _, window, cx| {
                    dialogs::result(this.host.clone(), &this.key(), window, cx)
                }))
        };
        let running = self.book.as_ref();
        if let Some(run) = running.and_then(|book| memory::progress(book, clock())) {
            let cancel = prefs::button("mem-pane-cancel", tr("取消"))
                .disabled(off)
                .on_click(cx.listener(|this, _, window, cx| {
                    let host = this.host.clone();
                    host.send(method::CANCEL, json!({}), window, cx);
                }));
            let buttons = [result("mem-pane-progress", tr("查看进度"), cx), cancel];
            let sticks = fr_ui::marks::sticks(16.);
            made.push(self.strip("mem-pane-run", sticks, &run.line, buttons, cx));
        }
        if !view.full.is_empty() {
            let tidy = prefs::button("mem-pane-full-tidy", memory::tidy_label())
                .disabled(off || view.busy)
                .on_click(cx.listener(|this, _, window, cx| this.tidy(window, cx)));
            made.push(self.strip("mem-pane-full", warn(), &view.full, Some(tidy), cx));
        }
        if !project.trouble.is_empty() {
            let icon = match project.warn {
                true => warn(),
                false => mark(IconName::Info, look.muted),
            };
            let see = (project.halted).then(|| result("mem-pane-halted", tr("查看结果"), cx));
            let again = (!project.tidy.is_empty()).then(|| {
                prefs::button("mem-pane-again", project.tidy.clone())
                    .disabled(off || view.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.tidy(window, cx)))
            });
            let buttons = see.into_iter().chain(again);
            made.push(self.strip("mem-pane-trouble", icon, &project.trouble, buttons, cx));
        }
        // 做完了、还有没采用的：看结果
        let news = match (project.news, project.asked.is_empty()) {
            (true, _) => tr("整理完成"),
            (false, false) => project.asked.as_str(),
            (false, true) => "",
        };
        if !news.is_empty() {
            let see = result("mem-pane-news", tr("查看结果"), cx);
            let icon = mark(IconName::Sparkles, look.muted);
            made.push(self.strip("mem-pane-done", icon, news, Some(see), cx));
        }
        if !view.held.is_empty() {
            let label = match self.holds {
                true => tr("收起"),
                false => tr("查看"),
            };
            let see =
                prefs::button("mem-held-see", label).on_click(cx.listener(|this, _, _, cx| {
                    this.holds = !this.holds;
                    cx.notify();
                }));
            let icon = mark(IconName::ShieldAlert, look.warning);
            made.push(self.strip("mem-held", icon, &view.held, Some(see), cx));
            if self.holds {
                let lines = view.holds.iter().enumerate().map(|(at, line)| {
                    crate::mcp_page::code_text(("mem-hold", at), line, look.muted).test_support()
                });
                made.push(v_flex().pl(px(40.)).gap(px(2.)).children(lines));
            }
        }
        made
    }

    fn row(&self, at: usize, item: &MemItem, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, selected, warning) = (
            theme.muted_foreground,
            theme.list_hover,
            theme.list_active,
            theme.warning,
        );
        let (on, name) = (item.name == self.on, item.name.clone());
        let mark = (!item.mark.is_empty()).then(|| {
            div()
                .id(("mem-item-mark", at))
                .test_support()
                .aria_label(item.mark.clone())
                .flex_none()
                .text_color(if item.warn { warning } else { muted })
                .child(item.mark.clone())
        });
        v_flex()
            .id(("mem-item", at))
            .test_support()
            .aria_label(item.about.clone())
            .aria_selected(on)
            .w_full()
            .flex_none()
            .px(px(10.))
            .py(px(7.))
            .gap(px(2.))
            .rounded(px(8.))
            .map(|row| match on {
                true => row.bg(selected),
                false => row
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(&name, cx))),
            })
            .child(
                ui::clamped(("mem-item-about", at), item.about.clone(), 2)
                    .text_size(ui::text_px(13.))
                    .line_height(px(19.)),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .gap(px(6.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(by(&item.by))
                    .children((!item.host.is_empty()).then(|| {
                        let host = format!("· {}", item.host);
                        div().min_w_0().truncate().child(host)
                    }))
                    .child(div().flex_none().child(format!("· {}", item.when)))
                    .child(div().flex_1())
                    .children(mark),
            )
            .into_any_element()
    }

    fn render_items(&self, view: &MemBook, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let found = (self.found.as_ref()).map(|(query, book)| {
            let items = memory::found(book, clock());
            (query.clone(), items)
        });
        let groups: Vec<MemGroup> = match (&found, self.kept) {
            (Some((_, items)), _) if items.is_empty() => Vec::new(),
            (Some((_, items)), _) => vec![MemGroup {
                title: String::new(),
                items: items.clone(),
            }],
            (None, false) => view.lives.clone(),
            (None, true) => view.keeps.clone(),
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut at = 0;
        for group in &groups {
            if !group.title.is_empty() {
                let title = prefs::heading(group.title.clone(), cx);
                rows.push(title.px(px(10.)).mt(px(6.)).into_any_element());
            }
            for item in &group.items {
                rows.push(self.row(at, item, cx));
                at += 1;
            }
        }
        if rows.is_empty() {
            let text = match (&found, self.kept) {
                (Some((query, _)), _) => fr_core::tf!("未找到「{query}」", query),
                (None, true) => trc("记忆", "暂无归档").to_string(),
                (None, false) => tr("暂无记忆").to_string(),
            };
            let said = div()
                .id("mem-none")
                .test_support()
                .aria_label(text.clone())
                .child(lay::nt(text, look).px(px(10.)).py(px(8.)));
            rows.push(said.into_any_element());
        }
        let searching = found.is_some();
        let tabs = [
            (false, "mem-tab-live", trc("记忆", "使用中"), view.live),
            (true, "mem-tab-kept", tr("已归档"), view.kept),
        ]
        .map(|(kept, id, label, count)| {
            let on = !searching && self.kept == kept;
            let label = format!("{label} {count}");
            ui::seg(id, label.clone(), on, cx)
                .test_support()
                .aria_label(label)
                .aria_selected(on)
                .when(!on, |tab| {
                    tab.on_click(cx.listener(move |this, _, window, cx| {
                        this.kept = kept;
                        (this.found, this.searching) = (None, None);
                        this.query
                            .update(cx, |query, cx| query.set_value("", window, cx));
                        this.settle(cx);
                    }))
                })
        });
        v_flex()
            .flex_none()
            .w(px(LIST))
            .h_full()
            .gap(px(8.))
            .child(h_flex().child(ui::segs(cx).children(tabs)))
            .child(ui::search_field(&self.query, cx))
            .child(
                v_flex()
                    .id("mem-items")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(1.))
                    .children(rows),
            )
    }

    fn render_note(&self, view: &MemBook, off: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let look = Look::of(cx);
        let (name, note) = self.note.as_ref()?;
        if *name != self.on {
            return None;
        }
        let said = |text: SharedString, color: Hsla| {
            div()
                .p(px(20.))
                .whitespace_normal()
                .text_size(ui::text_px(13.))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let mut note = match note {
            Ok(note) => memory::note(note, self.book.as_ref(), clock()),
            Err(why) => return Some(said(why.clone(), look.danger)),
        };
        let other = (note.others.iter())
            .find(|other| self.other.as_ref() == Some(&other.id))
            .cloned();
        let replaced = match (&other, note.others.first()) {
            (Some(other), _) => {
                let take = (self.on.clone(), other.id.clone());
                let drop = take.clone();
                let buttons = [
                    prefs::button("mem-other-take", tr("恢复此版本"))
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.settle_other(take.clone(), true, window, cx)
                        })),
                    prefs::button("mem-other-drop", tr("删除"))
                        .disabled(off)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.drop_other(drop.clone(), window, cx)
                        })),
                    prefs::button("mem-other-back", tr("返回当前版本")).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.other = None;
                            cx.notify();
                        },
                    )),
                ];
                let buttons = buttons.into_iter().skip(if view.edit { 0 } else { 1 });
                let icon = ui::icon(IconName::Info).text_color(look.warning);
                Some(self.strip("mem-other", icon, &other.title, buttons, cx))
            }
            (None, Some(first)) => {
                let id = first.id.clone();
                let see = prefs::button("mem-other-see", tr("查看")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.other = Some(id.clone());
                        cx.notify();
                    },
                ));
                let icon = ui::icon(IconName::TriangleAlert).text_color(look.warning);
                Some(self.strip("mem-replaced", icon, &note.replaced, Some(see), cx))
            }
            (None, None) => None,
        };
        let replaced = replaced.map(|strip| strip.mt(px(12.)));
        let item = self.item()?;
        let shown = self.shown(view);
        let host = (shown.as_ref()).filter(|item| !item.host.is_empty());
        let host = host.map(|item| {
            let tip =
                |window: &mut Window, cx: &mut App| ui::tip(tr("写入此记忆的主机"), window, cx);
            div()
                .id("mem-note-host")
                .test_support()
                .aria_label(item.host.clone())
                .tooltip(tip)
                .child(item.host.clone())
        });
        let meta = lay::meta(look)
            .child(note.kind.clone())
            .child(by(&note.by))
            .children(host)
            .child(note.when.clone())
            .child(
                div()
                    .font_family(fr_ui::fonts::mono())
                    .child(note.file.clone()),
            )
            .children(self.fors(view, item, off, cx));
        let tied = (!note.tied.is_empty()).then(|| {
            let (name, to) = (note.name.clone(), note.tie_to.clone());
            let keep = prefs::button("mem-tie", note.tie.clone())
                .disabled(off)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.keep_to(&name, &to, window, cx)),
                );
            let icon = ui::icon(IconName::Info).text_color(look.muted);
            let keep = view.edit.then_some(keep);
            (self.strip("mem-tied", icon, &note.tied, keep, cx)).mt(px(12.))
        });
        let acts = (other.is_none()).then(|| self.acts(&note, item, view.edit, off, cx));
        let tied = tied.filter(|_| other.is_none());
        if let Some(other) = other {
            (note.about, note.quote, note.text) = (other.about, other.quote, other.text);
        }
        let quote = (!note.quote.is_empty()).then(|| {
            v_flex()
                .flex_none()
                .mt(px(16.))
                .pl(px(12.))
                .gap(px(2.))
                .border_l_2()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted)
                        .child(tr("原话")),
                )
                .child(
                    div()
                        .id("mem-quote")
                        .test_support()
                        .aria_label(note.quote.clone())
                        .whitespace_normal()
                        .text_size(ui::text_px(13.))
                        .line_height(px(20.))
                        .child(note.quote.clone()),
                )
        });
        let pane = cx.entity().downgrade();
        let at = self.other.as_deref().unwrap_or_default();
        let id = SharedString::from(format!("mem-text-{name}{at}"));
        let face = StyleRefinement::default().card_face(cx);
        let body = fr_ui::code_copy::code_blocks(TextView::markdown(id, note.text.clone()), face)
            .selectable(true)
            .w_full()
            .text_size(ui::text_px(13.5))
            .line_height(relative(1.65))
            .on_link_click(move |url, _, window, cx| {
                pane.update(cx, |pane, cx| pane.follow_link(url, window, cx))
                    .ok();
            });
        Some(
            lay::info("mem-note")
                .child(lay::title("mem-note-about", note.about.clone()))
                .child(meta)
                .children(acts)
                .children(replaced)
                .children(tied)
                .children(quote)
                .child(div().flex_none().mt(px(16.)).child(body))
                .into_any_element(),
        )
    }

    /// 看着的那一条，写给人看的。
    fn shown(&self, view: &MemBook) -> Option<MemItem> {
        let mut all = view.lives.iter().chain(&view.keeps);
        all.find_map(|group| group.items.iter().find(|one| one.name == self.on).cloned())
    }

    /// 「适用主机」：项目在几台主机上才有。
    fn fors(&self, view: &MemBook, item: &Item, off: bool, cx: &mut Context<Self>) -> Option<Div> {
        let now = view.fors.iter().find(|one| one.machine == item.only)?;
        let (pane, name, fors) = (
            cx.entity().downgrade(),
            item.name.clone(),
            view.fors.clone(),
        );
        let only = item.only.clone();
        let pick = ui::field_button(Button::new("mem-fors"), cx)
            .xsmall()
            .label(now.label.clone())
            .dropdown_caret(true)
            .disabled(off || !view.edit)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                fors.iter().enumerate().fold(menu, |menu, (at, one)| {
                    let (pane, name, to) = (pane.clone(), name.clone(), one.machine.clone());
                    let label = SharedString::from(one.label.clone());
                    let item = PopupMenuItem::element(move |_, _| {
                        div()
                            .id(("mem-for", at))
                            .test_support()
                            .child(label.clone())
                    });
                    menu.item(
                        item.checked(one.machine == only)
                            .on_click(move |_, window, cx| {
                                pane.update(cx, |pane, cx| pane.keep_to(&name, &to, window, cx))
                                    .ok();
                            }),
                    )
                })
            });
        Some(h_flex().gap(px(6.)).child(tr("适用主机")).child(pick))
    }

    /// 哪几台主机的哪个目录在用这一份。
    fn seats(&self, view: &MemBook, off: bool, cx: &mut Context<Self>) -> Option<Div> {
        let look = Look::of(cx);
        if view.seats.is_empty() {
            return None;
        }
        let seats = view.seats.iter().enumerate().map(|(at, seat)| {
            let (tip, live) = (SharedString::from(seat.dir.clone()), seat.live);
            h_flex()
                .id(("mem-seat", at))
                .test_support()
                .aria_label(format!("{} {}", seat.host, seat.dir))
                .flex_none()
                .max_w(px(360.))
                .h(px(28.))
                .px(px(10.))
                .gap(px(7.))
                .rounded(px(8.))
                .bg(look.chip)
                .text_size(ui::text_px(12.5))
                .when(!live, |seat| seat.opacity(0.6))
                .tooltip(move |window, cx| match live {
                    true => ui::tip(tip.clone(), window, cx),
                    false => ui::tip(format!("{tip}\n{}", tr("未连接")), window, cx),
                })
                .child(div().flex_none().child(seat.host.clone()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_start()
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted)
                        .child(seat.dir.clone()),
                )
        });
        let share = prefs::button("mem-seats-share", tr("与其他项目共用…"))
            .flex_none()
            .disabled(off)
            .on_click(cx.listener(|this, _, window, cx| {
                dialogs::share(this.host.clone(), &this.key(), window, cx)
            }));
        Some(
            h_flex()
                .flex_none()
                .w_full()
                .flex_wrap()
                .gap(px(8.))
                .children(seats)
                .when(view.edit, |line| line.child(share)),
        )
    }

    /// 正文里的链接：指着别的记忆的在这里看，网址打开。
    fn follow_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = url.trim_start_matches("./").trim_end_matches(".md");
        let items = self.book.iter().flat_map(|book| &book.items);
        if items.into_iter().any(|item| item.name == name) {
            return self.go(name, window, cx);
        }
        if url.starts_with("https://") || url.starts_with("http://") {
            fr_ui::plugin_work::open_url(&self.host.app, &self.host.key, url, window, cx);
        }
    }

    fn acts(
        &self,
        note: &MemNote,
        item: &Item,
        edit: bool,
        off: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let button = |id: &'static str, label: &'static str, act: Act, cx: &mut Context<Self>| {
            prefs::button(id, label).disabled(off).on_click(cx.listener(
                move |this, _, window, cx| {
                    let name = this.on.clone();
                    this.act(&name, act, window, cx)
                },
            ))
        };
        let about = note.about.clone();
        let remove = prefs::button("mem-remove", tr("删除"))
            .disabled(off)
            .on_click(cx.listener(move |this, _, window, cx| this.remove(&about, window, cx)));
        let archive = match item.archived {
            true => button("mem-archive", trc("记忆", "取消归档"), Act::Restore, cx),
            false => button("mem-archive", tr("归档"), Act::Archive, cx),
        };
        let change = prefs::button("mem-edit", tr("编辑"))
            .disabled(off)
            .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx)));
        lay::acts()
            .when(edit, |acts| acts.child(change).child(archive))
            .child(remove)
            // 归档的不进索引，置顶没有用
            .when(edit && !item.archived, |acts| {
                acts.child(self.note_menu(item, off, cx))
            })
    }

    /// 一条的「⋯」。
    fn note_menu(
        &self,
        item: &Item,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let pane = cx.entity().downgrade();
        let (pinned, name) = (item.pinned, item.name.clone());
        let menu = lay::more("mem-note-more").disabled(off);
        menu.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let entry = |id: &'static str, label: &'static str, act: Act| {
                let (pane, name) = (pane.clone(), name.clone());
                PopupMenuItem::element(move |_, _| div().id(id).test_support().child(label))
                    .on_click(move |_, window, cx| {
                        pane.update(cx, |pane, cx| pane.act(&name, act, window, cx))
                            .ok();
                    })
            };
            let pin = match pinned {
                true => entry("mem-pin", tr("取消置顶"), Act::Unpin),
                false => entry("mem-pin", tr("置顶"), Act::Pin),
            };
            menu.min_w(px(160.)).item(pin)
        })
    }
}

/// 谁写的：程序带图标。
fn by(by: &MemBy) -> Div {
    let logo = (!by.logo.is_empty()).then(|| fr_ui::logo::logo(by.logo.clone(), None, 13.));
    h_flex()
        .min_w_0()
        .gap(px(5.))
        .children(logo)
        .child(div().min_w_0().truncate().child(by.text.clone()))
}

/// 页头、对话框里的「⋯」。
pub(super) fn more(pane: &Entity<Pane>, view: &MemBook, off: bool) -> impl IntoElement + use<> {
    let (pane, view) = (pane.downgrade(), view.clone());
    Button::new("mem-more")
        .ghost()
        .small()
        .size(px(30.))
        .rounded(px(8.))
        .icon(ui::icon(IconName::Ellipsis))
        .tooltip(tr("更多"))
        .disabled(off)
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            type Act = fn(&mut Pane, &mut Window, &mut Context<Pane>);
            let item = |id: &'static str, label: String, act: Act| {
                let (pane, label) = (pane.clone(), SharedString::from(label));
                PopupMenuItem::element(move |_, _| div().id(id).test_support().child(label.clone()))
                    .on_click(move |_, window, cx| {
                        pane.update(cx, |pane, cx| act(pane, window, cx)).ok();
                    })
            };
            let result = item(
                "mem-result",
                tr("上次整理的结果").into(),
                |pane, window, cx| dialogs::result(pane.host.clone(), &pane.key(), window, cx),
            );
            let import = item("mem-import", view.fresh.clone(), |pane, window, cx| {
                let ask = At::Key(pane.key()).ask("", "");
                pane.host.clone().send(method::IMPORT, ask, window, cx)
            });
            let files = item(
                "mem-files",
                tr("在文件页中打开").into(),
                |pane, window, cx| {
                    let dir = pane.book.as_ref().map(|book| book.files.clone());
                    // 在对话框里点的：先关上，不挡着文件页
                    window.close_all_dialogs(cx);
                    if let Some(dir) = dir {
                        pane.host.open_files(&dir, cx)
                    }
                },
            );
            let menu = menu
                .min_w(px(180.))
                .when(view.tidied, |menu| menu.item(result))
                .when(!view.fresh.is_empty(), |menu| menu.item(import))
                .when(!view.files.is_empty(), |menu| menu.item(files));
            let host = pane.read_with(cx, |pane, _| pane.host.clone());
            match host {
                Ok(host) if view.project.on => project_items(&host, &view.project.key)
                    .into_iter()
                    .fold(menu.separator(), PopupMenu::item),
                _ => menu,
            }
        })
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let off = !self.host.live(cx);
        let body = v_flex().size_full().gap(px(8.));
        let Some(view) = self.view() else {
            let text: SharedString = match &self.error {
                Some(why) => why.clone(),
                None if off => tr("主机未连接").into(),
                None => tr("正在读取…").into(),
            };
            return body.child(lay::nt(text, look));
        };
        let failed = (self.error.clone()).map(|why| lay::nt(why, look).text_color(look.danger));
        let seats = self.seats(&view, off, cx);
        let strips = self.strips(&view, off, cx);
        let list = self.render_items(&view, cx);
        let note = self.render_note(&view, off, cx);
        body.children(failed)
            .children(seats)
            .children(strips)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_stretch()
                    .gap(px(14.))
                    .child(list)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .rounded(px(14.))
                            .sheet_face(cx)
                            .overflow_hidden()
                            .children(note),
                    ),
            )
    }
}
