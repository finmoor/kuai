//! 内置终端要跑什么：本机的 shell，或服务器上的终端。

use std::path::PathBuf;

use fr_core::i18n::tr;
use fr_ui::app_state::AppState;
use fr_ui::settings::RepoEntry;
use fr_ui::shell::{local_shells, native_path, no_shell};
use futures::FutureExt as _;
use gpui_kit::{App, Entity};

use super::{Launch, LocalLaunch};

/// 内置终端要跑什么：本机仓库是设置里选的 shell（没选、选的找不到了就用第一个找得到的），开在这台
/// 电脑的 kuaid 里，kuaid 用不了时开在 Kuai 进程里；服务器上的仓库是开在服务器的 kuaid 里的终端，
/// 经这台服务器的连接接上（没连着就先连）。
///
/// `number`：这个仓库的第几个终端（从 1 起）。服务器上的终端靠它起名字，下次打开这个仓库时
/// 接上的还是原来那个。`dir`：开在仓库里的哪个目录（相对仓库根，空的是仓库根）。
pub fn terminal_launch(
    entry: &RepoEntry,
    app: &Entity<AppState>,
    number: u32,
    dir: &str,
    cx: &mut App,
) -> Result<Launch, String> {
    let root = entry.path.trim_end_matches(['/', '\\']);
    // 已有的工作树给的是完整路径
    let absolute = dir.starts_with(['/', '\\']) || dir.as_bytes().get(1) == Some(&b':');
    let cwd = match (dir.is_empty(), absolute) {
        (true, _) => entry.path.clone(),
        (false, true) => dir.to_string(),
        (false, false) => format!("{root}/{dir}"),
    };
    let Some(server) = &entry.server else {
        let state = app.read(cx);
        let preferred = state.settings.terminal_shell.clone();
        let mut shells = local_shells(state.machine_id(fr_ui::machines::LOCAL));
        let at = shells
            .iter()
            .position(|shell| shell.id == preferred)
            .unwrap_or(0);
        if shells.is_empty() {
            return Err(no_shell().into());
        }
        let shell = shells.swap_remove(at);
        let program = shell.program.to_string_lossy().into_owned();
        let mut command = vec![program.clone()];
        command.extend(shell.args.iter().cloned());
        let local = LocalLaunch {
            program,
            args: shell.args,
            cwd: Some(PathBuf::from(native_path(&cwd))),
            env: Vec::new(),
            keep: None,
        };
        // 开在这台电脑的 kuaid 里：Kuai 退出、更新以后终端还在，从别的电脑连上来看到的也是它
        let connecting = app.update(cx, |app, cx| app.connect_local(cx));
        return Ok(Launch {
            connect: connecting.boxed_local(),
            key: super::session_key(&entry.path, number),
            cwd: native_path(&cwd),
            shell: command,
            fallback: Some(local),
            first: None,
            worktree: None,
            made: None,
            archive: None,
            ssh: None,
        });
    };
    // 经别的服务器连的（A>B）：连接设置在那台服务器上
    if !app.read(cx).knows_server(server) {
        return Err(tr("未找到主机设置").into());
    }
    let connecting = app.update(cx, |app, cx| app.connect(server, cx));
    Ok(Launch {
        connect: connecting.boxed_local(),
        key: super::session_key(&entry.path, number),
        cwd,
        shell: Vec::new(),
        fallback: None,
        first: None,
        worktree: None,
        made: None,
        archive: None,
        ssh: None,
    })
}
