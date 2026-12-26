//! 创建合并请求的框（同网页 `GitRequests.tsx` 的 `CreateDialog`）：来源、目标两个分支，标题、说明先填好；还有提交
//! 没推送的先推送再创建；两个分支之间已经有打开着的，改成带去看它。

use fr_core::forge::{CreateAsk, Draft, DraftAsk, Request};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_core::write::{Write, WriteAsk};
use fr_front::forge::{DraftLook, RequestLine, draft};
use fr_ui::forge_site::clock;
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::{plugin_form, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;
use super::changes::undo_enter_newline;
use super::compare::menu_name;
use super::forges::request_icon;
use super::menus::push_branch_to;
use super::web::Page;

/// 创建到哪一步了。
enum Making {
    No,
    /// 先把来源分支推上去
    Pushing,
    /// 正等平台；丢掉就是不等了
    Creating {
        _task: Task<()>,
    },
}

pub(super) struct CreateForm {
    repo: WeakEntity<RepoView>,
    path: String,
    remote: String,
    /// 平台上「合并请求」的叫法
    called: String,
    /// 选了的两个分支；没选过的照主机给的
    source: String,
    target: String,
    draft: Option<Draft>,
    look: Option<DraftLook>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    /// 照主机给的填进去的字。和它不一样就是改过了，换了分支也不动
    filled: (SharedString, SharedString),
    as_draft: bool,
    reading: Option<Task<()>>,
    /// 上次看时主机连着没有
    live: bool,
    making: Making,
    bad: Option<SharedString>,
    /// 平台说已经有了的那一个的编号
    had: String,
    /// 标题不画的时候（已经有打开着的）光标在这：回车才到得了对话框
    focus: FocusHandle,
    /// 给过光标了：那时是不是已经有打开着的
    focused: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl RepoView {
    /// 打开创建框：从本地分支 `source` 到 `remote` 的默认分支。
    pub(super) fn open_create(
        &mut self,
        remote: String,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let called = self.request_name();
        let title = tf!("创建{request}", request = called.as_str());
        let (repo, path) = (cx.entity(), self.entry.path.clone());
        // 框里一打开就要读仓库页，等这一页改完
        window.defer(cx, move |window, cx| {
            let form = cx.new(|cx| CreateForm::new(repo, path, remote, called, source, window, cx));
            show(title, form, window, cx);
        });
    }
}

fn show(title: String, form: Entity<CreateForm>, window: &mut Window, cx: &mut App) {
    let view = form.clone();
    let leave = Leave::new(move |cx| view.read(cx).filling(cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        let room = window.viewport_size().height;
        form.update(cx, |form, cx| form.focus_once(window, cx));
        let busy = form.read(cx).busy();
        let enter = form.clone();
        let footer = form.update(cx, |form, cx| form.footer(cx));
        leave
            .on(dialog, cx)
            .title(title.clone())
            .w(px(560.))
            // 正在创建时按 Esc、点外面不关：停不停看「取消」
            .keyboard(!busy)
            .close_button(!busy)
            .on_ok(move |_, window, cx| {
                enter.update(cx, |form, cx| form.create(window, cx));
                false
            })
            .child(
                div()
                    .id("request-form")
                    .track_focus(&form.read(cx).focus)
                    .max_h((room - px(210.)).max(px(200.)))
                    .overflow_y_scroll()
                    .child(form.clone()),
            )
            .footer(footer)
    });
}

impl CreateForm {
    fn new(
        repo: Entity<RepoView>,
        path: String,
        remote: String,
        called: String,
        source: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder(tr("请输入标题")));
        let body = cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("支持 Markdown")));
        let subscriptions = vec![
            cx.subscribe(&title, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(
                &body,
                window,
                |this: &mut Self, body, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter {
                        secondary: true, ..
                    } = event
                    {
                        body.update(cx, |body, cx| undo_enter_newline(body, window, cx));
                        this.create(window, cx);
                    }
                },
            ),
            // 推送没成的、取消了的：不接着创建
            cx.observe_in(&repo, window, |this: &mut Self, repo, window, cx| {
                if matches!(this.making, Making::Pushing) && repo.read(cx).busy().is_none() {
                    this.making = Making::No;
                }
                // 重新连上了，还没读成的接着读
                let live = repo.read(cx).forge_conn(cx).is_some();
                let back = live && !std::mem::replace(&mut this.live, live);
                if back && this.unread() {
                    this.read_draft(window, cx);
                }
                cx.notify();
            }),
        ];
        let mut form = Self {
            repo: repo.downgrade(),
            path,
            remote,
            called,
            source,
            target: String::new(),
            draft: None,
            look: None,
            title,
            body,
            filled: Default::default(),
            as_draft: false,
            reading: None,
            live: true,
            making: Making::No,
            bad: None,
            had: String::new(),
            focus: cx.focus_handle(),
            focused: None,
            _subscriptions: subscriptions,
        };
        form.read_draft(window, cx);
        form
    }

    /// 打开时光标在标题里；已经有打开着的时没有标题，在框上。
    fn focus_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had = self.exists(cx).is_some();
        if self.focused.replace(had) != Some(had) {
            match had {
                true => self.focus.focus(window, cx),
                false => self.title.focus_handle(cx).focus(window, cx),
            }
        }
    }

    fn busy(&self) -> bool {
        !matches!(self.making, Making::No)
    }

    /// 两个分支差多少没读成。
    fn unread(&self) -> bool {
        self.look.is_none() && self.reading.is_none()
    }

    /// 填到哪了，见 [`Leave`]。
    fn filling(&self, cx: &App) -> Filling {
        Filling {
            changed: self.exists(cx).is_none()
                && (self.title.read(cx).value() != self.filled.0
                    || self.body.read(cx).value() != self.filled.1),
            saving: self.busy(),
        }
    }

    fn take(&mut self, now: Draft) {
        self.look = Some(draft(&now));
        self.draft = Some(now);
    }

    /// 问主机这两个分支差多少、标题和说明先填什么。
    fn read_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.had.clear();
        let conn = self.repo.upgrade().and_then(|repo| {
            let repo = repo.read(cx);
            repo.forge_conn(cx)
        });
        self.live = conn.is_some();
        let Some(conn) = conn else {
            self.reading = None;
            self.look = None;
            self.bad = Some(tr("主机未连接").into());
            return;
        };
        let ask = DraftAsk {
            repo: self.path.clone(),
            remote: self.remote.clone(),
            source: self.source.clone(),
            target: self.target.clone(),
        };
        let read = conn.forge_draft(&ask);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            let got = read.await;
            this.update_in(cx, |this, window, cx| {
                this.reading = None;
                cx.notify();
                match got {
                    Ok(now) => {
                        this.bad = None;
                        this.fill(&now, window, cx);
                        this.take(now);
                    }
                    Err(err) => {
                        this.look = None;
                        this.bad = Some(format!("{err:#}").into());
                    }
                }
            })
            .ok();
        }));
    }

    /// 标题、说明填上主机给的；改过的不动。
    fn fill(&mut self, now: &Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.title.read(cx).value() == self.filled.0 {
            let title = now.title.clone();
            (self.title).update(cx, |state, cx| state.set_value(title, window, cx));
            self.filled.0 = self.title.read(cx).value();
        }
        if self.body.read(cx).value() == self.filled.1 {
            let body = now.body.clone();
            (self.body).update(cx, |state, cx| state.set_value(body, window, cx));
            self.filled.1 = self.body.read(cx).value();
        }
    }

    /// 两个分支之间已经打开着的那一个。
    fn exists(&self, cx: &App) -> Option<RequestLine> {
        let repo = self.repo.upgrade()?;
        let book = &repo.read(cx).forges.book;
        if !self.had.is_empty() {
            return book.request(&self.had);
        }
        let now = self.draft.as_ref()?;
        let ready = self.reading.is_none() && self.look.as_ref().is_some_and(|look| look.ready);
        ready
            .then(|| book.open(&now.pushed_as, &now.target))
            .flatten()
    }

    fn can_create(&self, cx: &App) -> bool {
        !self.busy()
            && self.reading.is_none()
            && self.look.as_ref().is_some_and(|look| look.ready)
            && !self.title.read(cx).value().trim().is_empty()
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(line) = self.exists(cx).filter(|_| !self.busy()) {
            return self.look_at(&line.id, window, cx);
        }
        if !self.can_create(cx) {
            return;
        }
        let (Some(now), Some(repo)) = (self.draft.clone(), self.repo.upgrade()) else {
            return;
        };
        self.bad = None;
        cx.notify();
        if !self.look.as_ref().is_some_and(|look| look.push) {
            return self.send(window, cx);
        }
        // 先把来源分支推上去
        let push = push_branch_to(&now.source, &self.remote, &now.pushed_as, now.fresh, None);
        let form = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let after = form.clone();
            let started = repo.update(cx, |repo, cx| {
                let idle = repo.busy().is_none();
                let ask = WriteAsk::new(&repo.entry.path, Write::Push(push.clone()));
                repo.run_write_with(
                    tr("推送"),
                    ask,
                    window,
                    cx,
                    Box::new(move |repo, result, window, cx| match result {
                        Ok(_) => {
                            repo.pushed(window, cx);
                            goes_on(&after, cx);
                            // 发请求要读仓库页，等它改完
                            window.defer(cx, move |window, cx| {
                                after
                                    .update(cx, |form, cx| form.after_push(window, cx))
                                    .ok();
                            });
                        }
                        Err(detail) => repo.push_failed(detail, push, window, cx),
                    }),
                );
                idle && repo.busy().is_some()
            });
            // 正在做别的：没推，已经提示过了
            if started {
                form.update(cx, |form, cx| {
                    form.making = Making::Pushing;
                    cx.notify();
                })
                .ok();
            }
        });
    }

    fn after_push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(now) = self.draft.clone() {
            self.take(Draft {
                unpushed: 0,
                fresh: false,
                ..now
            });
        }
        self.send(window, cx);
    }

    /// 让平台建。
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let conn = self.repo.upgrade().and_then(|repo| {
            let repo = repo.read(cx);
            repo.forge_conn(cx)
        });
        let (Some(conn), Some(now)) = (conn, &self.draft) else {
            self.making = Making::No;
            self.bad = Some(tr("主机未连接").into());
            return;
        };
        let ask = CreateAsk {
            repo: self.path.clone(),
            remote: self.remote.clone(),
            source: now.source.clone(),
            target: now.target.clone(),
            title: self.title.read(cx).value().trim().to_string(),
            body: self.body.read(cx).value().to_string(),
            draft: self.as_draft,
        };
        let made = conn.forge_create(&ask);
        let task = cx.spawn_in(window, async move |this, cx| {
            let got = made.await;
            this.update_in(cx, |this, window, cx| {
                cx.notify();
                this.making = Making::No;
                match got {
                    Ok(made) => this.finish(made.request, window, cx),
                    Err(err) => this.refused(&err, cx),
                }
            })
            .ok();
        });
        self.making = Making::Creating { _task: task };
    }

    /// 建好了：关掉框，看它。
    fn finish(&mut self, made: Request, window: &mut Window, cx: &mut Context<Self>) {
        let id = made.id.clone();
        self.add(made, cx);
        self.look_at(&id, window, cx);
    }

    fn add(&self, made: Request, cx: &mut Context<Self>) {
        self.repo
            .update(cx, |repo, cx| {
                repo.forges.book.created(made, clock().now);
                repo.forges_moved(cx);
            })
            .ok();
    }

    fn refused(&mut self, err: &anyhow::Error, cx: &mut Context<Self>) {
        let api = ApiError::from_anyhow(err);
        // 平台说已经有了：带着是哪一个
        let had = (api.code == ErrorCode::Conflict)
            .then(|| api.details.get("request").cloned())
            .flatten()
            .and_then(|had| serde_json::from_value::<Request>(had).ok());
        match had {
            Some(had) => {
                self.had = had.id.clone();
                self.add(had, cx);
            }
            None => {
                let err = api.message;
                self.bad = Some(tf!("创建失败：{err}", err).into());
            }
        }
    }

    /// 正在推送的停推送，正在创建的停创建，都没有就关掉。
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        match self.making {
            Making::No => {
                leave::go(self.filling(cx), window, cx, |window, cx| {
                    window.close_dialog(cx)
                });
            }
            Making::Pushing => {
                self.repo.update(cx, |repo, cx| repo.cancel_op(cx)).ok();
            }
            Making::Creating { .. } => {
                self.making = Making::No;
                // 平台那边可能已经创建好了
                (self.repo)
                    .update(cx, |repo, cx| repo.refresh_requests(cx))
                    .ok();
            }
        }
    }

    /// 关掉框，到「合并请求」页看编号是 `id` 的。
    fn look_at(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        let (repo, id) = (self.repo.clone(), id.to_string());
        window.defer(cx, move |window, cx| {
            repo.update(cx, |repo, cx| repo.show_requests(Some(&id), window, cx))
                .ok();
        });
    }

    fn pick(&mut self, source: bool, name: String, window: &mut Window, cx: &mut Context<Self>) {
        // 另一头也定下来：换了来源，目标不跟着变
        if let Some(now) = &self.draft {
            for (mine, given) in [
                (&mut self.source, &now.source),
                (&mut self.target, &now.target),
            ] {
                if mine.is_empty() {
                    *mine = given.clone();
                }
            }
        }
        match source {
            true => self.source = name,
            false => self.target = name,
        }
        self.read_draft(window, cx);
    }

    // ---- 画 ----

    fn branch_pick(&self, source: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (id, label, mine) = match source {
            true => ("request-from", tr("来源"), &self.source),
            false => ("request-to", tr("目标"), &self.target),
        };
        let given = self.draft.as_ref().map(|now| match source {
            true => (now.source.clone(), now.sources.clone()),
            false => (now.target.clone(), now.targets.clone()),
        });
        let (given, all) = given.unwrap_or_default();
        let value = if mine.is_empty() { given } else { mine.clone() };
        let muted = cx.theme().muted_foreground;
        let shown: SharedString = match value.is_empty() {
            true => label.into(),
            false => value.clone().into(),
        };
        let view = cx.entity().downgrade();
        let off = self.busy() || all.is_empty();
        let button = Button::new(id)
            .secondary()
            .w_full()
            .h(px(34.))
            .disabled(off)
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_left()
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(13.))
                            .when(value.is_empty(), |text| text.text_color(muted))
                            .child(shown),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(14.))
                            .flex_none()
                            .text_color(muted),
                    ),
            )
            .when(!value.is_empty(), |button| button.tooltip(value.clone()))
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu.min_w(px(240.)).max_h(px(440.)).scrollable(true);
                for name in &all {
                    let (view, to) = (view.clone(), name.clone());
                    menu = menu.item(
                        PopupMenuItem::new(menu_name(name))
                            .checked(*name == value)
                            .on_click(move |_, window, cx| {
                                let to = to.clone();
                                view.update(cx, |form, cx| form.pick(source, to, window, cx))
                                    .ok();
                            }),
                    );
                }
                menu
            });
        div().flex_1().min_w_0().child(button)
    }

    /// 两个分支差多少那一行。
    fn summary(&self, cx: &App) -> Div {
        let (theme, tones) = (cx.theme(), ui::tones(cx));
        let row = h_flex()
            .flex_wrap()
            .min_h(px(18.))
            .mt(px(8.))
            .mb(px(12.))
            .mx(px(2.))
            .text_size(ui::text_px(12.5))
            .text_color(theme.muted_foreground);
        if self.reading.is_some() {
            return row.child(tr("正在读取…"));
        }
        let Some(look) = &self.look else {
            return row;
        };
        let part = |text: String, color: Hsla| div().ml(px(4.)).text_color(color).child(text);
        row.child(div().whitespace_normal().child(look.text.clone()))
            .when(!look.added.is_empty(), |row| {
                row.child(part(look.added.clone(), tones.add_fg))
            })
            .when(!look.removed.is_empty(), |row| {
                row.child(part(look.removed.clone(), tones.del_fg))
            })
            .when(!look.unpushed.is_empty(), |row| {
                row.child(div().ml(px(4.)).child("·"))
                    .child(part(look.unpushed.clone(), theme.warning))
            })
    }

    fn footer(&mut self, cx: &mut Context<Self>) -> DialogFooter {
        let exists = self.exists(cx);
        let busy = self.busy();
        let fresh = self.draft.as_ref().is_some_and(|now| now.fresh);
        let web = exists.is_none().then(|| {
            Button::new("request-on-web")
                .ghost()
                .label(tr("在网页上创建"))
                .disabled(busy || self.reading.is_some() || self.look.is_none() || fresh)
                .when(fresh, |button| button.tooltip(tr("分支尚未推送")))
                .on_click(cx.listener(|this, _, window, cx| {
                    let name = this.draft.as_ref().map(|now| now.pushed_as.clone());
                    let (repo, remote) = (this.repo.clone(), this.remote.clone());
                    window.close_dialog(cx);
                    window.defer(cx, move |window, cx| {
                        repo.update(cx, |repo, cx| {
                            let page = Page::NewRequest(name.unwrap_or_default());
                            repo.open_web(remote, page, window, cx)
                        })
                        .ok();
                    });
                }))
        });
        let go = match exists {
            Some(line) => Button::new("ok").primary().label(tr("查看")).on_click(
                cx.listener(move |this, _, window, cx| this.look_at(&line.id, window, cx)),
            ),
            None => {
                let label = match (busy, &self.look) {
                    (true, _) => tr("正在创建…").to_string(),
                    (_, Some(look)) => look.button.clone(),
                    (_, None) => tr("创建").to_string(),
                };
                Button::new("ok")
                    .primary()
                    .label(label)
                    .loading(busy)
                    .disabled(!self.can_create(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx)))
            }
        };
        DialogFooter::new()
            .children(web)
            .child(div().flex_1())
            .child(
                Button::new("cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
            )
            .child(go)
    }

    /// 已经有打开着的：写出是哪一个，点了去看。
    fn existing(&self, line: RequestLine, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, rest, hover) = (theme.muted_foreground, theme.list_hover, theme.list_active);
        let way = format!("{} · {} → {}", line.id, line.source, line.target);
        let said = tf!(
            "{branch} 已有打开的{request}。",
            branch = line.source.as_str(),
            request = self.called.as_str()
        );
        let id = line.id.clone();
        v_flex()
            .gap(px(8.))
            .child(
                h_flex()
                    .id("request-had")
                    .test_support()
                    .items_start()
                    .gap(px(10.))
                    .px(px(12.))
                    .py(px(9.))
                    .rounded(px(12.))
                    .bg(rest)
                    .cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .child(request_icon(line.kind, 14., cx).mt(px(3.)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_size(ui::text_px(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(line.title.clone()),
                            )
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_size(ui::text_px(12.5))
                                    .text_color(muted)
                                    .child(way),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.look_at(&id, window, cx)),
                    ),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_size(ui::text_px(14.))
                    .text_color(muted)
                    .child(said),
            )
    }
}

/// 推送成了：接着创建，别让「推送停了」的那一眼收走。
fn goes_on(form: &WeakEntity<CreateForm>, cx: &mut App) {
    form.update(cx, |form, _| {
        form.making = Making::Creating {
            _task: Task::ready(()),
        };
    })
    .ok();
}

impl Render for CreateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (danger, dim) = (cx.theme().danger, ui::tones(cx).dim);
        let busy = self.busy();
        let ends = h_flex()
            .gap(px(10.))
            .child(self.branch_pick(true, cx))
            .child(
                Icon::new(IconName::ArrowRight)
                    .size(px(14.))
                    .flex_none()
                    .text_color(dim),
            )
            .child(self.branch_pick(false, cx));
        let body = v_flex().text_sm().child(ends).child(self.summary(cx));
        let body = match self.exists(cx) {
            Some(line) => body.child(self.existing(line, cx)),
            None => {
                let title = Input::new(&self.title)
                    .aria_label(tr("标题"))
                    .disabled(busy);
                let text = Textarea::new(&self.body)
                    .aria_label(tr("说明"))
                    .h(px(118.))
                    .disabled(busy);
                let tick = Checkbox::new("request-draft")
                    .label(tr("创建为草稿"))
                    .checked(self.as_draft)
                    .disabled(busy)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.as_draft = *on;
                        cx.notify();
                    }));
                body.child(
                    v_flex()
                        .gap(px(12.))
                        .child(plugin_form::stacked(tr("标题"), title, cx))
                        .child(plugin_form::stacked(tr("说明"), text, cx))
                        .child(tick),
                )
            }
        };
        let retry = self.unread().then(|| {
            Button::new("request-retry")
                .small()
                .secondary()
                .flex_none()
                .label(tr("重试"))
                .on_click(cx.listener(|this, _, window, cx| this.read_draft(window, cx)))
        });
        body.children(self.bad.clone().map(|text| {
            h_flex()
                .id("request-bad")
                .test_support()
                .mt(px(8.))
                .gap(px(8.))
                .text_color(danger)
                .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                .children(retry)
        }))
    }
}
