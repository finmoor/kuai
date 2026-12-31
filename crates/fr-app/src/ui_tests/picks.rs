//! 选程序和模型的弹层（`AiPick`）：换一家带出上次选的，新建会话页在它里面选预设，对话里点另一家是转交、再按一下才转。
//! 选项目的在 `new_spaces`、`mcp`。

use fr_ui::settings::SessionShow;
use gpui_kit::{ElementId, TestAppContext, Window};

use super::mcp::label;
use super::writer::Fakes;
use super::*;
use crate::testkit::until;

const SEAT: &str = "ai-seat";
const MODEL: &str = "ai-model";

/// `id` 开头的那一串里，名字是 `name` 的那个。
fn named(window: &Window, id: &'static str, name: &str) -> Option<ElementId> {
    (0..40usize)
        .map(|at| ElementId::from((id, at)))
        .find(|id| label(window, id.clone()) == name)
}

fn on(window: &Window, id: &'static str, name: &str) -> bool {
    (named(window, id, name).and_then(|id| window.try_find(id)))
        .is_some_and(|one| one.selected() == Some(true))
}

/// 等那一排都停稳了再点：弹层、卡片开出来时在动。只看要点的不够：头一张不动，别的从它上面展开，还盖着它。
pub(super) async fn tap(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    id: &'static str,
    name: &str,
) {
    let mut last = None;
    until(cx, handle, &format!("{id}：{name}"), |window, _| {
        let one = named(window, id, name).and_then(|id| window.try_find(id));
        let now = one.filter(|one| one.visible()).map(|_| {
            let row = (0..40usize).filter_map(|at| window.try_find((id, at)));
            row.map(|one| one.bounds()).collect::<Vec<_>>()
        });
        let still = now.is_some() && now == last;
        last = now;
        still
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let id = named(window, id, name).unwrap();
        window.click(id, cx)
    });
}

#[gpui_kit::test]
async fn 新建会话_在弹层里换预设_各记着上次选的_终端在最后(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let _fakes = Fakes::new(&ui);
    for own in ["opencode", "agy", "pi"] {
        ui.kuai(&["preset", "set", own, "--shown", "no"]);
    }
    let repo = changed_repo(&ui, "picks");
    let mut settings = Ui::settings();
    settings.session_show = SessionShow::Chat;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    let button = "new-pick-button";
    until(cx, handle, "选程序的按钮", settled(button)).await;
    in_window(cx, handle, |window, cx| window.click(button, cx));

    tap(cx, handle, SEAT, "claude").await;
    tap(cx, handle, MODEL, "Small").await;
    until(cx, handle, "按钮写着选的", |window, _| {
        label(window, button).contains("Small") && on(window, MODEL, "Small")
    })
    .await;
    // 换一家：弹层不关，换成它的模型
    tap(cx, handle, SEAT, "codex").await;
    tap(cx, handle, MODEL, "M 3").await;
    until(cx, handle, "换成了另一家的", |window, _| {
        label(window, button).contains("M 3") && on(window, SEAT, "codex")
    })
    .await;
    // 换回来：带出上次在它里面选的
    tap(cx, handle, SEAT, "claude").await;
    until(cx, handle, "还是上次选的", |window, _| {
        label(window, button).contains("Small") && on(window, MODEL, "Small")
    })
    .await;

    // 「终端」是最后一张，没有模型可选
    let last = in_window(cx, handle, |window, _| {
        (0..40usize)
            .map(|at| label(window, (SEAT, at)))
            .take_while(|name| !name.is_empty())
            .last()
    });
    assert_eq!(last.as_deref(), Some("终端"));
    tap(cx, handle, SEAT, "终端").await;
    until(cx, handle, "只开终端", |window, _| {
        label(window, button) == "终端" && !shown(window, (MODEL, 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "弹层关上了", |window, _| {
        !shown(window, "ai-pick")
    })
    .await;
    ui.finish(cx);
}

/// 主机上有几个会话。
fn sessions(ui: &Ui) -> usize {
    let listed: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["session", "list", "--json"])).unwrap();
    listed["items"].as_array().map_or(0, Vec::len)
}

#[gpui_kit::test]
async fn 对话里点另一家_再按一下才转交_关掉就当没点(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "hand-off");
    let (command, config) = fake_claude(&ui);
    let home = config.to_string_lossy().into_owned();
    for name in ["替身甲", "替身乙"] {
        ui.kuai(
            &[
                &["preset", "add", "--name", name, "--program", "claude"][..],
                &["--home", &home, "--command", &command],
            ]
            .concat(),
        );
    }
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.notify_terminal_stopped = false;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;
    let cwd = repo.to_string_lossy().into_owned();
    ui.kuai(&[
        "session",
        "new",
        "--chat",
        "替身甲",
        "--cwd",
        &cwd,
        "kuai-hand-off",
    ]);
    let (first, _) = first_terminal(&ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    wait(cx, "说完了一句", |_| {
        fake_recorded(&config, "收到：kuai-hand-off")
    })
    .await;

    let (button, go) = ("chat-model", "ai-hand-off");
    let open = async |cx: &mut TestAppContext| {
        until(cx, handle, "模型的按钮", settled(button)).await;
        in_window(cx, handle, |window, cx| window.click(button, cx));
        until(cx, handle, "弹层开了", settled("ai-pick")).await;
    };
    open(cx).await;
    // 点别家：只是看着，写着会怎样
    tap(cx, handle, SEAT, "替身乙").await;
    until(cx, handle, "转交的按钮", settled(go)).await;
    assert_eq!(
        in_window(cx, handle, |window, _| label(window, go)),
        "转交给 替身乙"
    );
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "弹层关上了", |window, _| {
        !shown(window, "ai-pick")
    })
    .await;
    assert_eq!(sessions(&ui), 1, "没按就没转");

    // 再打开还是自己这一家；这次按了，开出新会话，原来的留着
    open(cx).await;
    assert!(!in_window(cx, handle, |window, _| shown(window, go)));
    tap(cx, handle, SEAT, "替身乙").await;
    until(cx, handle, "又有了", settled(go)).await;
    in_window(cx, handle, |window, cx| window.click(go, cx));
    until(cx, handle, "看着新开的那个", |window, cx| {
        !shown(window, "ai-pick") && (ws.read(cx).shown_term_id(cx)).is_some_and(|id| id != first)
    })
    .await;
    assert_eq!(sessions(&ui), 2);
    ui.finish(cx);
}
