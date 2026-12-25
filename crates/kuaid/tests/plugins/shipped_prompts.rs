//! 随 Kuai 提供的提示词（`plugins/builtin/prompts`）：不用装，外挂的那份存下的接着用。

use super::*;

#[test]
fn 随_kuai_提供的_提示词_接着用外挂那份存的() {
    let Some(home) = Home::shipped() else { return };
    let kept = r#"[{"id":"a-1","name":"审查","text":"审查 {{目录=src}}\n只看改动","used":2}]"#;
    let file = ".kuai/plugin-data/prompts/prompts.json";
    home.write(file, kept);
    let pi = Pi::at(home);
    let home = &pi.home;
    let term = pi.open("prompts", json!({}));
    let on = |command: &'static str| ["plugin", "run", command, "--session", &term];
    let insert = [
        &on("prompts/insert")[..],
        &["--input", "审", "--answer", "v0=web"],
    ]
    .concat();
    assert_eq!(home.kuai(&insert), "审查 web\n只看改动");
    // 要人填的：写明填什么，不写是哪个插件
    let asked = home.fails(&[&on("prompts/insert")[..], &["--input", "审"]].concat());
    assert!(asked.contains("审查") && !asked.contains("插件"), "{asked}");

    let said = "写测试 {{x}}";
    pi.send(&term, said);
    pi.said(&term, &format!("收到：{said}"));
    let items = pi.items(&term);
    let item = items.iter().rfind(|item| item["kind"] == "user").unwrap();
    let id = item["id"].as_str().unwrap();
    // 消息里的 `{{` 照原样，不是要填的
    let save = [
        &on("prompts/save")[..],
        &["--message", id, "--answer", "name=测试"],
    ]
    .concat();
    assert_eq!(home.kuai(&save), "已存为提示词");
    let insert = [&on("prompts/insert")[..], &["--input", "测试"]].concat();
    assert_eq!(home.kuai(&insert), said);

    let shown = home.kuai(&["plugin", "view", "prompts/prompts"]);
    let at = |name: &str| {
        shown
            .find(name)
            .unwrap_or_else(|| panic!("没有 {name}：{shown}"))
    };
    assert!(at("审查") < at("测试"), "{shown}");
    let text = std::fs::read_to_string(home.dir.join(file)).unwrap();
    let text: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (&text[0]["id"], &text[0]["used"]),
        (&json!("a-1"), &json!(3))
    );
    assert_eq!(text[1]["text"], "写测试 \\{{x}}");
}
