//! 合并请求：顶栏、左栏、提交行上的小牌和卡片，「合并请求」页，创建，「管理此主机 › 托管平台」。
//!
//! 平台是一个插件，照测试目录里的 `yard.json` 回；仓库的远程在本机一个只读的网页服务上（git 能照文件获取），推送
//! 走目录。

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use gpui_kit::{MouseButton, SharedString, Window};
use serde_json::{Value, json};

use super::plugins::install;
use super::*;
use crate::testkit::{click_top, cut, find_label, press, until};

/// 假的托管平台：读合并请求、检查，创建；令牌填 `old` 的说过期了。
const YARD: (&str, &str) = (
    r#"protocol = 4
name = "yard"
version = "1.0.0"
run = ["node", "main.js"]

[[forge]]
id = "lab"
name = "码场"
request = "合并请求"
request_en = "merge request"
commit = "{web}/commit/{id}"
branch = "{web}/tree/{branch}"
new = "{web}/new?source={source}&target={target}"
features = ["requests", "checks", "create"]

[[forge.field]]
id = "token"
label = "访问令牌"
kind = "secret"
"#,
    r#"
const fs = require("node:fs");
const { codes, fail, serve } = require("./kuai.js");
const FILE = STATE;
const read = () => JSON.parse(fs.readFileSync(FILE, "utf8"));
const allow = (values) => { if (values.token === "old") throw fail("401", { code: codes.LOGIN }); };
serve({
  "forge.requests": ({ values, state, branch }) => {
    allow(values);
    const requests = read().requests;
    return { requests: requests.filter((one) => (!state || one.state === state) && (!branch || one.source === branch)) };
  },
  "forge.checks": ({ values, commits }) => {
    allow(values);
    const checks = read().checks;
    return { checks: Object.fromEntries(commits.map((id) => [id, checks[id] ?? { state: "none", items: [] }])) };
  },
  "forge.test": ({ values }) => { allow(values); return { message: "dev-a" }; },
  "forge.create": ({ source, target, title, body, draft }) => {
    const now = read();
    const made = { id: "!9", title, body, url: "", state: "open", draft: !!draft, source, target, head: now.next, author: "dev-a", updated: 1797870480112, checks: "none", review: "waiting" };
    now.requests.unshift(made);
    fs.writeFileSync(FILE, JSON.stringify(now));
    return made;
  },
});
"#,
);

/// 把目录 `root` 当网页给出去；回地址（`127.0.0.1:端口`）。
fn site(root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let host = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let (mut stream, root) = (stream.unwrap(), root.clone());
            std::thread::spawn(move || {
                let (mut text, mut buffer) = (Vec::new(), [0; 4096]);
                while !text.windows(4).any(|end| end == b"\r\n\r\n") {
                    match stream.read(&mut buffer) {
                        Ok(n) if n > 0 => text.extend_from_slice(&buffer[..n]),
                        _ => return,
                    }
                }
                let line = String::from_utf8_lossy(&text).into_owned();
                let asked = line.split(' ').nth(1).unwrap_or_default();
                let file = asked.split('?').next().unwrap().trim_start_matches('/');
                let found = std::fs::read(root.join(file));
                let status = if found.is_ok() {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let body = found.unwrap_or_default();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).ok();
                stream.write_all(&body).ok();
            });
        }
    });
    host
}

/// 造好的仓库和平台。
struct Yard {
    repo: PathBuf,
    /// 平台现在的样子
    state: PathBuf,
    host: String,
}

fn commit(repo: &Path, file: &str, text: &str, message: &str) -> String {
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-q", "-m", message]);
    git(repo, &["rev-parse", "HEAD"]).trim().to_string()
}

/// `main`、`topic`（当前，比 `main` 多一个提交）都推送了；`other` 只在远程上；`guest` 从别的仓库来，提交还没
/// 获取；`fresh` 只在本地。
fn yard(ui: &Ui) -> Yard {
    let srv = ui.dir.join("srv");
    let bare = srv.join("team").join("shop.git");
    std::fs::create_dir_all(&bare).unwrap();
    git(&bare, &["init", "-q", "--bare", "-b", "main"]);
    // 推送以后更新照文件获取要的清单
    git(&bare, &["config", "receive.updateServerInfo", "true"]);
    let host = site(srv);
    let repo = ui.git_repo("shop", &[]);
    let far = bare.to_string_lossy().replace('\\', "/");
    let url = format!("http://{host}/team/shop.git");
    git(&repo, &["remote", "add", "origin", &url]);
    git(
        &repo,
        &["config", &format!("url.{far}.pushInsteadOf"), &url],
    );
    let first = commit(&repo, "a.txt", "one\n", "first");
    git(&repo, &["push", "-q", "origin", "main"]);
    // 别人的提交：推上去了，本地没有
    let guest = ui.git_repo("guest", &[&["pull", "-q", &far, "main"]]);
    let forked = commit(&guest, "guest.txt", "hello\n", "来自别处");
    git(
        &guest,
        &["push", "-q", &far, "HEAD:refs/merge-requests/4/head"],
    );
    git(&repo, &["checkout", "-q", "-b", "other"]);
    let other = commit(&repo, "other.txt", "1\n2\n", "另一件事");
    git(&repo, &["push", "-q", "origin", "other"]);
    git(&repo, &["checkout", "-q", "-b", "fresh", "main"]);
    let fresh = commit(&repo, "fresh.txt", "new\n", "加上新的");
    git(&repo, &["checkout", "-q", "-b", "topic", "main"]);
    let topic = commit(&repo, "topic.txt", "1\n", "登录改用手机号");
    git(&repo, &["push", "-q", "-u", "origin", "topic"]);
    git(&repo, &["branch", "-q", "-D", "other"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);
    let kept = ui.dir.join("yard.json");
    let path = json!(kept.to_string_lossy()).to_string();
    install(ui, "yard", (YARD.0, &YARD.1.replace("STATE", &path)));
    let one = |id: &str, title: &str, state: &str, source: &str, head: &str, checks: &str| {
        json!({
            "id": id, "title": title, "url": format!("http://{host}/{id}"), "state": state,
            "draft": false, "source": source, "target": "main", "head": head, "author": "dev-a",
            "updated": 1797870190856u64, "checks": checks, "review": "waiting",
        })
    };
    let state = json!({
        "next": fresh,
        "requests": [
            one("!5", "登录改用手机号", "open", "topic", &topic, "fail"),
            one("!4", "来自别处", "open", "guest:patch", &forked, "none"),
            one("!3", "另一件事", "open", "other", &other, "pass"),
            one("!2", "以前的", "merged", "old", &first, "none"),
        ],
        "checks": {
            topic: { "state": "fail", "items": [
                { "name": "build", "state": "pass", "url": "", "ms": 169000 },
                { "name": "test", "state": "fail", "url": "", "ms": 42000 },
            ] },
            other: { "state": "pass", "items": [{ "name": "build", "state": "pass", "ms": 1000 }] },
        },
    });
    std::fs::write(&kept, state.to_string()).unwrap();
    Yard {
        repo,
        state: kept,
        host,
    }
}

/// 编号是 `id` 的合并请求在不在列表里。
fn listed(window: &Window, id: &str) -> bool {
    find_label(window, id).is_some()
}

async fn open_repo(
    ui: &Ui,
    repo: &Path,
    cx: &mut TestAppContext,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let dir = repo.to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.open_local_dir(dir, window, cx))
    });
    (handle, ws)
}

#[gpui_kit::test]
async fn 小牌_卡片_合并请求页_看改动_获取别处来的(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let yard = yard(&ui);
    let (handle, _) = open_repo(&ui, &yard.repo, cx).await;
    until(cx, handle, "提交列表", |window, _| {
        listed(window, "topic.txt")
    })
    .await;
    // 没指定是哪种平台：左栏有这一项，没有小牌。在主机上指定了，窗口开着就出来
    assert!(in_window(cx, handle, |window, _| {
        listed(window, "合并请求") && !shown(window, "forge-head")
    }));
    ui.kuai(&["forge", "set", &yard.host, "--forge", "yard/lab"]);
    until(cx, handle, "顶栏的小牌", |window, _| {
        ready(window, "forge-head")
    })
    .await;
    let topic = git(&yard.repo, &["rev-parse", "topic"]).trim().to_string();
    until(cx, handle, "左栏、提交行上的小牌", |window, _| {
        shown(window, "forge-side-b:topic")
            && shown(window, SharedString::from(format!("forge-commit:{topic}")))
    })
    .await;

    // 提交行上的小牌：弹卡片，不选中那一行；列着各项检查。再点收起
    let chip = SharedString::from(format!("forge-commit:{topic}"));
    in_window(cx, handle, |window, cx| window.click(chip.clone(), cx));
    until(cx, handle, "卡片里的检查", |window, _| {
        shown(window, "forge-card") && shown(window, ("forge-check", 1usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(chip.clone(), cx));
    until(cx, handle, "卡片收起", |window, _| {
        !shown(window, "forge-card")
    })
    .await;
    // Esc 收起
    in_window(cx, handle, |window, cx| window.click("forge-head", cx));
    until(cx, handle, "卡片", |window, _| {
        shown(window, "forge-card")
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "Esc 收起卡片", |window, _| {
        !shown(window, "forge-card")
    })
    .await;

    // 「查看详情」：到合并请求页，选着这一个
    in_window(cx, handle, |window, cx| window.click("forge-head", cx));
    until(cx, handle, "卡片的按钮", |window, _| {
        ready(window, "forge-card-open")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("forge-card-open", cx));
    until(cx, handle, "合并请求页", |window, _| {
        shown(window, "request-detail") && shown(window, ("forge-check", 1usize))
    })
    .await;
    assert!(in_window(cx, handle, |window, _| {
        listed(window, "!5") && listed(window, "!4") && !shown(window, "request-switch")
    }));

    // 别处来的，提交还没获取：写着、给「获取」；取完列出改动
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "!4").unwrap();
        press(window, at, MouseButton::Left, cx);
        window.click("request-files", cx);
    });
    until(cx, handle, "获取", |window, _| {
        ready(window, "request-fetch")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("request-fetch", cx));
    until(cx, handle, "取来以后的改动", |window, _| {
        listed(window, "guest.txt")
    })
    .await;

    // 切到「已合并」再切回来
    in_window(cx, handle, |window, cx| window.click("merged", cx));
    until(cx, handle, "已合并的", |window, _| {
        listed(window, "!2") && !listed(window, "!5")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("open", cx));
    until(cx, handle, "打开着的", |window, _| listed(window, "!3")).await;

    // 本地没有来源分支的：切过去照远程上的新建一个
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "!3").unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    until(cx, handle, "它的改动", |window, _| {
        listed(window, "other.txt") && ready(window, "request-switch")
    })
    .await;
    // 点改动里的文件：在「比较」里打开它
    in_window(cx, handle, |window, cx| {
        window.click(("request-file", 0usize), cx)
    });
    until(cx, handle, "比较页", |window, _| {
        !shown(window, "request-detail") && listed(window, "合并请求")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "合并请求").unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    until(cx, handle, "回到合并请求", |window, _| {
        ready(window, "request-switch")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("request-switch", cx));
    until(cx, handle, "成了当前分支", |window, _| {
        shown(window, "request-detail") && !shown(window, "request-switch")
    })
    .await;
    let now = git(&yard.repo, &["branch", "--show-current"]);
    assert_eq!(now.trim(), "other");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 创建合并请求_没推送的先推送_已有的写出是哪个(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let yard = yard(&ui);
    ui.kuai(&["forge", "set", &yard.host, "--forge", "yard/lab"]);
    let (handle, _) = open_repo(&ui, &yard.repo, cx).await;
    until(cx, handle, "左栏的合并请求", |window, _| {
        listed(window, "合并请求")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "合并请求").unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    until(cx, handle, "合并请求页", |window, _| {
        listed(window, "!5")
    })
    .await;

    // 当前分支已经有了一个：写出是哪个，按钮是「查看」
    in_window(cx, handle, |window, cx| window.click("requests-create", cx));
    until(cx, handle, "已有打开的", |window, _| {
        shown(window, "request-had") && ready(window, "ok")
    })
    .await;
    // 回车也是「查看」
    in_window(cx, handle, |window, cx| window.press("enter", cx));
    until(cx, handle, "对话框收起", |window, cx| {
        crate::testkit::closed(window, cx) && shown(window, "request-detail")
    })
    .await;

    // 只在本地的分支：推送并创建
    git(&yard.repo, &["checkout", "-q", "fresh"]);
    until(cx, handle, "换到 fresh", |window, _| {
        !shown(window, "forge-head")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("requests-create", cx));
    until(cx, handle, "推送并创建", |window, _| {
        ready(window, "ok") && !shown(window, "request-had")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    until(cx, handle, "建好的", |window, cx| {
        crate::testkit::closed(window, cx) && listed(window, "!9")
    })
    .await;
    let state: Value = serde_json::from_str(&read(&yard.state)).unwrap();
    let made = &state["requests"][0];
    assert_eq!(
        (&made["title"], &made["source"], &made["target"]),
        (&json!("加上新的"), &json!("fresh"), &json!("main"))
    );
    let bare = ui.dir.join("srv").join("team").join("shop.git");
    assert_eq!(
        git(&bare, &["rev-parse", "fresh"]),
        git(&yard.repo, &["rev-parse", "fresh"])
    );
    until(cx, handle, "顶栏的小牌", |window, _| {
        shown(window, "forge-head")
    })
    .await;

    // 换来源分支时没读成：不给「在网页上创建」，那是原来那个分支的
    git(&yard.repo, &["checkout", "-q", "-b", "solo", "main"]);
    commit(&yard.repo, "solo.txt", "1\n", "推送过的");
    git(&yard.repo, &["push", "-q", "-u", "origin", "solo"]);
    let app = cx.update(|cx| cx.global::<crate::windows::Shared>().app.clone());
    until(cx, handle, "换到 solo", |window, _| {
        listed(window, "solo") && !shown(window, "forge-head")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("requests-create", cx));
    until(cx, handle, "能在网页上创建", |window, _| {
        ready(window, "request-on-web")
    })
    .await;
    // 改过标题：Esc 先问
    let oks = |count: usize| {
        move |window: &mut Window, _: &mut gpui_kit::App| window.find_all("ok").len() == count
    };
    in_window(cx, handle, |window, cx| window.input("改", cx));
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    until(cx, handle, "问要不要放弃", oks(2)).await;
    in_window(cx, handle, |window, cx| click_top(window, "cancel", cx));
    until(cx, handle, "接着填", oks(1)).await;
    in_window(cx, handle, |window, cx| window.click("request-from", cx));
    // 左栏、详情里也有它，要菜单里的
    let fresh = |window: &Window| {
        let menu = gpui_kit::ElementId::from("popup-menu");
        (window.elements().iter())
            .find(|one| one.path().contains(&menu) && one.label() == Some("fresh"))
            .map(|one| one.bounds().center())
    };
    until(cx, handle, "来源分支的菜单", |window, _| {
        fresh(window).is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        cut(&app, cx);
        let at = fresh(window).unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    until(cx, handle, "没读成", |window, _| {
        shown(window, "request-retry") && !ready(window, "request-on-web")
    })
    .await;
    // 重新连上：自己接着读，它已经有一个了
    until(cx, handle, "读成了", |window, _| {
        shown(window, "request-had") && !shown(window, "request-retry")
    })
    .await;
    // 不用再建了，填的也不用留：直接关
    in_window(cx, handle, |window, cx| window.click("cancel", cx));
    until(cx, handle, "对话框收起", crate::testkit::closed).await;
    ui.local_ready(&app, cx).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 过滤着时看详情清掉过滤_看改动时去了别的页不拉回来(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let yard = yard(&ui);
    ui.kuai(&["forge", "set", &yard.host, "--forge", "yard/lab"]);
    let (handle, ws) = open_repo(&ui, &yard.repo, cx).await;
    until(cx, handle, "顶栏的小牌", |window, _| {
        ready(window, "forge-head") && listed(window, "合并请求")
    })
    .await;
    in_window(cx, handle, |window, cx| click_label(window, "合并请求", cx));
    until(cx, handle, "合并请求页", |window, _| {
        listed(window, "!5") && shown(window, "request-detail")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click("request-files", cx);
        ws.update(cx, |ws, cx| ws.find_commit(window, cx));
    });
    in_window(cx, handle, |window, cx| {
        window.input("另一件事", cx);
    });
    until(cx, handle, "过滤过的", |window, _| {
        listed(window, "!3") && !listed(window, "!5") && listed(window, "other.txt")
    })
    .await;

    // 点了改动里的文件，马上去看提交：留在那里
    in_window(cx, handle, |window, cx| {
        window.click(("request-file", 0usize), cx);
        click_label(window, "所有提交", cx);
    });
    until(cx, handle, "提交列表", |window, _| {
        find_label(window, "登录改用手机号").is_some() && !shown(window, "request-detail")
    })
    .await;
    cx.executor().timer(Duration::from_secs(2)).await;
    assert!(in_window(cx, handle, |window, _| {
        find_label(window, "登录改用手机号").is_some()
    }));

    // 小牌上看详情：它不在过滤出来的里面，清掉过滤
    in_window(cx, handle, |window, cx| window.click("forge-head", cx));
    until(cx, handle, "卡片的按钮", |window, _| {
        ready(window, "forge-card-open")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("forge-card-open", cx));
    until(
        cx,
        handle,
        "列表里有它，看着的是它",
        |window, _| listed(window, "!5") && listed(window, "!3") && shown(window, "request-detail"),
    )
    .await;

    // 看着它的时候在平台上合并了：这一栏里没有它了，详情还是它
    let mut state: Value = serde_json::from_str(&read(&yard.state)).unwrap();
    state["requests"][0]["state"] = json!("merged");
    std::fs::write(&yard.state, state.to_string()).unwrap();
    in_window(cx, handle, |window, cx| {
        window.click("requests-refresh", cx)
    });
    until(cx, handle, "合并了，还看着它", |window, _| {
        !listed(window, "!5") && listed(window, "!3") && listed(window, "topic.txt")
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 令牌过期了从合并请求页改_托管平台页添加_修改_删除(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let yard = yard(&ui);
    ui.kuai(&[
        "forge",
        "set",
        &yard.host,
        "--forge",
        "yard/lab",
        "token=old",
        "-y",
    ]);
    let (handle, ws) = open_repo(&ui, &yard.repo, cx).await;
    until(cx, handle, "左栏的合并请求", |window, _| {
        listed(window, "合并请求")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = find_label(window, "合并请求").unwrap();
        press(window, at, MouseButton::Left, cx);
    });
    // 读不到：当中写原因和按钮
    until(cx, handle, "改令牌的按钮", |window, _| {
        ready(window, "requests-fix")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("requests-fix", cx));
    until(cx, handle, "修改平台的框", |window, _| {
        ready(window, "ok") && shown(window, ("plugin-field", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input("new", cx);
    });
    until(cx, handle, "保存", |window, _| ready(window, "ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    // 列表可能比框关得早：没关完的框里也有「删除」
    until(cx, handle, "读到了，框关了", |window, cx| {
        crate::testkit::closed(window, cx) && listed(window, "!5")
    })
    .await;

    // 「管理此主机 › 托管平台」
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Forges, window, cx)
        })
    });
    let edit = ("forge-edit", 0usize);
    until(cx, handle, "这个主机名", |window, _| {
        ready(window, edit)
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(edit, cx));
    until(cx, handle, "删除", settled("forge-delete")).await;
    in_window(cx, handle, |window, cx| window.click("forge-delete", cx));
    // 先确认：上面叠着一个框
    let mut last = None;
    let sure = move |window: &Window| {
        (window.find_all("ok").iter())
            .find(|one| one.label().is_some_and(|label| label == "删除"))
            .map(|one| one.bounds())
    };
    until(cx, handle, "确认删除", |window, _| {
        let now = sure(window);
        std::mem::replace(&mut last, now) == now && now.is_some()
    })
    .await;
    in_window(cx, handle, |window, cx| {
        let at = sure(window).unwrap().center();
        press(window, at, MouseButton::Left, cx);
    });
    until(
        cx,
        handle,
        "没指定的，给「设置」",
        |window, cx| crate::testkit::closed(window, cx) && ready(window, ("forge-fix", 0usize)),
    )
    .await;
    let board: Value = serde_json::from_str(&ui.kuai(&["forge", "list", "--json"])).unwrap();
    assert_eq!(board["sites"][0]["saved"], json!(false), "{board}");
    ui.finish(cx);
}
