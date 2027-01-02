//! 主机的占用：标题栏右边的按钮和弹层，主机菜单，「管理此主机 → 概览」。

use gpui_kit::SharedString;

use super::*;
use crate::manager::Section;

/// 主机菜单里第 `row` 台写着什么；菜单没开、没有这台是空的。
fn menu_row(window: &gpui_kit::Window, row: usize) -> Option<String> {
    let row = window.try_find(("host-row", row))?;
    (row.visible()).then(|| row.label().unwrap_or_default().to_string())
}

/// 有读数了：名字里有百分比（`CPU 23%`）。
fn measured(window: &gpui_kit::Window, id: &'static str) -> bool {
    (window.try_find(id)).is_some_and(|element| {
        element.visible() && element.label().is_some_and(|label| label.contains('%'))
    })
}

#[gpui_kit::test]
async fn 标题栏的主机占用_点开看进程和概览_主机菜单列全部主机_停用的到它的连接页(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 另一台主机：停用着，不会去连
    let other = ui.kuai(&[
        "host",
        "add",
        "other",
        "nobody@127.0.0.1",
        "--enabled",
        "no",
        "-q",
    ]);
    let other = other.trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&other, cx))
        .await;

    // 标题栏右边有本机的读数；点开是弹层，Esc、再点一下都关上
    cx.wait_for(handle, WAIT, |window, _| measured(window, "host-status"))
        .await;
    for close in ["escape", ""] {
        in_window(cx, handle, |window, cx| window.click("host-status", cx));
        cx.wait_for(handle, WAIT, |window, _| ready(window, "host-status-over"))
            .await;
        in_window(cx, handle, |window, cx| match close {
            "" => window.click("host-status", cx),
            key => window.press(key, cx),
        });
        cx.wait_for(handle, WAIT, |window, _| {
            window.find_all("host-status-now").is_empty()
        })
        .await;
    }

    // 「概览」：到「管理此主机 → 概览」，有读数
    in_window(cx, handle, |window, cx| window.click("host-status", cx));
    cx.wait_for(handle, WAIT, |window, _| ready(window, "host-status-over"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("host-status-over", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| measured(window, "overview-cpu"))
        .await;
    cx.read(|cx| {
        let ws = ws.read(cx);
        assert_eq!(ws.host_id(), LOCAL);
        assert!(ws.managing(cx) == Some(Section::Overview));
    });

    // 主机菜单里两台都列着。点停用的那台：窗口换成它，停在「连接」（能在那里启用），不是「概览」
    in_window(cx, handle, |window, cx| window.click("host", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        menu_row(window, 0).is_some_and(|row| row.contains("CPU"))
            && menu_row(window, 1)
                .is_some_and(|row| row.contains("other") && row.contains("已停用"))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("host-row", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, cx| {
        let ws = ws.read(cx);
        ws.host_id() == other
            && ws.managing(cx) == Some(Section::Conn)
            && window.find_all("overview-cpu").is_empty()
    })
    .await;
    ui.finish(cx);
}

/// 「概览」：走势有读数、能换范围；会话点开看它起的进程，进程、端口能搜，结束一个进程，跳到会话。
#[gpui_kit::test]
async fn 概览_会话起的进程_搜进程和端口_结束_去会话(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let wait = match cfg!(windows) {
        true => ["ping", "-n", "600", "127.0.0.1"],
        false => ["sleep", "600", "", ""],
    };
    let wait: Vec<&str> = wait.into_iter().filter(|arg| !arg.is_empty()).collect();
    let args = ["session", "new", "-q", "--name", "waiting", "--"];
    let args: Vec<&str> = args.into_iter().chain(wait.iter().copied()).collect();
    let term = ui.kuai(&args).trim().to_string();
    let name = wait[0];
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(Section::Overview, window, cx)
        })
    });
    cx.wait_for(handle, WAIT, |window, _| measured(window, "overview-cpu"))
        .await;
    // 一小时的：走势换了范围还在
    in_window(cx, handle, |window, cx| {
        window.click(("overview-span", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| measured(window, "overview-mem"))
        .await;

    // 会话点开：里面有它起的那个
    let session = SharedString::from(format!("overview-session-{term}"));
    cx.wait_for(handle, WAIT, |window, _| shown(window, session.clone()))
        .await;
    in_window(cx, handle, |window, cx| window.click(session.clone(), cx));
    let row = |window: &gpui_kit::Window| -> Option<SharedString> {
        let one = (window.elements().iter())
            // Windows 上叫 PING
            .filter(|one| {
                let label = one.label().unwrap_or_default();
                one.visible() && label.eq_ignore_ascii_case(name)
            })
            .find_map(|one| {
                let path = format!("{:?}", one.path());
                let pid = path.rsplit_once("overview-row-")?.1;
                Some(
                    pid.chars()
                        .take_while(char::is_ascii_digit)
                        .collect::<String>(),
                )
            })?;
        Some(format!("overview-row-{one}").into())
    };
    cx.wait_for(handle, WAIT, |window, _| row(window).is_some())
        .await;

    // 进程：搜得到，写着几个里的几个
    in_window(cx, handle, |window, cx| {
        window.click("overview-tab-procs", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-by-mem"))
        .await;
    in_window(cx, handle, |window, cx| window.click("overview-by-mem", cx));
    in_window(cx, handle, |window, cx| {
        window.click("overview-find", cx);
        window.input(&format!("waiting {name}"), cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        let found = (window.try_find("overview-found"))
            .is_some_and(|one| one.label().is_some_and(|label| label.starts_with("1 / ")));
        found && row(window).is_some()
    })
    .await;

    // 结束它：问过才结束
    let pid = in_window(cx, handle, |window, _| row(window)).unwrap();
    let end = SharedString::from(pid.replace("overview-row-", "overview-end-"));
    in_window(cx, handle, |window, cx| {
        window.hover(pid.clone(), cx);
        window.click(end, cx)
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "ok"))
        .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        row(window).is_none() && shown(window, "overview-clear")
    })
    .await;

    // 端口：换一栏接着搜同一个词，没有匹配的；清掉以后去那个会话
    in_window(cx, handle, |window, cx| {
        window.click("overview-tab-ports", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "overview-clear"))
        .await;
    in_window(cx, handle, |window, cx| window.click("overview-clear", cx));
    in_window(cx, handle, |window, cx| {
        window.click("overview-tab-sessions", cx)
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, session.clone()))
        .await;
    let go = SharedString::from(format!("overview-go-{term}"));
    in_window(cx, handle, |window, cx| {
        window.hover(session.clone(), cx);
        window.click(go, cx)
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).managing(cx).is_none())
        .await;
    ui.kuai(&["session", "close", &term, "-y"]);
    ui.finish(cx);
}

/// 关着机的主机：几次没连上就停，菜单里那台后面是「重新连接」，点了才再连，窗口和菜单都不动。
#[gpui_kit::test]
async fn 几次没连上的主机不再自己连_菜单里能重新连接(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.var("FR_TEST_RETRIES", "1");
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    // 1 号端口没人听：每次都马上被拒绝
    let add = ["host", "add", "asleep", "ssh://nobody@127.0.0.1:1", "-q"];
    let asleep = ui.kuai(&add).trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_host(&asleep, cx))
        .await;
    cx.update(|cx| app.update(cx, |app, cx| drop(app.connect(&asleep, cx))));
    in_window(cx, handle, |window, cx| window.click("host", cx));
    let connecting =
        |window: &gpui_kit::Window| menu_row(window, 1).is_some_and(|row| row.contains("正在连接"));
    let again = |window: &gpui_kit::Window| ready(window, ("host-again", 1usize));
    cx.wait_for(handle, WAIT, |window, _| connecting(window))
        .await;
    // 两轮，每轮试两次
    cx.wait_for(handle, WAIT * 4, |_, cx| {
        let app = app.read(cx);
        app.gave_up(&asleep) && !app.reconnecting(&asleep) && app.connect_failed(&asleep)
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| again(window)).await;

    // 窗口回到前台：悄悄试，界面上还是没连上
    in_window(cx, handle, |window, cx| {
        app.update(cx, |app, cx| app.retry_now(cx));
        assert!(again(window) && !connecting(window));
    });
    cx.run_until_parked();
    in_window(cx, handle, |window, _| {
        assert!(again(window) && !connecting(window));
    });

    // 点了：写出正在连，还在原来的主机上，菜单没关
    in_window(cx, handle, |window, cx| {
        window.click(("host-again", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, |window, _| connecting(window))
        .await;
    cx.read(|cx| assert_eq!(ws.read(cx).host_id(), LOCAL));
    // 还是没连上：不从头来一遍
    cx.wait_for(handle, WAIT * 2, |window, _| again(window))
        .await;
    cx.read(|cx| assert!(!app.read(cx).reconnecting(&asleep)));
    ui.finish(cx);
}
