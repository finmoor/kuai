//! 样本测试：`samples/<版本>/*.json` 是从真的 agy 录下来的一屏屏画面（去掉了本机的路径和账号的数字），连同当时认定
//! 的结果（`view`）。另装的那份插件也拿它核对，只存在插件库里：在那边改，这里跟着变。

use std::path::PathBuf;

use agent_agy::models::Models;
use agent_agy::view::{Document, recorded, stopped, view};
use fr_core::agent::{Body, EditOp, FileEdit, Hunk, Item, ItemStatus};
use fr_plugin::proto::{Line, Screen, ScreenKind, Tri, View};
use serde_json::{Value, json};

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../official/plugins/antigravity-agent/samples")
}

fn sample(name: &str) -> (Screen, View) {
    let file = samples().join("1.6.4").join(format!("{name}.json"));
    let text = std::fs::read_to_string(&file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    let sample: Value = serde_json::from_str(&text).unwrap();
    let read = |part: &str| sample[part].clone();
    (
        serde_json::from_value(read("screen")).unwrap(),
        serde_json::from_value(read("view")).unwrap(),
    )
}

fn seen(screen: &Screen) -> View {
    view(screen, &Models::default().names(), |_| None)
}

#[test]
fn 录下来的每一屏都认成原来的结果() {
    let mut wrong = Vec::new();
    let mut looked = 0;
    let versions = std::fs::read_dir(samples());
    let versions = versions.expect("没有样本：git submodule update --init");
    for version in versions.flatten() {
        for file in std::fs::read_dir(version.path()).unwrap().flatten() {
            let text = std::fs::read_to_string(file.path()).unwrap();
            let sample: Value = serde_json::from_str(&text).unwrap();
            let screen: Screen = serde_json::from_value(sample["screen"].clone()).unwrap();
            let found = seen(&screen);
            // 同一屏问两次答案一样（认画面是纯函数）
            assert_eq!(found, seen(&screen));
            looked += 1;
            if found != serde_json::from_value(sample["view"].clone()).unwrap() {
                let found = json!(found);
                wrong.push(format!("{:?}：现在认成 {found}", file.file_name()));
            }
        }
    }
    assert!(looked > 0, "没有样本");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn kinds(view: &View) -> Vec<(&str, &str)> {
    let choices = view.ask.choices.iter();
    choices.map(|one| (&*one.kind, &*one.key)).collect()
}

#[test]
fn 批准框比屏幕高_只差标题的照认_再矮的要临时改高_看不成的只能到终端答() {
    let (screen, whole) = sample("ask-command-long");
    let title = screen.lines.iter().position(|line| line.text == "Command");
    let cut = |count: usize, more: usize| {
        let lines = screen.lines[title.unwrap() + count..].iter().cloned();
        Screen {
            lines: (lines.chain(vec![Line::default(); more])).collect(),
            ..screen.clone()
        }
    };
    let high = seen(&cut(2, 4));
    assert_eq!(high.ask.title, "Command");
    assert_eq!(
        (&high.ask.body, &high.ask.choices),
        (&whole.ask.body, &whole.ask.choices)
    );
    // 同样只差标题，窗口很矮的不认；命令也看不到了；只剩选项
    for small in [cut(2, 0), cut(4, 0), cut(8, 0)] {
        let view = seen(&small);
        assert_eq!(view.screen, ScreenKind::Terminal);
        assert_eq!((&*view.ask.kind, &*view.ask.title), ("dialog", "Command"));
        assert_eq!(kinds(&view), [("cancel", "esc")]);
        assert!(view.folded && view.stretch);
    }
}

#[test]
fn 批准框的选项里照抄着命令_有和选项长得一样的行_分不清就不给选项() {
    let (screen, whole) = sample("ask-command-hidden");
    let at = screen
        .lines
        .iter()
        .position(|line| line.text == "echo row2");
    let with = |text: &str| {
        let mut screen = screen.clone();
        screen.lines[at.unwrap()].text = text.into();
        seen(&screen)
    };
    let all = [
        ("allow", "1"),
        ("session", "2"),
        ("always", "3"),
        ("deny", "4"),
    ];
    assert_eq!(kinds(&whole), all);
    for text in [
        "  1. No, cancel",
        "> 1. No, cancel",
        "  3. No, cancel",
        "  4. No, cancel",
        "  5. Yes",
    ] {
        let view = with(text);
        assert_eq!(view.ask.kind, "dialog", "{text}");
        assert_eq!(kinds(&view), [("cancel", "esc")], "{text}");
        // 改高也分不清
        assert!(!view.folded, "{text}");
    }
    // 空行、别的编号写法不影响
    for text in ["", "1. No, cancel", "    1. No, cancel"] {
        assert_eq!(kinds(&with(text)), all, "{text}");
    }
}

#[test]
fn 长改动只画了头二十行_照记录里等着的那一次认() {
    let (screen, whole) = sample("ask-create-long");
    assert!(!whole.ask.complete);
    let ask = seen(&screen).ask;
    let text = |to: usize| -> Vec<String> { (1..=to).map(|n| format!("+K{n}={n}")).collect() };
    let edit = |id: &str, path: &str, lines: Vec<String>| {
        let hunk = Hunk {
            old_start: 0,
            new_start: 1,
            lines,
        };
        let files = vec![FileEdit::new(path, EditOp::Add, vec![hunk])];
        let output = String::new();
        Item {
            id: id.into(),
            status: ItemStatus::Running,
            body: Body::Edit { files, output },
            ..Item::default()
        }
    };
    let home = r"C:\Users\me\work\.env";
    let found = |calls: &[Item]| recorded(&ask, calls);
    assert_eq!(found(&[edit("a", home, text(60))]).as_deref(), Some("a"));
    // 别的文件、内容对不上的、没画全的那几行都没有的不是
    for one in [
        edit("b", r"C:\Users\me\other\.env", text(60)),
        edit("c", home, text(19)),
        edit("d", home, vec!["-K1=1".into()]),
    ] {
        assert_eq!(found(&[one.clone()]), None, "{}", one.id);
        assert_eq!(
            found(&[one, edit("a", home, text(60))]).as_deref(),
            Some("a")
        );
    }
    // 两条都对得上：分不清
    let twice = [edit("a", home, text(60)), edit("e", home, text(61))];
    assert_eq!(found(&twice), None);
}

#[test]
fn 批准框里没见过的第二个_yes_不当成批准这一次_照原话显示() {
    let (mut screen, _) = sample("ask-create");
    let line = screen
        .lines
        .iter_mut()
        .find(|one| one.text.contains("2. No, "));
    line.unwrap().text = "  2. Yes, open the gates".into();
    let choices = json!(seen(&screen).ask.choices);
    let kinds = choices.as_array().unwrap().iter();
    let kinds: Vec<_> = kinds
        .map(|one| json!([one["kind"], one["label"]]))
        .collect();
    assert_eq!(
        json!(kinds),
        json!([
            ["allow", "Yes, allow creation"],
            ["other", "Yes, open the gates"]
        ])
    );
}

#[test]
fn 要人过目的计划_读得到全文的出成批准计划_读不到的只能关掉() {
    let (screen, _) = sample("panel-artifact");
    let names = Models::default().names();
    let body = vec!["# 计划".to_string(), "建一个文件".to_string()];
    let found = view(&screen, &names, |name| {
        Some(Document {
            file: format!("/brain/{name}"),
            body: body.clone(),
        })
    });
    assert_eq!(found.screen, ScreenKind::Ask);
    let ask = json!(found.ask);
    assert_eq!(ask["kind"], "plan");
    assert_eq!(ask["title"], "implementation_plan.md");
    assert_eq!(ask["body"], json!(body));
    let choices = ask["choices"].as_array().unwrap().iter();
    let choices: Vec<_> = choices
        .map(|one| json!([one["kind"], one["key"]]))
        .collect();
    assert_eq!(
        json!(choices),
        json!([["allow", "y"], ["deny", "n"], ["cancel", "esc"]])
    );
    assert_eq!(json!(seen(&screen).ask)["kind"], "dialog");
}

/// 排着好几句时，转圈的那行离输入框很远：还是在干活。马上交出去的键照最后一句后面写的，窄了折行也认得。
#[test]
fn 排着好几句_还在干活_认得马上交出去的键() {
    let (mut screen, _) = sample("busy-queued");
    let row = |text: &str| Line {
        text: text.into(),
        ..Line::default()
    };
    let at = (screen.lines.iter())
        .position(|line| line.text.starts_with("▸ "))
        .unwrap();
    let more = (1..8).map(|n| row(&format!("▸ 第 {n} 句")));
    screen.lines.splice(at..at, more);
    let found = seen(&screen);
    assert_eq!((found.busy, &found.push[..]), (Tri::Yes, "alt+m"));

    let at = (screen.lines.iter())
        .position(|line| line.text.contains("(alt+m"))
        .unwrap();
    let wrapped = ["▸ 最后一句 (alt+m to send", "  immediately)"].map(row);
    screen.lines.splice(at..=at, wrapped);
    assert_eq!(seen(&screen).push, "alt+m");
    // 按下去了，正在交
    screen.lines[at + 1] = row("  ⎿  Sending to agent...");
    let found = seen(&screen);
    assert_eq!((found.busy, &found.push[..]), (Tri::Yes, ""));
}

#[test]
fn 认不出的画面说认不出() {
    let lines = |texts: &[&str]| Screen {
        rev: 1,
        cols: 80,
        rows: 24,
        lines: texts
            .iter()
            .map(|text| Line {
                text: text.to_string(),
                ..Line::default()
            })
            .collect(),
        ..Screen::default()
    };
    assert_eq!(seen(&lines(&[])).screen, ScreenKind::Starting);
    let shell = lines(&["C:\\work>dir", " a.txt"]);
    assert_eq!(seen(&shell).screen, ScreenKind::Unknown);
    // 输入框下面多出来几行没见过的
    let (mut screen, _) = sample("idle");
    let rule = |line: &Line| !line.text.is_empty() && line.text.chars().all(|one| one == '─');
    let at = screen.lines.iter().rposition(rule).unwrap();
    let more = ["  一", "  二", "  三"].map(|text| Line {
        text: text.into(),
        ..Line::default()
    });
    screen.lines.splice(at + 1..at + 1, more);
    let found = seen(&screen);
    assert_eq!((found.screen, found.can_send), (ScreenKind::Unknown, false));
}

#[test]
fn 一轮是怎么停的_打断的_出错的只写在画面上() {
    let how = |name: &str| stopped(&sample(name).0).map(|how| how.text);
    assert_eq!(how("interrupted").as_deref(), Some(""));
    assert_eq!(how("interrupted-agents").as_deref(), Some(""));
    let text = how("error-network").unwrap();
    assert!(text.starts_with("agent executor error: "), "{text}");
    assert!(text.contains("cloudcode-pa.googleapis.com"), "{text}");
    assert!(text.ends_with(": Bad Gateway"), "{text}");
    assert_eq!(how("idle"), None);
}

/// 旁问（`/btw`）画在输入框上面。
#[test]
fn 旁问_给问题和答案在哪几行_收着的先展开_没露全的要改高() {
    let (screen, _) = sample("idle");
    let top = (screen.lines.iter())
        .rposition(|line| line.text.starts_with('>'))
        .unwrap()
        - 1;
    let with = |rows: &[&str]| {
        let mut screen = screen.clone();
        let rows = rows.iter().map(|text| Line {
            text: text.to_string(),
            ..Line::default()
        });
        screen.lines.splice(top - 1..top, rows);
        seen(&screen)
    };
    let from = top as u16 - 1;
    let head = [" ┃ /btw 刚才用的是", " ┃ 哪个函数？", " ┃"];
    let after = |rows: &[&'static str]| with(&[&head, rows].concat());
    let done = after(&[
        " ┃   用的是 bucket()。",
        " ┃",
        " ┃   没有别的。",
        " ┃ Enter/Esc to dismiss",
    ]);
    assert_eq!(done.screen, ScreenKind::Terminal);
    assert_eq!((done.can_send, done.leave.as_str()), (false, "esc"));
    let aside = done.aside.unwrap();
    assert_eq!(aside.ask, "刚才用的是 哪个函数？");
    assert_eq!((aside.rows, aside.left), (Some([from + 3, from + 5]), 5));
    assert!(!aside.busy && !aside.folded && aside.expand.is_empty());

    let busy = after(&[" ┃ Working... (Enter/Esc to cancel)"]);
    assert!(
        busy.aside
            .is_some_and(|aside| aside.busy && aside.rows.is_none())
    );
    let shut = after(&[
        " ┃   一",
        " ┃ ... (truncated) — Tab to expand · Enter/Esc to dismiss",
    ]);
    assert_eq!(shut.aside.unwrap().expand, "tab");
    let part = after(&[
        " ┃   一",
        " ┃ ↑/↓ to scroll (1-17 of 28) — Tab to collapse · Enter/Esc to dismiss",
    ]);
    assert!(part.aside.is_some_and(|aside| aside.folded));
    // 别的带竖线的不是
    assert!(with(&[" ┃ 引用一句"]).aside.is_none());
}
