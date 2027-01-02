//! 等代理、预设的程序找不到时终端上面的提示条。

use fr_core::program::Program;
use gpui_kit::component::button::ButtonVariants as _;

use super::*;

/// 预设的程序在主机上找不到时终端上面那条提示。
#[derive(Clone)]
pub(super) struct MissingTool {
    text: SharedString,
    /// 安装命令（认得的几个常用程序才有）
    install: Option<SharedString>,
}

/// 这一行是不是 shell 说找不到 `word` 这个命令（[`fr_core::programs::not_found_line`]）。
pub(super) fn not_found_line(line: &str, word: &str) -> bool {
    fr_core::programs::not_found_line(line, word)
}

/// 常用的几个程序的安装命令，和装的时候要不要 npm：和「AI 程序」的安装按钮同一份
/// （[`fr_core::programs::install_for`]）。`windows` 是那里的 shell 在 Windows 上。
pub(super) fn install_command(on: &Place, word: &str, windows: bool) -> Option<(String, bool)> {
    fr_core::programs::install_for(&on.host, word, windows, on.proxied)
}

/// 终端开在哪台主机上。
#[derive(Default)]
pub(super) struct Place {
    /// 机器标识
    pub host: String,
    /// 不是本机
    pub remote: bool,
    /// 设了代理
    pub proxied: bool,
}

/// 把用户目录下的 `dir`（程序表的 `user_bin`，`.local/bin`）加进用户的 PATH。Windows 上 Claude Code
/// 的官方安装脚本装在那里，却不把它加进 PATH（只提示去系统设置里加），装完新开终端还是找不到 claude。
/// 同样交给 `powershell`；不写 `$env:`，Git Bash 会把双引号里的 `$` 当成变量展开。
pub(super) fn add_user_bin(dir: &str) -> String {
    let dir = dir.replace('/', "\\");
    format!(
        r#"powershell -NoProfile -Command "[Environment]::SetEnvironmentVariable('Path', ([string][Environment]::GetEnvironmentVariable('Path', 'User')).TrimEnd(';') + ';' + [Environment]::GetFolderPath('UserProfile') + '\{dir}', 'User')""#
    )
}

/// 本机（Windows）装过程序 `word`，只是用户目录下的 `user_bin` 不在 PATH 中：给那个目录。
pub(super) fn off_path(word: &str) -> Option<(Program, &'static str)> {
    if !cfg!(windows) {
        return None;
    }
    let program = Program::by_bin(word)?;
    let dir = program.spec().setup.user_bin?;
    let home = std::path::PathBuf::from(std::env::var_os("USERPROFILE")?);
    let exe = (dir.split('/').fold(home, |path, part| path.join(part)))
        .join(format!("{}.exe", program.bin()));
    exe.is_file().then_some((program, dir))
}

/// 找不到的是哪个程序：常用的几个给出安装命令，装好后再运行一次登录。`windows` 见 [`install_command`]。
pub(super) fn missing_tool(on: &Place, word: &str, name: &str, windows: bool) -> MissingTool {
    // 本机的终端里找不到、其实已经装了：给加进 PATH 的命令（kuaid 新开终端时从注册表现读环境变量，
    // 加完新开的终端就找得到）
    if let Some((program, dir)) = off_path(word).filter(|_| !on.remote && windows) {
        let shown = format!("%USERPROFILE%\\{}", dir.replace('/', "\\"));
        return MissingTool {
            text: tf!(
                "{program} 所在的 {dir} 不在 PATH 中。请运行下方命令，再打开新终端：",
                program = program.name,
                dir = shown
            )
            .into(),
            install: Some(add_user_bin(dir).into()),
        };
    }
    let install = install_command(on, word, windows);
    let missing = match on.remote {
        true => tf!("主机上未找到 {word}（{name} 可能未安装）。", word, name),
        false => tf!("本机未找到 {word}（{name} 可能未安装）。", word, name),
    };
    let then = match &install {
        Some((_, false)) => tf!("请用下方命令安装，再运行 {word} 登录：", word),
        Some((_, true)) => tf!(
            "请用下方命令安装（需 Node.js 和 npm），再运行 {word} 登录：",
            word
        ),
        None => tr("请先安装。").to_string(),
    };
    MissingTool {
        text: fr_core::i18n::sentences([missing.as_str(), &then]).into(),
        install: install.map(|(command, _)| command.into()),
    }
}

impl TerminalView {
    /// 要运行的命令在等代理：终端最上面一条，等了多久，去设置、取消。
    pub(super) fn render_wait(
        &self,
        wait: &fr_core::proxy::Wait,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let bar = fr_ui::ui::tones(cx).card;
        let text = match wait.run.is_empty() {
            true => tf!(
                "代理 {proxy} 尚未就绪，就绪后运行命令。",
                proxy = wait.proxy
            ),
            false => tf!(
                "代理 {proxy} 尚未就绪，就绪后运行 {run}。",
                proxy = wait.proxy,
                run = wait.run
            ),
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .top_0()
            .px(px(PADDING))
            .py_1()
            .bg(bar)
            .text_xs()
            .text_color(fg)
            .child(
                h_flex()
                    .gap_2()
                    .child(fr_ui::marks::sticks(15.))
                    .child(div().flex_1().min_w_0().whitespace_normal().child(text))
                    .child(
                        div()
                            .flex_none()
                            .text_color(muted)
                            .child(fr_ui::proxy::waited(wait.since)),
                    )
                    .child(
                        gpui_kit::component::button::Button::new("proxy-settings")
                            .secondary()
                            .xsmall()
                            .label(tr("代理设置…"))
                            .on_click(|_, _, cx| fr_ui::proxy::open_settings(cx)),
                    )
                    .child(
                        gpui_kit::component::button::Button::new("proxy-cancel")
                            .secondary()
                            .xsmall()
                            .label(tr("取消"))
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_wait(cx))),
                    ),
            )
            .into_any_element()
    }

    /// 预设的程序没装：终端最上面一条，写清楚、给安装命令（可复制），右边可以关掉。
    pub(super) fn render_missing(
        &self,
        missing: MissingTool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let bar = fr_ui::ui::tones(cx).card;
        div()
            .flex_none()
            .w_full()
            .px(px(PADDING))
            .py_1()
            .bg(bar)
            .text_xs()
            .text_color(fg)
            .child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().whitespace_normal().child(missing.text.clone()))
                            .children(missing.install.map(|command| {
                                let copied = command.clone();
                                // 终端窄时按钮折到命令下面
                                h_flex()
                                    .flex_wrap()
                                    .gap_2()
                                    // 长的命令（加进 PATH 那条）在框里折行
                                    .child(
                                        div()
                                            .min_w_0()
                                            .whitespace_normal()
                                            .font_family(fr_ui::fonts::mono())
                                            .text_color(muted)
                                            .child(command.clone()),
                                    )
                                    // 点击即在此终端中运行，提示条随之收起
                                    .child(
                                        gpui_kit::component::button::Button::new("run-install")
                                            .secondary()
                                            .xsmall()
                                            .label(tr("运行"))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                log::info!("Running suggested installation command in terminal");
                                                this.write(format!("{command}\r").into_bytes());
                                                this.missing = None;
                                                this.focus.focus(window, cx);
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        gpui_kit::component::button::Button::new("copy-install")
                                            .secondary()
                                            .xsmall()
                                            .label(tr("复制"))
                                            .on_click(move |_, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    copied.to_string(),
                                                ))
                                            }),
                                    )
                            })),
                    )
                    .child(
                        gpui_kit::component::button::Button::new("close-missing")
                            .secondary()
                            .xsmall()
                            .label(tr("关闭"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.missing = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod missing_tests {
    use super::{Place, add_user_bin, install_command, missing_tool, not_found_line};

    #[test]
    fn 用户目录加进_path_的命令() {
        assert_eq!(
            add_user_bin(".local/bin"),
            r#"powershell -NoProfile -Command "[Environment]::SetEnvironmentVariable('Path', ([string][Environment]::GetEnvironmentVariable('Path', 'User')).TrimEnd(';') + ';' + [Environment]::GetFolderPath('UserProfile') + '\.local\bin', 'User')""#
        );
    }

    #[test]
    fn 认出_shell_说找不到命令() {
        assert!(not_found_line("bash: claude: command not found", "claude"));
        assert!(not_found_line("zsh: command not found: codex", "codex"));
        assert!(not_found_line("sh: 1: opencode: not found", "opencode"));
        assert!(not_found_line(
            "claude : The term 'claude' is not recognized as a name of a cmdlet",
            "claude"
        ));
        assert!(not_found_line("bash: claude：未找到命令", "claude"));
        // PowerShell 7 的中文说法和 5.1 不同
        assert!(not_found_line(
            "codex: 术语 'codex' 不会被识别为 cmdlet、函数、脚本文件或可执行程序的名称。",
            "codex"
        ));
        // 程序自己的输出：没提到这个命令，或者没有 shell 的说法
        assert!(!not_found_line("bash: vim: command not found", "claude"));
        assert!(!not_found_line("claude is thinking…", "claude"));
    }

    #[test]
    fn 安装命令按系统给_有官方脚本的不要_npm() {
        // Claude Code：Linux 主机用 install.sh，Windows 上交给 powershell 跑 install.ps1（终端里可能是
        // 命令提示符、Git Bash），都不要 Node.js
        let here = Place::default();
        assert_eq!(
            install_command(&here, "claude", false),
            Some((
                "curl -fsSL https://claude.ai/install.sh | bash".into(),
                false
            ))
        );
        assert_eq!(
            install_command(&here, "claude", true),
            Some((
                r#"powershell -NoProfile -Command "irm https://claude.ai/install.ps1 | iex""#
                    .into(),
                false
            ))
        );
        assert_eq!(
            install_command(&here, "opencode", false),
            Some(("npm install -g @opencode/cli".into(), true)),
            "和「AI 程序」装同一个包（OpenCode 2）"
        );
        assert_eq!(
            install_command(&here, "codex", false).map(|(_, npm)| npm),
            Some(true)
        );
        assert_eq!(install_command(&here, "agy", false), None);
    }

    #[test]
    fn 本机和主机上找不到的说法分开() {
        let there = Place {
            remote: true,
            ..Place::default()
        };
        let remote = missing_tool(&there, "claude", "Claude Code", false);
        assert!(remote.text.starts_with("主机上未找到 claude"));
        assert!(!remote.text.contains("Node.js"));
        let local = missing_tool(&Place::default(), "codex", "Codex", true);
        assert!(local.text.starts_with("本机未找到 codex"));
        assert!(local.text.contains("Node.js"));
        let unknown = missing_tool(&there, "agy", "Antigravity CLI", false);
        assert!(unknown.text.ends_with("请先安装。"));
        assert_eq!(unknown.install, None);
    }
}
