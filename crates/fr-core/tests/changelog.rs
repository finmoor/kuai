//! 中英两份更新记录逐条对应：版本、小标题、条数、先后都一样，安卓的在同一个位置。发版时照第几条取中文的
//! （`tools/release-notes.ps1`）。

use std::path::Path;

/// 一版一节：标题，和里面的各行（条目、小标题）。
fn versions(file: &str) -> Vec<(String, Vec<String>)> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(file);
    let text = std::fs::read_to_string(path).unwrap();
    let mut all: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            all.push((title.replace("未发布", "Unreleased"), Vec::new()));
        } else if line.starts_with("- ") || line.starts_with("### ") {
            all.last_mut().unwrap().1.push(line.into());
        }
    }
    all
}

#[test]
fn 中英两份更新记录逐条对应() {
    let (english, chinese) = (versions("CHANGELOG.md"), versions("CHANGELOG.zh-CN.md"));
    let titles = |all: &[(String, Vec<String>)]| -> Vec<String> {
        all.iter().map(|(title, _)| title.clone()).collect()
    };
    assert_eq!(titles(&english), titles(&chinese));
    for ((title, english), (_, chinese)) in english.iter().zip(&chinese) {
        assert_eq!(english.len(), chinese.len(), "{title} 的条数不一样");
        for (english, chinese) in english.iter().zip(chinese) {
            let pair = format!("{title}\n{english}\n{chinese}");
            assert_eq!(
                english.starts_with("### "),
                chinese.starts_with("### "),
                "{pair}"
            );
            let android = english.starts_with("- Android: ");
            assert_eq!(android, chinese.starts_with("- 安卓："), "{pair}");
        }
    }
}
