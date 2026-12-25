//! 仓库里的插件（`plugins/`）：清单读得进、没有写错的键，各份 SDK 和源文件一样。

use std::path::{Path, PathBuf};

use fr_plugin::manifest::Manifest;

/// 官方插件在另一个仓库里，这里是子模块。
const OFFICIAL: &str = "official/plugins";

fn plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

/// 文件的内容，换行一律 `\n`（Windows 上检出来的是 CRLF）。
fn read(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    text.replace("\r\n", "\n")
}

/// `group` 下的各个插件目录：`builtin`，或者 [`OFFICIAL`]。
fn dirs(group: &str) -> Vec<PathBuf> {
    let dir = plugins().join(group);
    let all = std::fs::read_dir(&dir);
    let all = all.unwrap_or_else(|_| panic!("没有 {dir:?}：git submodule update --init"));
    let mut dirs: Vec<PathBuf> = all
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty());
    dirs
}

/// 编进 kuaid 的几个插件的清单：一个包里可以有几份。
fn shipped() -> Vec<PathBuf> {
    let mut all = Vec::new();
    for dir in dirs("builtin") {
        let files = std::fs::read_dir(&dir).unwrap();
        all.extend(files.map(|entry| entry.unwrap().path()).filter(|path| {
            path.extension().is_some_and(|ext| ext == "toml") && !path.ends_with("Cargo.toml")
        }));
    }
    all.sort();
    assert!(!all.is_empty());
    all
}

#[test]
fn 每份清单都读得进_没有写错的键() {
    let official = dirs(OFFICIAL).into_iter();
    let official = official.chain([plugins().join("sdk/template")]);
    let official = official.map(|dir| (dir.join("plugin.toml"), true));
    // 另装的由 kuaid 照 `run` 起（只声明的用不着起），编进来的没有
    for (file, runs) in official.chain(shipped().into_iter().map(|file| (file, false))) {
        let text = read(&file);
        let manifest = Manifest::parse(&text).unwrap_or_else(|err| panic!("{file:?}：{err}"));
        assert_eq!(Manifest::unread(&text), Vec::<String>::new(), "{file:?}");
        assert_eq!(manifest.runnable(), runs, "{file:?}");
    }
}

/// 它们编进了 kuaid，容易不知不觉用上内部的东西：仓库里的包只许依赖接口包和公共的库。
#[test]
fn 随_kuai_提供的几家只依赖接口包() {
    for dir in dirs("builtin") {
        let text = read(&dir.join("Cargo.toml"));
        let file: toml::Table = text.parse().unwrap();
        for part in [
            "dependencies",
            "dev-dependencies",
            "build-dependencies",
            "target",
        ] {
            let own = (file.get(part).and_then(|part| part.as_table()).into_iter())
                .flat_map(|part| part.keys())
                .filter(|name| Path::new("..").join(name).is_dir() || part == "target");
            let own: Vec<&String> = own.collect();
            let known = own
                .iter()
                .all(|name| *name == "fr-core" || *name == "fr-plugin");
            assert!(known, "{dir:?} 的 {part}：{own:?}");
        }
        assert!(!text.contains("path ="), "{dir:?} 直接依赖了仓库里的目录");
    }
}

/// 插件装上去是整个目录拷走，所以各带一份 SDK。改了 `plugins/sdk/` 里的，官方插件仓库里的跟着换：
///
/// ```text
/// cd plugins/official && node sync-sdk.js ../sdk
/// ```
#[test]
fn 各个插件里的_sdk_和源文件一样() {
    for dir in dirs(OFFICIAL) {
        let mut copies = 0;
        for name in ["kuai.js", "kuai.py", "jsonl.js"] {
            let copy = dir.join(name);
            if copy.is_file() {
                copies += usize::from(name != "jsonl.js");
                let source = plugins().join("sdk").join(name);
                assert!(
                    read(&copy) == read(&source),
                    "{copy:?} 和 {source:?} 不一样"
                );
            }
        }
        let manifest = Manifest::parse(&read(&dir.join("plugin.toml"))).unwrap();
        let wanted = usize::from(!manifest.run.is_empty());
        assert_eq!(copies, wanted, "{dir:?} 里要有一份 SDK");
    }
}

/// 从真的 Nushell 0.118 的屏幕上抄的：右边的日期和时间不当成敲的字。
#[test]
fn nushell_的提示符() {
    let text = read(&plugins().join(OFFICIAL).join("nushell/plugin.toml"));
    let offers = Manifest::parse(&text).unwrap().offers(|_| String::new());
    let hosted = fr_core::program::Hosted {
        offers,
        ..Default::default()
    };
    fr_core::program::hosted("", &hosted);
    for (line, dir, typed) in [
        (
            r"~\src\app> print 甲乙                              12/23/2026 12:54:00 AM",
            r"~\src\app",
            "print 甲乙",
        ),
        (
            "/srv/a b>                                     12/23/2026 01:02:03 PM",
            "/srv/a b",
            "",
        ),
        ("~> ls | where size > 1kb", "~", "ls | where size > 1kb"),
        (
            r"C:\work> echo 2026-01-02 10:00:00",
            r"C:\work",
            "echo 2026-01-02 10:00:00",
        ),
        ("~/app>    2026-01-02 23:00:00", "~/app", ""),
    ] {
        let found = fr_core::term_text::prompt_dir(line);
        assert_eq!(found.as_deref(), Some(dir), "{line}");
        let found = fr_core::term_text::prompt_rest(line).map(str::trim);
        assert_eq!(found, Some(typed), "{line}");
    }
    assert_eq!(fr_core::term_text::prompt_dir("a > b"), None);
}
