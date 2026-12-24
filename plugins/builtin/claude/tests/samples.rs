//! 样本测试：`samples/<版本>/*.json` 是从真的 Claude Code 录下来的一屏屏画面（去掉了本机的路径和
//! 账号的数字），连同当时认定的结果（`view`）。认画面的规则改了以后，每个样本的结果都不该变；该变的
//! （规则本来认错了）改完用 `SAMPLES_BLESS=1 cargo test -p agent-claude --test samples` 重写，再逐个
//! 看改动对不对。
//!
//! 录新样本：在 Kuai 的终端里把程序开到要录的那个画面，`kuai api talk.sample '{"term":"t1"}'`，把输出
//! 里的 `screen` 存成一个样本文件（写上 `about`），去掉个人信息，再照上面重写结果。

use std::path::PathBuf;

use fr_plugin::proto::{Screen, View};
use serde_json::{Value, json};

fn samples() -> Vec<PathBuf> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples");
    let mut files = Vec::new();
    for version in std::fs::read_dir(&root).unwrap().flatten() {
        for file in std::fs::read_dir(version.path()).unwrap().flatten() {
            if file.path().extension().is_some_and(|ext| ext == "json") {
                files.push(file.path());
            }
        }
    }
    files.sort();
    files
}

/// 批准计划的选项（编号、种类、写的字）：头一项写成 `first`，后面多一项自动接受修改。
fn plan_choices(first: &str) -> Vec<(String, String, String)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples/2.1.354/plan.json");
    let text = std::fs::read_to_string(path).unwrap();
    let text = text.replace(
        "❯ 1. Yes, and switch to BYPASS PERMISSIONS (no further prompts) for this session",
        &format!("❯ 1. {first}"),
    );
    let sample: Value = serde_json::from_str(&text).unwrap();
    let mut screen: Screen = serde_json::from_value(sample["screen"].clone()).unwrap();
    let at = (screen.lines.iter())
        .position(|line| line.text.contains("2. Yes, manually"))
        .unwrap();
    let mut more = screen.lines[at].clone();
    more.text = "   2. Yes, auto-accept edits".into();
    for (step, line) in screen.lines[at..at + 2].iter_mut().enumerate() {
        let (from, to) = (format!("{}. ", step + 2), format!("{}. ", step + 3));
        line.text = line.text.replacen(&from, &to, 1);
    }
    screen.lines.insert(at, more);
    screen.lines.remove(0);
    let ask = agent_claude::view::view(&screen).ask;
    (ask.choices.into_iter())
        .map(|one| (one.id, one.kind, one.label))
        .collect()
}

/// 开了「批准计划时可清空上下文」的多一项：和自动接受修改的那一项分得开，照程序的原话显示。同一种有两项的
/// 编号也不一样，不然点后一项按到前一项。
#[test]
fn 批准计划_先清空上下文的一项不混进自动接受修改() {
    for (first, id, kind, second) in [
        (
            "Yes, clear context (34% used) and auto-accept edits",
            "o1",
            "other",
            "session",
        ),
        (
            "Yes, and auto-accept edits in this folder",
            "session",
            "session",
            "session2",
        ),
    ] {
        let wanted = [
            (id, kind, first),
            (second, "session", "Yes, auto-accept edits"),
            ("allow", "allow", "Yes, manually approve edits"),
        ];
        let wanted = wanted.map(|(id, kind, label)| (id.into(), kind.into(), label.into()));
        assert_eq!(plan_choices(first)[..3], wanted);
    }
}

#[test]
fn 录下来的每一屏都认成原来的结果() {
    let bless = std::env::var_os("SAMPLES_BLESS").is_some();
    let files = samples();
    assert!(!files.is_empty(), "没有样本");
    let mut wrong = Vec::new();
    for path in files {
        let text = std::fs::read_to_string(&path).unwrap();
        let mut sample: Value = serde_json::from_str(&text).unwrap();
        let screen: Screen = serde_json::from_value(sample["screen"].clone()).unwrap();
        let view = agent_claude::view::view(&screen);
        // 同一屏问两次答案一样（认画面是纯函数）
        assert_eq!(view, agent_claude::view::view(&screen));
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if bless {
            sample["view"] = json!(view);
            let text = serde_json::to_string_pretty(&sample).unwrap();
            std::fs::write(&path, text + "\n").unwrap();
            continue;
        }
        match serde_json::from_value::<View>(sample["view"].clone()) {
            Ok(expected) if expected == view => {}
            Ok(_) => wrong.push(format!(
                "{name}：现在认成 {}",
                serde_json::to_string(&view).unwrap()
            )),
            Err(err) => wrong.push(format!("{name}：样本里没有认定的结果（{err}）")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
