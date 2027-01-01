//! 随 Kuai 提供的提示词（`plugins/builtin/prompts`）：不用装，外挂的那份存下的接着用，各台主机共用。

use super::sync::reaches;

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
    let kept = stored(home);
    assert_eq!(
        (&kept["审查"]["used"], &kept["测试"]["used"]),
        (&json!(3), &json!(1))
    );
    assert_eq!(kept["测试"]["text"], "写测试 \\{{x}}");
    assert!(!home.dir.join(file).exists(), "搬走了");
}

/// 存着的提示词：名称 → 各格。
fn stored(home: &Home) -> Value {
    let text = std::fs::read_to_string(home.dir.join(".kuai/share.json")).unwrap_or_default();
    let all: Value = serde_json::from_str(&text).unwrap_or_default();
    let named = |one: &Value| Some((one["name"].as_str()?.to_string(), one.clone()));
    let all = all["prompts"].as_object().into_iter().flatten();
    Value::Object(all.filter_map(|(_, one)| named(one)).collect())
}

/// 两台各存着的凑成一份，一样的只有一条；在一台删了，另一台也没有了。
#[test]
fn 提示词各台共用() {
    let (Some(mut pc), Some(server)) = (Home::shipped(), Home::shipped()) else {
        return;
    };
    let file = ".kuai/plugin-data/prompts/prompts.json";
    let same = r#"{"id":"1","name":"审查","text":"审查改动"}"#;
    pc.write(file, &format!("[{same}]"));
    let more = r#"{"id":"2","name":"发版","text":"先跑测试","used":4}"#;
    server.write(file, &format!("[{same},{more}]"));
    server.kuai(&["daemon", "start"]);
    reaches(&mut pc, &[("server", &server)]);
    let view = |home: &Home| home.kuai(&["plugin", "view", "prompts/prompts"]);
    view(&server);
    pc.sees("那台存的", || {
        view(&pc).contains("先跑测试").then_some(())
    });
    let names = |home: &Home| {
        let kept = stored(home);
        kept.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };
    for home in [&pc, &server] {
        home.sees("两条", || (names(home) == ["发版", "审查"]).then_some(()));
        assert_eq!(view(home).matches("审查改动").count(), 1);
    }
}
