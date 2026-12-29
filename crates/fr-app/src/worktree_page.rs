//! 「管理此主机 → 仓库」里一个仓库的工作树：新建会话开新工作树时用的设置（位置、准备命令、拷贝的
//! 文件、会话结束后怎么处理，存在主机上，见 `Store::worktrees`），和仓库现有的工作树。

use fr_core::i18n::{tr, trc};
use fr_core::protocol::CAP_WORKTREE;
use fr_core::store::{AfterEnd, Op, WorktreeSetup};
use fr_core::tf;
use fr_core::worktree::Row;
use fr_term::term_board::TermBoard;
use fr_ui::app_state::{AppState, HostConnected};
use fr_ui::settings::RepoEntry;
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub enum WorktreePageEvent {
    /// 回到仓库列表
    Back,
    /// 在标签页中打开这个工作树
    Open(RepoEntry),
}

pub struct WorktreePage {
    app: Entity<AppState>,
    board: Entity<TermBoard>,
    entry: RepoEntry,
    dir: Entity<InputState>,
    prep: Entity<InputState>,
    copy: Entity<TextareaState>,
    /// 输入框是照这个填的（主机上存的）：别处改了、这里没动过就跟着换
    base: WorktreeSetup,
    /// 仓库的工作树；还在读是 None
    rows: Option<Result<Vec<Row>, String>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<WorktreePageEvent> for WorktreePage {}

/// 主机上的 kuaid 不认工作树（没有 [`CAP_WORKTREE`]）：给人看的说明；认得是 None。
pub(crate) fn too_old(conn: &fr_channel::Connection) -> Option<String> {
    (!conn.can(CAP_WORKTREE)).then(|| {
        tf!(
            "此主机的 kuaid {version} 不支持此功能，请更新",
            version = conn.hello.version.as_str()
        )
    })
}

impl WorktreePage {
    pub fn new(
        app: Entity<AppState>,
        board: Entity<TermBoard>,
        entry: RepoEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let base = saved(app.read(cx), &entry);
        let dir = cx.new(|cx| {
            let example = fr_core::worktree::default_path(&entry.path, "");
            InputState::new(window, cx).placeholder(tf!("留空使用 {value}", value = example))
        });
        let prep = cx.new(|cx| InputState::new(window, cx).placeholder(tr("例如 npm ci")));
        let copy = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 8)
                .placeholder(tr("例如 .env*"))
        });
        let mut subscriptions = Vec::new();
        for input in [&dir, &prep] {
            subscriptions.push(cx.subscribe_in(
                input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.save(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ));
        }
        subscriptions.push(cx.subscribe(&copy, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe(&app, |_, _, cx| cx.notify()));
        subscriptions.push(cx.observe(&board, |_, _, cx| cx.notify()));
        // 所在的主机（重新）连上了：重新读工作树。原来只在打开时读一次，打开时没连上就一直报错
        subscriptions.push(cx.subscribe(&app, |this, _, event: &HostConnected, cx| {
            if event.0 == this.machine() {
                this.load(cx);
            }
        }));
        let mut page = Self {
            app,
            board,
            entry,
            dir,
            prep,
            copy,
            base: WorktreeSetup::default(),
            rows: None,
            _subscriptions: subscriptions,
        };
        page.fill(base, window, cx);
        page.load(cx);
        page
    }

    pub fn entry(&self) -> &RepoEntry {
        &self.entry
    }

    fn machine(&self) -> String {
        fr_ui::machines::machine_of(&self.entry).to_string()
    }

    /// 输入框照 `setup` 填。
    fn fill(&mut self, setup: WorktreeSetup, window: &mut Window, cx: &mut Context<Self>) {
        let (dir, prep, copy) = (setup.dir.clone(), setup.prep.clone(), setup.copy.join("\n"));
        self.dir
            .update(cx, |input, cx| input.set_value(dir, window, cx));
        self.prep
            .update(cx, |input, cx| input.set_value(prep, window, cx));
        self.copy
            .update(cx, |input, cx| input.set_value(copy, window, cx));
        self.base = setup;
    }

    /// 读仓库的工作树。
    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).live_conn(&self.machine()) else {
            self.rows = Some(Err(tr("主机未连接").to_string()));
            return;
        };
        if let Some(old) = too_old(&conn) {
            self.rows = Some(Err(old));
            return;
        }
        let list = conn.worktree_list(&self.entry.path);
        cx.spawn(async move |this, cx| {
            let rows = list.await.map_err(|err| format!("{err:#}"));
            this.update(cx, |this, cx| {
                this.rows = Some(rows);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 输入框里填的（「会话结束后」照存着的）。
    fn typed(&self, cx: &App) -> WorktreeSetup {
        WorktreeSetup {
            dir: self.dir.read(cx).value().trim().to_string(),
            prep: self.prep.read(cx).value().trim().to_string(),
            copy: (self.copy.read(cx).value().lines())
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect(),
            after: self.base.after,
        }
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let stored = saved(self.app.read(cx), &self.entry);
        let setup = WorktreeSetup {
            after: stored.after,
            ..self.typed(cx)
        };
        if setup == stored {
            return;
        }
        log::info!("Saving worktree settings for {}", self.entry.path);
        if self.apply(setup.clone(), cx) {
            self.base = setup;
        }
        cx.notify();
    }

    /// 「会话结束后」：马上存（位置等照存着的，没保存的字不带上）。
    fn set_after(&mut self, after: AfterEnd, cx: &mut Context<Self>) {
        let mut setup = saved(self.app.read(cx), &self.entry);
        setup.after = after;
        if self.apply(setup, cx) {
            self.base.after = after;
        }
        cx.notify();
    }

    fn apply(&self, setup: WorktreeSetup, cx: &mut Context<Self>) -> bool {
        let (machine, path) = (self.machine(), self.entry.path.clone());
        // 旧版 kuaid 不认这项设置：存进去也不起作用
        if let Some(old) = (self.app.read(cx).live_conn(&machine)).and_then(|conn| too_old(&conn)) {
            self.app.update(cx, |_, cx| {
                cx.emit(fr_ui::mapping::Notice::Warning(old.into()));
            });
            return false;
        }
        let op = Op::SetWorktree { path, setup };
        self.app
            .update(cx, |app, cx| app.apply(&machine, vec![op], cx))
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> Div {
        let typed = self.typed(cx);
        let stored = saved(self.app.read(cx), &self.entry);
        let changed = WorktreeSetup {
            after: stored.after,
            ..typed
        } != stored;
        let field = |input: AnyElement| div().w(px(320.)).child(input);
        let after = segmented(stored.after, cx);
        let save = prefs::button("wt-save", tr("保存"))
            .disabled(!changed)
            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)));
        let save = match changed {
            true => save.primary(),
            false => save,
        };
        let rows = [
            prefs::line(
                tr("新工作树的位置"),
                None,
                field(ui::input(&self.dir, cx).small().into_any_element()),
                cx,
            ),
            prefs::line(
                tr("准备命令"),
                Some(tr("创建工作树后运行").into()),
                field(ui::input(&self.prep, cx).small().into_any_element()),
                cx,
            ),
            prefs::line(
                tr("复制的文件"),
                Some(tr("从原目录复制被忽略的文件，每行一个模式").into()),
                field(ui::textarea(&self.copy, cx).into_any_element()),
                cx,
            ),
            prefs::line(tr("会话结束后"), None, after, cx),
        ];
        let rows = rows.map(|row| row.into_any_element());
        v_flex()
            .w_full()
            .mb(px(20.))
            .child(prefs::card(rows, cx))
            .child(h_flex().mt(px(10.)).justify_end().child(save))
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = lay::Look::of(cx);
        let rows = match &self.rows {
            None => return div().into_any_element(),
            // 读不到：写原因，给「重新读取」（别的窗口、命令行改了工作树也能点它重读）
            Some(Err(err)) => {
                return h_flex()
                    .gap(px(10.))
                    .text_size(ui::text_px(13.))
                    .text_color(look.muted)
                    .child(err.clone())
                    .child(
                        prefs::button("wt-reload", tr("重新读取"))
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    )
                    .into_any_element();
            }
            Some(Ok(rows)) => rows,
        };
        let machine = self.machine();
        let mut lines: Vec<AnyElement> = Vec::new();
        for (index, tree) in rows.iter().enumerate() {
            let sessions = match tree.main {
                true => 0,
                false => self.board.read(cx).sessions_in(&machine, &tree.path, ""),
            };
            let state = match (tree.main, tree.gone, sessions, tree.changed) {
                (true, ..) => tr("主工作树").to_string(),
                (_, true, ..) => tr("目录不存在").to_string(),
                (_, _, n, _) if n > 0 => tf!("{n} 个会话", n = n.to_string()),
                (_, _, _, n) if n > 0 => tf!("{n} 个文件未提交", n = n.to_string()),
                _ => String::new(),
            };
            let name = match tree.branch.is_empty() {
                true => tr("（分离的 HEAD）").to_string(),
                false => tree.branch.clone(),
            };
            // git 给的是正斜杠：仓库路径用反斜杠写的（Windows）也换成反斜杠
            let path = match self.entry.path.contains('\\') {
                true => tree.path.replace('/', "\\"),
                false => tree.path.clone(),
            };
            let open = (!tree.main && !tree.gone).then(|| {
                // 同 repo/worktrees.rs 的 tree_dir：本机的按这边的写法，服务器上的照 git 给的
                let entry = RepoEntry {
                    server: self.entry.server.clone(),
                    path: match self.entry.server.is_none() {
                        true => path.clone(),
                        false => tree.path.clone(),
                    },
                };
                prefs::button(("wt-open", index), tr("打开"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(WorktreePageEvent::Open(entry.clone()))
                    }))
                    .into_any_element()
            });
            let icon = ui::icon(IconName::GitBranch).size(px(16.)).flex_none();
            lines.push(
                prefs::list_row(("wt-row", index), cx)
                    .child(icon.text_color(look.muted))
                    .child(lay::words(("wt-dir", index), name, path, look))
                    .child(lay::cell(look).child(state))
                    .children(open)
                    .into_any_element(),
            );
        }
        prefs::list(lines, cx).into_any_element()
    }
}

/// 「会话结束后」三选一：保留、询问、无改动时删除。点了马上存。
fn segmented(now: AfterEnd, cx: &mut Context<WorktreePage>) -> Div {
    let items = [
        (AfterEnd::Keep, trc("工作树", "保留")),
        (AfterEnd::Ask, tr("询问")),
        (AfterEnd::Clean, tr("无改动时删除")),
    ];
    ui::segs(cx).children(items.into_iter().map(|(value, label)| {
        let id = SharedString::from(format!("wt-after-{value:?}"));
        ui::seg(id, label, value == now, cx)
            .on_click(cx.listener(move |this, _, _, cx| this.set_after(value, cx)))
    }))
}

/// 主机上存的这个仓库的设置。
fn saved(app: &AppState, entry: &RepoEntry) -> WorktreeSetup {
    let machine = fr_ui::machines::machine_of(entry);
    (app.machine(machine))
        .map(|loaded| loaded.store.worktree_of(&entry.path, loaded.windows))
        .unwrap_or_default()
}

impl Render for WorktreePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 别处改了（命令行、另一台电脑）、这里没动过：跟着换（画完再换）
        let stored = saved(self.app.read(cx), &self.entry);
        if stored != self.base && self.typed(cx) == self.base {
            let page = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                page.update(cx, |this, cx| {
                    this.fill(stored, window, cx);
                    cx.notify();
                })
                .ok();
            });
        }
        let name = self.app.read(cx).repo_name(&self.entry);
        let back = Button::new("wt-back")
            .ghost()
            .small()
            .icon(ui::icon(IconName::ArrowLeft))
            .tooltip(tr("返回"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(WorktreePageEvent::Back)));
        let note = tf!(
            "{path} · 保存在此主机，此仓库的会话共用",
            path = self.entry.path.as_str()
        );
        let title = tf!("{name} · 工作树", name = name.as_ref());
        let head = lay::back_head(back, title, note, div(), cx);
        let body = v_flex()
            .w_full()
            .child(self.render_settings(cx))
            .child(prefs::heading(tr("此仓库的工作树"), cx))
            .child(self.render_rows(cx));
        prefs::page(
            "host-worktrees",
            head,
            prefs::WIDE,
            None,
            [body.into_any_element()],
        )
    }
}
