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
    for dir in dirs("builtin").into_iter().chain(dirs("extra")) {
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

/// 插件装上去是整个目录拷走，所以各带一份 SDK。改了 `plugins/sdk/kuai.js` 要拷到各个插件里：
///
/// ```text
/// for dir in plugins/extra/*/; do cp plugins/sdk/kuai.js "$dir"; done
/// ```
#[test]
fn 各个插件里的_sdk_和源文件一样() {
    let source = read(&plugins().join("sdk/kuai.js"));
    for copy in dirs("extra").iter().map(|dir| dir.join("kuai.js")) {
        // 两个示例还没换成它
        if !copy.is_file() {
            continue;
        }
        assert!(
            read(&copy) == source,
            "{copy:?} 和 plugins/sdk/kuai.js 不一样"
        );
    }
}
