//! 插件读写项目记忆（`host.memory.*`）：要 `[grant] memory`，只看得到开着的项目。

use super::*;

#[test]
fn 把消息记到项目记忆_写明是哪个插件_没开的记不了() {
    let Some(pi) = Pi::new() else { return };
    let home = &pi.home;
    git(Path::new(&pi.code), &["init", "-q"]);
    home.add("remember");
    let term = pi.open("记", json!({}));
    let cwd = home.json(&["session", "show", &term])["cwd"].clone();
    let dir = ["--dir", cwd.as_str().unwrap()];
    let run = ["plugin", "run", "remember/remember", "--session", &term];
    let say = [&run[..], &["--input", "发版前先跑 Linux 测试", "--answer"]].concat();
    let save = |about: &str| home.run(&[&say[..], &[about]].concat());

    let (ok, _, err) = save("about=发版前测试");
    assert!(!ok && err.contains("此项目未使用记忆"), "{err}");
    home.kuai(&[&["memory", "on"][..], &dir].concat());
    let (ok, out, err) = save("about=Release tests");
    assert!(ok && out == "已记到项目记忆", "{out}\n{err}");
    // 同名的换一个名字，不盖掉
    assert!(save("about=Release tests").0);
    let listed = home.json(&[&["memory", "list"][..], &dir].concat());
    let mut names: Vec<&str> = (listed["items"].as_array().unwrap().iter())
        .map(|row| row["name"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["release-tests", "release-tests-2"]);
    let read = home.json(&[&["memory", "read", "release-tests"][..], &dir].concat());
    let note = &read["note"];
    assert_eq!(
        (&note["by"], &note["kind"], &note["quote"]),
        (
            &json!("remember"),
            &json!("feedback"),
            &json!("发版前先跑 Linux 测试")
        )
    );
}
