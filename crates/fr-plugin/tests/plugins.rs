//! 仓库里的插件（`plugins/`）：清单读得进、没有写错的键，各份 SDK 和源文件一样。

use std::path::{Path, PathBuf};

use fr_plugin::manifest::Manifest;

fn plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins")
}

/// 文件的内容，换行一律 `\n`（Windows 上检出来的是 CRLF）。
fn read(file: &Path) -> String {
    let text = std::fs::read_to_string(file).unwrap_or_else(|err| panic!("{file:?}：{err}"));
    text.replace("\r\n", "\n")
}

/// `group`（`builtin`、`extra`）下的各个插件目录。
fn dirs(group: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = (std::fs::read_dir(plugins().join(group)).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty());
    dirs
}

#[test]
fn 每份清单都读得进_没有写错的键() {
    let template = plugins().join("sdk/template");
    for dir in (dirs("builtin").into_iter().chain(dirs("extra"))).chain([template]) {
        let text = read(&dir.join("plugin.toml"));
        let manifest = Manifest::parse(&text).unwrap_or_else(|err| panic!("{dir:?}：{err}"));
        assert_eq!(Manifest::unread(&text), Vec::<String>::new(), "{dir:?}");
        // 另装的由 kuaid 照 `run` 起，编进来的没有
        assert_eq!(
            manifest.run.is_empty(),
            dir.starts_with(plugins().join("builtin"))
        );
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

/// 插件装上去是整个目录拷走，所以各带一份 SDK。改了 `plugins/sdk/kuai.js`、`kuai.py` 要拷到各个插件里：
///
/// ```text
/// for file in plugins/extra/*/kuai.*; do cp "plugins/sdk/${file##*/}" "$file"; done
/// ```
#[test]
fn 各个插件里的_sdk_和源文件一样() {
    for dir in dirs("extra") {
        let mut copies = 0;
        for name in ["kuai.js", "kuai.py"] {
            let copy = dir.join(name);
            if copy.is_file() {
                copies += 1;
                let source = plugins().join("sdk").join(name);
                assert!(
                    read(&copy) == read(&source),
                    "{copy:?} 和 {source:?} 不一样"
                );
            }
        }
        assert_eq!(copies, 1, "{dir:?} 里要有一份 SDK");
    }
}
