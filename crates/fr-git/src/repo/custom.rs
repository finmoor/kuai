//! 自定义命令：新建终端的预设（`presets.rs`）除了出现在新建终端的菜单里，还可以出现在提交、分支、
//! 文件的右键菜单里，命令里的 `$sha`、`$branch`、`$file`、`$repo`、`$remote` 换成点的那个对象。
//!
//! 最用得上的是把对象交给终端里的 AI：「让 Claude Code 评审此提交」就是 `claude "评审提交 $sha"`
//! 在新终端里跑。菜单里只写名称和图标，不写命令。默认开一个终端运行；勾了「在后台运行」的不开
//! 终端，交给 kuaid 在仓库目录里用 sh 执行（`repo.custom.run`），输出显示在底部的「输出」里。

use fr_core::i18n::tr;
use fr_core::tf;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use fr_core::write::{self, Write, WriteAsk};
use fr_ui::presets::{self, Place, Preset, Vars};

use super::RepoView;

/// 右键点的是什么：没有的那几样空着。
#[derive(Clone, Default)]
pub(super) struct At {
    pub(crate) sha: Option<String>,
    pub(crate) branch: Option<String>,
    pub(crate) file: Option<String>,
}

impl At {
    pub(super) fn commit(id: &str) -> Self {
        Self {
            sha: Some(id.to_string()),
            ..Self::default()
        }
    }

    pub(super) fn branch(name: &str) -> Self {
        Self {
            branch: Some(name.to_string()),
            ..Self::default()
        }
    }

    pub(super) fn file(path: &str) -> Self {
        Self {
            file: Some(path.to_string()),
            ..Self::default()
        }
    }
}

/// 把这种对象的自定义命令加到右键菜单的最下面（没有就不加）。在构建菜单的回调里调。
pub(super) fn items(
    menu: PopupMenu,
    view: &WeakEntity<RepoView>,
    place: Place,
    at: At,
    cx: &App,
) -> PopupMenu {
    // 仓库所在的那台主机的预设
    let machine = view
        .upgrade()
        .map(|view| fr_ui::machines::machine_of(&view.read(cx).entry).to_string())
        .unwrap_or_default();
    let commands = presets::for_place(&machine, place, cx);
    if commands.is_empty() {
        return menu;
    }
    let mut menu = menu.separator();
    for preset in commands {
        let icon =
            presets::icon(&preset.icon).text_color(presets::color(&preset.icon, preset.hue, cx));
        let (view, at) = (view.clone(), at.clone());
        menu = menu.item(PopupMenuItem::new(preset.name.clone()).icon(icon).on_click(
            move |_, window, cx| {
                let (preset, at) = (preset.clone(), at.clone());
                view.update(cx, |this, cx| this.run_custom(preset, at, window, cx))
                    .ok();
            },
        ));
    }
    menu
}

impl RepoView {
    /// 命令里的变量换成什么：没点着的那几样用当前的（当前分支、HEAD）。
    pub(super) fn custom_vars(&self, at: &At, cx: &App) -> Vars {
        let status = self.status.as_ref();
        let branch = at
            .branch
            .clone()
            .or_else(|| status.and_then(|s| s.branch.clone()))
            .unwrap_or_default();
        let sha = at
            .sha
            .clone()
            .or_else(|| {
                // 点的是分支：它指着的提交
                at.branch.as_ref().and_then(|name| {
                    self.refs
                        .branches
                        .iter()
                        .chain(&self.refs.remotes)
                        .find(|b| b.name == *name)
                        .map(|b| b.target.clone())
                })
            })
            .or_else(|| status.and_then(|s| s.head.clone()))
            .unwrap_or_default();
        Vars {
            sha,
            branch,
            file: at.file.clone().unwrap_or_default(),
            repo: self.app.read(cx).repo_name(&self.entry).to_string(),
            remote: self.web_remote(),
        }
    }

    /// 运行一条自定义命令：变量换好以后，在新终端里输入，或者在后台执行。
    pub(super) fn run_custom(
        &mut self,
        preset: Preset,
        at: At,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 后台运行由 kuaid 用 sh 跑，终端里按终端的 shell 引用
        let shell = match preset.background {
            true => fr_core::task::Shell::Posix,
            false => self.terminal_shell(cx),
        };
        let command = match presets::expand(&preset.command, &self.custom_vars(&at, cx), shell) {
            Ok(command) => command,
            Err(text) => {
                window.push_notification(Notification::error(text).autohide(false), cx);
                return;
            }
        };
        if !preset.background {
            let start = presets::Start {
                command,
                ..presets::Start::of(&preset)
            };
            // 变量已经换过：不经 new_terminal_with，免得值里的 `$file` 之类再被换一遍
            let _ = window;
            cx.emit(super::RepoEvent::NewTerminal {
                entry: self.entry.clone(),
                dir: String::new(),
                start: Some(start),
            });
            return;
        }
        // kuaid 在仓库根目录里用 sh 跑（本机和主机上都是）：工具栏上有「取消」，会连同子进程一起结束
        let ask = WriteAsk::new(&self.entry.path, Write::Custom(write::Custom { command }));
        let name = preset.name.clone();
        self.run_write_with(
            preset.name,
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| match result {
                Ok(_) => {
                    let text = tf!("「{name}」已完成", name = name.as_str());
                    // 后台运行的命令只有这里看得到输出：通知留着，等人点「查看输出」或关掉
                    // （和推送成功带「创建合并请求」的那条一样）
                    let note = match this.output_opener(cx) {
                        Some(open) => fr_ui::ui::action_note(
                            gpui_kit::component::notification::NotificationType::Success,
                            text,
                            move |_, _, cx| {
                                let (open, me) = (open.clone(), cx.entity().downgrade());
                                gpui_kit::component::button::Button::new("custom-output")
                                    .label(tr("查看输出"))
                                    .on_click(move |_, window, cx| {
                                        open(window, cx);
                                        me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                    })
                            },
                        ),
                        None => Notification::success(text),
                    };
                    window.push_notification(note, cx);
                }
                // 是自己写的命令：不按 git 的报错解释
                Err(text) => {
                    let title = tf!("「{name}」失败", name = name.as_str());
                    let note = Notification::error(tr("命令的输出如下。"))
                        .title(title.clone())
                        .autohide(false);
                    let note =
                        super::ops::with_detail_and(note, &title, &text, this.output_opener(cx));
                    window.push_notification(note, cx);
                }
            }),
        );
    }

    /// 给预设设的快捷键、新建终端菜单里选了预设：命令里要是用了变量，按当前的分支、HEAD 换。
    pub(super) fn expand_start(
        &self,
        start: presets::Start,
        cx: &App,
    ) -> Result<presets::Start, String> {
        if !start.command.contains('$') {
            return Ok(start);
        }
        let vars = self.custom_vars(&At::default(), cx);
        Ok(presets::Start {
            command: presets::expand(&start.command, &vars, self.terminal_shell(cx))?,
            ..start
        })
    }

    /// 仓库里新开的终端用哪种 shell：本机看设置里选的；Windows 主机看 kuaid 说的默认 shell（sshd
    /// 配的，旧版 kuaid 不说，按 PowerShell），别的是 sh 一类。
    fn terminal_shell(&self, cx: &App) -> fr_core::task::Shell {
        let program = match &self.entry.server {
            None if cfg!(windows) => fr_ui::shell::local_shell_command(&self.app, cx)
                .into_iter()
                .next()
                .unwrap_or_default(),
            None => return fr_core::task::Shell::Posix,
            Some(id) => match self.app.read(cx).status(id) {
                fr_ui::app_state::ConnStatus::Ready(conn) if conn.hello.os == "windows" => {
                    conn.hello.shell.clone()
                }
                _ => return fr_core::task::Shell::Posix,
            },
        };
        windows_shell(&program)
    }
}

/// Windows 上的 shell 程序按哪种规则引用参数。空（不知道）按 PowerShell：kuaid 找不到 sshd 配的
/// 就先找它。
fn windows_shell(program: &str) -> fr_core::task::Shell {
    use fr_core::task::Shell;
    let name = (program.rsplit(['\\', '/']).next())
        .unwrap_or_default()
        .to_lowercase();
    match name.trim_end_matches(".exe") {
        "cmd" => Shell::Cmd,
        "" | "pwsh" | "powershell" => Shell::PowerShell,
        _ => Shell::Posix,
    }
}

#[cfg(test)]
mod tests {
    use super::windows_shell;
    use fr_core::task::Shell;

    #[test]
    fn 按主机实际的_shell_引用() {
        assert_eq!(windows_shell(r"C:\Windows\System32\cmd.exe"), Shell::Cmd);
        assert_eq!(
            windows_shell(r"C:\Program Files\Git\bin\bash.exe"),
            Shell::Posix
        );
        assert_eq!(
            windows_shell(r"C:\Program Files\PowerShell\7\pwsh.exe"),
            Shell::PowerShell
        );
        // 旧版 kuaid 不说：照它默认的 PowerShell
        assert_eq!(windows_shell(""), Shell::PowerShell);
    }
}
