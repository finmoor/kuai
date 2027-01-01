//! Kuai 界面的底层：组件和配色、设置、应用状态（主机、连接）、预设、键位表、打开文件和网址、本机副本，
//! 以及全局的动作。上层的包（终端、Git、对话、定时任务、SSH、主程序）都建在它上面；改上层时不用重编它。

pub mod ai_pick;
pub mod app_state;
pub mod appearance;
pub mod autostart;
pub mod browser;
pub mod caps;
pub mod clock;
pub mod code_copy;
pub mod copies;
pub mod desktop;
pub mod diagnose;
pub mod dropper;
pub mod elevate;
pub mod enlarge;
pub mod ext_tools;
pub mod failure;
pub mod find_bar;
pub mod fit_row;
pub mod floating;
pub mod fonts;
pub mod forge_site;
pub mod graph_paint;
pub mod history;
pub mod hooks;
pub mod http;
pub mod images;
pub mod instance;
pub mod keymap;
pub mod kinds;
pub mod lay;
pub mod leave;
pub mod link_open;
pub mod linked_text;
pub mod lit;
pub mod logo;
mod look_sync;
pub mod machines;
pub mod mapping;
pub mod marks;
pub mod menu_at;
pub mod notes;
pub mod open_dir;
pub mod open_with;
pub mod packaging;
pub mod palette;
pub mod pdf_page;
pub mod pick;
pub mod plugin_commands;
pub mod plugin_form;
pub mod plugin_host;
pub mod plugin_links;
pub mod plugin_work;
mod plugins_settings;
pub mod port_forward;
pub mod prefs;
mod preset_form;
pub mod presets;
pub mod proxy;
pub mod quota_state;
pub mod redirect_guard;
pub mod repo_pick;
pub mod roll;
pub mod runner;
mod secret_pick;
pub mod secrets;
pub mod settings;
pub mod shell;
pub mod side_row;
pub mod side_split;
#[cfg(target_os = "linux")]
pub mod signals;
pub mod ssh_state;
pub mod strip;
pub mod sync;
pub mod task_state;
pub mod text;
pub mod toast;
pub mod ui;
pub mod web_serve;
pub mod win;
pub mod ws_links;
pub mod zoom;

// 全局的动作：快捷键、菜单触发，由上层（工作区、各页）接
gpui_kit::actions!(
    kuai,
    [
        ToggleFrameOverlay,
        Refresh,
        CloseTab,
        NextTab,
        PrevTab,
        FindCommit,
        QuickOpen,
        ShowChanges,
        ShowHistory,
        OpenSettings,
        OpenTerminal,
        NewTerminal,
        ToggleSidebar,
        ShowFiles,
        SaveFile,
        TogglePreview,
        GoBack,
        GoForward,
        ShowTerminals,
        ShowSsh,
        PickNewTerminal,
        GoToHead,
        NextProgram,
        PrevProgram,
        DiffLineUp,
        DiffLineDown,
        DiffExtendUp,
        DiffExtendDown,
        Fetch,
        Pull,
        Push,
        StashChanges,
        PopStash,
        NewBranch,
        FocusSwitch,
        FocusSwitchBack,
        RenameTerminal,
        OpenTerminalRepo,
        AddSshHost
    ]
);

/// 窗口标题里的程序名：开发版后面写明是哪一个（见 `fr_core::profile`）。
pub fn app_title() -> String {
    format!("Kuai{}", fr_core::profile::suffix())
}
