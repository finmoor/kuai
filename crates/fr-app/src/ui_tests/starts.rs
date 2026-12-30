//! 从「新建会话」开的对话，程序没起来：写原因、留着第一句话，能重新启动、切换到终端；等代理时能取消。
//! 权限模式说不出是哪种时写什么。

use std::net::TcpListener;

use fr_term::term_board::{BoardHandle, Row, TermId};
use fr_term::term_look::state_text;
use fr_ui::settings::SessionShow;
use gpui_kit::{ElementId, px, size};

use super::*;
use crate::testkit::until;

fn label(window: &gpui_kit::Window, id: impl Into<ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 本机上的会话 `id` 在左栏里的那一行。
fn row(cx: &gpui_kit::App, id: &str) -> Option<Row> {
    let id = TermId {
        machine: LOCAL.to_string(),
        term: id.to_string(),
    };
    cx.global::<BoardHandle>().0.read(cx).row(&id)
}

/// 在 `repo` 里用 `command` 开一个对话，在会话页打开它。
pub(super) async fn open(
    ui: &Ui,
    handle: AnyWindowHandle,
    ws: &Entity<Workspace>,
    repo: &Path,
    command: &str,
    cx: &mut TestAppContext,
) -> String {
    let cwd = repo.to_string_lossy().into_owned();
    let open = serde_json::json!({
        "agent": "claude",
        "command": command,
        "key": fr_core::task::term_key(&cwd, 1),
        "cwd": cwd,
        "text": "kuai-start-test",
    });
    let opened = ui.kuai(&["api", "chat.open", &open.to_string()]);
    let opened: serde_json::Value = serde_json::from_str(&opened).unwrap();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    opened["id"].as_str().unwrap().to_string()
}

fn settings() -> Settings {
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings
}

#[gpui_kit::test]
async fn 没起来的对话写明原因_切到终端再回来_装好以后重新启动交第一句话(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "starts");
    let (command, config) = fake_claude(&ui);
    // 命令里写的是还没装的那一个
    let here = ui.dir.join("fake-claude");
    let later = ui.dir.join("later");
    let command = command.replacen(&here.display().to_string(), &later.display().to_string(), 1);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = open(&ui, handle, &ws, &repo, &command, cx).await;

    until(cx, handle, "写着没起来和原因", |window, _| {
        // 第二行是 shell 说的原因
        let said = label(window, "chat-live-start");
        (said.split_once('\n'))
            .is_some_and(|(title, why)| title == "Claude 启动失败" && !why.is_empty())
    })
    .await;
    // 左栏：正看着，不算要人处理，一直标着「启动失败」
    wait(cx, "左栏标着启动失败", |cx| {
        row(cx, &id).is_some_and(|row| {
            row.failed().is_some_and(|brief| !brief.error.is_empty())
                && state_text(&row) == "启动失败"
        })
    })
    .await;
    // 没有一轮可停
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "chat-live-stop"));
        assert!(!shown(window, "chat-stop"));
    });

    cx.wait_for(handle, WAIT, settled("chat-live-terminal"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-live-terminal", cx)
    });
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    cx.wait_for(handle, WAIT, |window, _| shown(window, "hub-talk"))
        .await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, settled("chat-restart")).await;

    std::fs::create_dir_all(&later).unwrap();
    let exe = Path::new("claude").with_extension(std::env::consts::EXE_EXTENSION);
    std::fs::copy(here.join(&exe), later.join(&exe)).unwrap();
    in_window(cx, handle, |window, cx| window.click("chat-restart", cx));
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-start-test")
    })
    .await;
    cx.wait_for(handle, WAIT, |window, _| !shown(window, "chat-live-start"))
        .await;
    wait(cx, "左栏不再标启动失败", |cx| {
        row(cx, &id).is_some_and(|row| row.failed().is_none())
    })
    .await;
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 从现在到连上对话，一次也没露出终端，一直是对话页。
async fn always_talk(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) {
    let mut frames = 0;
    loop {
        let (term, opening, chat, live) = in_window(cx, handle, |window, cx| {
            let chat = ws.read(cx).chat_shown(cx);
            let live = shown(window, "chat-mode");
            (
                shown(window, "terminal"),
                shown(window, "chat-opening"),
                chat,
                live,
            )
        });
        assert!(!term && (opening || chat), "第 {frames} 次看，不是对话页");
        if live {
            return;
        }
        frames += 1;
        assert!(frames < 1500, "没连上对话");
        cx.executor().timer(Duration::from_millis(20)).await;
    }
}

#[gpui_kit::test]
async fn 新建对话_点了开始就是对话页_第一句话已经在上面(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws) = super::drafts::ready_to_open(&mut ui, "begun", SessionShow::Chat, cx).await;
    super::drafts::write(handle, "首条消息", "kuai-begun-test", cx);
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    always_talk(cx, handle, &ws).await;
    let config = ui.dir.join("fake-claude").join("config");
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-begun-test")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新建对话附了图_启动时就画着(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, ws) = super::drafts::ready_to_open(&mut ui, "shots", SessionShow::Chat, cx).await;
    super::drafts::write(handle, "首条消息", "kuai-shots-test", cx);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(40, 20)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, png.into_inner());
    in_window(cx, handle, |window, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image));
        window.press("ctrl-v", cx);
    });
    until(cx, handle, "附上了", |window, _| {
        shown(window, ("new-draft", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    // 主机回话以前、会话开成以后，图都在
    until(cx, handle, "摆出了对话页", |window, _| {
        shown(window, "chat-opening")
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(shown(window, "chat-img-first-0"))
    });
    until(cx, handle, "会话开成了，图还在", |window, cx| {
        ws.read(cx).chat_shown(cx) && shown(window, "chat-img-first-0")
    })
    .await;
    let config = ui.dir.join("fake-claude").join("config");
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-shots-test")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 从预设的菜单开的_也直接是对话页(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    let (handle, ws) =
        super::drafts::ready_to_open(&mut ui, "menu-talk", SessionShow::Chat, cx).await;
    let id = cx.update(|cx| {
        let all = fr_ui::presets::all(LOCAL, cx);
        all.iter()
            .find(|one| one.name == "fake")
            .unwrap()
            .id
            .clone()
    });
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.run_preset_in_active(&id, window, cx))
    });
    always_talk(cx, handle, &ws).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 新建会话页选的是终端_不照设置换成对话_下次打开还是对话(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    let (handle, ws) =
        super::drafts::ready_to_open(&mut ui, "as-term", SessionShow::Chat, cx).await;
    // 选着对话时输入框底下有权限模式，终端的没有
    until(cx, handle, "照设置选着对话", settled("new-mode")).await;
    in_window(cx, handle, |window, cx| window.click("new-mode-term", cx));
    until(cx, handle, "换成了终端", |window, _| {
        shown(window, "new-begin") && !shown(window, "new-mode")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("new-begin", cx));
    until(cx, handle, "认出它连着对话", settled("hub-talk")).await;
    stays_terminal(cx, &ws, 2).await;
    // 选终端只管那一次
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.pick_new_terminal(window, cx))
    });
    until(cx, handle, "又照设置选着对话", settled("new-mode")).await;
    ui.finish(cx);
}

/// 一直显示着终端：等 `secs` 秒，中间一次也没换成对话。
async fn stays_terminal(cx: &mut TestAppContext, ws: &Entity<Workspace>, secs: u64) {
    for _ in 0..secs * 5 {
        assert!(
            !cx.update(|cx| ws.read(cx).chat_shown(cx)),
            "自己换成了对话"
        );
        cx.executor().timer(Duration::from_millis(200)).await;
    }
}

#[gpui_kit::test]
async fn 看着终端时不自己换成对话(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "stays");
    let (command, config) = fake_claude(&ui);
    let mut settings = settings();
    settings.session_show = fr_ui::settings::SessionShow::Chat;
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    // 从「新建对话」开的，切到终端以后它答完、又答了一句，还是终端
    let id = open(&ui, handle, &ws, &repo, &command, cx).await;
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-start-test")
    })
    .await;
    cx.wait_for(handle, WAIT, settled("hub-talk")).await;
    ui.kuai(&["session", "send", &id, "slow 干完再说"]);
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| !ws.read(cx).chat_shown(cx))
        .await;
    wait(cx, "假 Claude Code 答完", |_| {
        fake_recorded(&config, "收到：slow 干完再说")
    })
    .await;
    stays_terminal(cx, &ws, 3).await;
    ui.kuai(&["session", "close", &id, "-y"]);

    // 看着的普通终端里后来才跑起来的，认出了对话也不换；点了才换
    let cwd = repo.to_string_lossy().into_owned();
    let term = ui.kuai(&["session", "new", "--cwd", &cwd, "-q"]);
    let term = term.trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| {
        ws.read(cx).shown_term_id(cx).as_deref() == Some(term.as_str())
    })
    .await;
    stays_terminal(cx, &ws, 4).await;
    ui.kuai(&["session", "send", &term, &command, "--enter"]);
    until(cx, handle, "认出它连着对话", settled("hub-talk")).await;
    stays_terminal(cx, &ws, 2).await;
    in_window(cx, handle, |window, cx| window.click("hub-talk", cx));
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).chat_shown(cx))
        .await;
    ui.kuai(&["session", "close", &term, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 等代理时在对话里取消_算没起来_能重新启动接着等(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    let repo = changed_repo(&ui, "waits");
    let (command, config) = fake_claude(&ui);
    // 没人听着的端口
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = closed.local_addr().unwrap().to_string();
    drop(closed);
    ui.kuai(&["proxy", "set", &format!("http://{proxy}")]);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = open(&ui, handle, &ws, &repo, &command, cx).await;

    let waits = |window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
        label(window, "chat-live").starts_with("等待代理就绪")
    };
    until(cx, handle, "写着在等代理", waits).await;
    in_window(cx, handle, |window, cx| {
        window.click("chat-proxy-cancel", cx)
    });
    until(cx, handle, "写着没起来", |window, _| {
        label(window, "chat-live-start").contains("代理")
    })
    .await;

    cx.wait_for(handle, WAIT, settled("chat-restart")).await;
    in_window(cx, handle, |window, cx| window.click("chat-restart", cx));
    until(cx, handle, "又在等代理", waits).await;
    let ready = TcpListener::bind(&proxy).unwrap();
    wait(cx, "假 Claude Code 收到第一句话", |_| {
        fake_recorded(&config, "收到：kuai-start-test")
    })
    .await;
    drop(ready);
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 预设命令里的权限模式对不上时写按预设_点开能换(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    const NAME: &str = "替身：名字很长，写得下模型、思考深度和在哪个目录中运行，窄窗口里放不下";
    let repo = changed_repo(&ui, "modes");
    let (command, config) = fake_claude(&ui);
    let command = format!("{command} --permission-mode dontAsk");
    let (add, config) = (["preset", "add"], config.to_string_lossy());
    let added = ui.kuai(
        &[
            &add[..],
            &["--name", NAME, "--program", "claude"],
            &["--home", &*config, "--command", &command, "--json"],
        ]
        .concat(),
    );
    let added: serde_json::Value = serde_json::from_str(&added).unwrap();
    let mut settings = settings();
    settings.session_show = SessionShow::Chat;
    let mut view = HostView::default();
    view.form.preset = Some(added["id"].as_str().unwrap().to_string());
    settings.host_views.insert(LOCAL.to_string(), view);
    let (handle, ws) = open_changes(&ui, settings, &repo, cx).await;

    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.terminal_in_active(window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "overview-new-repo"))
        .await;
    in_window(cx, handle, |window, cx| {
        window.click("overview-new-repo", cx)
    });
    until(cx, handle, "模式按钮写着按预设", |window, _| {
        label(window, "new-mode") == "按预设"
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("new-mode", cx));
    cx.wait_for(handle, WAIT, settled("new-mode-plan")).await;
    in_window(cx, handle, |window, cx| window.click("new-mode-plan", cx));
    until(cx, handle, "换成了选的", |window, _| {
        label(window, "new-mode") == "规划"
    })
    .await;

    // 窗口最窄、预设的名字长：名字省略，发送按钮还在卡片里
    in_window(cx, handle, |window, cx| window.click("new-mode-term", cx));
    cx.simulate_window_resize(handle, size(px(720.), px(700.)));
    until(cx, handle, "发送按钮还在卡片里", |window, _| {
        let own = (0..20usize).find(|at| label(window, ("new-preset", *at)) == NAME);
        let (Some(own), Some(pick), Some(send)) = (
            own.and_then(|at| window.try_find(("new-preset", at))),
            window.try_find("new-pick-button"),
            window.try_find("new-begin"),
        ) else {
            return false;
        };
        let (own, pick, send) = (own.bounds(), pick.bounds(), send.bounds());
        own.right() <= send.right() + px(9.)
            && own.size.width > px(200.)
            && pick.right() < send.left()
            && send.right() < px(690.)
    })
    .await;
    ui.finish(cx);
}
