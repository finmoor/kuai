//! 编进 kuaid 的压缩包：没装 Node.js、没装插件，直接就能看。

use super::*;

#[test]
fn 随_kuai_提供的压缩包_不用装就能看() {
    let Some(home) = Home::shipped() else { return };
    let long = "一行字\n".repeat(600_000);
    home.write("pack/src/long.txt", &long);
    home.write("pack/src/a.txt", "one\n");
    let packed = (Command::new("tar").args(["-czf", "pack.tar.gz", "pack"]))
        .current_dir(&home.dir)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&packed.stderr);
    assert!(packed.status.success(), "{said}");
    let file = |name: &str| home.dir.join(name).to_string_lossy().into_owned();
    let inside = format!("{}/pack/src", file("pack.tar.gz"));
    let names = home.kuai(&["fs", "list", &inside, "-q"]);
    assert_eq!(names, "a.txt\nlong.txt");
    // 比一次读的（4 MB）大：一段段读，拼起来和原来的一样
    let read = home.kuai(&["fs", "read", &format!("{inside}/long.txt")]);
    assert!(read == long.trim(), "读出来 {} 个字节", read.len());
    let err = home.fails(&["fs", "stat", &format!("{inside}/没有")]);
    assert!(err.contains("未找到"), "{err}");

    // 里面的文件也能预览，换了一份的看到新的
    let table = zip(&[("docs/表.csv", "a,b\n1,2\n"), ("../evil.txt", "x")]);
    std::fs::write(home.dir.join("a.zip"), table).unwrap();
    assert_eq!(home.kuai(&["fs", "list", &file("a.zip"), "-q"]), "docs");
    let shown = format!("{}/docs/表.csv", file("a.zip"));
    let shown = home.json(&["fs", "preview", &shown]);
    assert_eq!(shown["sheets"][0]["rows"][1], json!(["1", "2"]), "{shown}");
    std::fs::write(home.dir.join("a.zip"), zip(&[("new.txt", "12345")])).unwrap();
    assert_eq!(home.kuai(&["fs", "list", &file("a.zip"), "-q"]), "new.txt");
    let bad = home.write("bad.zip", "not a zip");
    let err = home.fails(&["fs", "list", &bad]);
    assert!(err.contains("文件已损坏"), "{err}");

    // 在插件列表里，能停用；停用了只是一个文件
    let listed = home.json(&["plugin", "show", "archive"]);
    assert_eq!(listed["plugin"]["builtin"], true, "{listed}");
    home.kuai(&["plugin", "disable", "archive"]);
    home.fails(&["fs", "list", &file("a.zip")]);
}
