//! 仓库页里和会话有关的：在仓库里（或它的子目录里）新建会话的菜单，交给会话页去开（会话都在那里，
//! 见 `RepoEvent::NewTerminal`）；这个仓库的会话从主窗口的实时列表（[`TermBoard`]）里读，详情栏、
//! 移除工作树前看它；Git、文件两页之间的切换。

use std::rc::Rc;

use fr_term::term_board::{BoardHandle, Row as TermRow, TermBoard};
use fr_ui::presets::{self, Start};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Page, RepoView};

/// 仓库页记着的主窗口的实时终端列表（没有主窗口的地方是 None）。
#[derive(Default)]
pub(super) struct Terminals {
    board: Option<Entity<TermBoard>>,
}

/// 在 `view` 这个仓库里的 `dir` 目录（相对仓库根，空的是仓库根）新建终端的菜单（见 [`presets::menu`]），
/// 选了就在那里开；`place` 写在「运行命令」对话框的标题里（见 [`RepoView::launch_place`]）。
pub(super) fn launch_menu(
    view: WeakEntity<RepoView>,
    place: SharedString,
    dir: String,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    let host = view.clone();
    let on_start: presets::OnStart = Rc::new(move |start, window, cx| {
        view.update(cx, |this, cx| {
            this.new_terminal_with(dir.clone(), start, window, cx)
        })
        .ok();
    });
    // 列仓库所在的那台主机的预设
    move |popup, window, cx| {
        let machine = host
            .upgrade()
            .map(|view| fr_ui::machines::machine_of(&view.read(cx).entry).to_string())
            .unwrap_or_default();
        presets::menu(
            popup,
            machine.into(),
            place.clone(),
            on_start.clone(),
            window,
            cx,
        )
    }
}

impl RepoView {
    /// 这个仓库里的会话（会话页里列的；定时任务开出来的不算）。
    pub(super) fn sessions(&self, cx: &App) -> Vec<TermRow> {
        (self.terminals.board.as_ref())
            .and_then(|board| board.read(cx).terms_of(&self.entry))
            .unwrap_or_default()
            .into_iter()
            .filter(|row| row.task.is_none())
            .collect()
    }

    /// 这个仓库的会话里有几个的程序还在跑。
    pub(super) fn terminals_running(&self, cx: &App) -> usize {
        self.sessions(cx).iter().filter(|row| row.alive).count()
    }

    /// 跟着主窗口的那份实时终端列表走（变了就重画）。建视图时调用。
    pub(super) fn follow_board(&mut self, cx: &mut Context<Self>) {
        let Some(board) = cx
            .try_global::<BoardHandle>()
            .map(|handle| handle.0.clone())
        else {
            return;
        };
        let observe = cx.observe(&board, |this, _, cx| {
            // 主机上的插件、指定的托管平台变了，是随会话列表推来的
            this.openers_changed(cx);
            this.previews_changed(cx);
            this.sync_forges(cx);
            cx.notify();
        });
        self._subscriptions.push(observe);
        self.terminals.board = Some(board);
    }

    /// 到 Git 页（标题栏的「Git」、文件页的「打开仓库」）。
    pub fn show_git_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(Page::Git, window, cx);
    }

    /// 切到 Git 或文件页。到文件页时焦点放到打开的文件（没有就是目录树）上。
    pub(super) fn show_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        // 焦点还留在看不见的那一页上的话，键盘就没反应了（或者改到看不见的文件里去）
        let stray = match self.page {
            Page::Files => page != Page::Files && self.files_focused(window, cx),
            Page::Git => false,
        };
        if stray {
            window.blur(cx);
        }
        let from = std::mem::replace(&mut self.page, page);
        match page {
            Page::Files => {
                self.focus_files(window, cx);
                if from != Page::Files {
                    self.refresh_files(cx);
                }
            }
            Page::Git => self.pump_forges(cx),
        }
        if from != page {
            cx.emit(super::RepoEvent::Page);
        }
        cx.notify();
    }

    /// Ctrl+Shift+E：切到文件页；已经在文件页就把焦点放到目录树上。
    pub fn show_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Files {
            self.files.focus.focus(window, cx);
            return;
        }
        self.show_page(Page::Files, window, cx);
    }

    /// 再开一个终端，开在仓库里的 `dir` 目录（相对仓库根，空的是仓库根；文件页的「终端」、目录树的
    /// 「在此新建终端」），在新开的 shell 里输入 `start`（None 是只开 shell）。会话都在会话页里：
    /// 交给主窗口到那里开。
    pub(super) fn new_terminal_with(
        &mut self,
        dir: String,
        start: Option<Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 预设的命令里用了 `$branch` 这类变量：按当前的分支、HEAD 换（右键菜单里点的已经换过了）
        let start = match start.map(|start| self.expand_start(start, cx)).transpose() {
            Ok(start) => start,
            Err(text) => {
                window.push_notification(fr_ui::failure::from_text(&text), cx);
                return;
            }
        };
        cx.emit(super::RepoEvent::NewTerminal {
            entry: self.entry.clone(),
            dir,
            start,
        });
    }

    /// 再开一个终端（侧栏的「新终端」、Ctrl+Shift+`），运行「默认运行」的那个预设。
    pub(crate) fn new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = presets::default_start(fr_ui::machines::machine_of(&self.entry), cx);
        self.new_terminal_with(String::new(), start, window, cx);
    }

    /// 在仓库根新开一个终端，输入 `start`（None 是只开 shell）：给预设设的快捷键。
    pub fn new_terminal_running(
        &mut self,
        start: Option<Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_terminal_with(String::new(), start, window, cx);
    }

    /// 在仓库里的 `dir` 目录（相对仓库根，空的是仓库根）新建终端的菜单：文件页工具栏的「终端」、目录树
    /// 右键的「在此新建终端」也用它。「运行命令」对话框的标题写这个目录。
    pub(super) fn presets_menu_in(
        &self,
        dir: String,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        launch_menu(cx.entity().downgrade(), self.launch_place(&dir, cx), dir)
    }

    /// 「运行命令」对话框的标题里写的开在哪：仓库根是仓库名，子目录是它相对仓库根的路径。
    pub(super) fn launch_place(&self, dir: &str, cx: &App) -> SharedString {
        match dir.is_empty() {
            true => self.app.read(cx).repo_name(&self.entry),
            false => dir.to_string().into(),
        }
    }
}
