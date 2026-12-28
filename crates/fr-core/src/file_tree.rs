//! 文件清单的排法：平铺，或者按目录排成树（电脑版、网页共用）。
//!
//! 树形里一串只有一个子目录、自己没有文件的目录并成一行（`crates/fr-app/src/repo`），
//! 目录行右边是里面的文件数；同一层里目录在前、文件在后，都不分大小写按名字排。

use std::collections::{BTreeMap, HashMap};

/// 清单里的一行。
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Row {
    Dir {
        /// 从仓库根到这个目录的完整路径：收起、展开按它记
        path: String,
        /// 显示的字：并成一行的几层目录用 `/` 接着
        label: String,
        depth: usize,
        /// 里面（含子目录）有几个文件
        files: usize,
        open: bool,
    },
    File {
        /// 调用的人给的下标（文件在它那份清单里的位置）
        index: usize,
        depth: usize,
    },
}

#[derive(Default)]
struct Node<'a> {
    dirs: BTreeMap<(String, &'a str), Node<'a>>,
    files: Vec<(&'a str, usize)>,
}

impl Node<'_> {
    fn count(&self) -> usize {
        self.files.len() + self.dirs.values().map(Node::count).sum::<usize>()
    }
}

/// 把文件排成要显示的行。`files` 是（路径，下标）；`tree` 为假时原样平铺。
/// `folded` 说哪些目录（按完整路径）收着，收着的不往下列。
pub fn rows(files: &[(&str, usize)], tree: bool, folded: &dyn Fn(&str) -> bool) -> Vec<Row> {
    if !tree {
        let flat = files.iter();
        return flat
            .map(|(_, index)| Row::File {
                index: *index,
                depth: 0,
            })
            .collect();
    }
    let mut root = Node::default();
    for (path, index) in files {
        let mut node = &mut root;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_some() {
                node = node.dirs.entry((part.to_lowercase(), part)).or_default();
            } else {
                node.files.push((part, *index));
            }
        }
    }
    fn walk(
        node: &Node,
        prefix: &str,
        depth: usize,
        folded: &dyn Fn(&str) -> bool,
        out: &mut Vec<Row>,
    ) {
        for ((_, name), child) in &node.dirs {
            // 一串只有一个子目录的并成一行
            let (mut label, mut child) = (name.to_string(), child);
            while child.files.is_empty() && child.dirs.len() == 1 {
                let Some(((_, next), only)) = child.dirs.iter().next() else {
                    break;
                };
                label.push('/');
                label.push_str(next);
                child = only;
            }
            let path = match prefix.is_empty() {
                true => label.clone(),
                false => format!("{prefix}/{label}"),
            };
            let open = !folded(&path);
            out.push(Row::Dir {
                path: path.clone(),
                label,
                depth,
                files: child.count(),
                open,
            });
            if open {
                walk(child, &path, depth + 1, folded, out);
            }
        }
        let mut files = node.files.clone();
        files.sort_by_key(|(name, _)| name.to_lowercase());
        for (_, index) in files {
            out.push(Row::File { index, depth });
        }
    }
    let mut out = Vec::new();
    walk(&root, "", 0, folded, &mut out);
    out
}

/// 一个目录里（含子目录）的改动合起来。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sum {
    pub added: usize,
    pub removed: usize,
    /// 都是同一种改动时是它的字母
    pub kind: Option<char>,
}

/// 每个目录的改动合起来，按目录的完整路径（和 [`Row::Dir`] 的 `path` 一样写法）记。`files` 是
/// （路径，增加几行，删除几行，改动的字母）。
pub fn sums<'a>(
    files: impl IntoIterator<Item = (&'a str, usize, usize, char)>,
) -> HashMap<&'a str, Sum> {
    let mut out: HashMap<&str, Sum> = HashMap::new();
    for (path, added, removed, kind) in files {
        for (at, _) in path.match_indices('/') {
            let sum = out.entry(&path[..at]).or_insert(Sum {
                kind: Some(kind),
                ..Sum::default()
            });
            sum.added += added;
            sum.removed += removed;
            if sum.kind != Some(kind) {
                sum.kind = None;
            }
        }
    }
    out
}

/// 路径里有没有过滤框里的字（不分大小写；`needle` 要先转成小写）。
pub fn matches(path: &str, needle: &str) -> bool {
    needle.is_empty() || path.to_lowercase().contains(needle)
}

/// 路径拆成目录和文件名：平铺时目录写淡一些。
pub fn split_name(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => ("", path),
    }
}

/// 路径在不在这个目录里面。
pub fn within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::{Row, Sum, matches, rows, split_name, sums, within};

    /// 把清单画成缩进的文字，好比对。
    fn draw(paths: &[&str], tree: bool, folded: &[&str]) -> Vec<String> {
        let files: Vec<(&str, usize)> = paths.iter().enumerate().map(|(i, p)| (*p, i)).collect();
        rows(&files, tree, &|path| folded.contains(&path))
            .into_iter()
            .map(|row| match row {
                Row::Dir {
                    label,
                    depth,
                    files,
                    open,
                    ..
                } => format!(
                    "{}{} {label}/ ({files})",
                    "  ".repeat(depth),
                    if open { "v" } else { ">" }
                ),
                Row::File { index, depth } => {
                    format!("{}{}", "  ".repeat(depth), split_name(paths[index]).1)
                }
            })
            .collect()
    }

    const PATHS: [&str; 8] = [
        "crates/fr-app/assets/compare-empty.png",
        "crates/fr-app/src/repo/compare.rs",
        "crates/fr-app/src/repo/menus.rs",
        "crates/fr-app/src/repo/mod.rs",
        "crates/fr-core/src/diff.rs",
        "crates/fr-core/src/protocol.rs",
        "docs/架构.md",
        "README.md",
    ];

    #[test]
    fn 名字开头一样的目录不算在里面() {
        assert!(within("src/repo/mod.rs", "src/repo"));
        assert!(!within("src/repo2/mod.rs", "src/repo"));
        assert!(!within("src/repo", "src/repo"));
    }

    #[test]
    fn 按目录排成树_只有一个子目录的并成一行() {
        assert_eq!(
            draw(&PATHS, true, &[]),
            [
                "v crates/ (6)",
                "  v fr-app/ (4)",
                "    v assets/ (1)",
                "      compare-empty.png",
                "    v src/repo/ (3)",
                "      compare.rs",
                "      menus.rs",
                "      mod.rs",
                "  v fr-core/src/ (2)",
                "    diff.rs",
                "    protocol.rs",
                "v docs/ (1)",
                "  架构.md",
                // 同一层里目录在前、文件在后
                "README.md",
            ]
        );
        // 只有一条路的：从最上面一层就并起来
        assert_eq!(draw(&["a/b/c/x.rs"], true, &[]), ["v a/b/c/ (1)", "  x.rs"]);
        assert!(draw(&[], true, &[]).is_empty());
    }

    #[test]
    fn 目录里的改动合起来_都是同一种时有字母() {
        let got = sums([
            ("a/b/x.rs", 0, 10, 'D'),
            ("a/b/y.rs", 0, 5, 'D'),
            ("a/z.rs", 3, 1, 'M'),
            ("README.md", 1, 0, 'M'),
        ]);
        let sum = |added, removed, kind| Sum {
            added,
            removed,
            kind,
        };
        assert_eq!(got.len(), 2);
        assert_eq!(got["a/b"], sum(0, 15, Some('D')));
        assert_eq!(got["a"], sum(3, 16, None));
    }

    #[test]
    fn 收起的目录不往下列() {
        assert_eq!(
            draw(&PATHS, true, &["crates/fr-app", "docs"]),
            [
                "v crates/ (6)",
                "  > fr-app/ (4)",
                "  v fr-core/src/ (2)",
                "    diff.rs",
                "    protocol.rs",
                "> docs/ (1)",
                "README.md",
            ]
        );
        // 并成一行的目录按最里面一层的完整路径记
        assert_eq!(
            draw(&PATHS, true, &["crates/fr-core/src"])[8],
            "  > fr-core/src/ (2)"
        );
    }

    #[test]
    fn 平铺时照原来的顺序() {
        let flat = draw(&PATHS, false, &["crates"]);
        assert_eq!(flat.len(), PATHS.len());
        assert_eq!(flat[0], "compare-empty.png");
        assert_eq!(flat[7], "README.md");
    }

    #[test]
    fn 不分大小写_过滤和拆路径() {
        assert_eq!(
            draw(&["b/x", "A/y", "a/z", "Z", "c"], true, &[]),
            [
                "v A/ (1)", "  y", "v a/ (1)", "  z", "v b/ (1)", "  x", "c", "Z"
            ]
        );
        assert!(matches("crates/fr-core/src/Diff.rs", "diff"));
        assert!(matches("x", ""));
        assert!(!matches("src/a.rs", "diff"));
        assert_eq!(split_name("src/repo/mod.rs"), ("src/repo/", "mod.rs"));
        assert_eq!(split_name("README.md"), ("", "README.md"));
    }
}
