//! 样本测试：`samples/<版本>/*.json` 是从真的 agy 录下来的一屏屏画面（去掉了本机的路径和账号的数字），连同当时认定
//! 的结果（`view`）。另装的那份插件也拿它核对，只存在插件库里：在那边改，这里跟着变。

use std::path::PathBuf;

use agent_agy::models::Models;
use agent_agy::view::{Document, stopped, view};
use fr_plugin::proto::{Line, Presence, Screen, ScreenKind, View};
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

#[test]
fn 批准框的上边滚出去了_先要滚出去的几行_补上以后和原来的是同一个提问() {
    let (screen, whole) = sample("ask-command");
    let title = screen.lines.iter().position(|line| line.text == "Command");
    let title = title.unwrap();
    // 标题、横线滚出去了；命令也滚出去了；只剩选项
    for cut in [title + 2, title + 5, title + 7] {
        let small = Screen {
            lines: screen.lines[cut..].to_vec(),
            ..screen.clone()
        };
        let part = seen(&small);
        assert_eq!(part.screen, ScreenKind::Ask, "滚出去 {cut} 行");
        assert!(part.above > 0, "滚出去 {cut} 行");
        let ask = part.ask;
        assert_eq!((ask.state, &*ask.mark), (Presence::Unknown, ""));
        let back = seen(&Screen {
            over: screen.lines[..cut].to_vec(),
            ..small
        });
        assert_eq!(
            (back.ask, back.above),
            (whole.ask.clone(), 0),
            "补上 {cut} 行"
        );
    }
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
