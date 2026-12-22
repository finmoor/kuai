//! 生成插件库的目录（`kuai plugin index`）：照仓库里现在的文件，没提交的也算。
//!
//! 摘要要和装的人取到的一样，而工作区里的文件可能换过行尾（Windows 上的 `core.autocrlf`）。所以先照提交时
//! 的样子存进一个临时的仓库，再和装的时候一样写出来算。

use std::path::{Path, PathBuf};

use fr_core::library::{INDEX, Index, Item, PLUGINS};
use fr_core::tf;

use super::super::source::Staged;
use super::super::{installed, tree};
use super::{CHANGES, READ, TAKE, git, init, io, line, write_out};

/// `repo`（仓库里的哪个目录都行）的目录文件在哪，和该写的内容。
pub fn generate(repo: &Path) -> Result<(PathBuf, String), String> {
    let ask = |what: &[&str]| git(repo, READ, what, &[]).map(line);
    let top = PathBuf::from(ask(&["rev-parse", "--show-toplevel"])?);
    if !top.join(PLUGINS).is_dir() {
        return Err(tf!("找不到目录 {path}", path = PLUGINS));
    }
    let objects = ask(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "objects",
    ])?;
    let work = Staged::new(&std::env::temp_dir());
    let store = work.dir().join("git");
    init(&store)?;
    std::fs::write(
        store.join("objects/info/alternates"),
        format!("{}\n", objects.replace('\\', "/")),
    )
    .map_err(io)?;

    // 用仓库自己的换行规矩存，存到临时的仓库里：它的暂存区、对象都不动
    let index = work.dir().join("index");
    let env = [
        ("GIT_INDEX_FILE", index.as_path()),
        ("GIT_OBJECT_DIRECTORY", &store.join("objects")),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES", Path::new(&objects)),
    ];
    // 还没有提交的仓库读不出来：空的
    let _ = git(&top, TAKE, &["read-tree", "HEAD"], &env);
    git(&top, TAKE, &["add", "--all", "--", PLUGINS], &env)?;
    let prefix = format!("--prefix={PLUGINS}/");
    let tree = line(git(&top, TAKE, &["write-tree", &prefix], &env)?);

    let out = work.dir().join("out");
    write_out(&store, &tree, &out)?;
    let mut dirs: Vec<String> = (std::fs::read_dir(&out).map_err(io)?)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    dirs.sort();
    let plugins: Result<Vec<Item>, String> = (dirs.iter())
        .map(|name| item(&out.join(name), name).map_err(|err| format!("{PLUGINS}/{name}：{err}")))
        .collect();
    let index = Index { plugins: plugins? };
    let names = index.plugins.iter().map(|item| item.name.as_str());
    if let Some(name) = names
        .clone()
        .find(|name| names.clone().filter(|one| one == name).count() > 1)
    {
        return Err(tf!("有两个插件叫「{name}」", name = name));
    }
    let text = serde_json::to_string_pretty(&index).map_err(|err| err.to_string())?;
    // 逐段接上：Windows 上分隔符是一种
    let path = top.join(INDEX).components().collect();
    Ok((path, text + "\n"))
}

/// 一个插件写进目录的那一项。
fn item(dir: &Path, name: &str) -> Result<Item, String> {
    let manifest = installed::runnable(dir)?;
    let text = tree::read(dir, CHANGES, super::INTRO_MAX as u64)
        .map_err(|err| format!("{CHANGES}：{err}"))?;
    let releases = fr_core::library::changes(&text);
    let latest = releases.first().map(|one| (&one.version, &one.date));
    let Some((version, date)) = latest else {
        return Err(tf!("{file} 中没有版本", file = CHANGES));
    };
    if *version != manifest.version {
        return Err(tf!(
            "清单的版本是 {manifest}，{file} 最新的是 {latest}",
            manifest = manifest.version.as_str(),
            file = CHANGES,
            latest = version.as_str()
        ));
    }
    if manifest.about.is_empty() {
        return Err(tf!("清单未写明 {key}", key = "about"));
    }
    Ok(Item {
        path: format!("{PLUGINS}/{name}"),
        digest: tree::digest(dir, true)?,
        updated: date.clone(),
        ..manifest.listed()
    })
}
