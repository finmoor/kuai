//! 主机页「常驻进程」一栏（原型见 `docs/design/scheduled-tasks/` 第三版：常驻进程不在任务页配置，放在主机页）。
//!
//! 第一行：正在运行、运行了多久、几个终端、几个启用的定时任务、时区和现在几点，右边「重启…」。
//! 第二行：开机时启动（远程 Linux 写 crontab，远程 Windows 写登录启动项；本机是 Kuai 的开机自启，
//! Kuai 启动时会拉起本机的常驻进程）。没开又有启用的任务时一条黄色说明。接着是 AI 工作时不睡眠
//! （见 kuaid 的 `awake`）、休眠闲置的 AI 会话（见 kuaid 的 `agent::start_sleep`、`doze`），都是那台的常驻
//! 进程认得才有；再下面是这台的代理（见 `fr_ui::proxy`）。最下面一行小字说什么时候退出。重启要先确认：
//! 会结束这台上的终端。

use fr_core::i18n::{tr, trc};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use fr_core::protocol::LogonState;
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::machines::LOCAL;
use fr_ui::ui;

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
    let (restarting, daemon, windows, host, awake, sleep) = {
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
        let restarting = state.daemon_restarting(key);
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
        // 重启时连接断开一会儿：这一栏留着，写「正在重启…」，不然整栏消失、下面的仓库往上跳
        if conn.is_none() && !restarting {
            return None;
        }
        (
            restarting,
            state
                .daemon(key)
                .map(|daemon| (daemon.status.clone(), daemon.at)),
            state.machine(key).is_some_and(|m| m.windows),
            state.machine_name(key),
            awake,
            sleep,
        )
    };
    // 没问过、问过一阵了：再问（画完再问，不在画的时候改）。重启时连着的是要退出的那个，不问
    if !restarting && daemon.as_ref().is_none_or(|(_, at)| at.elapsed() > STALE) {
        let (app, key) = (app.clone(), key.to_string());
        window.defer(cx, move |_, cx| {
            app.update(cx, |app, cx| app.refresh_daemon(&key, cx));
        });
    }
    let status = daemon.map(|(status, _)| status);
    let theme = cx.theme();
    let (muted, border, success, warning, secondary) = (
        theme.muted_foreground,
        theme.border,
        theme.success,
        theme.warning,
        theme.secondary,
    );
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
    let (dot, state_text) = match restarting {
        true => (muted, tr("正在重启…")),
        false => (success, tr("运行中")),
    };
    let restart = {
        let (app, key, host) = (app.clone(), key.to_string(), host.clone());
        Button::new("daemon-restart")
            .small()
            .icon(ui::icon(IconName::RotateCw))
            .label(tr("重启…"))
            .disabled(restarting)
            .on_click(move |_, window, cx| {
                let (app, key) = (app.clone(), key.clone());
                // 点的时候取最新的终端数；还没问到的不能当成零，重启会结束所有终端
                let counts = app
                    .read(cx)
                    .daemon(&key)
                    .map(|daemon| (daemon.status.info.terms, daemon.status.task_terms));
                let mut description = match counts {
                    None => tr("终端数量未知，重启将结束此主机上的所有终端。").to_string(),
                    Some((0, _)) => tr("此主机无终端。").to_string(),
                    Some((n, 0)) => tf!("将结束 {n} 个终端。", n),
                    Some((n, m)) => tf!("将结束 {n} 个终端，其中 {m} 个在运行定时任务。", n, m),
                };
                description.push_str(tr("定时任务、仓库列表和工作区不受影响。"));
                description.push('\n');
                description.push_str(tr("仅在用户组或登录环境变更、常驻进程无响应时重启。"));
                let title = match key == LOCAL {
                    true => tr("重启本机常驻进程？").to_string(),
                    false => tf!("重启 {host} 上的常驻进程？", host = host.to_string()),
                };
                fr_ui::ui::confirm(
                    title,
                    description,
                    tr("重启"),
                    true,
                    window,
                    cx,
                    move |cx| app.update(cx, |app, cx| app.restart_daemon(&key, cx)),
                );
            })
    };
    let first = h_flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .text_xs()
        .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
        .child(div().flex_none().text_color(dot).child(state_text))
        // 窗口窄、英文长时放不下就折行，不截掉时区和现在几点
        .child(
            div()
                .min_w_0()
                .flex_1()
                .whitespace_normal()
                .text_color(muted)
                .child(facts.join(" · ")),
        )
        .child(div().flex_none().child(restart));
    // 常驻进程经 ssh 拉起、带着 Redirection Guard（没能交给任务计划程序起：普通用户默认没有批处理
    // 登录的权限，见 kuaid 的 `win_task`）：它开的终端进不了目录联接。这台的 Kuai 起来后会搬到桌面上
    let guarded = (!local && !restarting)
        .then_some(status.as_ref())
        .flatten()
        .filter(|status| status.info.guarded && status.info.session == Some(0))
        .map(|_| {
            div().px(px(14.)).pb(px(10.)).child(warning_note(
                tr("常驻进程经 SSH 启动，终端中无法访问目录联接和符号链接（例如 nvm 的 Node.js）。请在该主机上打开 Kuai。"),
                warning,
            ))
        });
    // 第二行：开机时启动
    let (title, description, on, usable, error): (&str, &str, bool, bool, Option<String>) =
        match local {
            true => (
                tr("登录时启动"),
                tr(
                    "本机重启后，登录时启动 Kuai 和常驻进程以恢复定时任务。与设置中的「开机时自动启动」同步。",
                ),
                fr_ui::autostart::enabled(),
                true,
                None,
            ),
            false => {
                // Windows 主机存了密码、任务带着开机触发器：开机就启动，不用等人登录
                let boot = (status.as_ref().and_then(|status| status.logon.as_ref()))
                    .is_some_and(|logon| logon.state == LogonState::Saved && logon.boot);
                let description = match (windows, boot) {
                    (true, true) => tr("主机开机时启动常驻进程，恢复定时任务，无需登录。"),
                    (true, false) => tr("登录主机时启动常驻进程，恢复定时任务。"),
                    (false, _) => tr("主机开机时启动常驻进程，恢复定时任务。无需 root 权限。"),
                };
                match &status {
                    Some(status) => (
                        tr("开机时启动"),
                        description,
                        status.autostart == Some(true),
                        status.autostart.is_some() && !restarting,
                        (!status.autostart_error.is_empty())
                            .then(|| status.autostart_error.clone()),
                    ),
                    None => (tr("开机时启动"), description, false, false, None),
                }
            }
        };
    let toggle = {
        let (app, key) = (app.clone(), key.to_string());
        Switch::new("daemon-autostart")
            .accessibility_label(title)
            .checked(on)
            .disabled(!usable)
            .on_click(move |on: &bool, window, cx| {
                if key == LOCAL {
                    if let Err(err) = fr_ui::autostart::set(*on) {
                        log::warn!("设置开机自启失败：{err:#}");
                        let text = tf!("无法设置开机时启动：{err}", err = format!("{err:#}"));
                        window.push_notification(Notification::error(text).autohide(false), cx);
                    }
                    window.refresh();
                } else {
                    app.update(cx, |app, cx| app.set_autostart(&key, *on, cx));
                }
            })
    };
    let tasks = status.as_ref().map_or(0, |status| status.tasks);
    let warn = (!on && tasks > 0 && error.is_none()).then(|| match local {
        true => tf!(
            "未开启时，本机重启后，{n} 个定时任务须等 Kuai 启动。",
            n = tasks
        ),
        false => tf!(
            "未开启时，{host} 重启后，{n} 个定时任务须等 Kuai 重连。",
            host = host.to_string(),
            n = tasks
        ),
    });
    let second = v_flex()
        .gap(px(8.))
        .px(px(14.))
        .py(px(10.))
        .border_t_1()
        .border_color(border)
        .child(
            h_flex()
                .gap(px(12.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .whitespace_normal()
                                .child(description),
                        ),
                )
                .child(div().flex_none().child(toggle)),
        )
        .children(error.map(|error| {
            div()
                .text_xs()
                .text_color(muted)
                .whitespace_normal()
                .child(error)
        }))
        .children(warn.map(|warn| warning_note(warn, warning)));
    // Windows 主机（含本机）：保存的 Windows 密码。认得的常驻进程才报
    let logon = (status.as_ref().and_then(|status| status.logon.as_ref()))
        .map(|logon| super::logon::row(app, key, logon, restarting, cx));
    // AI 工作时不睡眠
    let awake = awake.map(|on| {
        let now = (status.as_ref())
            .and_then(|status| status.awake.clone())
            .filter(|now| now.on && on);
        let hint = now.and_then(|now| match (now.error.is_empty(), now.held, now.working) {
            (false, ..) => Some(tf!("无法阻止睡眠：{err}", err = now.error)),
            (true, true, 0) => Some(tr("会话刚停止工作，稍后允许睡眠。").to_string()),
            (true, true, n) => Some(tf!("{n} 个会话正在工作，已阻止睡眠。", n)),
            (true, false, _) => None,
        });
        let title = tr("AI 工作时不睡眠");
        let toggle = {
            let (app, key) = (app.clone(), key.to_string());
            Switch::new("daemon-awake")
                .accessibility_label(title)
                .checked(on)
                .disabled(restarting)
                .on_click(move |on: &bool, _, cx| {
                    app.update(cx, |app, cx| app.set_awake(&key, *on, cx));
                })
        };
        v_flex()
            .gap(px(6.))
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .whitespace_normal()
                                    .child(tr("有会话正在工作时阻止睡眠，屏幕照常关闭。")),
                            ),
                    )
                    .child(div().flex_none().child(toggle)),
            )
            .children(hint.map(|hint| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(hint)
            }))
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
            Button::new("daemon-sleep-after")
                .small()
                .outline()
                .label(after_text(minutes))
                .dropdown_caret(true)
                .disabled(!on || restarting)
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
                .accessibility_label(title)
                .checked(on)
                .disabled(restarting)
                .on_click(move |on: &bool, _, cx| {
                    app.update(cx, |app, cx| app.set_sleep(&key, *on, 0, cx));
                })
        };
        h_flex()
            .gap(px(12.))
            .px(px(14.))
            .py(px(10.))
            .border_t_1()
            .border_color(border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(tr(
                                "结束程序以释放内存；终端点击「继续」恢复，对话发送消息即恢复。",
                            )),
                    ),
            )
            .child(div().flex_none().child(after))
            .child(div().flex_none().child(toggle))
    });
    let third = div()
        .px(px(14.))
        .py(px(9.))
        .border_t_1()
        .border_color(border)
        .text_xs()
        .text_color(muted)
        .whitespace_normal()
        .child(tr(
            "退出 Kuai 不结束常驻进程。无 Kuai 连接、终端及启用的定时任务时，常驻进程 10 分钟后退出，下次连接时启动。更新 Kuai 时自动替换，终端不中断。",
        ));
    Some(
        v_flex()
            .gap(px(8.))
            // 说明放不下时换到标题下面一行，再放不下就折行，不截断
            .child(
                h_flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.))
                    .gap_y(px(2.))
                    .child(
                        div()
                            .flex_none()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(trc("标题", "常驻进程")),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("kuaid · 管理终端和定时任务")),
                    ),
            )
            .child(
                v_flex()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(border)
                    .bg(secondary.opacity(0.5))
                    .child(first)
                    .children(guarded)
                    .child(second)
                    .children(logon)
                    .children(awake)
                    .children(sleep)
                    .children(proxy)
                    .child(third),
            )
            .into_any_element(),
    )
}

/// 黄色的提示条：图标加一句话。
pub(super) fn warning_note(text: impl Into<SharedString>, warning: Hsla) -> Div {
    h_flex()
        .gap(px(8.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(ui::RADIUS))
        .bg(warning.opacity(0.12))
        .text_xs()
        .child(
            Icon::new(IconName::TriangleAlert)
                .size(px(13.))
                .text_color(warning),
        )
        .child(div().min_w_0().whitespace_normal().child(text.into()))
}
