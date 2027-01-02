//! 对话页照官方的几处：mod 画的横条、面板，上下文的明细，右侧栏的指令、记忆、MCP 服务，恢复会话。

use fr_core::about::{About, Server};
use gpui_kit::{App, ElementId, Window};
use serde_json::{Value, json};

use super::*;
use crate::testkit::{click_top, find_label, until};

const OLD: &str = "aaaaaaaa-0000-4000-8000-000000000003";

fn label(window: &Window, id: impl Into<ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    in_window(cx, handle, |window, cx| window.click(id, cx));
}

fn press_key(cx: &mut TestAppContext, handle: AnyWindowHandle, key: &str) {
    in_window(cx, handle, |window, cx| window.press(key, cx));
}

/// 假 Claude Code 的预设，返回它的配置目录。
pub(super) fn prepare(ui: &Ui) -> PathBuf {
    let (command, config) = fake_claude(ui);
    let home = config.to_string_lossy().into_owned();
    let args = ["preset", "add", "--name", "替身", "--program", "claude"];
    let more = ["--home", &*home, "--command", &*command];
    ui.kuai(&[&args[..], &more].concat());
    config
}

/// `cwd` 的记录放在哪个目录。
pub(super) fn project(config: &Path, cwd: &Path) -> PathBuf {
    let name: String = (cwd.to_string_lossy().chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    config.join("projects").join(name)
}

/// 在 `repo` 里从预设开一个对话会话，等它显示出来、空闲着。返回它的编号。
pub(super) async fn talk(
    ui: &Ui,
    handle: AnyWindowHandle,
    ws: &Entity<Workspace>,
    repo: &Path,
    cx: &mut TestAppContext,
) -> String {
    let presets = ui.kuai(&["preset", "list", "--json"]);
    let presets: Value = serde_json::from_str(&presets).unwrap();
    let own = |one: &&Value| one["name"] == "替身";
    let preset = (presets["items"].as_array().unwrap().iter()).find(own);
    let preset = preset.expect("没有预设")["id"].as_str().unwrap();
    let cwd = repo.to_string_lossy().into_owned();
    ui.kuai(&["session", "new", "--chat", preset, "--cwd", &cwd, "-q"]);
    let (id, _) = first_terminal(ui, handle, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_sessions(window, cx))
    });
    let page = ws.clone();
    cx.wait_for(handle, WAIT, move |_, cx| page.read(cx).chat_shown(cx))
        .await;
    for _ in 0..150 {
        if ui
            .kuai(&["api", "talk.inspect", "{}"])
            .contains("\"status\": \"idle\"")
        {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    id
}

pub(super) fn settings() -> Settings {
    let mut settings = Ui::settings();
    settings.terminal_shell = if cfg!(windows) { "cmd" } else { "sh" }.to_string();
    settings.layout.details_shown = true;
    settings
}

/// 小 mod 写给会话 `id` 的一份。
fn draw(ui: &Ui, id: &str, part: &str, what: Value) {
    let dir = ui.dir.join("kuaid-home").join(".kuai").join("mods");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.{part}.json")), what.to_string()).unwrap();
}

fn pane(text: &str) -> Value {
    let row = json!({"type": "Text", "children": [text]});
    let tree = json!({"type": "Box", "props": {"flexDirection": "column"}, "children": [row]});
    json!([{"key": "dash/main", "title": "仪表盘", "tree": tree}])
}

#[gpui_kit::test]
async fn 横条_面板的标签_上下文的明细(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "drawn");
    prepare(&ui);
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = talk(&ui, handle, &ws, &repo, cx).await;
    in_window(cx, handle, |window, _| {
        assert!(!shown(window, "chat-band") && !shown(window, ("side-tab", 0usize)));
    });

    let band = json!([{"type": "Text", "children": ["ctx 17%"]}]);
    draw(&ui, &id, "band", band);
    draw(&ui, &id, "panes", pane("第一版"));
    let parts = json!([
        {"id": "messages", "name": "Messages", "tokens": 9000, "kind": "used"},
        {"id": "mcp_tools", "name": "MCP tools", "tokens": 21000, "kind": "used"},
        {"id": "free_space", "name": "Free space", "tokens": 170000, "kind": "free"},
    ]);
    let servers = json!([{"name": "demo", "tokens": 21000}]);
    let context = json!({"used": 30000, "max": 200000, "parts": parts, "servers": servers});
    draw(&ui, &id, "context", context);
    until(cx, handle, "横条和面板的标签", |window, _| {
        shown(window, "chat-band") && label(window, ("side-tab", 1usize)) == "仪表盘"
    })
    .await;

    // 换到面板：「详情」的几段不画了；关了的标签没了，回到「详情」
    assert!(in_window(cx, handle, |window, _| shown(
        window,
        "details-host"
    )));
    click(cx, handle, ("side-tab", 1usize));
    until(cx, handle, "面板", |window, _| {
        shown(window, "side-pane-close") && !shown(window, "details-host")
    })
    .await;
    draw(&ui, &id, "panes", json!([]));
    until(cx, handle, "回到详情", |window, _| {
        shown(window, "details-host") && !shown(window, ("side-tab", 0usize))
    })
    .await;

    // 明细：用掉的几项按多少排，有里面的点开
    until(cx, handle, "上下文的圆环", |window, _| {
        shown(window, "chat-ctx-chip")
    })
    .await;
    click(cx, handle, "chat-ctx-chip");
    until(cx, handle, "明细", |window, _| {
        shown(window, ("chat-ctx-row", 2usize))
    })
    .await;
    let rows: Vec<String> = in_window(cx, handle, |window, _| {
        (0..3usize)
            .map(|at| label(window, ("chat-ctx-row", at)))
            .collect()
    });
    assert_eq!(rows, ["MCP 工具", "消息", "可用空间"]);
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 右侧栏的指令_记忆_mcp_服务(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "seat");
    let config = prepare(&ui);
    std::fs::write(repo.join("CLAUDE.md"), "# 旧的\r\n").unwrap();
    let server = json!({"mcpServers": {"demo": {"command": "demo"}}});
    std::fs::write(repo.join(".mcp.json"), server.to_string()).unwrap();
    let memory = project(&config, &repo).join("memory");
    std::fs::create_dir_all(&memory).unwrap();
    let note = "---\nname: 压测\ndescription: 用 64 个协程\n---\n\n正文\n";
    std::fs::write(memory.join("load.md"), note).unwrap();
    std::fs::write(memory.join("MEMORY.md"), "- [压测](load.md)\n").unwrap();
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = talk(&ui, handle, &ws, &repo, cx).await;
    until(cx, handle, "右侧栏问到了", |window, _| {
        shown(window, "details-rules")
            && shown(window, "details-memory")
            && label(window, ("details-mcp", 0usize)) == "demo"
    })
    .await;

    // 指令：改了「保存」才能点，存回去换行照旧；没建的那份保存后新建
    click(cx, handle, "details-rules");
    until(cx, handle, "指令弹窗", |window, _| {
        shown(window, ("rule-tab", 0usize)) && !ready(window, "rule-save")
    })
    .await;
    until(cx, handle, "读好了", |window, _| {
        shown(window, "sheet-text")
    })
    .await;
    click(cx, handle, "sheet-text");
    in_window(cx, handle, |window, cx| window.input("新的\n", cx));
    until(cx, handle, "能保存", |window, _| {
        ready(window, "rule-save")
    })
    .await;
    click(cx, handle, "rule-save");
    until(cx, handle, "弹窗关了", |window, _| {
        window.try_find("rule-save").is_none()
    })
    .await;
    let saved = read(&repo.join("CLAUDE.md"));
    assert!(
        saved.contains("新的\r\n") && saved.contains("# 旧的\r\n"),
        "{saved:?}"
    );

    // 还没有的那份：保存时新建
    click(cx, handle, "details-rules");
    until(cx, handle, "再打开", |window, _| {
        shown(window, ("rule-tab", 1usize))
    })
    .await;
    click(cx, handle, ("rule-tab", 1usize));
    until(cx, handle, "换到「仅自己」", |window, _| {
        let tab = window.try_find(("rule-tab", 1usize));
        tab.is_some_and(|tab| tab.selected() == Some(true)) && !shown(window, "sheet-note")
    })
    .await;
    until(cx, handle, "读好了", |window, _| {
        shown(window, "sheet-text")
    })
    .await;
    click(cx, handle, "sheet-text");
    in_window(cx, handle, |window, cx| window.input("只给自己\n", cx));
    until(cx, handle, "能保存", |window, _| {
        ready(window, "rule-save")
    })
    .await;
    click(cx, handle, "rule-save");
    let own = repo.join("CLAUDE.local.md");
    wait(cx, "新建了", |_| {
        std::fs::read_to_string(&own).is_ok_and(|text| text == "只给自己\n")
    })
    .await;
    until(cx, handle, "弹窗关了", |window, _| {
        window.try_find("rule-save").is_none()
    })
    .await;

    // 记忆：索引在最后；删一条，索引里那一行一起没了
    click(cx, handle, "details-memory");
    until(cx, handle, "记忆弹窗", |window, _| {
        label(window, ("memory-row", 0usize)) == "压测" && shown(window, "memory-delete")
    })
    .await;
    click(cx, handle, "memory-delete");
    until(cx, handle, "先问", |window, _| shown(window, "ok")).await;
    in_window(cx, handle, |window, cx| click_top(window, "ok", cx));
    let gone = memory.join("load.md");
    wait(cx, "记忆删了", |_| !gone.exists()).await;
    until(cx, handle, "只剩索引", |window, _| {
        shown(window, ("memory-row", 0usize)) && !shown(window, ("memory-row", 1usize))
    })
    .await;
    assert!(!read(&memory.join("MEMORY.md")).contains("load.md"));
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 右侧栏写出由_kuai_提供的服务_没带上的写原因_更改后重启会话(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "carried");
    prepare(&ui);
    let own = json!({"mcpServers": {"demo": {"command": "demo"}}});
    std::fs::write(repo.join(".mcp.json"), own.to_string()).unwrap();
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = talk(&ui, handle, &ws, &repo, cx).await;
    ui.kuai(&["session", "send", &id, "你好", "--wait"]);
    until(
        cx,
        handle,
        "说完了，只有它自己配的",
        |window, _| {
            dump(window).contains("chat-said") && label(window, ("details-mcp", 0usize)) == "demo"
        },
    )
    .await;
    // 一轮说完右侧栏会再问一次，等它问完
    cx.executor().timer(Duration::from_secs(1)).await;

    // 假 Claude Code 的命令不会带上 Kuai 的服务：当成主机回的
    let server = |name: &str, from: &str, why: &str| Server {
        name: name.into(),
        from: from.into(),
        kuai: from.is_empty(),
        why: why.into(),
        late: name == "open",
        ..Server::default()
    };
    let about = About {
        servers: vec![
            server("demo", ".mcp.json", ""),
            server("open", "", ""),
            server("shut", "", "缺少密钥 TOKEN"),
        ],
        reconnect: true,
        ..About::default()
    };
    in_window(cx, handle, |_, cx| {
        ws.update(cx, |ws, cx| ws.told(&about, cx))
    });
    until(cx, handle, "没带上的写原因", |window, _| {
        label(window, ("details-mcp-why", 2usize)) == "缺少密钥 TOKEN"
            && label(window, ("details-mcp-why", 1usize)).is_empty()
    })
    .await;
    // 点开写着是谁提供的；没带上的没有「重新连接」
    let all = [".mcp.json", "由 Kuai 提供", "由 Kuai 提供"];
    for (row, from) in all.into_iter().enumerate() {
        click(cx, handle, ("details-mcp", row));
        until(cx, handle, "写着是谁提供的", move |window, _| {
            label(window, "mcp-from") == from
        })
        .await;
        in_window(cx, handle, |window, _| {
            assert_eq!(shown(window, "mcp-again"), row != 2, "{}", dump(window));
        });
        press_key(cx, handle, "escape");
        until(cx, handle, "弹窗关了", |window, _| {
            window.try_find("mcp-from").is_none()
        })
        .await;
    }

    // 清单改过了：重启会话，接着原来的对话
    let talking = |ui: &Ui| {
        let listed = ui.kuai(&["session", "list", "--json"]);
        let listed: Value = serde_json::from_str(&listed).unwrap();
        let one = &listed["items"][0];
        (one["term"].clone(), one["talk"]["session"].clone())
    };
    let before = talking(&ui);
    until(cx, handle, "「重启会话」", |window, _| {
        shown(window, "details-late") && ready(window, "details-restart")
    })
    .await;
    click(cx, handle, "details-restart");
    until(cx, handle, "重启完了，重新问过", |window, _| {
        label(window, ("details-mcp", 0usize)) == "demo"
            && !shown(window, "details-late")
            && !shown(window, ("details-mcp", 1usize))
            && dump(window).contains("chat-said")
    })
    .await;
    assert_eq!(talking(&ui), before);
    ui.kuai(&["session", "close", &id, "-y"]);
    ui.finish(cx);
}

/// 一个不是在 Kuai 里开的对话。
pub(super) fn old_talk(config: &Path, cwd: &Path, title: &str) {
    let (mut rows, mut parent) = (String::new(), Value::Null);
    for (id, kind, text) in [("q", "user", title), ("r", "assistant", "好了")] {
        let message = json!({"role": kind, "content": [{"type": "text", "text": text}]});
        let row = json!({"type": kind, "uuid": id, "parentUuid": parent, "cwd": cwd,
            "version": "2.1.353", "sessionId": OLD, "gitBranch": "main", "message": message});
        rows += &format!("{row}\n");
        parent = id.into();
    }
    let dir = project(config, cwd);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{OLD}.jsonl")), rows).unwrap();
}

pub(super) fn past_ready(title: &'static str) -> impl FnMut(&mut Window, &mut App) -> bool {
    move |window, _| label(window, ("past-row", 0usize)) == title && ready(window, "past-resume")
}

#[gpui_kit::test]
async fn 输入恢复会话的命令_弹框_不发给程序_回车恢复(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.isolate_shell();
    ui.own_home();
    let repo = changed_repo(&ui, "past");
    let config = prepare(&ui);
    old_talk(&config, &repo, "限流换令牌桶");
    let (handle, ws) = open_changes(&ui, settings(), &repo, cx).await;
    let id = talk(&ui, handle, &ws, &repo, cx).await;

    let page = ws.clone();
    let typed = move |cx: &App| page.read(cx).typed(cx);
    let hint = "输入消息 · @ 文件 · / 命令";
    until(cx, handle, "输入框", move |window, _| {
        find_label(window, hint).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, hint, cx));
    // 带着的字填进搜索框：对不上的一个也不列
    in_window(cx, handle, |window, cx| {
        window.input("/resume 没有这个", cx);
        window.press("enter", cx);
    });
    until(cx, handle, "没有匹配的", |window, _| {
        label(window, "past-end") == "没有匹配的会话" && !shown(window, ("past-row", 0usize))
    })
    .await;
    assert_eq!(in_window(cx, handle, |_, cx| typed(cx)), "");
    press_key(cx, handle, "escape");
    until(cx, handle, "弹框关了", |window, _| {
        window.try_find("past-resume").is_none()
    })
    .await;

    // 不带字：列出来，Enter 恢复它，原来的会话还在
    in_window(cx, handle, |window, cx| {
        window.input("/resume", cx);
        window.press("escape", cx);
        window.press("enter", cx);
    });
    until(cx, handle, "以前的会话", past_ready("限流换令牌桶")).await;
    press_key(cx, handle, "enter");
    let mut listed = Value::Null;
    for _ in 0..100 {
        listed = serde_json::from_str(&ui.kuai(&["session", "list", "--json"])).unwrap();
        if listed["items"].as_array().is_some_and(|all| all.len() == 2) {
            break;
        }
        cx.executor().timer(Duration::from_millis(100)).await;
    }
    let items = listed["items"].as_array().unwrap();
    let resumed = |item: &&Value| {
        let command = item["start"]["command"].as_str().unwrap_or_default();
        command.contains(&format!("--resume {OLD}"))
    };
    let new = items.iter().find(resumed).expect("没有接着原来的对话");
    assert!(items.iter().any(|item| item["term"] == id.as_str()));
    let new = new["term"].as_str().unwrap().to_string();
    let page = ws.clone();
    let own = new.clone();
    cx.wait_for(handle, WAIT, move |_, cx| {
        page.read(cx).shown_term_id(cx).as_deref() == Some(own.as_str())
    })
    .await;
    assert!(!fake_recorded(&config, "/resume"), "发给了程序");
    ui.kuai(&["session", "close", &id, &new, "-y"]);
    ui.finish(cx);
}
