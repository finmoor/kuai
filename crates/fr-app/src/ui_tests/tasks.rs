//! 定时任务：详情里的步骤，编辑框的四页，一次运行里各步的结果和输出，用着的插件停用以后。
//!
//! 步骤都是跑一个小脚本，不起 AI 程序。

use fr_ui::mapping::Notice;
use gpui_kit::{App, Pixels, TestAppContext, Window, px, size};
use serde_json::{Value, json};

use super::picks::tap;
use super::writer::Fakes;
use super::*;
use crate::testkit::{click_top, until};

/// `say 字`：写这几个字；`fail 字`：写完以 3 退出；`wait 文件`：等到有这个文件；`need 文件`：没有就以 3 退出。
const STEP: &str = r#"
const fs = require("node:fs");
const [what, word] = process.argv.slice(2);
if (what === "wait") {
  console.log("started");
  const timer = setInterval(() => {
    if (!fs.existsSync(word)) return;
    console.log("released");
    clearInterval(timer);
  }, 50);
} else {
  console.log(word);
  process.exitCode = what === "fail" || (what === "need" && !fs.existsSync(word)) ? 3 : 0;
}
"#;

/// 脚本写成 `command node <脚本> <做什么>`：路径用正斜杠，几种 shell 都认。
fn step(ui: &Ui, what: &str) -> String {
    let script = ui.dir.join("step.js");
    std::fs::write(&script, STEP).unwrap();
    let script = script.to_string_lossy().replace('\\', "/");
    format!("command node {script} {what}")
}

pub(super) fn install(ui: &Ui, name: &str) {
    let official = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/official/plugins");
    ui.kuai(&[
        "plugin",
        "add",
        &official.join(name).to_string_lossy(),
        "-y",
    ]);
    ui.kuai(&["plugin", "enable", name, "-y"]);
}

fn repo(ui: &Ui) -> PathBuf {
    let repo = ui.git_repo("shop", &[]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    repo
}

/// 建一个手动运行的任务，返回编号。
fn add(ui: &Ui, args: &[&str]) -> String {
    let args = [&["task", "add", "--name", "build", "-q"], args].concat();
    ui.kuai(&args).trim().to_string()
}

fn task(ui: &Ui, id: &str) -> Value {
    serde_json::from_str(&ui.kuai(&["task", "show", id, "--json"])).unwrap()
}

/// 开窗口，看任务 `id` 的详情。
async fn open(ui: &Ui, id: &str, cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<Workspace>) {
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    // 保存失败这类只弹一下的，也打出来
    cx.update(|cx| {
        cx.subscribe(&app, |_, notice: &Notice, _| {
            if let Notice::Error(text) = notice {
                eprintln!("提示：{text}");
            }
        })
        .detach()
    });
    ui.local_ready(&app, cx).await;
    look(handle, &ws, id, cx).await;
    (handle, ws)
}

async fn look(handle: AnyWindowHandle, ws: &Entity<Workspace>, id: &str, cx: &mut TestAppContext) {
    let own = id.to_string();
    wait(handle, cx, |_, cx| ws.read(cx).knows_task(&own, cx)).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(id, window, cx))
    });
    wait(handle, cx, |window, _| ready(window, "task-edit")).await;
}

/// 等到 `done`；等不到时写明是哪一行，打出窗口里有什么。
#[track_caller]
fn wait<'a>(
    handle: AnyWindowHandle,
    cx: &'a mut TestAppContext,
    done: impl FnMut(&mut Window, &mut App) -> bool + 'a,
) -> impl Future<Output = ()> + 'a {
    let at = std::panic::Location::caller().line();
    async move { until(cx, handle, &format!("tasks.rs:{at}"), done).await }
}

fn label(window: &Window, id: impl Into<gpui_kit::ElementId>) -> String {
    (window.try_find(id))
        .and_then(|one| one.label().map(|label| label.to_string()))
        .unwrap_or_default()
}

/// 「步骤」一行里的各块。
fn chain(window: &Window) -> Vec<String> {
    (0..10usize)
        .map(|ix| label(window, ("task-chain", ix)))
        .take_while(|one| !one.is_empty())
        .collect()
}

/// 「添加步骤」菜单里选一种。
async fn pick_step(
    handle: AnyWindowHandle,
    button: &'static str,
    kind: &'static str,
    cx: &mut TestAppContext,
) {
    in_window(cx, handle, |window, cx| window.click(button, cx));
    wait(handle, cx, settled(kind)).await;
    in_window(cx, handle, |window, cx| window.click(kind, cx));
    wait(handle, cx, move |window, _| !shown(window, kind)).await;
}

#[gpui_kit::test]
async fn 编辑框_步骤能加能排_没填的保存时标红_去过管理预设都还在(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    install(&ui, "git-publish");
    install(&ui, "http-check");
    let repo = repo(&ui);
    let (ready_step, built) = (step(&ui, "say ready"), step(&ui, "say built"));
    let id = add(
        &ui,
        &[
            "--repo",
            &repo.to_string_lossy(),
            "--job",
            &built,
            "--before",
            "check git status",
            "--before",
            &ready_step,
            "--after",
            "git-publish/publish draft=true",
        ],
    );
    let (handle, _) = open(&ui, &id, cx).await;
    let steps = in_window(cx, handle, |window, _| chain(window));
    assert_eq!(steps.len(), 4, "{steps:?}");
    assert_eq!(steps[0], "运行前检查：git status");
    assert!(steps[1].ends_with("say ready"), "{steps:?}");
    assert_eq!(steps[2], "命令");

    // 加「新建工作树」：自己排到检查后面、命令前面
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 2usize), cx)
    });
    wait(handle, cx, settled("task-add-before")).await;
    pick_step(handle, "task-add-before", "task-add-kuai/worktree", cx).await;
    wait(handle, cx, |window, _| {
        label(window, ("task-before-step", 1usize)) == "新建工作树"
    })
    .await;

    // 刚加的不报红；保存时才标出来，停在那一页
    pick_step(handle, "task-add-after", "task-add-kuai/command", cx).await;
    let bad = ("task-page-bad", 2usize);
    assert!(!in_window(cx, handle, |window, _| shown(window, bad)));
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 3usize), cx);
        window.click("task-save", cx);
    });
    wait(handle, cx, |window, _| {
        shown(window, bad) && shown(window, "task-problem") && shown(window, "task-add-after")
    })
    .await;

    // 填好，挪到前面，去一趟「管理预设…」再回来，填的都还在
    let line = ("plugin-field", 0usize);
    wait(handle, cx, |window, _| ready(window, line)).await;
    in_window(cx, handle, |window, cx| {
        window.click(line, cx);
        window.input("git log -1", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.click(("task-after-up", 1usize), cx);
        window.click(("task-page", 0usize), cx);
        window.click(("task-job", 0usize), cx);
    });
    let manage = "task-manage-presets";
    wait(handle, cx, settled(manage)).await;
    in_window(cx, handle, |window, cx| window.click(manage, cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    in_window(cx, handle, |window, cx| window.click("nav-back", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-job", 1usize), cx);
        window.click("task-save", cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    wait(handle, cx, |window, _| chain(window).len() == 6).await;
    let saved = task(&ui, &id);
    let named = |part: &str| -> Vec<String> {
        (saved[part].as_array().into_iter().flatten())
            .map(|one| one["step"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    assert_eq!(
        named("before"),
        ["kuai/check", "kuai/worktree", "kuai/command"]
    );
    assert_eq!(named("after"), ["kuai/command", "git-publish/publish"]);
    assert_eq!(saved["after"][0]["values"]["line"], "git log -1");
    assert_eq!(saved["after"][1]["values"]["draft"], true);
    assert_eq!(saved["job"]["job"], "kuai/command", "{saved}");

    // 换成插件带来的种类，再换回来，原来的命令还在
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-job", 2usize), cx)
    });
    wait(handle, cx, |window, _| ready(window, line)).await;
    in_window(cx, handle, |window, cx| {
        window.click(line, cx);
        window.input("https://example.com", cx);
    });
    in_window(cx, handle, |window, cx| {
        window.click(("task-job", 1usize), cx);
        window.click(("task-job", 2usize), cx);
        window.click("task-save", cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    let saved = task(&ui, &id);
    assert_eq!(saved["job"]["job"], "http-check/http", "{saved}");
    assert_eq!(saved["job"]["values"]["url"], "https://example.com");
    ui.finish(cx);
}

/// 点开编辑框，把名称换成 `name`。
async fn rename(handle: AnyWindowHandle, name: &str, cx: &mut TestAppContext) {
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "名称", cx);
        window.press("ctrl-a", cx);
        window.input(name, cx);
    });
}

#[gpui_kit::test]
async fn 编辑框_改过的先问再关_别处改了别的照样存_改了同一样的写明(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let id = add(&ui, &["--job", "command echo built"]);
    let (handle, ws) = open(&ui, &id, cx).await;
    let app = cx.update(|cx| cx.global::<crate::windows::Shared>().app.clone());
    let seen = |name: &'static str, on: bool| {
        let (app, id) = (app.clone(), id.clone());
        move |_: &mut Window, cx: &mut App| {
            let book = app.read(cx).task_book(LOCAL);
            let task = book.and_then(|book| book.file.task(&id));
            task.is_some_and(|task| task.name == name && task.enabled == on)
        }
    };
    let asks = |window: &mut Window, _: &mut App| shown(window, "ok");

    // 没改过：Esc 就关
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;

    // 删的请求没回来就看别的：不关它
    let doomed = add(&ui, &["--job", "command echo doomed"]);
    look(handle, &ws, &doomed, cx).await;
    in_window(cx, handle, |window, cx| window.click("task-more", cx));
    wait(handle, cx, |window, _| dump(window).contains("删除…")).await;
    in_window(cx, handle, |window, cx| click_label(window, "删除…", cx));
    wait(handle, cx, settled("ok")).await;
    in_window(cx, handle, |window, cx| {
        window.click("ok", cx);
        ws.update(cx, |ws, cx| ws.select_task(&id, window, cx));
    });
    let gone = {
        let (app, doomed) = (app.clone(), doomed.clone());
        move |_: &mut Window, cx: &mut App| {
            let book = app.read(cx).task_book(LOCAL);
            book.is_some_and(|book| book.file.task(&doomed).is_none())
        }
    };
    wait(handle, cx, gone).await;
    wait(handle, cx, closed).await;
    wait(handle, cx, |window, _| ready(window, "task-edit")).await;

    // 改过：先问，取消了接着填。这时它在别处暂停了：改的名称存得上，还是暂停着
    rename(handle, "mine", cx).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    wait(handle, cx, asks).await;
    in_window(cx, handle, |window, cx| click_top(window, "cancel", cx));
    wait(handle, cx, closed).await;
    ui.kuai(&["task", "disable", &id]);
    wait(handle, cx, seen("build", false)).await;
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    let saved = task(&ui, &id);
    assert_eq!(
        (&saved["name"], &saved["enabled"]),
        (&json!("mine"), &json!(false))
    );

    // 改了同一样：写明是哪一样，不关
    rename(handle, "again", cx).await;
    ui.kuai(&["task", "set", &id, "--name", "theirs"]);
    wait(handle, cx, seen("theirs", false)).await;
    in_window(cx, handle, |window, cx| window.click("task-save", cx));
    wait(handle, cx, |window, _| {
        label(window, "task-problem").contains("「名称」已在别处修改")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-cancel", cx));
    wait(handle, cx, asks).await;
    in_window(cx, handle, |window, cx| click_top(window, "ok", cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    assert_eq!(task(&ui, &id)["name"], "theirs");

    // 去了「管理预设…」没退回来，又编辑别的：填到一半的那份还在
    let other = add(&ui, &["--job", "command echo other"]);
    rename(handle, "half", cx).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-job", 0usize), cx)
    });
    let manage = "task-manage-presets";
    wait(handle, cx, settled(manage)).await;
    in_window(cx, handle, |window, cx| window.click(manage, cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    look(handle, &ws, &other, cx).await;
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    look(handle, &ws, &id, cx).await;
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-job", 1usize), cx);
        window.click("task-save", cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    assert_eq!(task(&ui, &id)["name"], "half");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 用着的插件停用了_写出来_存着的不动_能启用(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    install(&ui, "git-publish");
    let repo = repo(&ui);
    let built = step(&ui, "say built");
    let id = add(
        &ui,
        &[
            "--repo",
            &repo.to_string_lossy(),
            "--job",
            &built,
            "--after",
            "git-publish/publish draft=true",
        ],
    );
    ui.kuai(&["plugin", "disable", "git-publish", "-y"]);
    let (handle, _) = open(&ui, &id, cx).await;
    let mend = "task-mend git-publish";
    wait(handle, cx, |window, _| ready(window, mend)).await;
    in_window(cx, handle, |window, _| {
        let said = label(window, "task-lost git-publish");
        assert!(said.contains("已停用"), "{said}");
    });

    // 编辑框里也写；改别的存下去，那一步原样留着
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    wait(handle, cx, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 2usize), cx)
    });
    wait(handle, cx, |window, _| {
        ready(window, "mend step git-publish/publish")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 0usize), cx);
        click_label(window, "名称", cx);
        window.press("ctrl-a", cx);
        window.input("publish", cx);
        window.click("task-save", cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-save")).await;
    let saved = task(&ui, &id);
    assert_eq!(saved["name"], "publish");
    assert_eq!(saved["after"][0]["step"], "git-publish/publish");
    assert_eq!(saved["after"][0]["values"]["draft"], true);

    // 从详情里启用
    in_window(cx, handle, |window, cx| window.click(mend, cx));
    wait(handle, cx, settled("ok")).await;
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    wait(handle, cx, |window, _| !shown(window, mend)).await;
    ui.finish(cx);
}

/// 一次运行里的各步。
fn rail(window: &Window) -> Vec<String> {
    (0..10usize)
        .map(|ix| label(window, ("task-step", ix)))
        .take_while(|one| !one.is_empty())
        .collect()
}

/// 右边写着的输出（最后一行）。
fn output(window: &Window) -> String {
    label(window, "task-step-output")
}

/// 等右边的输出是 `want`；没等到时能看见它写过什么。
async fn printed(handle: AnyWindowHandle, want: &str, cx: &mut TestAppContext) {
    let mut last = None;
    wait(handle, cx, |window, _| {
        let now = output(window);
        if last.as_ref() != Some(&now) {
            let said = label(window, "task-run-said");
            eprintln!("输出：{now} {said} {:?}", rail(window));
            last = Some(now.clone());
        }
        now == want
    })
    .await;
}

fn step_top(window: &Window, ix: usize) -> Pixels {
    window.find(("task-step", ix)).bounds().origin.y
}

#[gpui_kit::test]
async fn 一次运行_先看失败的那步_点开看各步输出_窄了排在顶上_等着的重试能取消(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = repo(&ui);
    let id = add(
        &ui,
        &[
            "--repo",
            &repo.to_string_lossy(),
            "--job",
            &step(&ui, "say built"),
            "--before",
            &step(&ui, "say ready"),
            "--after",
            &step(&ui, "fail broken"),
            "--after",
            &step(&ui, "say never"),
        ],
    );
    ui.kuai(&["task", "run", &id]);
    let (handle, ws) = open(&ui, &id, cx).await;
    let row = ("task-run", 0usize);
    wait(handle, cx, |window, _| {
        ready(window, ("task-run-failed", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    printed(handle, "退出码 3", cx).await;
    in_window(cx, handle, |window, _| {
        let steps = rail(window);
        assert_eq!(steps.len(), 4, "{steps:?}");
        assert!(steps[0].contains("say ready · 成功"), "{steps:?}");
        assert!(steps[1].contains("say built · 成功"), "{steps:?}");
        assert!(steps[2].contains("fail broken · 失败"), "{steps:?}");
        assert!(steps[3].contains("say never · 已跳过"), "{steps:?}");
        assert!(step_top(window, 0) < step_top(window, 1), "竖着排");
    });

    // 点别的步骤；没做的点不开；点运行内容回到画面
    in_window(cx, handle, |window, cx| {
        window.click(("task-step", 0usize), cx)
    });
    printed(handle, "ready", cx).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-step", 3usize), cx)
    });
    cx.run_until_parked();
    in_window(cx, handle, |window, cx| {
        window.render_frame(cx);
        assert_eq!(output(window), "ready", "没做的点不开");
        window.click(("task-step", 1usize), cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-step-output")).await;

    // 窄了排成顶上一排
    cx.simulate_window_resize(handle, size(px(900.), px(700.)));
    wait(handle, cx, |window, _| {
        step_top(window, 0) == step_top(window, 1)
    })
    .await;

    // 运行内容失败了、等着重试的：上面写一条，能取消
    let fail = step(&ui, "fail broken");
    let id = add(
        &ui,
        &["--job", &fail, "--retry", "1", "--retry-every", "10m"],
    );
    ui.kuai(&["task", "run", &id]);
    look(handle, &ws, &id, cx).await;
    wait(handle, cx, |window, _| {
        ready(window, ("task-run-unretry", 0usize))
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    wait(handle, cx, |window, _| ready(window, "task-run-unretry")).await;
    in_window(cx, handle, |window, cx| {
        let said = label(window, "task-run-notice");
        assert!(said.ends_with("重试。"), "{said}");
        window.click("task-run-unretry", cx);
    });
    wait(handle, cx, |window, _| !shown(window, "task-run-notice")).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 运行前的步骤还在做_看得到输出_能取消运行(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let repo = repo(&ui);
    let gate = ui.dir.join("gate").to_string_lossy().replace('\\', "/");
    let id = add(
        &ui,
        &[
            "--repo",
            &repo.to_string_lossy(),
            "--job",
            &step(&ui, "say built"),
            "--before",
            &step(&ui, &format!("wait {gate}")),
        ],
    );
    let (handle, _) = open(&ui, &id, cx).await;
    in_window(cx, handle, |window, cx| window.click("task-run", cx));
    let row = ("task-run", 0usize);
    wait(handle, cx, |window, _| ready(window, row)).await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    printed(handle, "started", cx).await;
    // 步骤做完了接着走到运行内容，没挑过的跟过去
    std::fs::write(ui.dir.join("gate"), "").unwrap();
    wait(handle, cx, |window, _| {
        let steps = rail(window);
        steps.len() == 2 && steps[1].contains("· 成功") && !shown(window, "task-step-output")
    })
    .await;

    // 再来一次，取消
    std::fs::remove_file(ui.dir.join("gate")).unwrap();
    in_window(cx, handle, |window, cx| window.click("task-run-back", cx));
    wait(handle, cx, |window, _| ready(window, "task-run")).await;
    // 记下结束了才能再运行
    until(cx, handle, "第一次运行结束", |_, _| {
        ui.kuai(&["task", "runs", &id, "--json"])
            .contains("\"ended\"")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click("task-run", cx));
    wait(handle, cx, |window, _| ready(window, ("task-run", 1usize))).await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    wait(handle, cx, |window, _| ready(window, "task-run-stop")).await;
    // 标题栏的后退：先回到任务，还在定时任务页
    in_window(cx, handle, |window, cx| window.click("nav-back", cx));
    wait(handle, cx, |window, _| {
        ready(window, row) && !shown(window, "task-run-back")
    })
    .await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    wait(handle, cx, |window, _| ready(window, "task-run-stop")).await;
    in_window(cx, handle, |window, cx| window.click("task-run-stop", cx));
    wait(handle, cx, |window, _| {
        !shown(window, "task-run-stop") && rail(window).iter().any(|one| one.contains("已跳过"))
    })
    .await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 运行后的步骤能停_剩下的跳过_运行内容的结果不变(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    let repo = repo(&ui);
    let gate = ui.dir.join("gate").to_string_lossy().replace('\\', "/");
    let id = add(
        &ui,
        &[
            "--repo",
            &repo.to_string_lossy(),
            "--job",
            &step(&ui, "say built"),
            "--after",
            &step(&ui, &format!("wait {gate}")),
            "--after",
            &step(&ui, "say never"),
        ],
    );
    let (handle, _) = open(&ui, &id, cx).await;
    in_window(cx, handle, |window, cx| window.click("task-run", cx));
    let row = ("task-run", 0usize);
    wait(handle, cx, |window, _| ready(window, row)).await;
    in_window(cx, handle, |window, cx| window.click(row, cx));
    // 没开始的那步点不动
    wait(handle, cx, |window, _| {
        label(window, "task-run-stop") == "停止步骤"
            && (rail(window).get(1)).is_some_and(|one| one.contains("· 运行中"))
    })
    .await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-step", 1usize), cx)
    });
    printed(handle, "started", cx).await;
    in_window(cx, handle, |window, cx| window.click("task-run-stop", cx));
    wait(handle, cx, |window, _| !shown(window, "task-run-stop")).await;
    let steps = in_window(cx, handle, |window, _| rail(window));
    eprintln!("各步：{steps:?}");
    assert!(steps[0].contains("· 成功"), "{steps:?}");
    assert!(!steps[1].contains("· 成功"), "{steps:?}");
    assert!(steps[2].contains("· 已跳过"), "{steps:?}");
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 运行后失败的那步_修好了点重试_接着做完(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let gate = ui.dir.join("gate.ok");
    let word = gate.to_string_lossy().replace('\\', "/");
    let (built, need) = (step(&ui, "say built"), step(&ui, &format!("need {word}")));
    let tail = step(&ui, "say sent");
    let steps = ["--job", &built, "--after", &need, "--after", &tail];
    let id = add(&ui, &steps);
    let (handle, _) = open(&ui, &id, cx).await;
    // 开着这一页看它跑完：能不能重试是推过来的
    in_window(cx, handle, |window, cx| window.click("task-run", cx));
    wait(handle, cx, |window, _| ready(window, ("task-run", 0usize))).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-run", 0usize), cx)
    });
    wait(handle, cx, |window, _| ready(window, "task-run-redo")).await;
    let state = |window: &Window| label(window, "task-run-state");
    assert_eq!(in_window(cx, handle, |window, _| state(window)), "步骤失败");

    std::fs::write(&gate, "").unwrap();
    in_window(cx, handle, |window, cx| window.click("task-run-redo", cx));
    wait(handle, cx, move |window, _| {
        state(window) == "已完成" && !shown(window, "task-run-redo")
    })
    .await;
    let runs: Value = serde_json::from_str(&ui.kuai(&["task", "runs", "--json"])).unwrap();
    assert_eq!(runs["items"].as_array().unwrap().len(), 1, "{runs}");
    ui.finish(cx);
}

/// 在窗口里的上边、下边。
fn span(window: &Window, id: impl Into<gpui_kit::ElementId>) -> (Pixels, Pixels) {
    let bounds = window.find(id).bounds();
    (bounds.top(), bounds.bottom())
}

#[gpui_kit::test]
async fn 窗口窄了_详情排到列表下面_一次运行折成两行(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let id = add(&ui, &["--job", &step(&ui, "say built")]);
    ui.kuai(&["task", "run", &id]);

    let mut settings = Ui::settings();
    settings.layout.sidebar = Some(300.);
    let (handle, ws, app) = ui.workspace(settings, cx);
    ui.local_ready(&app, cx).await;
    cx.simulate_window_resize(handle, size(px(1200.), px(800.)));
    look(handle, &ws, &id, cx).await;
    let last = ("task-run-last", 0usize);
    let row = ("task-run", 0usize);
    let item = ("task-item", 0usize);
    let tall = |window: &Window| window.find(row).bounds().size.height;
    // 列表在左、详情在右，一次运行一行
    wait(handle, cx, |window, _| {
        shown(window, last)
            && label(window, last).contains("built")
            && tall(window) < px(40.)
            && window.find("task-title").bounds().left() > window.find(item).bounds().right()
    })
    .await;

    // 窄了：详情在列表下面，最后一行在下面占一整行，都在窗口里
    cx.simulate_window_resize(handle, size(px(660.), px(700.)));
    wait(handle, cx, |window, _| {
        tall(window) > px(40.) && span(window, "task-title").0 > span(window, item).1
    })
    .await;
    in_window(cx, handle, |window, _| {
        assert!(window.find("task-title").bounds().size.width >= px(180.));
        assert!(window.find(row).bounds().right() < px(660.));
        assert!(window.find("task-edit").bounds().right() < px(660.));
    });

    cx.simulate_window_resize(handle, size(px(1200.), px(800.)));
    wait(handle, cx, |window, _| tall(window) < px(40.)).await;
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 编辑框_弹层里换预设_填列表外的模型_换仓库(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let _fakes = Fakes::new(&ui);
    let [one, two] = ["task-one", "task-two"].map(|name| {
        let repo = changed_repo(&ui, name).to_string_lossy().into_owned();
        ui.kuai(&["repo", "add", &repo]);
        repo
    });
    let ai = ["--preset", "claude", "--prompt", "hi"];
    let id = add(&ui, &[&["--repo", &one][..], &ai].concat());
    let (handle, _) = open(&ui, &id, cx).await;
    let edit = async |cx: &mut TestAppContext| {
        in_window(cx, handle, |window, cx| window.click("task-edit", cx));
        wait(handle, cx, settled("task-save")).await;
    };
    let save = async |cx: &mut TestAppContext| {
        in_window(cx, handle, |window, cx| window.click("task-save", cx));
        wait(handle, cx, |window, _| !shown(window, "task-save")).await;
        wait(handle, cx, |window, _| ready(window, "task-edit")).await;
        task(&ui, &id)
    };

    edit(cx).await;
    wait(handle, cx, settled("task-ai")).await;
    in_window(cx, handle, |window, cx| window.click("task-ai", cx));
    tap(cx, handle, "ai-seat", "codex").await;
    // 列表外的：打字，点「使用 …」
    wait(handle, cx, |window, _| shown(window, ("ai-model", 0usize))).await;
    in_window(cx, handle, |window, cx| window.input("my-model", cx));
    wait(handle, cx, settled("ai-custom")).await;
    in_window(cx, handle, |window, cx| window.click("ai-custom", cx));
    wait(handle, cx, |window, _| {
        label(window, "task-ai") == "codex · my-model"
    })
    .await;
    in_window(cx, handle, |window, cx| window.press("escape", cx));
    wait(handle, cx, |window, _| !shown(window, "ai-pick")).await;
    in_window(cx, handle, |window, cx| window.click("task-repo", cx));
    tap(cx, handle, "repo-row", "task-two").await;
    wait(handle, cx, |window, _| {
        !shown(window, "repo-pick") && label(window, "task-repo") == "task-two"
    })
    .await;
    let saved = save(cx).await;
    assert_eq!(saved["preset"]["name"], "codex", "{saved}");
    assert_eq!(saved["model"], "my-model", "{saved}");
    let place = |saved: &Value| {
        let repo = saved["repo"].as_str().unwrap_or_default();
        repo.replace('\\', "/")
    };
    assert_eq!(place(&saved), two.replace('\\', "/"));

    // 头一行是「不选仓库」
    edit(cx).await;
    wait(handle, cx, settled("task-repo")).await;
    in_window(cx, handle, |window, cx| window.click("task-repo", cx));
    tap(cx, handle, "repo-row", "不选仓库").await;
    wait(handle, cx, |window, _| {
        label(window, "task-repo") == "不选仓库"
    })
    .await;
    assert_eq!(place(&save(cx).await), "");
    ui.finish(cx);
}
