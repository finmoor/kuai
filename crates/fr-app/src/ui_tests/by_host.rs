//! 设置里按主机列的几处：各台的都列出来，选一台只看它，接管在那台上做。

use fr_core::skills::Shelf;
use gpui_kit::Window;

use super::mcp::{click, label, offline, with_claude};
use super::*;
use crate::manager::Section;
use crate::testkit::{find_label, until};

/// 放在 `home` 里 Claude Code 的技能目录里的一个。
fn skill(home: &Path, name: &str) {
    let dir = home.join(".claude/skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("---\nname: {name}\ndescription: About {name}\n---\n# {name}\n");
    std::fs::write(dir.join("SKILL.md"), text).unwrap();
}

fn open(
    section: Section,
    ws: &Entity<Workspace>,
    handle: AnyWindowHandle,
    cx: &mut TestAppContext,
) {
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_host_section(section, window, cx))
    });
}

fn sees(window: &Window, text: &str) -> bool {
    find_label(window, text).is_some()
}

#[gpui_kit::test]
async fn 各台的技能都列着_选一台只看它_在那台上接管(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    offline(&mut ui);
    with_claude(&mut ui);
    ui.outside_repos();
    let there = ui.dir.join("server");
    skill(&ui.dir.join("kuaid-home"), "near");
    skill(&there, "far");
    let server = ui.server();
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    open(Section::Skills, &ws, handle, cx);
    // 只有这一台：没有那一排
    until(cx, handle, "这台上的", |window, _| {
        label(window, ("skill-own", 0usize)) == "near" && !shown(window, ("by-host", 0usize))
    })
    .await;

    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    until(cx, handle, "两台的都在", |window, _| {
        ready(window, ("by-host", 2usize)) && sees(window, "near") && sees(window, "far")
    })
    .await;
    assert!(in_window(cx, handle, |window, _| {
        label(window, ("by-host", 2usize)).starts_with("server")
    }));

    click(cx, handle, ("by-host", 2usize));
    until(cx, handle, "只有那台的", |window, _| {
        label(window, ("skill-own", 0usize)) == "far" && !sees(window, "near")
    })
    .await;
    // 移到 Kuai：在那台上搬；不在仓库里的只有那台有，列在上面、写明
    click(cx, handle, ("skill-adopt", 0usize));
    until(cx, handle, "接管的框", settled("ok")).await;
    click(cx, handle, "ok");
    until(cx, handle, "归 Kuai 管了", |window, _| {
        sees(window, "far") && !shown(window, ("skill-own", 0usize))
    })
    .await;
    let shelf: Shelf = serde_json::from_str(&server.kuai(&["api", "skills.list", "{}"])).unwrap();
    assert!(shelf.own.is_empty());
    assert!(shelf.skills.iter().any(|row| row.skill.name == "far"));

    // 换到别的页，选着的还在；回到「全部」
    open(Section::Mcp, &ws, handle, cx);
    until(cx, handle, "MCP 页", |window, _| ready(window, "mcp-add")).await;
    open(Section::Skills, &ws, handle, cx);
    until(cx, handle, "还只看那台", |window, _| {
        ready(window, ("by-host", 0usize)) && !shown(window, ("skill-own", 0usize))
    })
    .await;
    click(cx, handle, ("by-host", 0usize));
    until(cx, handle, "又都列着", |window, _| {
        label(window, ("skill-own", 0usize)) == "near"
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 记忆的项目按主机列_那台上没有的不列(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    ui.server();
    let repo = changed_repo(&ui, "mochi");
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    super::memory::filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    open(Section::Memory, &ws, handle, cx);
    let row = ("mem-row", 0usize);
    until(cx, handle, "两台，项目在这台下面", |window, _| {
        ready(window, ("by-host", 2usize)) && label(window, row) == "mochi"
    })
    .await;
    // 那台上没有这个仓库：不列
    click(cx, handle, ("by-host", 2usize));
    until(cx, handle, "那台上没有", |window, _| {
        !shown(window, row)
    })
    .await;
    click(cx, handle, ("by-host", 1usize));
    until(cx, handle, "这台上的", |window, _| {
        label(window, row) == "mochi"
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 同一个仓库在两台上_写明共用_换适用主机(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.own_home();
    let server = ui.server();
    let repo = changed_repo(&ui, "mochi");
    let far = changed_repo(&ui, "mochi-b");
    for dir in [&repo, &far] {
        git(dir, &["remote", "add", "origin", "https://x.test/me/mochi"]);
    }
    let (handle, ws) = open_changes(&ui, Ui::settings(), &repo, cx).await;
    super::memory::filled(&ui, &repo, &[("load", "压测用 64 个协程")]);
    server.kuai(&["repo", "add", &far.to_string_lossy()]);
    ui.kuai(&["host", "add", "server", "ops@server", "-q"]);
    open(Section::Memory, &ws, handle, cx);
    // 内容同步过去，那台上写的是它自己的名称
    let row = ("mem-row", 0usize);
    until(cx, handle, "两台", |window, _| {
        ready(window, ("by-host", 2usize))
    })
    .await;
    click(cx, handle, ("by-host", 1usize));
    until(cx, handle, "这台的写着和谁共用", |window, _| {
        label(window, ("mem-line", 0usize)).ends_with("与 server 上的 mochi-b 共用")
    })
    .await;
    click(cx, handle, ("by-host", 2usize));
    until(cx, handle, "那台上的", |window, _| {
        label(window, row) == "mochi-b"
    })
    .await;
    click(cx, handle, row);
    until(
        cx,
        handle,
        "两台的目录都写着，能换适用主机",
        |window, _| {
            label(window, ("mem-seat", 0usize)).starts_with("server ")
                && label(window, ("mem-seat", 1usize)).ends_with("mochi")
                && ready(window, "mem-fors")
        },
    )
    .await;
    click(cx, handle, "mem-fors");
    until(cx, handle, "菜单", |window, _| {
        ready(window, ("mem-for", 1usize))
    })
    .await;
    click(cx, handle, ("mem-for", 1usize));
    until(cx, handle, "标着只用于那台", |window, _| {
        label(window, ("mem-item-mark", 0usize)) == "仅 server"
    })
    .await;
    ui.finish(cx);
}
