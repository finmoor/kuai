//! 记忆的几个对话框：开启（用在哪些项目、导不导入 Claude Code 已有的）、关闭、选项目、与其他项目共用、整理、整理结果、
//! 新建和编辑一条，会话右侧栏点开的整个项目（[`from_session`]）。

use std::collections::BTreeSet;

use fr_core::memory::{Ask, Book, Note, Peers, Pick, Place, Scope, Take, Tidied, Tidy, Undo};
use fr_core::tf;
use fr_front::memory::{MemDraft, MemNote, MemOn, MemPeers, MemStep, MemWay};
use fr_front::pick::LOOSE;
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::machines::own_entry;
use fr_ui::repo_pick::{self, RepoEvent, RepoGive, RepoPick};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::TextareaState;

use super::*;
use crate::mcp_page::rolling;
use crate::plugin_view::diff_file;
use crate::ways::ways;

/// 出了什么错，写在对话框里。
fn bad_line(why: &Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    why.clone().map(|why| {
        div()
            .id("mem-bad")
            .test_support()
            .aria_label(why.clone())
            .whitespace_normal()
            .text_size(ui::text_px(13.))
            .text_color(cx.theme().danger)
            .child(why)
    })
}

fn small(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .whitespace_normal()
        .text_size(ui::text_px(13.))
        .line_height(px(20.))
        .text_color(color)
        .child(text.into())
}

/// 几种办法，画成单选的。
fn listed(list: &[MemWay]) -> Vec<(String, String, String)> {
    (list.iter())
        .map(|one| (one.code.clone(), one.title.clone(), one.note.clone()))
        .collect()
}

/// 一个对话框：「取消」和一个主按钮。`now` 是在不在等主机。
fn framed<V: Render>(
    form: Entity<V>,
    (title, wide): (String, f32),
    label: &'static str,
    now: fn(&V, &App) -> (Filling, bool),
    go: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut App,
) {
    let leave = {
        let form = form.clone();
        Leave::new(move |cx| now(form.read(cx), cx).0)
    };
    let title = SharedString::from(title);
    let room = window.viewport_size().height;
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (filling, ready) = now(form.read(cx), cx);
        let (click, enter) = (form.clone(), form.clone());
        leave
            .on(dialog, cx)
            .title(title.clone())
            .w(px(wide))
            .on_ok(move |_, window, cx| {
                enter.update(cx, |form, cx| go(form, window, cx));
                false
            })
            .child(rolling("mem-dialog", room, form.clone()))
            .footer(
                DialogFooter::new().child(leave.button("cancel", cx)).child(
                    Button::new("ok")
                        .primary()
                        .label(label)
                        .loading(filling.saving)
                        .disabled(filling.saving || !ready)
                        .on_click(move |_, window, cx| {
                            click.update(cx, |form, cx| go(form, window, cx))
                        }),
                ),
            )
    });
}

// ---------- 开启、关闭 ----------

struct TurnOn {
    host: Host,
    view: MemOn,
    /// 使用范围的编号
    range: String,
    import: bool,
    waiting: bool,
    bad: Option<SharedString>,
}

/// 开总开关。
pub(super) fn turn_on(host: Host, shelf: Shelf, window: &mut Window, cx: &mut App) {
    let view = memory::turning_on(&shelf);
    let (title, action) = (view.title.clone(), tr("开启"));
    let form = cx.new(|_| TurnOn {
        host,
        range: (view.ranges.first()).map_or(String::new(), |way| way.code.clone()),
        import: !view.import.is_empty(),
        view,
        waiting: false,
        bad: None,
    });
    let now = |form: &TurnOn, _: &App| {
        let filling = Filling {
            changed: false,
            saving: form.waiting,
        };
        (filling, true)
    };
    framed(form, (title, 480.), action, now, TurnOn::send, window, cx);
}

impl TurnOn {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let take = match self.import {
            true => Take::Copy,
            false => Take::None,
        };
        let params = json!({ "on": true, "range": self.range, "take": take });
        let ask = self.host.call::<Shelf>(method::SWITCH, params, cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(shelf) => {
                    window.close_dialog(cx);
                    // 接着选项目
                    if shelf.range == Range::Picked {
                        names(form.host.clone(), window, cx);
                    }
                }
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }
}

impl Render for TurnOn {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let view = &self.view;
        let pick = |form: &mut TurnOn, code| form.range = code;
        let ranges = ways("mem-on-range", listed(&view.ranges), &self.range, pick, cx);
        let import = (!view.import.is_empty()).then(|| {
            let note = match self.import {
                true => view.import_on.clone(),
                false => view.import_off.clone(),
            };
            v_flex()
                .gap(px(3.))
                .child(
                    Checkbox::new("mem-take")
                        .label(view.import.clone())
                        .checked(self.import)
                        .on_click(cx.listener(|form, on: &bool, _, cx| {
                            form.import = *on;
                            cx.notify();
                        })),
                )
                .child(
                    small(note, look.muted)
                        .pl(px(24.))
                        .text_size(ui::text_px(12.)),
                )
        });
        v_flex()
            .w_full()
            .gap(px(14.))
            .child(small(view.lead.clone(), look.muted))
            .child(ranges)
            .children(import)
            .children(bad_line(&self.bad, cx))
    }
}

pub(super) fn turn_off(host: Host, window: &mut Window, cx: &mut App) {
    let ask = memory::turning_off();
    let run = move |window: &mut Window, cx: &mut App| {
        host.send(method::SWITCH, json!({ "on": false }), window, cx)
    };
    ui::confirm_in(ask.title, ask.body, ask.action, false, window, cx, run);
}

/// 右侧栏、一个项目的页面上点的：总开关关着的开它，开着的用上这个项目。
pub(crate) fn put_to_use(host: Host, book: &Book, window: &mut Window, cx: &mut App) {
    if !book.main {
        let ask = host.call::<Shelf>(method::LIST, json!({}), cx);
        return then(ask, window, cx, move |shelf, window, cx| {
            turn_on(host, shelf, window, cx)
        });
    }
    let ask = json!({ "key": book.place.key, "dir": book.place.dir, "used": true });
    let ask = host.call::<Value>(method::SWITCH, ask, cx);
    then(ask, window, cx, |_, window, cx| {
        let said = tr("已在此项目中使用，重启会话后生效");
        window.push_notification(ui::done_note(said), cx)
    });
}

/// 等主机回了接着做 `go`；没成的弹出原因。
fn then<T: 'static>(
    ask: impl Future<Output = Result<T, ApiError>> + 'static,
    window: &mut Window,
    cx: &mut App,
    go: impl FnOnce(T, &mut Window, &mut App) + 'static,
) {
    window
        .spawn(cx, async move |cx| {
            let got = ask.await;
            cx.update(|window, cx| match got {
                Ok(got) => go(got, window, cx),
                Err(err) => window.push_notification(fr_ui::failure::from_text(&err.message), cx),
            })
            .ok();
        })
        .detach();
}

// ---------- 使用范围的名单 ----------

/// 选着的几个，勾了就存。
struct Listing {
    host: Host,
    shelf: Shelf,
    /// 一次一次存
    order: Rc<Mutex<()>>,
    _heard: Subscription,
}

/// 排除哪些项目，或者选哪些：各台上的一起列。
pub(super) fn names(host: Host, window: &mut Window, cx: &mut App) {
    let ask = host.call::<Shelf>(method::LIST, on(EVERY), cx);
    then(ask, window, cx, move |shelf, window, cx| {
        pick_names(host, shelf, window, cx)
    });
}

fn pick_names(host: Host, shelf: Shelf, window: &mut Window, cx: &mut App) {
    let title = match shelf.range {
        Range::All => tr("排除项目"),
        Range::Picked => tr("选择项目"),
    };
    let pick = cx.new(|cx| RepoPick::new("mem-projects", window, cx));
    let list = cx.new(|cx| Listing {
        host,
        shelf,
        order: Rc::default(),
        _heard: cx.subscribe_in(&pick, window, |this: &mut Listing, _, event, window, cx| {
            if let RepoEvent::Set(list) = event {
                this.set(list.clone(), window, cx);
            }
        }),
    });
    let give = move |cx: &mut App| list.read(cx).give(cx);
    RepoPick::dialog(&pick, title, give, window, cx);
}

impl Listing {
    fn give(&self, cx: &App) -> RepoGive {
        let (app, key) = (self.host.app.read(cx), &self.host.key);
        let windows = app.machine(key).is_some_and(|own| own.windows);
        let spaces = |dir: &str| match dir.is_empty() {
            true => Vec::new(),
            false => repo_pick::spaces_of(app, key, &own_entry(key, windows, dir)),
        };
        RepoGive {
            items: memory::choices(&self.shelf, spaces),
            named: match memory::hosts(&self.shelf) {
                hosts if hosts.is_empty() => repo_pick::spaces(app, key),
                hosts => hosts,
            },
            chosen: memory::chosen(&self.shelf),
            ..RepoGive::default()
        }
    }

    fn set(&mut self, list: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.shelf.clone();
        relist(&mut self.shelf, list.clone());
        cx.notify();
        let ask = json!({ "list": list });
        let ask = self.host.call::<Value>(method::SWITCH, ask, cx);
        let order = self.order.clone();
        let ask = async move {
            let _one = order.lock().await;
            ask.await
        };
        cx.spawn_in(window, async move |this, cx| {
            let Err(err) = ask.await else { return };
            this.update_in(cx, |this, window, cx| {
                // 没存上：勾回原来的样子
                this.shelf = before;
                window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

// ---------- 与其他项目共用 ----------

struct ShareForm {
    host: Host,
    peers: Peers,
    view: MemPeers,
    on: Vec<String>,
    pick: Entity<RepoPick>,
    waiting: bool,
    bad: Option<SharedString>,
    _heard: Subscription,
}

/// 项目 `key` 和几台主机上的哪些项目共用一份：选好才存。
pub(super) fn share(host: Host, key: &str, window: &mut Window, cx: &mut App) {
    let ask = Ask {
        key: key.to_string(),
        ..Ask::default()
    };
    let ask = host.call::<Peers>(method::PEERS, json!(ask), cx);
    then(ask, window, cx, move |peers, window, cx| {
        let view = memory::peers(&peers);
        let title = view.title.clone();
        let form = cx.new(|cx| {
            let pick = cx.new(|cx| RepoPick::new("mem-peers", window, cx).tall());
            let _heard = cx.subscribe(&pick, |form: &mut ShareForm, _, event, cx| {
                if let RepoEvent::Set(on) = event {
                    form.on = on.clone();
                    cx.notify();
                }
            });
            ShareForm {
                host,
                peers,
                on: view.on.clone(),
                view,
                pick,
                waiting: false,
                bad: None,
                _heard,
            }
        });
        let now = |form: &ShareForm, _: &App| {
            let filling = Filling {
                changed: form.changed(),
                saving: form.waiting,
            };
            (filling, form.changed())
        };
        let label = tr("保存");
        framed(form, (title, 500.), label, now, ShareForm::send, window, cx);
    });
}

impl ShareForm {
    fn changed(&self) -> bool {
        let was = &self.view.on;
        was.len() != self.on.len() || was.iter().any(|one| !self.on.contains(one))
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting || !self.changed() {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let ask = json!(memory::share(&self.peers, &self.on));
        let ask = self.host.call::<Value>(method::SHARE, ask, cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(_) => window.close_dialog(cx),
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }
}

impl Render for ShareForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let body = v_flex().w_full().gap(px(12.));
        if self.view.items.is_empty() {
            return body.child(small(tr("没有其他项目"), look.muted));
        }
        // 「全部」由部件自己加
        let hosts = self.view.groups.iter();
        let hosts = hosts.filter(|one| !one.key.is_empty() && one.key != LOOSE);
        let give = RepoGive {
            items: self.view.items.clone(),
            named: hosts
                .map(|one| (one.key.clone(), one.name.clone()))
                .collect(),
            chosen: self.on.clone(),
            ..RepoGive::default()
        };
        self.pick.update(cx, |pick, _| pick.give(give));
        let said = memory::sharing(&self.peers, &self.on);
        let said = div()
            .id("mem-sharing")
            .test_support()
            .aria_label(said.clone())
            .child(small(said, look.muted));
        body.child(self.pick.clone())
            .child(said)
            .children(bad_line(&self.bad, cx))
    }
}

// ---------- 整理 ----------

struct TidyForm {
    host: Host,
    place: Place,
    /// 从哪个会话点开的：编号、标题
    session: Option<(String, String)>,
    scope: String,
    writer: Entity<Writer>,
    waiting: bool,
    bad: Option<SharedString>,
}

pub(super) fn tidy(
    host: Host,
    place: Place,
    session: Option<(String, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let writer = {
        let host = host.clone();
        cx.new(|cx| {
            Writer::new(
                ("mem-tidy-writer", "mem-tidy-model"),
                host,
                None,
                window,
                cx,
            )
        })
    };
    let title = session.as_ref().map(|(_, title)| title.as_str());
    let view = memory::tidying(&place, title, clock());
    let scope = (view.scopes.first()).map_or(String::new(), |way| way.code.clone());
    let form = cx.new(|_| TidyForm {
        host,
        place,
        session,
        scope,
        writer,
        waiting: false,
        bad: None,
    });
    let now = |form: &TidyForm, _: &App| {
        let filling = Filling {
            changed: false,
            saving: form.waiting,
        };
        (filling, true)
    };
    framed(
        form,
        (view.title, 480.),
        trc("记忆", "开始整理"),
        now,
        TidyForm::send,
        window,
        cx,
    );
}

impl TidyForm {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let scope = match (self.scope.as_str(), &self.session) {
            ("session", Some((term, _))) => Scope::Session(term.clone()),
            ("new", _) => Scope::New,
            _ => Scope::Own,
        };
        let ask = Tidy {
            key: self.place.key.clone(),
            scope,
            ..Tidy::default()
        };
        let ask = self.host.call::<Shelf>(method::TIDY, json!(ask), cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(_) => window.close_dialog(cx),
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }
}

impl Render for TidyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let title = self.session.as_ref().map(|(_, title)| title.as_str());
        let view = memory::tidying(&self.place, title, clock());
        let pick = |form: &mut TidyForm, code| form.scope = code;
        v_flex()
            .w_full()
            .gap(px(16.))
            .child(ways(
                "mem-scope",
                listed(&view.scopes),
                &self.scope,
                pick,
                cx,
            ))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(small(tr("使用的模型"), look.muted).flex_none())
                    .child(self.writer.clone()),
            )
            .children(bad_line(&self.bad, cx))
    }
}

// ---------- 整理结果 ----------

struct TidiedView {
    host: Host,
    key: String,
    got: Option<Result<Tidied, SharedString>>,
    /// 点开看着前后对比的
    open: BTreeSet<u32>,
    waiting: bool,
    bad: Option<SharedString>,
}

pub(super) fn result(host: Host, key: &str, window: &mut Window, cx: &mut App) {
    let ask = pane::At::Key(key.to_string()).ask("", "");
    let ask = host.call::<Tidied>(method::TIDIED, ask, cx);
    let form = cx.new(|cx| {
        cx.spawn(async move |this: WeakEntity<TidiedView>, cx| {
            let got = ask.await.map_err(|err| err.message.into());
            this.update(cx, |this, cx| {
                this.got = Some(got);
                cx.notify();
            })
            .ok();
        })
        .detach();
        TidiedView {
            host,
            key: key.to_string(),
            got: None,
            open: BTreeSet::new(),
            waiting: false,
            bad: None,
        }
    });
    let room = window.viewport_size().height;
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let all = form.clone();
        let (undo, waiting) = {
            let form = form.read(cx);
            let made = form.got.as_ref().and_then(|got| got.as_ref().ok());
            let undo = made.is_some_and(|made| memory::tidied(made).undo);
            (undo, form.waiting)
        };
        dialog
            .title(tr("整理结果"))
            .w(px(680.))
            .child(rolling("mem-tidied", room, form.clone()))
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("mem-undo-all")
                            .ghost()
                            .label(tr("全部撤销"))
                            .disabled(!undo || waiting)
                            .on_click(move |_, window, cx| {
                                all.update(cx, |form, cx| form.undo(Vec::new(), false, window, cx))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("mem-tidied-done")
                            .primary()
                            .label(tr("完成"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

impl TidiedView {
    /// 撤销做了的，采用等着的；`steps` 空着是全部。
    fn undo(
        &mut self,
        steps: Vec<usize>,
        accept: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waiting {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let ask = Undo {
            key: self.key.clone(),
            steps,
            accept,
        };
        let ask = self.host.call::<Tidied>(method::UNDO, json!(ask), cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, _, cx| {
            form.waiting = false;
            match got {
                Ok(made) => form.got = Some(Ok(made)),
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }

    fn step_row(&self, step: &MemStep, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let (key, at) = (step.at, step.at as usize);
        let open = self.open.contains(&key);
        let tag = div()
            .flex_none()
            .mt(px(1.))
            .px(px(7.))
            .rounded(px(6.))
            .bg(look.chip)
            .text_size(ui::text_px(12.))
            .text_color(look.muted)
            .child(step.tag.clone());
        let words = v_flex()
            .id(("mem-step-open", at))
            .test_support()
            .aria_label(step.about.clone())
            .aria_expanded(open)
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.open.remove(&key) {
                    this.open.insert(key);
                }
                cx.notify();
            }))
            .child(
                div()
                    .whitespace_normal()
                    .text_size(ui::text_px(13.))
                    .line_height(px(20.))
                    .child(step.about.clone()),
            )
            .children((!step.was.is_empty()).then(|| {
                small(step.was.clone(), look.muted)
                    .text_size(ui::text_px(12.))
                    .line_through()
            }))
            .children(
                (!step.why.is_empty())
                    .then(|| small(step.why.clone(), look.muted).text_size(ui::text_px(12.))),
            );
        let state = (!step.state.is_empty()).then(|| {
            lay::cell(look)
                .id(("mem-step-state", at))
                .test_support()
                .aria_label(step.state.clone())
                .child(step.state.clone())
        });
        let act = |id: &'static str, label: &'static str, accept: bool, cx: &mut Context<Self>| {
            prefs::button((id, at), label)
                .flex_none()
                .disabled(self.waiting)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.undo(vec![at], accept, window, cx)),
                )
        };
        let undo = step.undo.then(|| act("mem-undo", tr("撤销"), false, cx));
        let accept = (step.accept).then(|| act("mem-accept", tr("采用"), true, cx));
        let mark = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        v_flex()
            .w_full()
            .gap(px(8.))
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        ui::icon(mark)
                            .size(px(14.))
                            .mt(px(3.))
                            .flex_none()
                            .text_color(look.muted),
                    )
                    .child(tag)
                    .child(words)
                    .children(state)
                    .children(undo)
                    .children(accept),
            )
            .when(open, |row| {
                let key = format!("mem-diff-{at}");
                row.child(
                    div()
                        .id(("mem-step-diff", at))
                        .test_support()
                        .aria_label(format!("+{} −{}", step.view.added, step.view.removed))
                        .pl(px(24.))
                        .child(diff_file(&key, &step.view, cx)),
                )
            })
    }
}

impl Render for TidiedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let body = v_flex().w_full().gap(px(14.));
        let made = match &self.got {
            None => return body.child(small(tr("正在读取…"), look.muted)),
            Some(Err(why)) => return body.child(small(why.clone(), look.danger)),
            Some(Ok(made)) => memory::tidied(made),
        };
        let line = div()
            .id("mem-tidied-line")
            .test_support()
            .aria_label(made.line.clone())
            .child(small(made.line.clone(), look.fg));
        let left = (!made.left.is_empty()).then(|| small(made.left.clone(), look.muted));
        let steps: Vec<Div> = (made.steps.iter())
            .map(|step| self.step_row(step, cx))
            .collect();
        body.child(v_flex().gap(px(2.)).child(line).children(left))
            .children(bad_line(&self.bad, cx))
            .children(steps)
    }
}

// ---------- 新建、编辑 ----------

struct Form {
    host: Host,
    key: String,
    /// 打开时的样子
    first: MemDraft,
    about: Entity<InputState>,
    code: String,
    text: Entity<TextareaState>,
    saving: bool,
    /// 存的时候主机上的已经变了
    clash: bool,
    bad: Option<SharedString>,
    /// 存好了看它
    pane: Entity<Pane>,
    focused: bool,
    _heard: [Subscription; 2],
}

/// 编辑 `note`；没有是新建。
pub(super) fn edit(
    host: Host,
    key: String,
    note: Option<MemNote>,
    pane: Entity<Pane>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match note {
        Some(_) => tr("编辑记忆"),
        None => tr("新建记忆"),
    };
    let first = match note {
        Some(note) => draft_of(note),
        None => MemDraft {
            code: "project".into(),
            ..MemDraft::default()
        },
    };
    let form = cx.new(|cx| Form::new(host, key, first, pane, window, cx));
    let now = |form: &Form, cx: &App| {
        let draft = form.draft(cx);
        let filling = Filling {
            changed: draft != form.first,
            saving: form.saving,
        };
        (filling, filling.changed && memory::ready(&draft))
    };
    framed(
        form,
        (title.to_string(), 640.),
        tr("保存"),
        now,
        |form, window, cx| form.save(None, window, cx),
        window,
        cx,
    );
}

fn draft_of(note: MemNote) -> MemDraft {
    MemDraft {
        name: note.name,
        rev: note.rev,
        about: note.about,
        code: note.code,
        text: note.text,
    }
}

impl Form {
    fn new(
        host: Host,
        key: String,
        first: MemDraft,
        pane: Entity<Pane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let about = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("一句话，显示在索引中"))
                .default_value(first.about.clone())
        });
        let text = cx.new(|cx| {
            let mut text = TextareaState::new(window, cx);
            text.set_value(first.text.clone(), window, cx);
            text
        });
        // 框里的字和给的可能不完全一样（换行）：照框里的记
        let first = MemDraft {
            text: text.read(cx).value().to_string(),
            ..first
        };
        let heard = [
            cx.subscribe(&about, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self {
            host,
            key,
            code: first.code.clone(),
            first,
            about,
            text,
            saving: false,
            clash: false,
            bad: None,
            pane,
            focused: false,
            _heard: heard,
        }
    }

    fn draft(&self, cx: &App) -> MemDraft {
        MemDraft {
            about: self.about.read(cx).value().to_string(),
            code: self.code.clone(),
            text: self.text.read(cx).value().to_string(),
            ..self.first.clone()
        }
    }

    /// `rev`：盖掉哪一版；None 是打开时的那一版。
    fn save(&mut self, rev: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let mut draft = self.draft(cx);
        if self.saving || !memory::ready(&draft) || draft == self.first {
            return;
        }
        if let Some(rev) = rev {
            draft.rev = rev;
        }
        (self.saving, self.bad, self.clash) = (true, None, false);
        cx.notify();
        let params = json!(memory::save(&self.key, &draft));
        let ask = self.host.call::<Note>(method::SAVE, params, cx);
        let changed = Rc::new(std::cell::Cell::new(false));
        let clash = changed.clone();
        let ask = async move {
            ask.await.map_err(|err| {
                clash.set(err.code == ErrorCode::Conflict);
                err.message
            })
        };
        leave::wait(ask, window, cx, move |form, got, window, cx| {
            form.saving = false;
            match got {
                Ok(note) => {
                    window.close_dialog(cx);
                    form.pane.update(cx, |pane, cx| {
                        pane.go(&note.name, window, cx);
                        pane.load(cx);
                    });
                }
                Err(why) => {
                    form.clash = changed.get() && !form.first.name.is_empty();
                    form.bad = Some(why.into());
                }
            }
            cx.notify();
        });
    }

    /// 主机上的变了：换成现在的（不要写着的），或者把写着的盖上去。
    fn again(&mut self, over: bool, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.saving, true) {
            return;
        }
        self.bad = None;
        cx.notify();
        let pick = Pick {
            key: self.key.clone(),
            name: self.first.name.clone(),
        };
        let ask = self.host.call::<Note>(method::READ, json!(pick), cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, move |form, got, window, cx| {
            form.saving = false;
            let note = match got {
                Ok(note) => note,
                Err(why) => {
                    form.bad = Some(why.into());
                    return cx.notify();
                }
            };
            if over {
                return form.save(Some(note.rev()), window, cx);
            }
            let first = draft_of(memory::note(&note.into(), None, clock()));
            form.about.update(cx, |about, cx| {
                about.set_value(first.about.clone(), window, cx)
            });
            form.text.update(cx, |text, cx| {
                text.set_value(first.text.clone(), window, cx)
            });
            form.code = first.code.clone();
            form.first = MemDraft {
                text: form.text.read(cx).value().to_string(),
                ..first
            };
            (form.clash, form.bad) = (false, None);
            cx.notify();
        });
    }
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !std::mem::replace(&mut self.focused, true) {
            self.about.update(cx, |about, cx| about.focus(window, cx));
        }
        let kinds = memory::kinds();
        let now = (kinds.iter().find(|one| one.code == self.code))
            .map_or(String::new(), |one| one.label.clone());
        let form = cx.entity().downgrade();
        let code = self.code.clone();
        let kind = ui::field_button(Button::new("mem-kind"), cx)
            .label(now)
            .dropdown_caret(true)
            .disabled(self.saving)
            .dropdown_menu(move |menu, _, _| {
                kinds.iter().fold(menu, |menu, one| {
                    let (form, code, on) = (form.clone(), one.code.clone(), one.code == code);
                    menu.item(PopupMenuItem::new(one.label.clone()).checked(on).on_click(
                        move |_, _, cx| {
                            form.update(cx, |form, cx| {
                                form.code = code.clone();
                                cx.notify();
                            })
                            .ok();
                        },
                    ))
                })
            });
        let clash = self.clash.then(|| {
            h_flex()
                .gap(px(8.))
                .child(
                    prefs::button("mem-reload", tr("重新载入"))
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.again(false, window, cx))),
                )
                .child(
                    prefs::button("mem-over", tr("覆盖保存"))
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.again(true, window, cx))),
                )
        });
        let text = ui::textarea(&self.text, cx)
            .h(px(260.))
            .disabled(self.saving);
        v_flex()
            .w_full()
            .gap(px(12.))
            .child(lay::form_row(
                tr("说明"),
                div()
                    .id("mem-about")
                    .test_support()
                    .child(ui::input(&self.about, cx).disabled(self.saving)),
                cx,
            ))
            .child(lay::form_row(tr("分类"), h_flex().child(kind), cx))
            .child(lay::form_row(
                trc("记忆", "内容"),
                div().id("mem-text").test_support().child(text),
                cx,
            ))
            .children(bad_line(&self.bad, cx))
            .children(clash)
    }
}

// ---------- 会话里点开的 ----------

/// 会话 `term`（标题 `title`）开在 `dir`：看它所在项目的记忆。
pub(crate) fn from_session(
    host: Host,
    (term, title): (String, String),
    place: &Place,
    dir: String,
    window: &mut Window,
    cx: &mut App,
) {
    let name = place.name.clone();
    let pane =
        cx.new(|cx| Pane::new(host, pane::At::Dir(dir), name, window, cx).of_session(term, title));
    show(pane, place, window, cx);
}

/// 对话里写的那一条 `name`：在主机 `key` 上、会话开在 `dir`。项目不用记忆了的说一声。
pub(crate) fn note_of(key: &str, dir: &str, name: &str, window: &mut Window, cx: &mut App) {
    let Some(app) = fr_ui::hooks::app(cx) else {
        return;
    };
    let host = Host::new(app, key);
    let at = pane::At::Dir(dir.to_string());
    let ask = host.call::<Book>(method::BOOK, at.ask("", ""), cx);
    let name = name.to_string();
    window
        .spawn(cx, async move |cx| {
            let got = ask.await;
            cx.update(|window, cx| match got {
                Ok(book) => {
                    let title = book.place.name.clone();
                    let pane = cx.new(|cx| {
                        let mut pane = Pane::new(host, at, title, window, cx);
                        pane.go(&name, window, cx);
                        pane
                    });
                    show(pane, &book.place, window, cx);
                }
                Err(err) => window.push_notification(fr_ui::failure::from_text(&err.message), cx),
            })
            .ok();
        })
        .detach();
}

/// 项目 `place` 的记忆，放在对话框里。
fn show(pane: Entity<Pane>, place: &Place, window: &mut Window, cx: &mut App) {
    let name = tf!("{name} 的记忆", name = place.name);
    let key = place.key.clone();
    let title = SharedString::from(name);
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let view = pane.read(cx).view();
        let (wide, high) = (
            window.viewport_size().width,
            (window.viewport_size().height - px(230.)).clamp(px(260.), px(560.)),
        );
        let key = key.clone();
        let manage = Button::new("mem-manage")
            .ghost()
            .label(tr("在管理页中打开"))
            .on_click(move |_, window, cx| {
                let key = key.clone();
                window.close_all_dialogs(cx);
                crate::windows::with_front(cx, move |ws, window, cx| {
                    ws.open_memory(&key, window, cx)
                });
            });
        let mut footer = DialogFooter::new().child(manage).child(div().flex_1());
        if let Some(view) = view {
            let (tidy, add) = (pane.clone(), pane.clone());
            let off = pane.read(cx).is_off(cx);
            footer = footer.child(pane::more(&pane, &view, off));
            if view.edit {
                footer = footer
                    .child(
                        Button::new("mem-dialog-tidy")
                            .secondary()
                            .label(memory::tidy_label())
                            .disabled(off || view.busy || !view.project.tidy)
                            .on_click(move |_, window, cx| {
                                tidy.update(cx, |pane, cx| pane.tidy(window, cx))
                            }),
                    )
                    .child(
                        Button::new("mem-dialog-new")
                            .secondary()
                            .label(tr("新建…"))
                            .disabled(off)
                            .on_click(move |_, window, cx| {
                                add.update(cx, |pane, cx| pane.add(window, cx))
                            }),
                    );
            }
        }
        dialog
            .title(title.clone())
            .w((wide - px(48.)).min(px(920.)))
            .on_ok(|_, _, _| false)
            .child(div().h(high).child(pane.clone()))
            .footer(footer)
    });
}
