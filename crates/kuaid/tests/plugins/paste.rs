//! 往终端里粘贴几行字：收不到粘贴标记的程序（Windows 上的 Codex）收到的也是原样的几行。替身照它的办法读按键，见
//! kuaid 的 `native::fake::burst`。

use super::*;

/// 屏幕上（含滚走的）写着 `mark` 的几行，后面跟的话。
fn said(home: &Home, term: &str, mark: &str) -> Vec<String> {
    let args = ["session", "capture", term, "--area", "all"];
    let text = home.kuai(&[&args[..], &["--join-wrapped"]].concat());
    (text
        .lines()
        .filter_map(|line| line.trim().strip_prefix(mark)))
    .filter_map(|line| serde_json::from_str(line.trim()).ok())
    .collect()
}

/// 照客户端那样把 `bytes` 写进终端。这个接口不回话：看到 `done` 就行。
fn input(home: &Home, term: &str, bytes: &str, done: impl Fn() -> bool) {
    let file = home.dir.join("typed.bin");
    std::fs::write(&file, bytes).unwrap();
    let ask = json!({ "term": term }).to_string();
    let mut child = (home.command())
        .args(["api", "term.input", &ask, "--input"])
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    home.wait("写进去", || done().then_some(()));
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn 几行的话_不丢换行_不提前发送() {
    let Some(mut home) = Home::new() else { return };
    let exe = stand_in(&mut home, "codex").with_extension("exe");
    let exe = exe.to_string_lossy();
    let args = [
        "session",
        "new",
        "-q",
        "--shell",
        "cmd",
        "--",
        &exe,
        "fake-burst",
    ];
    let term = home.kuai(&args);
    home.wait("替身起来", || said(&home, &term, "框").pop());

    let texts = [
        "普通第一行\n普通第二行\n普通第三行",
        "好\n的\n\n嗯",
        "ascii one\nascii two",
        "第一行 有空格\n第二行",
        "一句话",
        "?为什么\n第二行",
    ];
    for text in texts {
        home.kuai(&["session", "send", &term, text, "--enter"]);
    }
    let all = home.wait("都发出去", || {
        let all = said(&home, &term, "发出");
        (all.len() >= texts.len()).then_some(all)
    });
    assert_eq!(all, texts);

    // 各端的终端里粘贴的：换行有写成回车的，也有写成换行符的
    for line in ["\r", "\n", "\r\n"] {
        let text = ["好", "的", "嗯"].join(line);
        let shown = || said(&home, &term, "框").pop();
        input(&home, &term, &format!("\x1b[200~{text}\x1b[201~"), || {
            shown().as_deref() == Some("好\n的\n嗯")
        });
        home.kuai(&["session", "keys", &term, "Ctrl+U"]);
        home.wait("清空", || (shown().as_deref() == Some("")).then_some(()));
    }
    assert_eq!(
        said(&home, &term, "发出").len(),
        texts.len(),
        "都没有发出去"
    );
}
