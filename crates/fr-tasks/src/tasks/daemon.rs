//! 主机页「常驻进程」一栏（原型见 `docs/design/scheduled-tasks/` 第三版：常驻进程不在任务页配置，放在主机页）。
//!
//! 第一行：正在运行、运行了多久、几个终端、几个启用的定时任务、时区和现在几点，右边「重启」「关闭…」。重启保留
//! 会话；关闭要先确认（会话都结束），之后这一栏只剩一行「已关闭」和「启动」，点它之前不自己拉起来。
//! 第二行：开机时启动（远程 Linux 写 crontab，远程 Windows 写登录启动项；本机是 Kuai 的开机自启，
//! Kuai 启动时会拉起本机的常驻进程）。没开又有启用的任务时一条黄色说明。接着是 AI 工作时不睡眠
//! （见 kuaid 的 `awake`）、休眠闲置的 AI 会话（见 kuaid 的 `agent::start_sleep`、`doze`），都是那台的常驻
//! 进程认得才有；再下面是这台的代理（见 `fr_ui::proxy`）。最下面一行小字说什么时候退出。

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use fr_core::protocol::LogonState;
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::machines::LOCAL;
use fr_ui::task_state::Turn;
use fr_ui::{prefs, ui};

use super::{host_now, text};

/// 问到的情况多久以后再问一遍（主机页显示着时）
const STALE: std::time::Duration = std::time::Duration::from_secs(30);
/// 休眠前闲置多久的选项（分钟）
const SLEEP_CHOICES: [u32; 7] = [15, 30, 60, 120, 240, 360, 720];

/// 主机页选中 `key` 时这一栏；没连着、kuaid 太旧（不认 `daemon.status`）的不画。`proxy` 是代理那一行
/// （`fr_ui::proxy::ProxyField`，那台的常驻进程认得代理才有）。
pub fn render(
    app: &Entity<AppState>,
    key: &str,
    proxy: Option<AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let (turn, daemon, windows, host, awake, sleep, closable, tray) = {
        let state = app.read(cx);
        let conn = match key == LOCAL {
            true => state
                .links
                .get(LOCAL)
                .filter(|conn| conn.is_alive())
                .cloned(),
            false => match state.status(key) {
                ConnStatus::Ready(conn) => Some(conn),
                _ => None,
            },
        };
        let turn = state.daemon_turn(key);
        let closed = state.daemon_closed(key);
        // 关着的、正在启动的：连着的只可能是正要退出的那个
        if (closed && turn.is_none()) || turn == Some(Turn::Starting) {
            return Some(off(app, key, turn.is_some(), cx));
        }
        let closable = (conn.as_ref()).is_some_and(|conn| conn.can(fr_core::protocol::CAP_CLOSE));
        // 不睡眠的开关：那台的常驻进程认得才有
        let awake = (conn.as_ref())
            .filter(|conn| conn.can(fr_core::protocol::CAP_AWAKE))
            .map(|_| state.machine(key).is_none_or(|m| !m.store.awake_off));
        // 休眠的开关和时长：同上
        let sleep = (conn.as_ref())
            .filter(|conn| conn.can(fr_core::protocol::CAP_SLEEP))
            .map(|_| match state.machine(key) {
                Some(m) => (!m.store.sleep_off, m.store.sleep_minutes()),
                None => (true, fr_core::store::SLEEP_AFTER),
            });
        let tray = (conn.as_ref())
            .filter(|conn| conn.can(fr_core::protocol::CAP_TRAY))
            .map(|_| state.machine(key).is_none_or(|m| !m.store.tray_off));
        // 重启时连接断开一会儿：这一栏留着，写「正在重启…」，不然整栏消失、下面的仓库往上跳
        if conn.is_none() && turn.is_none() {
            return None;
        }
        (
            turn,
            state
                .daemon(key)
                .map(|daemon| (daemon.status.clone(), daemon.at)),
            state.machine(key).is_some_and(|m| m.windows),
            state.machine_name(key),
            awake,
            sleep,
            closable,
            tray,
        )
    };
    let busy = turn.is_some();
    // 没问过、问过一阵了：再问（画完再问，不在画的时候改）。重启时连着的是要退出的那个，不问
    if !busy && daemon.as_ref().is_none_or(|(_, at)| at.elapsed() > STALE) {
        let (app, key) = (app.clone(), key.to_string());
        window.defer(cx, move |_, cx| {
            app.update(cx, |app, cx| app.refresh_daemon(&key, cx));
        });
    }
    let status = daemon.map(|(status, _)| status);
    let theme = cx.theme();
    let (muted, warning) = (theme.muted_foreground, theme.warning);
    let local = key == LOCAL;
    // 第一行
    let mut facts: Vec<String> = Vec::new();
    if let Some(status) = &status {
        facts.push(tf!("已运行 {time}", time = text::uptime(status.uptime)));
        facts.push(tf!("{n} 个终端", n = status.info.terms));
        facts.push(tf!("{n} 个启用的定时任务", n = status.tasks));
        let now = host_now(&status.clock);
        facts.push(tf!(
            "{now}（{zone}）",
            zone = status.clock.offset_text(),
            now = format!("{:02}:{:02}", now.hour, now.minute)
        ));
    }
    let state = h_flex()
        .gap(px(8.))
        .text_size(ui::text_px(13.5))
        .line_height(px(20.))
        .when(busy, |line| line.child(fr_ui::marks::sticks(15.)))
        .child(match turn {
            Some(Turn::Closing) => tr("正在关闭…"),
            Some(_) => tr("正在重启…"),
            None => tr("运行中"),
        });
    let restart = {
        let (app, key) = (app.clone(), key.to_string());
        prefs::button("daemon-restart", tr("重启"))
            .disabled(busy)
            .tooltip(tr("保留会话"))
            .on_click(move |_, _, cx| app.update(cx, |app, cx| app.restart_daemon(&key, cx)))
    };
    let close = closable.then(|| {
        let (app, key, host) = (app.clone(), key.to_string(), host.clone());
        prefs::button("daemon-close", trc("常驻进程", "关闭…"))
            .disabled(busy)
            .on_click(move |_, window, cx| {
                let (app, key) = (app.clone(), key.clone());
                // 点的时候取最新的终端数；还没问到的不能当成零，关闭会结束所有终端
                let counts = app
                    .read(cx)
                    .daemon(&key)
                    .map(|daemon| (daemon.status.info.terms, daemon.status.task_terms));
                let ends = match counts {
                    None => tr("将结束此主机的所有终端（数量未知）。").to_string(),
                    Some((0, _)) => String::new(),
                    Some((n, 0)) => tf!("将结束 {n} 个终端。", n),
                    Some((n, m)) => tf!("将结束 {n} 个终端（{m} 个正在运行定时任务）。", n, m),
                };
                let local = key == LOCAL;
                let description = fr_core::i18n::sentences([
                    ends.as_str(),
                    match counts {
                        Some((0, _)) => "",
                        _ => tr("其中的 AI 会话转为休眠，启动后可恢复。"),
                    },
                    tr("定时任务、端口转发和网页访问停止，直到再次启动。"),
                    match local {
                        true => tr("与其他主机的连接断开。"),
                        false => "",
                    },
                ]);
                let title = match local {
                    true => tr("关闭本机的常驻进程？").to_string(),
                    false => tf!("关闭 {host} 的常驻进程？", host = host.to_string()),
                };
                fr_ui::ui::confirm(
                    title,
                    description,
                    trc("常驻进程", "关闭"),
                    true,
                    window,
                    cx,
                    move |cx| app.update(cx, |app, cx| app.close_daemon(&key, cx)),
                );
            })
    });
    // 窗口窄、英文长时放不下就折行，不截掉时区和现在几点
    let first = prefs::line_of(
        v_flex().min_w_0().child(state).child(
            div()
                .whitespace_normal()
                .text_size(ui::text_px(12.5))
                .line_height(px(18.))
                .text_color(muted)
                .child(facts.join(" · ")),
        ),
        h_flex()
            .flex_none()
            .gap(px(8.))
            .child(restart)
            .children(close),
    );
    // 常驻进程经 ssh 拉起、带着 Redirection Guard（没能交给任务计划程序起：没存 Windows 密码，凭据管理器里
    // 又存着东西，或者账户没有批处理登录的权限，见 kuaid 的 `win_task`）：它开的终端进不了目录联接。这台的 Kuai 起来后会搬到桌面上
    let guarded = (!local && !busy)
        .then_some(status.as_ref())
        .flatten()
        .filter(|status| status.info.guarded && status.info.session == Some(0))
        .map(|_| {
            warning_note(
                tr("常驻进程经 SSH 启动，终端中无法读取 Windows 凭据管理器，也无法访问目录联接和符号链接（例如 nvm 的 Node.js）。请在该主机上打开 Kuai。"),
                warning,
            )
            .into_any_element()
        });
    // 第二行：开机时启动
    let (title, description, on, usable, error): (&str, &str, bool, bool, Option<String>) =
        match local {
            true => (
                tr("登录时启动"),
                tr("启动 Kuai，恢复定时任务。与设置中的「登录时自动启动」同步。"),
                fr_ui::autostart::enabled(),
                true,
                None,
            ),
            false => {
                // Windows 主机存了密码、任务带着开机触发器：开机就启动，不用等人登录
                let boot = (status.as_ref().and_then(|status| status.logon.as_ref()))
                    .is_some_and(|logon| logon.state == LogonState::Saved && logon.boot);
                // 标题照实际什么时候起：Windows 没存密码要等人登录
                let (title, description) = match (windows, boot) {
                    (true, true) => (tr("开机时启动"), tr("恢复定时任务，无需登录。")),
                    (true, false) => (tr("登录时启动"), tr("恢复定时任务。")),
                    (false, _) => (tr("开机时启动"), tr("恢复定时任务，无需 root 权限。")),
                };
                match &status {
                    Some(status) => (
                        title,
                        description,
                        status.autostart == Some(true),
                        status.autostart.is_some() && !busy,
                        (!status.autostart_error.is_empty())
                            .then(|| status.autostart_error.clone()),
                    ),
                    None => (title, description, false, false, None),
                }
            }
        };
    let toggle = {
        let (app, key) = (app.clone(), key.to_string());
        Switch::new("daemon-autostart")
            .small()
            .accessibility_label(title)
            .checked(on)
            .disabled(!usable)
            .on_click(move |on: &bool, window, cx| {
                if key == LOCAL {
                    if let Err(err) = fr_ui::autostart::set(*on) {
                        log::warn!("Could not configure automatic startup: {err:#}");
                        let text = tf!("无法设置开机时启动：{err}", err = format!("{err:#}"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                    }
                    window.refresh();
                } else {
                    app.update(cx, |app, cx| app.set_autostart(&key, *on, cx));
                }
            })
    };
    let tasks = status.as_ref().map_or(0, |status| status.tasks);
    let warn = (!on && tasks > 0 && error.is_none()).then(|| match local {
        true => tf!("本机重启后，{n} 个定时任务须等待 Kuai 启动。", n = tasks),
        false => tf!(
            "{host} 重启后，{n} 个定时任务须等待 Kuai 重连。",
            host = host.to_string(),
            n = tasks
        ),
    });
    let error = error.map(|error| {
        div()
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .whitespace_normal()
            .child(error)
            .into_any_element()
    });
    let warn = warn.map(|warn| warning_note(warn, warning).into_any_element());
    let second = item(
        prefs::line(title, Some(description.into()), toggle, cx),
        error.into_iter().chain(warn),
    );
    // Windows 主机（含本机）：保存的 Windows 密码。认得的常驻进程才报
    let logon = (status.as_ref().and_then(|status| status.logon.as_ref()))
        .map(|logon| super::logon::row(app, key, logon, busy, cx));
    // AI 工作时阻止系统睡眠
    let awake = awake.map(|on| {
        let now = (status.as_ref())
            .and_then(|status| status.awake.clone())
            .filter(|now| now.on && on);
        // 现在的状态，和上面的说明分开
        let hint = now.and_then(|now| match (now.error.is_empty(), now.held, now.working) {
            (false, ..) => Some((tf!("无法阻止睡眠：{err}", err = now.why()), warning)),
            (true, true, 0) => Some((tr("稍后允许睡眠").to_string(), muted)),
            (true, true, n) => Some((tf!("已阻止睡眠 · {n} 个会话正在工作", n), muted)),
            (true, false, _) => None,
        });
        let title = tr("AI 工作时阻止系统睡眠");
        let toggle = {
            let (app, key) = (app.clone(), key.to_string());
            Switch::new("daemon-awake")
                .small()
                .accessibility_label(title)
                .checked(on)
                .disabled(busy)
                .on_click(move |on: &bool, _, cx| {
                    app.update(cx, |app, cx| app.set_awake(&key, *on, cx));
                })
        };
        let hint = hint.map(|(hint, color)| {
            div()
                .text_size(ui::text_px(12.5))
                .text_color(color)
                .whitespace_normal()
                .child(hint)
                .into_any_element()
        });
        item(
            prefs::line(title, Some(tr("屏幕照常关闭。").into()), toggle, cx),
            hint,
        )
    });
    // 休眠闲置的 AI 会话（对话会话、跑着 AI 程序的终端）：开关，开着时选闲置多久
    let sleep = sleep.map(|(on, minutes)| {
        let title = tr("休眠闲置的 AI 会话");
        let after_text = |minutes: u32| {
            let span = fr_core::store::sleep_text(minutes);
            tf!("闲置 {span}", span = span.as_str())
        };
        let after = {
            let (app, key) = (app.clone(), key.to_string());
            ui::field_button(Button::new("daemon-sleep-after"), cx)
                .small()
                .label(after_text(minutes))
                .dropdown_caret(true)
                .disabled(!on || busy)
                .dropdown_menu(move |mut menu, _, _| {
                    for choice in SLEEP_CHOICES {
                        let (app, key) = (app.clone(), key.clone());
                        menu = menu.item(
                            PopupMenuItem::new(after_text(choice))
                                .checked(choice == minutes)
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |app, cx| app.set_sleep(&key, true, choice, cx));
                                }),
                        );
                    }
                    menu
                })
        };
        let toggle = {
            let (app, key) = (app.clone(), key.to_string());
            Switch::new("daemon-sleep")
                .small()
                .accessibility_label(title)
                .checked(on)
                .disabled(busy)
                .on_click(move |on: &bool, _, cx| {
                    app.update(cx, |app, cx| app.set_sleep(&key, *on, 0, cx));
                })
        };
        prefs::line(
            title,
            Some(tr("结束程序以释放内存，可随时恢复。").into()),
            h_flex().flex_none().gap(px(8.)).child(after).child(toggle),
            cx,
        )
        .into_any_element()
    });
    // Windows 通知区的图标。常驻进程在会话 0（经 SSH 启动）时没有通知区，不列
    let tray = tray
        .filter(|_| (status.as_ref()).is_some_and(|now| now.info.session.unwrap_or(0) != 0))
        .map(|on| {
            let title = tr("在通知区显示图标");
            let toggle = {
                let (app, key) = (app.clone(), key.to_string());
                Switch::new("daemon-tray")
                    .small()
                    .accessibility_label(title)
                    .checked(on)
                    .disabled(busy)
                    .on_click(move |on: &bool, _, cx| {
                        app.update(cx, |app, cx| app.set_tray(&key, *on, cx));
                    })
            };
            prefs::line(
                title,
                Some(tr("查看运行情况，重启或关闭常驻进程。").into()),
                toggle,
                cx,
            )
            .into_any_element()
        });
    let rows = [item(first, guarded), second]
        .into_iter()
        .chain(tray)
        .chain(logon)
        .chain(awake)
        .chain(sleep)
        .chain(proxy);
    Some(
        v_flex()
            .w_full()
            .child(prefs::card(rows, cx))
            .child(
                prefs::lead(
                    tr("退出 Kuai 后，终端和定时任务继续运行。更新 Kuai 时终端不中断。"),
                    cx,
                )
                .mt(px(10.))
                .mb(px(18.)),
            )
            .into_any_element(),
    )
}

/// 常驻进程关着（`starting`：正在启动）：只有一行。
fn off(app: &Entity<AppState>, key: &str, starting: bool, cx: &App) -> AnyElement {
    let state = h_flex()
        .gap(px(8.))
        .text_size(ui::text_px(13.5))
        .line_height(px(20.))
        .when(starting, |line| line.child(fr_ui::marks::sticks(15.)))
        .child(match starting {
            true => tr("正在启动…"),
            false => trc("常驻进程", "已关闭"),
        });
    let left = v_flex().min_w_0().child(state).child(
        div()
            .whitespace_normal()
            .text_size(ui::text_px(12.5))
            .line_height(px(18.))
            .text_color(cx.theme().muted_foreground)
            .child(tr("会话、定时任务、端口转发和网页访问均已停止。")),
    );
    let start = {
        let (app, key) = (app.clone(), key.to_string());
        Button::new("daemon-start")
            .small()
            .primary()
            .label(trc("常驻进程", "启动"))
            .disabled(starting)
            .on_click(move |_, _, cx| app.update(cx, |app, cx| app.start_daemon(&key, cx)))
    };
    let row = prefs::line_of(left, start).into_any_element();
    prefs::card([row], cx).into_any_element()
}

/// 一项：`line` 是名称、说明和控件，`more` 接在它下面。
pub(super) fn item(line: Div, more: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    let more: Vec<AnyElement> = more.into_iter().collect();
    v_flex()
        .w_full()
        .child(line)
        .when(!more.is_empty(), |el| {
            el.child(
                v_flex()
                    .gap(px(6.))
                    .pl(px(16.))
                    .pr(px(14.))
                    .pb(px(12.))
                    .children(more),
            )
        })
        .into_any_element()
}

/// 要留意的一句：前面一个三角。
pub(super) fn warning_note(text: impl Into<SharedString>, warning: Hsla) -> Div {
    h_flex()
        .items_start()
        .gap(px(8.))
        .text_size(ui::text_px(12.5))
        .line_height(px(18.))
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(14.))
                .mt(px(2.))
                .flex_none()
                .text_color(warning),
        )
        .child(div().min_w_0().whitespace_normal().child(text.into()))
}
