//! 「管理此主机 › MCP」：粘贴添加、按程序开关、使用范围、删除，填密钥，接管各程序自己配的，会话里加的先确认，别的主机加的
//! 自己出现。
//!
//! 服务是一个假的（[`serve`]）；各家 AI 程序的配置在测试的主目录里（[`Ui::own_home`]）。

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};

use fr_core::mcp::{Board, End, Row};
use gpui_kit::{ElementId, Window};
use serde_json::{Value, json};

use super::*;
use crate::manager::Section;
use crate::testkit::until;

/// 假的 MCP 服务：两个工具；要令牌 `token`，空的不要。
fn serve(token: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, token));
        }
    });
    format!("http://{at}/mcp")
}

fn answer(mut stream: TcpStream, token: &str) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
        if line.trim().is_empty() {
            break;
        }
        head.push_str(&line);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let message: Value = serde_json::from_slice(&body).unwrap_or_default();
    let allowed = token.is_empty() || head.contains(&format!("Authorization: Bearer {token}\r\n"));
    let result = match message["method"].as_str() {
        Some("initialize") => json!({
            "protocolVersion": "2025-06-18", "capabilities": { "tools": {} },
            "serverInfo": { "name": "t", "version": "1" },
        }),
        _ => json!({ "tools": [{ "name": "search" }, { "name": "fetch" }] }),
    };
    let (status, body) = match (allowed, message["id"].is_null()) {
        (false, _) => ("401 Unauthorized", String::new()),
        (true, true) => ("202 Accepted", String::new()),
        (true, false) => {
            let reply = json!({ "jsonrpc": "2.0", "id": message["id"], "result": result });
            ("200 OK", reply.to_string())
        }
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn board(ui: &Ui) -> Board {
    serde_json::from_str(&ui.kuai(&["mcp", "list", "--json"])).unwrap()
}

pub(super) fn kept(ui: &Ui, name: &str) -> Option<Row> {
    let rows = board(ui).servers.into_iter();
    rows.into_iter().find(|row| row.server.name == name)
}

/// 等主机上叫 `name` 的变成 `ready` 要的样子。
pub(super) async fn until_kept(
    cx: &mut TestAppContext,
    ui: &Ui,
    name: &str,
    what: &str,
    ready: impl Fn(&Row) -> bool,
) -> Row {
    let since = std::time::Instant::now();
    loop {
        if let Some(row) = kept(ui, name).filter(|row| ready(row)) {
            return row;
        }
        assert!(since.elapsed() < WAIT, "{what}：{:?}", board(ui).servers);
        cx.executor().timer(Duration::from_millis(200)).await;
    }
}

pub(super) fn label(window: &Window, id: impl Into<ElementId>) -> String {
    let one = window.try_find(id);
    one.and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

pub(super) fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    in_window(cx, handle, |window, cx| window.click(id, cx));
}

/// 官方的来源换成一个空仓库：测试不联网。在 [`Ui::workspace`] 之前调。
pub(super) fn offline(ui: &mut Ui) {
    let none = ui.git_repo("no-store", &[]);
    ui.plugin_store(&none);
}

/// 公开目录都关掉：搜索词不发出去。
pub(super) fn quiet(ui: &Ui) {
    for url in [fr_core::source::REGISTRY, fr_core::source::SKILLS_SH] {
        let set = json!({ "url": url, "off": true });
        ui.kuai(&["api", "source.set", &set.to_string()]);
    }
}

/// 添加一个来源。
pub(super) fn source(ui: &Ui, url: &str) {
    ui.kuai(&["api", "source.add", &json!({ "url": url }).to_string()]);
}

pub(super) fn open(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(Section::Mcp, window, cx))
    });
}

/// 到添加页，在框里写 `text`。
async fn paste(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    until(cx, handle, "「添加…」", |window, _| {
        ready(window, "mcp-add")
    })
    .await;
    click(cx, handle, "mcp-add");
    until(cx, handle, "添加页，列着常用的", |window, _| {
        shown(window, "mcp-find") && shown(window, ("shelf-row", 0usize))
    })
    .await;
    // 打开就能粘贴，不用先点进框里
    in_window(cx, handle, |window, cx| window.input(text, cx));
    until(cx, handle, "认出来了", |window, _| {
        ready(window, ("mcp-paste-add", 0usize)) && !shown(window, ("shelf-row", 0usize))
    })
    .await;
}

/// 主机上装着 `claude`：不是 Windows 的，测试环境里没有替身。
pub(super) fn with_claude(ui: &mut Ui) {
    with_programs(ui, &["claude"]);
}

/// 装着这几个程序。
pub(super) fn with_programs(ui: &mut Ui, names: &[&str]) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = ui.dir.join("programs");
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            let file = dir.join(name);
            std::fs::write(&file, "#!/bin/sh\nexit 9\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = std::env::var("PATH").unwrap_or_default();
        ui.var("FR_TEST_PATH", &format!("{}:{path}", dir.display()));
    }
    #[cfg(not(unix))]
    let _ = (ui, names);
}

#[gpui_kit::test]
async fn 粘贴网址添加_按程序开关_改使用范围_删除(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    offline(&mut ui);
    with_claude(&mut ui);
    let url = serve("");
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    open(cx, handle, &ws);

    // 没有要填的：直接加，回到清单，检查完写有几个工具
    paste(cx, handle, &url).await;
    click(cx, handle, ("mcp-paste-add", 0usize));
    until(cx, handle, "检查完了", |window, _| {
        label(window, ("mcp-state", 0usize)) == "2 个工具"
    })
    .await;
    let row = kept(&ui, "local").expect("没加上");
    assert_eq!(row.server.at(), url);
    assert!(!in_window(cx, handle, |window, _| shown(
        window,
        "settings-need-MCP"
    )));

    // 清单里点程序的图标：停用；再点又启用
    let seat = "mcp-seat-0-claude";
    click(cx, handle, seat);
    until_kept(cx, &ui, "local", "停用", |row| {
        row.server.off.contains("claude")
    })
    .await;
    until(cx, handle, "图标暗了", |window, _| {
        label(window, seat).ends_with("已停用")
    })
    .await;
    click(cx, handle, seat);
    until_kept(cx, &ui, "local", "启用", |row| row.server.off.is_empty()).await;
    until(cx, handle, "图标亮了", |window, _| {
        !label(window, seat).ends_with("已停用")
    })
    .await;

    // 点开：开关一家，别的不变
    click(cx, handle, ("mcp-row", 0usize));
    let first = ("mcp-program", 0usize);
    until(cx, handle, "单个服务", |window, _| ready(window, first)).await;
    assert_eq!(
        in_window(cx, handle, |window, _| label(window, "mcp-at")),
        url
    );
    click(cx, handle, first);
    let row = until_kept(cx, &ui, "local", "在这一页停用", |row| {
        !row.server.off.is_empty()
    })
    .await;
    assert_eq!(row.server.off.len(), 1);

    // 使用范围：选了「仅所选项目」还没选的先不存
    let (all, some) = (("mcp-range", 0usize), ("mcp-range", 1usize));
    let row = |at: usize| ("repo-row", at);
    click(cx, handle, some);
    until(cx, handle, "写着没选", |window, _| {
        label(window, "names-empty") == "未选择项目" && ready(window, "mcp-pick")
    })
    .await;
    assert_eq!(kept(&ui, "local").unwrap().server.only, None, "还没选");
    click(cx, handle, "mcp-pick");
    until(cx, handle, "列出项目", |window, _| {
        label(window, row(0)) == "mochi"
    })
    .await;
    until(cx, handle, "开好了", settled("repo-done")).await;
    click(cx, handle, row(0));
    let only = |row: &Row| row.server.only.as_ref().map_or(0, Vec::len);
    until_kept(cx, &ui, "local", "勾了的存下来", |row| only(row) == 1).await;

    // 开着时在别处加了仓库：也列出来，选好的不变
    for name in ["nori", "nori-two"] {
        let other = changed_repo(&ui, name);
        ui.kuai(&["repo", "add", &other.to_string_lossy()]);
    }
    until(cx, handle, "新加的仓库", |window, _| {
        label(window, row(2)) == "nori-two"
    })
    .await;
    // 「全选」只管筛出来的，另外选着的不变
    in_window(cx, handle, |window, cx| window.input("nori", cx));
    until(cx, handle, "筛出两个", |window, _| {
        label(window, "repo-count") == "2 个项目" && label(window, row(0)) == "nori"
    })
    .await;
    click(cx, handle, "repo-all");
    until_kept(cx, &ui, "local", "两个都加上", |row| only(row) == 3).await;
    until(cx, handle, "数也变了", |window, _| {
        label(window, "repo-count") == "已选 2/2"
    })
    .await;
    click(cx, handle, "repo-all");
    until_kept(cx, &ui, "local", "两个都去掉", |row| only(row) == 1).await;
    // 键盘：往下到头一个，回车勾上
    in_window(cx, handle, |window, cx| {
        window.press("down", cx);
        window.press("enter", cx);
    });
    until_kept(cx, &ui, "local", "又有一个", |row| only(row) == 2).await;
    click(cx, handle, "repo-done");
    until(cx, handle, "对话框收了", |window, _| {
        !shown(window, "repo-pick") && label(window, "mcp-range-text") == "仅 2 个项目"
    })
    .await;

    // 选好的点叉去掉；都去掉了先不存，换回所有项目
    let chosen = in_window(cx, handle, |window, _| {
        [0, 1usize].map(|at| label(window, ("name", at)))
    });
    assert_eq!(chosen, ["mochi", "nori"]);
    click(cx, handle, ("name-drop", 1usize));
    until_kept(cx, &ui, "local", "去掉一个", |row| only(row) == 1).await;
    until(cx, handle, "写着哪一个", |window, _| {
        label(window, "mcp-range-text") == "仅 mochi" && !shown(window, ("name", 1usize))
    })
    .await;
    click(cx, handle, ("name-drop", 0usize));
    until(cx, handle, "提示要选", |window, _| {
        label(window, "names-empty") == "未选择项目"
    })
    .await;
    assert_eq!(only(&kept(&ui, "local").unwrap()), 1, "没选的不存");
    click(cx, handle, all);
    until_kept(cx, &ui, "local", "换回所有项目", |row| {
        row.server.only.is_none()
    })
    .await;

    // 删除：在「⋯」里，先确认；删完回到清单
    until(cx, handle, "「⋯」", |window, _| {
        ready(window, "mcp-more")
    })
    .await;
    click(cx, handle, "mcp-more");
    until(cx, handle, "菜单", settled("mcp-remove")).await;
    click(cx, handle, "mcp-remove");
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(kept(&ui, "local").is_some(), "还没确认");
    click(cx, handle, "ok");
    until(cx, handle, "回到清单，空了", |window, cx| {
        closed(window, cx) && ready(window, "mcp-add") && !shown(window, ("mcp-row", 0usize))
    })
    .await;
    assert!(board(&ui).servers.is_empty());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 要密钥的先填_编辑时留空不改_左栏画点(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    offline(&mut ui);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let url = serve("k2");
    let headers = json!({ "Authorization": "Bearer <token>" });
    let config = json!({ "mcpServers": { "hub": { "url": url, "headers": headers } } });
    open(cx, handle, &ws);
    paste(cx, handle, &config.to_string()).await;
    click(cx, handle, ("mcp-paste-add", 0usize));

    // 没填密钥的存不了
    until(cx, handle, "填写的框", settled("mcp-save")).await;
    click(cx, handle, "mcp-save");
    until(cx, handle, "说哪一项没填", |window, _| {
        label(window, "mcp-form-bad").contains("Authorization")
    })
    .await;
    assert!(board(&ui).servers.is_empty());
    let value = ("mcp-var-text", 0usize);
    in_window(cx, handle, |window, cx| {
        window.click(value, cx);
        window.input("k2", cx);
        window.press("enter", cx);
    });
    until(cx, handle, "带着密钥连上了", |window, _| {
        label(window, ("mcp-state", 0usize)) == "2 个工具" && window.try_find("mcp-save").is_none()
    })
    .await;
    let raw = ui.kuai(&["mcp", "list", "--json"]);
    assert!(!raw.contains("k2"), "密钥不交出来：{raw}");

    // 编辑：改名，密钥留空就是不改
    click(cx, handle, ("mcp-row", 0usize));
    until(cx, handle, "「⋯」", |window, _| {
        ready(window, "mcp-more")
    })
    .await;
    click(cx, handle, "mcp-more");
    until(cx, handle, "菜单", settled("mcp-edit")).await;
    click(cx, handle, "mcp-edit");
    until(cx, handle, "编辑的框", settled("mcp-save")).await;
    in_window(cx, handle, |window, cx| {
        window.press("end", cx);
        window.input("-2", cx);
        window.press("enter", cx);
    });
    let row = until_kept(cx, &ui, "hub-2", "改了名", |_| true).await;
    assert!(row.missing.is_empty());

    // 地址换了主机：原来的密钥不再用，左栏画点
    until(cx, handle, "框关了", |window, _| {
        ready(window, "mcp-more") && window.try_find("mcp-save").is_none()
    })
    .await;
    let mut server = row.server;
    server.kind = fr_core::mcp::Kind::Url {
        url: "http://127.0.0.1:9/mcp".into(),
        sse: false,
    };
    ui.kuai(&["api", "mcp.save", &json!({ "server": server }).to_string()]);
    // 别处改的自己换过来，不用重新打开
    until(cx, handle, "写缺少密钥", |window, _| {
        label(window, "mcp-strip").contains("缺少密钥") && shown(window, "settings-need-MCP")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 会话里加的先确认_允许以后检查(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    // 会话里的 AI 加的
    let url = serve("");
    let asked = json!({ "servers": [{
        "id": "docs", "name": "docs", "kind": { "url": { "url": url } },
        "asked": { "program": "codex", "session": "修复登录" },
    }] });
    let root = ui.dir.join("kuaid-home").join(".kuai");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("mcp.json"), asked.to_string()).unwrap();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);
    until(cx, handle, "待确认的", |window, _| {
        label(window, ("mcp-state", 0usize)) == "由 Codex 添加 · 待确认"
            && shown(window, "settings-need-MCP")
    })
    .await;
    assert!(
        kept(&ui, "docs").unwrap().checked.is_none(),
        "没确认的不检查"
    );

    // 「确认…」写出连哪里；「允许」以后检查
    click(cx, handle, ("mcp-act", 0usize));
    until(cx, handle, "确认的框", settled("mcp-allow")).await;
    assert_eq!(
        in_window(cx, handle, |window, _| label(window, "mcp-allow-at")),
        url
    );
    click(cx, handle, "mcp-allow");
    until(cx, handle, "允许了，检查完", |window, _| {
        label(window, ("mcp-state", 0usize)) == "2 个工具" && !shown(window, "settings-need-MCP")
    })
    .await;
    ui.finish(cx);
}

/// Claude Code 自己的配置里写上几个服务；回配置文件。
fn claude_has(ui: &Ui, servers: Value) -> PathBuf {
    let home = ui.dir.join("home").join(".claude");
    std::fs::create_dir_all(&home).unwrap();
    let text = json!({ "mcpServers": servers }).to_string();
    // 设了配置目录的读里面那份，没设的读主目录下那份
    for file in [home.join(".claude.json"), ui.dir.join("home/.claude.json")] {
        std::fs::write(file, &text).unwrap();
    }
    home.join(".claude.json")
}

/// 「各程序自行配置」里叫 `name` 的在第几行。
fn own_at(window: &Window, name: &str) -> Option<usize> {
    (0..20).find(|at| label(window, ("mcp-own", *at)) == name)
}

#[gpui_kit::test]
async fn 接管各程序自己配的_选放在哪_移走后又出现_去掉(
    cx: &mut TestAppContext,
) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    offline(&mut ui);
    let here = serve("");
    let command = |name: &str| json!({ "command": name });
    let servers = json!({
        "demo": command("no-such-mcp"), "near": { "type": "http", "url": here },
        "old": command("no-old-mcp"),
    });
    let file = claude_has(&ui, servers);
    let has = |name: &str| std::fs::read_to_string(&file).unwrap().contains(name);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);
    until(cx, handle, "三行，能一起接管", |window, _| {
        own_at(window, "old").is_some() && ready(window, "mcp-adopt-all")
    })
    .await;

    // 一个：默认移到 Kuai，原配置里去掉；都成了直接回清单
    let at = in_window(cx, handle, |window, _| own_at(window, "demo").unwrap());
    click(cx, handle, ("mcp-adopt", at));
    until(cx, handle, "接管的框", settled("ok")).await;
    let place = |window: &Window, at: usize| {
        let one = window.try_find(("mcp-place", at));
        one.is_some_and(|one| one.selected() == Some(true) || one.checked() == Some(true))
    };
    in_window(cx, handle, |window, _| {
        assert!(place(window, 0) && !place(window, 1), "{}", dump(window));
        assert!(shown(window, ("mcp-adopt-line", 0usize)), "写着从哪移除");
    });
    click(cx, handle, "ok");
    until(cx, handle, "回清单", |window, cx| {
        closed(window, cx)
            && label(window, ("mcp-row", 0usize)) == "demo"
            && own_at(window, "demo").is_none()
    })
    .await;
    let row = until_kept(cx, &ui, "demo", "检查过", |row| row.checked.is_some()).await;
    let end = row.checked.unwrap().end;
    assert!(
        matches!(&end, End::NoCommand { command } if command == "no-such-mcp"),
        "{end:?}"
    );
    assert!(!has("no-such-mcp"), "原配置里去掉了");

    // 剩下的一起：地址在本机的建议留在原处，不勾的不动
    click(cx, handle, "mcp-adopt-all");
    until(cx, handle, "两条", |window, _| {
        shown(window, ("mcp-group", 1usize))
    })
    .await;
    until(cx, handle, "开好了", settled("ok")).await;
    let (near, old) = in_window(cx, handle, |window, _| {
        let at = |name: &str| (0..2usize).find(|at| label(window, ("mcp-group", *at)) == name);
        (at("near").unwrap(), at("old").unwrap())
    });
    in_window(cx, handle, |window, _| {
        assert_eq!(
            label(window, ("mcp-why", near)),
            "地址在此主机上，可能由本机软件维护"
        );
    });
    click(cx, handle, ("mcp-group", old));
    until(cx, handle, "不勾了", |window, _| {
        let one = window.try_find(("mcp-group", old));
        one.is_some_and(|one| one.selected() == Some(false))
    })
    .await;
    click(cx, handle, "ok");
    let row = until_kept(cx, &ui, "near", "留在原处的也由 Kuai 列着", |_| {
        true
    })
    .await;
    assert!(has(&here) && kept(&ui, "old").is_none());
    until(
        cx,
        handle,
        "两行，「old」还在下面",
        |window, cx| {
            closed(window, cx)
                && shown(window, ("mcp-row", 1usize))
                && own_at(window, "old").is_some()
        },
    )
    .await;

    // 留在原处的：写着在哪，不能编辑
    let at = in_window(cx, handle, |window, _| {
        (0..2usize).find(|at| label(window, ("mcp-row", *at)) == row.server.name)
    });
    click(cx, handle, ("mcp-row", at.unwrap()));
    until(cx, handle, "单个服务", |window, _| {
        ready(window, "mcp-more") && label(window, "mcp-stay").contains(".claude.json")
    })
    .await;
    click(cx, handle, "mcp-more");
    until(cx, handle, "菜单", settled("mcp-remove")).await;
    in_window(cx, handle, |window, cx| {
        assert!(!shown(window, "mcp-edit"));
        window.press("escape", cx);
    });
    click(cx, handle, "mcp-back");

    // 去掉一个：先确认
    until(cx, handle, "清单", |window, _| {
        own_at(window, "old").is_some()
    })
    .await;
    let at = in_window(cx, handle, |window, _| own_at(window, "old").unwrap());
    click(cx, handle, ("mcp-own-more", at));
    until(cx, handle, "菜单", settled("mcp-own-drop")).await;
    click(cx, handle, "mcp-own-drop");
    until(cx, handle, "先确认", settled("ok")).await;
    assert!(has("no-old-mcp"), "还没确认");
    click(cx, handle, "ok");
    until(cx, handle, "没了", |window, cx| {
        closed(window, cx) && own_at(window, "old").is_none()
    })
    .await;
    assert!(!has("no-old-mcp"));

    // 移走的又被写回去：说一声，改成留在原处
    claude_has(&ui, json!({ "demo": command("no-such-mcp") }));
    open(cx, handle, &ws);
    let back = ("mcp-back-at", 0usize);
    until(cx, handle, "又出现了", |window, _| {
        (0..2usize).any(|at| label(window, ("mcp-back-at", at)) == "原配置中再次出现")
    })
    .await;
    let at = in_window(cx, handle, |window, _| {
        (0..2usize).find(|at| label(window, ("mcp-row", *at)) == "demo")
    });
    click(cx, handle, ("mcp-row", at.unwrap()));
    until(cx, handle, "提示条", |window, _| {
        ready(window, "mcp-mend-stay") && label(window, "mcp-back-strip").contains("已再次写入")
    })
    .await;
    click(cx, handle, "mcp-mend-stay");
    until(cx, handle, "留在原处了", |window, _| {
        !shown(window, "mcp-back-strip") && label(window, "mcp-stay").contains(".claude.json")
    })
    .await;
    click(cx, handle, "mcp-back");
    until(cx, handle, "不再提", |window, _| {
        ready(window, "mcp-add") && !shown(window, back)
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 别的主机加的自己出现(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(cx, handle, &ws);
    until(cx, handle, "空的清单", |window, _| {
        ready(window, "mcp-add")
    })
    .await;
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    server.kuai(&["mcp", "add", "--name", "far", "http://127.0.0.1:9/mcp"]);
    until(cx, handle, "传来了", |window, _| {
        label(window, ("mcp-row", 0usize)) == "far"
    })
    .await;
    ui.finish(cx);
}
