//! 内置终端：画面（alacritty 仿真，自己画）、按键和输入法、链接、粘贴附件；各窗口共用的终端情况（TermBoard）、
//! 分屏、结束程序前的确认。

pub mod term_board;
pub mod term_end;
pub mod term_look;
pub mod term_split;
pub mod terminal;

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
    ext_tools, fonts, graph_paint, history, hooks, instance, keymap, link_open, machines, mapping,
    notes, open_dir, open_with, packaging, palette, port_forward, presets, proxy, redirect_guard,
    secrets, settings, shell, side_split, ssh_state, task_state, term_memory, text, toast, ui,
    web_serve, win, zoom,
};
