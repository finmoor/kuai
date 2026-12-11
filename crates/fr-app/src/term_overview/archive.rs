//! 会话归档在会话页里的样子（`docs/design/session-archive/`）：侧栏仓库下面「已归档 N」，
//! 展开列出归档的会话；点一条右边显示存下的画面，对话会话显示它的对话（只读）；「继续」接着对话（终端
//! 在原目录新开会话，对话会话照原样恢复），「删除」不留。
//!
//! 右键「归档」、点 AI 会话那一行上的 × 时请 kuaid 存下再结束（终端 `session.archive`，对话会话
//! `agent_close`）；程序自己退出、kuaid 停下时 kuaid 自己存（见 kuaid 的 `archive.rs`）。

use chrono::TimeZone as _;
use fr_core::protocol::{ArchiveReason, Archived};
use fr_term::term_board::Program;

use super::*;

/// 侧栏里「已归档」展开着的一处：一个仓库（目录）的，或者全部临时会话的。
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Fold {
    Repo(RepoEntry),
    Temp,
}

/// 侧栏里的一条归档。
#[derive(Clone)]
pub(super) struct SideArchive {
    pub machine: String,
    /// 它是哪个仓库（目录）的：「继续」开在这里
    pub entry: RepoEntry,
    pub info: Archived,
}

/// 右边显示着的归档。
pub(super) struct ArchivePeek {
    machine: String,
    id: String,
    entry: RepoEntry,
    body: ArchiveBody,
}

impl ArchivePeek {
    pub(super) fn machine(&self) -> &str {
        &self.machine
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }
}

/// 归档右边显示的内容。
enum ArchiveBody {
    /// 存下的终端画面
    Screen(Entity<TerminalView>),
    /// 对话会话存下的对话（只读）；点了回复里仓库中的文件去文件页
    Chat {
        view: Entity<ChatView>,
        _events: Subscription,
    },
}

/// 结束的时刻：今天的写时分，昨天的写「昨天 时分」，别的写月日。
fn short_when(secs: u64) -> String {
    let Some(at) = chrono::Local.timestamp_opt(secs as i64, 0).single() else {
        return String::new();
    };
    let today = chrono::Local::now().date_naive();
    match today.signed_duration_since(at.date_naive()).num_days() {
        0 => at.format("%H:%M").to_string(),
        1 => tf!("昨天 {time}", time = at.format("%H:%M").to_string()),
        _ => at.format("%m-%d").to_string(),
    }
}

fn full_when(secs: u64) -> String {
    chrono::Local
        .timestamp_opt(secs as i64, 0)
        .single()
        .map(|at| at.format("%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// 为什么归档的，写成字。
fn reason_text(info: &Archived) -> Option<String> {
    Some(match info.reason {
        ArchiveReason::Manual => tr("手动归档").to_string(),
        ArchiveReason::Exited => match info.exit {
            Some(code) if code != 0 => tf!("程序已退出（退出码 {code}）", code = code.to_string()),
            _ => tr("程序已退出").to_string(),
        },
        ArchiveReason::Stopped => tr("常驻进程已停止").to_string(),
        ArchiveReason::Lost => tr("常驻进程意外退出").to_string(),
        ArchiveReason::Other => return None,
    })
}

/// 能「继续」：对话会话都能；终端要认得出程序、有会话号（见 [`resume_start`]）。
fn can_continue(machine: &str, info: &Archived, cx: &App) -> bool {
    info.agent.is_some() || resume_start(machine, info, cx).is_some()
}

/// 「继续」在 shell 里输入的命令：照这个程序的预设（自己加的优先），带上会话号。认不出程序、没有会话号
/// 的、对话会话（照原样恢复）是 None。
fn resume_start(machine: &str, info: &Archived, cx: &App) -> Option<presets::Start> {
    if info.agent.is_some() {
        return None;
    }
    let id = info
        .resume
        .as_deref()
        .filter(|id| fr_core::claude_code::valid_session(id))?;
    let mut start = presets::program_start(machine, std::slice::from_ref(&info.program), cx)?;
    start.command = resume_command(&info.program, &start.command, id)?;
    Some(start)
}

/// 见 [`fr_core::preset::resume_command`]。定时任务的「继续对话」也用。
pub(crate) use fr_core::preset::resume_command;

/// 路径比较前统一写法：Windows 路径（带盘符）的反斜杠当分隔符换成 `/`，Linux 路径里的反斜杠是
/// 名字里的普通字符，原样留着。
fn norm_path(path: &str, windows: bool) -> String {
    let path = match windows {
        true => path.replace('\\', "/"),
        false => path.to_string(),
    };
    path.trim_end_matches('/').to_string()
}

/// 重开会话（重启、继续归档）时开在哪里，给 [`fr_term::terminal::terminal_launch`]：仓库里的子目录
/// 相对仓库根；仓库外的（已有的工作树）给完整路径，不退回仓库根；就是仓库根、不知道的是空的。
pub(super) fn launch_dir(root: &str, cwd: &str) -> String {
    let windows = root.as_bytes().get(1) == Some(&b':');
    let (r, c) = (norm_path(root, windows), norm_path(cwd, windows));
    let same = match windows {
        true => c.eq_ignore_ascii_case(&r),
        false => c == r,
    };
    if c.is_empty() || same {
        return String::new();
    }
    match sub_dir(root, cwd) {
        sub if !sub.is_empty() => sub,
        _ => cwd.to_string(),
    }
}

/// 会话开在仓库里的哪个子目录（相对仓库根；就是仓库根、不在仓库里的是空的）。
fn sub_dir(root: &str, cwd: &str) -> String {
    let windows = root.as_bytes().get(1) == Some(&b':');
    let (root, cwd) = (norm_path(root, windows), norm_path(cwd, windows));
    let len = root.len();
    let inside = cwd.len() > len
        && cwd.is_char_boundary(len)
        && cwd[len..].starts_with('/')
        && match windows {
            true => cwd[..len].eq_ignore_ascii_case(&root),
            false => cwd[..len] == root,
        };
    match inside {
        true => cwd[len + 1..].to_string(),
        false => String::new(),
    }
}

impl TermOverview {
    /// 这台主机上的归档（经它连的主机上的也算），最近结束的在前。
    pub(super) fn side_archives(&self, cx: &App) -> Vec<SideArchive> {
        let mut list: Vec<SideArchive> = (self.board.read(cx).archive_list())
            .filter(|(_, entry, _)| on_machine(&self.host, entry))
            .map(|(machine, entry, info)| SideArchive {
                machine: machine.to_string(),
                entry: entry.clone(),
                info: info.clone(),
            })
            .collect();
        list.sort_by_key(|item| std::cmp::Reverse(item.info.ended));
        list
    }

    /// 归档的会话叫什么：起过的名字，程序的标题、预设的名字，都没有是「终端 N」。
    pub(super) fn archive_label(machine: &str, info: &Archived, cx: &App) -> SharedString {
        if !info.name.is_empty() {
            return info.name.clone().into();
        }
        // 对话会话：标题（第一句话），没有就叫程序的名字
        if let Some(agent) = info.agent {
            return match info.title.is_empty() {
                true => agent.label().into(),
                false => info.title.clone().into(),
            };
        }
        let start = (!info.program.is_empty())
            .then(|| presets::program_start(machine, std::slice::from_ref(&info.program), cx))
            .flatten();
        // 和在线的会话行一样：Codex 写在标题末尾的「 | 目录名」和仓库同名时去掉
        let folder = fr_ui::settings::base_name(terminal::split_session_key(&info.key).0);
        let title = (!info.title.is_empty()).then(|| presets::without_folder(&info.title, folder));
        presets::display_name(title, start.as_ref()).unwrap_or_else(|| {
            let number = terminal::split_session_key(&info.key).1;
            tf!("终端 {n}", n = number.to_string()).into()
        })
    }

    /// 程序的图标（和会话行的一样大，第五版 `.ag`）。
    fn archive_icon(machine: &str, info: &Archived, cx: &App) -> Div {
        let slot = h_flex().flex_none().size(px(15.)).justify_center();
        let icon = (!info.program.is_empty())
            .then(|| presets::program_icon(machine, std::slice::from_ref(&info.program), cx))
            .flatten();
        match icon {
            Some(icon) => {
                let color = presets::color(&icon, None, cx);
                slot.child(presets::icon(&icon).size(px(13.)).text_color(color))
            }
            None => slot.child(
                Icon::new(IconName::Terminal)
                    .size(px(13.))
                    .text_color(cx.theme().muted_foreground),
            ),
        }
    }

    pub(super) fn toggle_fold(&mut self, fold: &Fold, cx: &mut Context<Self>) {
        if !self.archive_folds.remove(fold) {
            self.archive_folds.insert(fold.clone());
        }
        cx.notify();
    }

    /// 侧栏里「已归档 N」那一行，展开着的话下面是各条归档。
    pub(super) fn push_archives(
        &self,
        fold: Fold,
        list: &[SideArchive],
        index: &mut usize,
        items: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        if list.is_empty() {
            return;
        }
        let open = self.archive_folds.contains(&fold);
        let lit = self.cursor == super::Cursor::Fold && self.fold_on.as_ref() == Some(&fold);
        items.push(self.render_fold(*index, fold, list.len(), open, lit, cx));
        *index += 1;
        if !open {
            return;
        }
        for item in list {
            items.push(self.render_archived(*index, item, cx));
            *index += 1;
        }
    }

    /// 「已归档 N」那一行（第五版 `.fr.more`）：点开就地列出，箭头转向下。
    fn render_fold(
        &self,
        index: usize,
        fold: Fold,
        count: usize,
        open: bool,
        lit: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fg = cx.theme().foreground;
        let dim = ui::tones(cx).dim;
        let selected = cx.theme().sidebar_accent;
        h_flex()
            .id(("hub-archive-fold", index))
            .flex_none()
            .w_full()
            .h(px(30.))
            .pl(px(INDENT))
            .pr(px(10.))
            .gap(px(9.))
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .text_color(dim)
            .when(lit, |s| s.bg(selected).text_color(fg))
            .hover(|s| s.text_color(fg))
            .child(
                h_flex()
                    .flex_none()
                    .size(px(15.))
                    .justify_center()
                    .child(Icon::new(IconName::Archive).size(px(13.))),
            )
            .child(tf!("已归档 {n}", n = count.to_string()))
            .child(div().flex_1())
            .child(
                Icon::new(match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                })
                .size(px(13.))
                .flex_none(),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.fold_on = Some(fold.clone());
                this.cursor = super::Cursor::Fold;
                this.toggle_fold(&fold, cx);
            }))
            .into_any_element()
    }

    /// 一条归档（第五版 `.fr.ar`）：和会话行一样排，名字淡一档，行尾是结束的时刻。
    fn render_archived(
        &self,
        index: usize,
        item: &SideArchive,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let on = self
            .archive
            .as_ref()
            .is_some_and(|peek| peek.id == item.info.id && peek.machine == item.machine)
            && self.aside.is_none()
            && self.composer.is_none();
        let label = Self::archive_label(&item.machine, &item.info, cx);
        let mut tip = vec![label.to_string()];
        tip.push(match reason_text(&item.info) {
            Some(reason) => tf!(
                "{when} 结束 · {reason}",
                when = full_when(item.info.ended),
                reason
            ),
            None => tf!("{when} 结束", when = full_when(item.info.ended)),
        });
        if !item.info.last.is_empty() {
            tip.push(item.info.last.clone());
        }
        let tip = tip.join("\n");
        let (for_open, for_menu) = (item.clone(), item.clone());
        let view = cx.entity().downgrade();
        Self::row_shell(("hub-archived", index), on, false, cx)
            .pl(px(INDENT))
            .gap(px(9.))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.open_archive(&for_open, window, cx);
                this.cursor = super::Cursor::Archived;
            }))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .child(Self::archive_icon(&item.machine, &item.info, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .child(label),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(short_when(item.info.ended)),
            )
            .context_menu(move |menu, _, cx| {
                let resume = can_continue(&for_menu.machine, &for_menu.info, cx);
                let (go, del) = (view.clone(), view.clone());
                let (open, delete) = (for_menu.clone(), for_menu.clone());
                menu.when(resume, |menu| {
                    menu.item(
                        PopupMenuItem::new(tr("继续对话")).on_click(move |_, window, cx| {
                            go.update(cx, |this, cx| {
                                this.open_archive(&open, window, cx);
                                this.continue_archive(window, cx);
                            })
                            .ok();
                        }),
                    )
                })
                .item(
                    PopupMenuItem::new(tr("删除")).on_click(move |_, window, cx| {
                        del.update(cx, |this, cx| {
                            this.delete_archive(&delete.machine, &delete.info.id, window, cx)
                        })
                        .ok();
                    }),
                )
            })
            .into_any_element()
    }

    /// 右边显示一条归档存下的画面。
    pub(super) fn open_archive(
        &mut self,
        item: &SideArchive,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 右边显示着定时任务、新建会话页：换回来（会关掉显示着的归档，所以放在前面）
        self.leave_aside(cx);
        if self
            .archive
            .as_ref()
            .is_some_and(|peek| peek.id == item.info.id && peek.machine == item.machine)
        {
            return;
        }
        let Some(conn) = self.board.read(cx).archive_conn(&item.machine) else {
            let host = self.app.read(cx).machine_name(&item.machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        let (id, cols, rows) = (item.info.id.clone(), item.info.cols, item.info.rows);
        let body = match item.info.agent {
            // 对话会话：kuaid 从存下的记录推一份整的（编号是原来会话的）
            Some(_) => {
                let term = TermId {
                    machine: item.machine.clone(),
                    term: item.info.term.clone(),
                };
                let entry = item.entry.clone();
                let view = cx.new(|cx| ChatView::new(conn, term, entry.clone(), true, window, cx));
                let events = cx.subscribe(&view, move |_, _, event: &ChatEvent, cx| match event {
                    ChatEvent::OpenFile { path, at, dir } => cx.emit(Go::File {
                        entry: entry.clone(),
                        path: path.clone(),
                        at: *at,
                        dir: *dir,
                    }),
                    // 归档只读：没有输入框，不会转交
                    ChatEvent::HandOff { .. } => {}
                });
                ArchiveBody::Chat {
                    view,
                    _events: events,
                }
            }
            None => ArchiveBody::Screen(
                cx.new(|cx| TerminalView::archived(&conn, &id, cols, rows, window, cx)),
            ),
        };
        log::info!("会话页：查看归档 {id}");
        self.archive = Some(ArchivePeek {
            machine: item.machine.clone(),
            id,
            entry: item.entry.clone(),
            body,
        });
        cx.notify();
    }

    /// 不再显示归档（左边选了别的）。
    pub(super) fn close_archive(&mut self, cx: &mut Context<Self>) {
        if self.archive.take().is_some() {
            cx.notify();
        }
    }

    /// 显示着的那条归档现在的样子；已经不在了（删了、超出条数被删了）是 None。
    fn shown_archive(&self, cx: &App) -> Option<Archived> {
        let peek = self.archive.as_ref()?;
        self.board
            .read(cx)
            .archive(&peek.machine, &peek.id)
            .cloned()
    }

    /// 画之前：显示着的归档已经不在了（删了、超出条数被删了）就不显示。
    pub(super) fn sync_archive(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.archive.is_some() && self.shown_archive(cx).is_none() {
            self.archive = None;
        }
    }

    /// 「继续」：在原目录新开一个会话，接着这次对话；这条归档不再留着（新开的结束时会再归档）。对话会话
    /// 照原样恢复（见 [`Self::continue_agent`]）。
    pub(super) fn continue_archive(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.shown_archive(cx) else {
            return;
        };
        if info.agent.is_some() {
            return self.continue_agent(info, window, cx);
        }
        let machine = self
            .archive
            .as_ref()
            .map(|peek| peek.machine.clone())
            .unwrap_or_default();
        let Some(start) = resume_start(&machine, &info, cx) else {
            return;
        };
        let Some(peek) = self.archive.take() else {
            return;
        };
        log::info!("会话页：继续归档 {}（{}）", peek.id, info.program);
        let conn = self.board.read(cx).archive_conn(&peek.machine);
        // 主机认得的：程序接上了 kuaid 再删归档（会话号接不上时归档还在）；旧版的照原来马上删
        let later = (conn.as_ref()).is_some_and(|conn| conn.can(fr_core::protocol::CAP_TERM_SLEEP));
        let continued = later.then(|| peek.id.clone());
        let (dir, tree) = match info.made.clone() {
            // 为它新建的工作树：开在那里，删了的由 kuaid 照分支建回来
            Some(made) => (made.path.clone(), Some(super::Tree::Again(made))),
            None => (launch_dir(&peek.entry.path, &info.cwd), None),
        };
        let entry = peek.entry.clone();
        self.new_terminal_first(entry, dir, Some(start), None, tree, continued, window, cx);
        if let Some(conn) = conn.filter(|_| !later) {
            let delete = conn.archive_delete(&peek.id);
            cx.background_executor()
                .spawn(async move {
                    if let Err(err) = delete.await {
                        log::warn!("无法删除已继续的归档：{err:#}");
                    }
                })
                .detach();
        }
        cx.notify();
    }

    /// 对话会话的「继续」：请 kuaid 照存下的样子恢复（同一份记录、同一个程序会话号），序号用这个仓库里
    /// 现在空着的；恢复了的归档 kuaid 自己去掉。
    fn continue_agent(&mut self, info: Archived, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agent) = info.agent else {
            return;
        };
        let Some(peek) = self.archive.take() else {
            return;
        };
        let Some(conn) = self.board.read(cx).archive_conn(&peek.machine) else {
            let host = self.app.read(cx).machine_name(&peek.machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        log::info!("会话页：继续归档 {}（对话会话 {}）", peek.id, info.term);
        let entry = peek.entry.clone();
        let machine = peek.machine.clone();
        cx.spawn_in(window, async move |this, cx| {
            let opened: Result<(u32, String), String> = async {
                let number = free_slot(&this, &conn, &entry, cx).await?;
                let open = fr_core::agent::Open {
                    agent,
                    key: terminal::session_key(&entry.path, number),
                    cwd: info.cwd.clone(),
                    archive: info.id.clone(),
                    ..Default::default()
                };
                let opened = conn
                    .agent_open(&open)
                    .await
                    .map_err(|err| format!("{err:#}"))?;
                Ok((number, opened.id))
            }
            .await;
            this.update_in(cx, |this, window, cx| match opened {
                Ok((number, term)) => {
                    let slot = TermSlot { entry, number };
                    let id = TermId { machine, term };
                    this.show_agent(slot, id, conn, window, cx);
                }
                Err(err) => {
                    let text = tf!("无法继续：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 删除一条归档（先问一句）。
    pub(super) fn delete_archive(
        &mut self,
        machine: &str,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = cx.entity().downgrade();
        let (machine, id) = (machine.to_string(), id.to_string());
        fr_ui::ui::confirm_in(
            tr("删除归档？").to_string(),
            tr("删除后无法恢复。").to_string(),
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                view.update(cx, |this, cx| this.delete_now(&machine, &id, window, cx))
                    .ok();
            },
        );
    }

    fn delete_now(&mut self, machine: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.board.read(cx).archive_conn(machine) else {
            let host = self.app.read(cx).machine_name(machine);
            let text = tf!("{host} 未连接。", host);
            window.push_notification(Notification::warning(text), cx);
            return;
        };
        if self
            .archive
            .as_ref()
            .is_some_and(|peek| peek.id == id && peek.machine == machine)
        {
            self.archive = None;
            self.focus.focus(window, cx);
        }
        let delete = conn.archive_delete(id);
        cx.spawn_in(window, async move |_, cx| {
            if let Err(err) = delete.await {
                cx.update(|window, cx| {
                    let text = tf!("无法删除归档：{err}", err = format!("{err:#}"));
                    window.push_notification(Notification::error(text).autohide(false), cx);
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    /// 连着主机：能归档。
    pub(super) fn can_archive(&self, row: &Row, cx: &App) -> bool {
        self.board.read(cx).conn(&row.id.machine).is_some()
    }

    /// 点行上的 × 是归档：在跑 AI 程序的会话（主机的 kuaid 能归档的话）。别的是结束。
    pub(super) fn closes_by_archive(&self, row: &Row, cx: &App) -> bool {
        row.alive && row.program() == Program::Agent && self.can_archive(row, cx)
    }

    /// 左栏行上的 ×。
    pub(super) fn close_tab(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.find(slot, cx) {
            Some(row) if self.closes_by_archive(&row, cx) => self.archive_term(slot, window, cx),
            _ => self.end(slot, window, cx),
        }
    }

    /// 右键「归档」：请 kuaid 存下再结束。
    pub(super) fn archive_term(
        &mut self,
        slot: &TermSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.find(slot, cx) else {
            return;
        };
        if !self.can_archive(&row, cx) {
            return self.end(slot, window, cx);
        }
        log::info!("会话页：归档 {}", row.id.term);
        self.finish_term(slot, &row.id, true, window, cx);
    }

    /// 右边显示着归档时画的（顶栏和会话的一样，第五版 `.mh`）：「仓库 / 名字」和对话、终端切换，
    /// 横幅（什么时候、为什么归档，「继续」「删除」），存下的画面或对话。
    pub(super) fn render_archive(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let peek = self.archive.as_ref()?;
        let info = self.shown_archive(cx)?;
        let theme = cx.theme();
        let (bg, border, muted, fg) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.foreground,
        );
        let tones = ui::tones(cx);
        let temp = fr_core::protocol::is_session_dir(&peek.entry.path);
        let place: SharedString = match temp {
            true => tr("临时会话").into(),
            false => self.app.read(cx).repo_name(&peek.entry),
        };
        let chip = match temp {
            true => ui::temp_chip(17., cx),
            false => ui::repo_chip(&place, 17., cx),
        };
        let label = Self::archive_label(&peek.machine, &info, cx);
        let header = h_flex()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(20.))
            .pr(px(12.))
            .gap(px(6.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .text_size(ui::text_px(14.))
                    .child(chip)
                    .child(
                        ui::clipped("archive-place", place)
                            .flex_none()
                            .max_w(px(240.))
                            .text_color(muted),
                    )
                    .child(div().flex_none().text_color(tones.dim).child("/"))
                    .child(
                        ui::clipped("archive-title", label)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg),
                    ),
            );
        let detail = match reason_text(&info) {
            Some(reason) => tf!(
                "· {when} 结束 · {reason}",
                when = full_when(info.ended),
                reason
            ),
            None => tf!("· {when} 结束", when = full_when(info.ended)),
        };
        let resume = can_continue(&peek.machine, &info, cx);
        let (machine, archive_id) = (peek.machine.clone(), peek.id.clone());
        let icon = Icon::new(IconName::Archive).size(px(14.));
        // 和定时任务结束的横幅一样：次要的在前，主操作「继续对话」在最右
        let banner = ui::banner("archive-detail", icon, tr("已归档"), detail, cx)
            .child(
                Button::new("archive-delete")
                    .small()
                    .ghost()
                    .label(tr("删除"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.delete_archive(&machine, &archive_id, window, cx)
                    })),
            )
            .when(resume, |banner| {
                banner.child(
                    Button::new("archive-continue")
                        .small()
                        .primary()
                        .label(tr("继续对话"))
                        .tooltip(match info.agent {
                            Some(_) => tr("恢复这个会话，接着对话"),
                            None => tr("在原目录新开会话，接着这次对话"),
                        })
                        .on_click(
                            cx.listener(|this, _, window, cx| this.continue_archive(window, cx)),
                        ),
                )
            });
        let body = match &peek.body {
            ArchiveBody::Chat { view, .. } => div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(view.clone())
                .into_any_element(),
            // 存下的画面和会话的终端一样放在圆角框里
            ArchiveBody::Screen(view) => div()
                .relative()
                .flex_1()
                .min_h_0()
                .mx(px(12.))
                .mb(px(12.))
                .p(px(4.))
                .rounded(px(12.))
                .border_1()
                .border_color(border)
                .bg(bg)
                .overflow_hidden()
                .child(view.clone())
                .into_any_element(),
        };
        Some(
            v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(bg)
                .child(header)
                .child(banner)
                .child(body)
                .into_any_element(),
        )
    }
}

/// 这个仓库里没用的最小序号，终端和对话会话一起排：kuaid 现有的（它可能刚被拉起来，列表还没推过来）、
/// 列表里的、正在开的都算。
pub(super) async fn free_slot(
    this: &WeakEntity<TermOverview>,
    conn: &Connection,
    entry: &RepoEntry,
    cx: &mut AsyncWindowContext,
) -> Result<u32, String> {
    let terms = conn.term_list().await.map_err(|err| format!("{err:#}"))?;
    let mut used: Vec<u32> = terms
        .iter()
        .filter_map(|term| terminal::session_number(&entry.path, &term.key))
        .collect();
    this.update(cx, |this, cx| {
        if let Some((_, rows)) = repo_in(&this.hub(cx), entry) {
            used.extend(rows.iter().map(|row| row.number));
        }
        let opening = this.opening.iter().filter(|slot| slot.entry == *entry);
        used.extend(opening.map(|slot| slot.number));
    })
    .map_err(|err| err.to_string())?;
    Ok(free_number(&used))
}

#[cfg(test)]
mod tests {
    use super::{launch_dir, resume_command, sub_dir};

    #[test]
    fn 继续的命令_带上会话号和预设里的参数() {
        let id = "0f9c2a1e-1b2c-4d5e-8f90-123456789abc";
        assert_eq!(
            resume_command("claude", "claude --settings x.json", id).unwrap(),
            format!("claude --settings x.json --resume {id}")
        );
        assert_eq!(
            resume_command("codex", "codex --no-alt-screen", id).unwrap(),
            format!("codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("codex", "codex", id).unwrap(),
            format!("codex resume {id}")
        );
        assert_eq!(
            resume_command(
                "opencode",
                "opencode --standalone",
                "ses_e03a37fc7ffecvErZYYv2J"
            )
            .unwrap(),
            "opencode --standalone --session ses_e03a37fc7ffecvErZYYv2J"
        );
        assert_eq!(
            resume_command("agy", "agy", id).unwrap(),
            format!("agy --conversation {id}")
        );
        assert_eq!(resume_command("gemini", "gemini", id), None);
    }

    #[test]
    fn 会话开在仓库的哪个子目录() {
        assert_eq!(sub_dir("C:/repo", "c:\\Repo\\crates\\app"), "crates/app");
        assert_eq!(sub_dir("C:/repo", "C:/repo"), "");
        assert_eq!(sub_dir("C:/repo", "C:/repo2/x"), "");
        assert_eq!(sub_dir("/home/a/repo", "/home/a/repo/src/"), "src");
        assert_eq!(sub_dir("/home/a/repo", "/home/a/Repo/src"), "");
        // Linux 上反斜杠是名字里的字符，不当分隔符
        assert_eq!(sub_dir("/home/a/repo", "/home/a/repo/a\\b"), "a\\b");
    }

    #[test]
    fn 重开会话的目录_仓库外的工作树给完整路径_不退回仓库根() {
        assert_eq!(launch_dir("C:/repo", "C:\\repo\\src"), "src");
        assert_eq!(launch_dir("C:/repo", "c:\\Repo"), "", "就是仓库根");
        assert_eq!(launch_dir("C:/repo", ""), "", "不知道");
        assert_eq!(launch_dir("C:/repo", "D:/trees/fix"), "D:/trees/fix");
        assert_eq!(
            launch_dir("/home/a/repo", "/home/a/repo-fix"),
            "/home/a/repo-fix"
        );
        assert_eq!(launch_dir("/home/a/repo", "/home/a/repo/"), "");
    }
}
