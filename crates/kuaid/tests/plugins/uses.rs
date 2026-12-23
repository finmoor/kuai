//! 清单里声明用到什么（`[uses]`）：启用前给人看，查得出没声明的、主机上没有的。

use super::*;

/// 没声明的写成 `uses` 空着；代码里连一个地址、运行 ssh。
fn plugin(home: &Home, name: &str, uses: &str) -> String {
    let head = format!(
        "protocol = 4\nname = \"{name}\"\nversion = \"0.1.0\"\nrun = [\"node\", \"main.js\"]\n"
    );
    let command = "[[command]]\nid = \"go\"\nname = \"走\"\nwhere = [\"app\"]\n";
    home.write(
        &format!("{name}/plugin.toml"),
        &format!("{head}{uses}\n{command}"),
    );
    home.write(
        &format!("{name}/main.js"),
        r#"
const { run, serve } = require("./kuai.js");
serve({
  async "command.run"() {
    await fetch("https://api.example.com/x");
    return { message: (await run("ssh", ["-V"])).stderr };
  },
});
"#,
    );
    let dir = home.dir.join(name);
    std::fs::copy(repo("plugins/sdk/kuai.js"), dir.join("kuai.js")).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn 声明会用到什么_启用前看得到_没有的程序写明() {
    let Some(home) = Home::new() else { return };
    let uses = "[uses]\nnet = [\"api.example.com\"]\nrun = [\"git\", \"no-such-tool\", \"ssh\"]\n\
                files = [\"~/.ssh/config\"]\nenv = [\"TOOL_TOKEN\"]\n";
    let said = "作者声明会用到：连接 api.example.com；运行 git、no-such-tool、ssh；读写 ~/.ssh/config；\
                读取环境变量 TOOL_TOKEN。未声明的不会被阻止。";
    let tool = plugin(&home, "tool", uses);
    home.kuai(&["plugin", "add", &tool]);

    // 没人确认的不启用，但看得到会怎样
    let asked = home.fails(&["plugin", "enable", "tool"]);
    for part in [said, "· 未找到 no-such-tool。", "需要确认"] {
        assert!(asked.contains(part), "缺「{part}」：{asked}");
    }
    let listed = home.json(&["plugin", "list"]);
    let one = listed["plugins"].as_array().unwrap().last().unwrap();
    assert_eq!(one["state"], "unconfirmed");
    assert_eq!(one["uses"]["net"], json!(["api.example.com"]));
    assert_eq!(one["missing"], json!(["no-such-tool"]));
    let shown = home.kuai(&["plugin", "show", "tool"]);
    assert!(
        shown.contains(said) && shown.contains("未找到 no-such-tool"),
        "{shown}"
    );
    // 没找到的不挡着启用
    home.kuai(&["plugin", "enable", "tool", "--yes"]);

    // 检查：都声明了的只提没找到的；没声明的各样提醒一句，不算错
    let checked = home.kuai(&["plugin", "check", &tool]);
    assert!(checked.contains("未找到 no-such-tool"), "{checked}");
    assert!(!checked.contains("未声明"), "{checked}");
    let plain = plugin(&home, "plain", "");
    let checked = home.json(&["plugin", "check", &plain]);
    assert_eq!(checked["ok"], true);
    assert_eq!(
        checked["undeclared"],
        json!([
            "清单未声明会用到什么（[uses]）",
            "[uses] 的 net 中未声明：api.example.com",
            "[uses] 的 run 中未声明：ssh"
        ])
    );
    home.kuai(&["plugin", "add", &plain]);
    let shown = home.kuai(&["plugin", "show", "plain"]);
    assert!(shown.contains("作者未声明会用到"), "{shown}");

    // 写错的
    let typo = plugin(&home, "typo", "[uses]\nnets = [\"a.b\"]\n");
    let failed = home.fails(&["plugin", "check", &typo]);
    assert!(failed.contains("uses.nets"), "{failed}");
    let wrong = plugin(&home, "wrong", "[uses]\nnet = \"a.b\"\n");
    home.fails(&["plugin", "add", &wrong]);

    // 照模板生成的什么都不用
    let new = home.dir.join("fresh").to_string_lossy().into_owned();
    home.kuai(&["plugin", "new", &new]);
    assert_eq!(
        home.json(&["plugin", "check", &new])["undeclared"],
        json!([])
    );
    home.kuai(&["plugin", "add", &new]);
    let shown = home.kuai(&["plugin", "show", "fresh"]);
    assert!(shown.contains("作者声明不连接网络"), "{shown}");
}
