//! 定时任务的界面：任务页、新建和编辑的对话框、主机页的常驻进程一栏、Windows 密码。状态在 fr-ui 的 `task_state`。

pub mod tasks;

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
