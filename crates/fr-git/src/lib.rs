//! Git 页：历史、本地修改、文件、分支和子仓库、合并和整理，仓库的终端页；仓库列表的行、扫描目录、克隆。

pub mod clone;
pub mod repo;
pub mod repo_rows;
pub mod repo_scan;

#[allow(unused_imports)]
use fr_term::{term_board, term_end, term_look, term_split, terminal};
#[cfg(target_os = "linux")]
#[allow(unused_imports)]
use fr_ui::signals;
#[allow(unused_imports)]
use fr_ui::{
    CloseTab, DiffExtendDown, DiffExtendUp, DiffLineDown, DiffLineUp, Fetch, FindCommit,
    FocusSwitch, FocusSwitchBack, GoBack, GoForward, GoToHead, NewBranch, NewTerminal, NextProgram,
    NextTab, OpenSettings, OpenTerminal, OpenTerminalRepo, PickNewTerminal, PopStash, PrevProgram,
    PrevTab, Pull, Push, QuickOpen, Refresh, RenameTerminal, SaveFile, ShowChanges, ShowFiles,
    ShowHistory, ShowTerminals, StashChanges, ToggleFrameOverlay, TogglePreview, ToggleSidebar,
    app_state, app_title, appearance, autostart, browser, copies, desktop, diagnose, elevate,
    ext_tools, fonts, graph_paint, history, hooks, images, instance, keymap, link_open, machines,
    mapping, notes, open_dir, open_with, packaging, palette, port_forward, presets, proxy,
    quota_state, redirect_guard, secrets, settings, shell, side_split, ssh_state, task_state,
    term_memory, text, toast, ui, web_serve, win, ws_links, zoom,
};
