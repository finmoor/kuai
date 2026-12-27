//! 样本测试：`samples/<版本>/*.json` 是从真的 pi 录下来的一屏屏画面（去掉了本机的路径），连同当时认定的结果
//! （`view`）。另装的那份插件也拿它核对，只存在插件库里：在那边改，这里跟着变。

use std::path::PathBuf;

use agent_pi::view::{Turned, room_of, turned, view};
use fr_plugin::proto::{Line, Screen, ScreenKind, Tri, View};
use serde_json::{Value, json};

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../official/plugins/pi-agent/samples")
}

fn read(file: PathBuf) -> (Screen, View) {
    let text = std::fs::read_to_string(&file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    let sample: Value = serde_json::from_str(&text).unwrap();
    (
        serde_json::from_value(sample["screen"].clone()).unwrap(),
        serde_json::from_value(sample["view"].clone()).unwrap(),
    )
}

fn sample(name: &str) -> (Screen, View) {
    read(samples().join("1.2.0").join(format!("{name}.json")))
}

#[test]
fn 录下来的每一屏都认成原来的结果() {
    let mut wrong = Vec::new();
    let mut looked = 0;
    let versions = std::fs::read_dir(samples());
    let versions = versions.expect("没有样本：git submodule update --init");
    for version in versions.flatten() {
        for file in std::fs::read_dir(version.path()).unwrap().flatten() {
            let (screen, wanted) = read(file.path());
            let found = view(&screen);
            // 同一屏问两次答案一样（认画面是纯函数）
            assert_eq!(found, view(&screen));
            looked += 1;
            if found != wanted {
                let found = json!(found);
                wrong.push(format!("{:?}：现在认成 {found}", file.file_name()));
            }
        }
    }
    assert!(looked > 0, "没有样本");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn 人敲的字里有_cancel_不当成面板() {
    let (mut screen, wanted) = sample("draft");
    let row = (screen.lines.iter_mut()).find(|line| line.text == wanted.draft.text);
    row.unwrap().text = "press esc to cancel".into();
    let seen = view(&screen);
    assert_eq!(seen.screen, ScreenKind::Input);
    assert_eq!(seen.draft.text, "press esc to cancel");
}

fn lines(texts: impl IntoIterator<Item = String>) -> Vec<Line> {
    let line = |text| Line {
        text,
        ..Line::default()
    };
    texts.into_iter().map(line).collect()
}

/// 一屏：输入框里是 `rows` 几行，上下的横线照 `top`、`bottom` 写，最底下的状态行是 `status`。
struct Shot<'a> {
    top: &'a str,
    bottom: &'a str,
    rows: &'a [&'a str],
    status: &'a str,
    cols: usize,
}

const SHOT: Shot = Shot {
    top: "",
    bottom: "",
    rows: &[""],
    status: "↑40 ↓20 3.5%/200k (auto)   m1 • medium",
    cols: 60,
};

impl Shot<'_> {
    fn screen(&self) -> Screen {
        let rule = |words: &str| {
            let more = self.cols - words.chars().count();
            format!("{words}{}", "─".repeat(more))
        };
        let mut texts = vec![rule(self.top)];
        texts.extend(self.rows.iter().map(|row| row.to_string()));
        texts.extend([rule(self.bottom), "~/work/demo".into(), self.status.into()]);
        let blank = vec![String::new(); 40 - texts.len()];
        Screen {
            rev: 1,
            cols: self.cols as u16,
            rows: 40,
            alt: true,
            lines: lines(blank.into_iter().chain(texts)),
            ..Screen::default()
        }
    }

    fn view(&self) -> View {
        view(&self.screen())
    }

    fn draft(&self) -> Value {
        json!(self.view().draft)
    }
}

#[test]
fn 输入框放不下_窗口很窄_贴了长文字() {
    let rows = &["三", "四", "五"];
    let text = "三\n四\n五";
    let full = Shot { rows, ..SHOT };
    assert_eq!(
        full.draft(),
        json!({ "state": "text", "text": text, "lines": 3 })
    );
    let part = json!({ "state": "partial", "text": text });
    let top = "─── ↑ 2 more ";
    assert_eq!(Shot { rows, top, ..SHOT }.draft(), part);
    let bottom = "─── ↓ 1 more ";
    assert_eq!(
        Shot {
            rows,
            bottom,
            ..SHOT
        }
        .draft(),
        part
    );
    let pasted = |text: &str| {
        let rows = &[text];
        Shot { rows, ..SHOT }.draft()
    };
    assert_eq!(
        pasted("[paste #1 +90 lines]"),
        json!({ "state": "folded", "lines": 90 })
    );
    assert_eq!(
        pasted("[paste #2 1234 chars]"),
        json!({ "state": "folded", "chars": 1234 })
    );
    // 干活时，字也可能滚出去
    let top = "── ⠋ Working ─────── ↑ 2 more ";
    let busy = Shot { rows, top, ..SHOT }.view();
    assert_eq!(
        (busy.busy, json!(busy.progress)),
        (Tri::Yes, json!({ "why": "work" }))
    );
    assert_eq!(json!(busy.draft)["state"], "partial");
    // 窄得只剩转圈
    let narrow = Shot {
        cols: 12,
        top: "───⠙",
        status: "m1 • low",
        ..SHOT
    };
    assert_eq!(narrow.view().busy, Tri::Yes);
    // 比输入框最高的还高：不是输入框
    let rows = &["话"; 20];
    assert_eq!(Shot { rows, ..SHOT }.view().screen, ScreenKind::Unknown);
}

#[test]
fn 有话排着_按_esc_退回输入框_框里有字的不做() {
    let queue = [
        " Steering: 看看登录",
        " ↳ Alt+Q to edit all queued messages",
        "",
    ];
    let push = |shot: &Shot, above: [&str; 3]| {
        let mut screen = shot.screen();
        let at = screen
            .lines
            .iter()
            .position(|line| line.text.starts_with('─'));
        let at = at.unwrap();
        screen
            .lines
            .splice(at - 3..at, lines(above.map(str::to_string)));
        view(&screen).push
    };
    let top = "── ⠋ Working ─";
    let busy = Shot { top, ..SHOT };
    assert_eq!(push(&busy, queue), "esc");
    let rows = &["敲了一半"];
    assert_eq!(push(&Shot { rows, top, ..SHOT }, queue), "");
    assert_eq!(push(&busy, [""; 3]), "");
    assert_eq!(push(&SHOT, queue), "");
}

#[test]
fn 等着重试_压缩时的进度_上下文一共多大() {
    let busy = |top: &str| json!(Shot { top, ..SHOT }.view().progress);
    assert_eq!(
        busy("── ⠙ Retrying (2/3) in 4s... (escape to cancel) "),
        json!({ "why": "work", "what": "Retrying (2/3)…" })
    );
    assert_eq!(
        busy("── ⠙ Auto-compacting... (escape to cancel) "),
        json!({ "why": "compact" })
    );
    let room = |status: &str| room_of(&Shot { status, ..SHOT }.screen());
    assert_eq!(room("↑40 ↓20 3.5%/200k (auto)  m1 • low"), 200_000);
    assert_eq!(room("?/1.0M (auto)  m1 • low"), 1_000_000);
    assert_eq!(room("~/work  m1 • low"), 0);
}

#[test]
fn 在程序里换了对话的记号() {
    let mark = |name: &str| {
        let (screen, _) = sample(name);
        let found = turned(&screen, &view(&screen));
        found.map(|(kind, above)| (kind, above.iter().map(|row| row.to_string()).collect()))
    };
    let (kind, above): (_, Vec<String>) = mark("idle-resumed").unwrap();
    assert_eq!(kind, Turned::Resumed);
    assert!(
        above
            .iter()
            .any(|row| row == " reply with the single word: beta")
    );
    assert_eq!(mark("idle-new-session").unwrap().0, Turned::Fresh);
    assert_eq!(mark("idle-fresh"), None);
}
