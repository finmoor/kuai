//! SSH 页的数据（主机、分组、快捷命令、端口转发）在 `ssh_state`，这里转出来；删主机用到终端和
//! 主机表单，留在这一层。

use fr_core::store::Op;
use gpui_kit::{App, Context};

pub(crate) use fr_ui::ssh_state::*;

use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;

/// 删 SSH 页的主机，连同它开着的 SSH 会话、存着的密码。
pub(crate) fn remove_host(
    app: &mut AppState,
    home: &str,
    id: &str,
    cx: &mut Context<AppState>,
) -> bool {
    if !app.apply(home, vec![Op::RemoveHost { id: id.to_string() }], cx) {
        return false;
    }
    close_host_sessions(app, home, id, cx);
    drop_host_secret(app, home, id, cx);
    true
}

/// 结束电脑 `home` 上主机 `id` 开着的 SSH 会话（主机删了、添加到一半取消了）。
pub(crate) fn close_host_sessions(app: &AppState, home: &str, id: &str, cx: &App) {
    let Some(conn) = app.ssh_conn(home) else {
        return;
    };
    let path = format!("{KEY}{id}");
    cx.background_executor()
        .spawn(async move {
            let Ok(terms) = conn.term_list().await else {
                return;
            };
            for term in terms {
                if fr_term::terminal::session_number(&path, &term.key).is_some() {
                    let _ = conn.term_close(&term.term).await;
                }
            }
        })
        .detach();
}

/// 删掉主机存着的密码、口令（本机窗口：凭据管理器；别的主机的窗口：那台主机上）。
pub(crate) fn drop_host_secret(app: &AppState, home: &str, id: &str, cx: &App) {
    match home == LOCAL {
        true => crate::host_form::drop_secret(id, cx),
        false => {
            if let Some(conn) = app.ssh_conn(home) {
                cx.background_executor()
                    .spawn(conn.ssh_secret(id, None))
                    .detach();
            }
        }
    }
}
