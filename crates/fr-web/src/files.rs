//! 文件页：怎么打开一个文件、内容的编码和换行、名字的规矩、过滤、目录树上的改动标记。规矩和电脑版
//! 同一份（`fr_core::textfile`）；列目录、读写文件由界面去调 `fs.*`。

use std::collections::{BTreeMap, BTreeSet};

use fr_core::status::{Kind, Status};
use fr_core::textfile::{self, Class, Encoding};
use serde::Serialize;

/// 一个文件在文件页里怎么打开。
#[derive(Debug, Serialize, PartialEq)]
pub struct Opening {
    /// `text` 进编辑器、`image` 直接显示、`opaque` 不在这里显示
    pub kind: &'static str,
    /// 图片的类型名（`image/png`）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime: Option<&'static str>,
    /// 不显示的是哪一类（「PDF 文档」）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<&'static str>,
    /// 这么大以内才打开（文本、图片各自的上限）
    pub limit: u64,
    /// 是 Markdown：可以看预览（同电脑版 `open_with::is_markdown`）
    pub markdown: bool,
    /// 网页、SVG：可以在浏览器中打开（同电脑版 `open_with::is_web`）
    pub web: bool,
    /// 是 PDF（照扩展名）：读出来再照内容认一次（`is_pdf`）
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub pdf: bool,
    /// 状态条上的语言名（同电脑版 `textfile::language`）
    pub lang: &'static str,
    /// 默认自动换行：文档、纯文本换，代码不换（同电脑版 `files::wraps`）
    pub wrap: bool,
}

pub fn opening(path: &str) -> Opening {
    let ext = textfile::extension(path);
    let markdown = matches!(ext.as_str(), "md" | "markdown");
    let web = matches!(ext.as_str(), "html" | "htm" | "xhtml" | "svg");
    let (id, lang) = textfile::language(path);
    let wrap = matches!(id, "markdown" | "text");
    match textfile::classify(path) {
        Class::Text => Opening {
            kind: "text",
            mime: None,
            label: None,
            limit: textfile::TEXT_LIMIT,
            markdown,
            web,
            pdf: false,
            lang,
            wrap,
        },
        Class::Image(image) => Opening {
            kind: "image",
            mime: Some(image.mime()),
            label: None,
            limit: textfile::IMAGE_LIMIT,
            markdown: false,
            web,
            pdf: false,
            lang,
            wrap,
        },
        Class::Opaque(label) => Opening {
            kind: "opaque",
            mime: None,
            label: Some(label),
            limit: 0,
            markdown: false,
            web,
            pdf: textfile::is_pdf(path),
            lang,
            wrap,
        },
    }
}

/// 一份预览里各端要一样的：状态条上写的，各张表的列、没给全的说明（字都在核心里写）。
#[derive(Debug, Default, Serialize)]
pub struct PreviewLayout {
    pub note: String,
    pub sheets: Vec<SheetLayout>,
}

#[derive(Debug, Default, Serialize)]
pub struct SheetLayout {
    pub note: String,
    /// 表尾那一行；给全了是空的
    pub tail: String,
    /// 要画几行：比 `rows` 多的是只有底色、合并进来的（[`fr_core::preview::Sheet::size`]）
    pub rows: usize,
    pub columns: Vec<fr_core::preview::Column>,
}

/// 两版预览比出来的（`fs.preview.diff`）里由核心写的字、位置。
#[derive(Debug, Default, Serialize)]
pub struct ComparedLayout {
    pub sheets: Vec<SheetDiffLayout>,
    /// 只有一版能看的，照看文件的画
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only: Option<PreviewLayout>,
    /// 转出来的文字比的（不是表格）：拆成各行的补丁
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<crate::git_diff::DiffView>,
}

#[derive(Debug, Default, Serialize)]
pub struct SheetDiffLayout {
    /// 改了多少；没有改动的是空的
    pub summary: String,
    pub count: u32,
    /// 每一处改动：第几行、第几列（整行的没有）
    pub spots: Vec<(usize, Option<usize>)>,
    /// 「仅改动」时画哪几段
    pub bands: Vec<fr_core::preview_diff::Band>,
    pub columns: Vec<fr_core::preview_diff::DiffColumn>,
    /// 没给、没比的
    pub note: String,
}

pub fn compared_layout(compared: &str) -> ComparedLayout {
    let compared: fr_core::preview_diff::Compared =
        serde_json::from_str(compared).unwrap_or_default();
    ComparedLayout {
        sheets: (compared.sheets.iter())
            .map(|sheet| SheetDiffLayout {
                summary: sheet.summary(),
                count: sheet.count(),
                spots: sheet.spots(),
                bands: sheet.bands(fr_core::preview_diff::AROUND),
                columns: sheet.columns(),
                note: sheet.note(),
            })
            .collect(),
        only: compared.only.map(layout_of),
        text: (!compared.patch.is_empty()).then(|| crate::git_diff::text_view(&compared.patch)),
    }
}

pub fn preview_layout(preview: &str) -> PreviewLayout {
    layout_of(serde_json::from_str(preview).unwrap_or_default())
}

fn layout_of(preview: fr_core::preview::Preview) -> PreviewLayout {
    PreviewLayout {
        note: preview.note(),
        sheets: (preview.sheets.iter())
            .map(|sheet| SheetLayout {
                note: sheet.note(),
                tail: sheet.tail(),
                rows: sheet.size().0,
                columns: sheet.columns(),
            })
            .collect(),
    }
}

/// 解出来的文字。`binary` 为真时别的都没有（内容是二进制）。
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Text {
    pub binary: bool,
    pub text: String,
    /// 写回去时原样交回来：`utf8`、`gb18030`、`utf16le`、`utf16be`
    pub encoding: &'static str,
    /// 状态条上写的（「UTF-8 BOM」）
    pub label: String,
    pub bom: bool,
    pub crlf: bool,
    /// 不能编辑的原因
    #[serde(skip_serializing_if = "Option::is_none")]
    pub readonly: Option<&'static str>,
}

fn encoding_id(encoding: Encoding) -> &'static str {
    match encoding {
        Encoding::Utf8 => "utf8",
        Encoding::Gb18030 => "gb18030",
        Encoding::Utf16Le => "utf16le",
        Encoding::Utf16Be => "utf16be",
    }
}

fn encoding_of(id: &str) -> Encoding {
    match id {
        "gb18030" => Encoding::Gb18030,
        "utf16le" => Encoding::Utf16Le,
        "utf16be" => Encoding::Utf16Be,
        _ => Encoding::Utf8,
    }
}

pub fn decode(bytes: &[u8]) -> Text {
    let Some(decoded) = textfile::decode(bytes) else {
        return Text {
            binary: true,
            ..Text::default()
        };
    };
    // 同电脑版状态条：有 BOM 就写（UTF-16 也写）
    let label = match decoded.bom {
        true => format!("{} BOM", decoded.encoding.label()),
        false => decoded.encoding.label().to_string(),
    };
    Text {
        binary: false,
        text: decoded.text,
        encoding: encoding_id(decoded.encoding),
        label,
        bom: decoded.bom,
        crlf: decoded.crlf,
        readonly: decoded.readonly,
    }
}

pub fn encode(text: &str, encoding: &str, bom: bool, crlf: bool) -> Vec<u8> {
    textfile::encode(text, encoding_of(encoding), bom, crlf)
}

/// 过滤出来的一行。
#[derive(Debug, Serialize, PartialEq)]
pub struct Match<'a> {
    pub path: &'a str,
    pub name: &'a str,
    pub dir: &'a str,
    /// 被忽略的（树上列着的、清单里没有的）：变淡
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ignored: bool,
}

/// 仓库里的全部文件（`repo.files` 给的），在里面找。
#[derive(Debug, Default)]
pub struct Index {
    files: Vec<String>,
}

impl Index {
    /// `files`：相对仓库根的路径；目录（末尾带 `/`）不要。
    pub fn new(files: Vec<String>) -> Index {
        let mut files: Vec<String> = (files.into_iter())
            .filter(|path| !path.ends_with('/'))
            .collect();
        files.sort();
        files.dedup();
        Index { files }
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// 同电脑版 `files::filter_rows`：清单之外，树上列着的文件（`shown`：路径和是否被忽略）也搜，
    /// 两边都有的只出一次。
    pub fn filter<'a>(&'a self, typed: &str, shown: &'a [(String, bool)]) -> Vec<Match<'a>> {
        let extra: Vec<&(String, bool)> = (shown.iter())
            .filter(|(path, _)| self.files.binary_search(path).is_err())
            .collect();
        let candidates = (self.files.iter().map(String::as_str))
            .chain(extra.iter().map(|(path, _)| path.as_str()));
        textfile::filter_paths(candidates, typed)
            .into_iter()
            .map(|path| {
                let (dir, name) = textfile::split(path);
                let ignored = extra.iter().any(|(one, ignored)| *ignored && one == path);
                Match {
                    path,
                    name,
                    dir,
                    ignored,
                }
            })
            .collect()
    }
}

/// 目录树上的改动标记：文件的字母，里面有改动的目录。
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Marks {
    /// 路径 → [`Kind::letter`]
    pub files: BTreeMap<String, &'static str>,
    pub dirs: BTreeSet<String>,
}

/// 同电脑版 `Files::set_status`：冲突、未跟踪、已暂存的新增优先，其余先看未暂存的那种；不是删除的，
/// 各级上级目录都算有改动。
pub fn marks(status: &Status) -> Marks {
    let mut marks = Marks::default();
    for entry in &status.entries {
        let kind = match (entry.unstaged, entry.staged) {
            (Some(Kind::Conflicted), _) => Kind::Conflicted,
            (Some(Kind::Untracked), _) => Kind::Untracked,
            (_, Some(Kind::Added)) => Kind::Added,
            (Some(kind), _) | (None, Some(kind)) => kind,
            (None, None) => continue,
        };
        marks.files.insert(entry.path.clone(), kind.letter());
        if kind == Kind::Deleted {
            continue;
        }
        let mut dir = entry.path.as_str();
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if !marks.dirs.insert(parent.to_string()) {
                break;
            }
            dir = parent;
        }
    }
    marks
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::status::Entry;

    #[test]
    fn 怎么打开_文本_图片_不显示的() {
        assert_eq!(opening("src/a.rs").kind, "text");
        assert!(opening("README.md").markdown && opening("README.md").wrap);
        // 同电脑版：.mdx 不给预览；代码默认不换行
        assert!(!opening("a.mdx").markdown);
        assert!(!opening("src/a.rs").wrap);
        assert_eq!(opening("src/a.rs").lang, "Rust");
        assert!(opening("site/index.html").web && opening("a.svg").web);
        let image = opening("a/b.PNG");
        assert_eq!((image.kind, image.mime), ("image", Some("image/png")));
        let pdf = opening("说明.pdf");
        assert_eq!((pdf.kind, pdf.label), ("opaque", Some("PDF 文档")));
        assert!(pdf.pdf && !image.pdf && !opening("a.docx").pdf);
        // `.ts` 是代码不是视频
        assert_eq!(opening("src/index.ts").kind, "text");
    }

    #[test]
    fn 两版预览比出来的_表格和文字() {
        let layout = compared_layout(
            &serde_json::json!({
                "old": {}, "new": {},
                "sheets": [{
                    "name": "价格", "state": "changed", "head": true,
                    "cols": [{"old": 1, "new": 1}, {"old": 2, "new": 2}],
                    "rows": [
                        {"old": 1, "new": 1, "cells": ["编号", "单价"]},
                        {"state": "changed", "old": 2, "new": 2, "cells": ["P-1", ["128", "149"]]},
                    ],
                    "cells": 1,
                }],
            })
            .to_string(),
        );
        let sheet = &layout.sheets[0];
        assert_eq!(
            (sheet.count, sheet.spots.as_slice()),
            (1, &[(1, Some(1))][..])
        );
        assert_eq!(sheet.columns[1].widest, "单价");
        assert_eq!(sheet.bands.len(), 1);
        assert!(layout.text.is_none() && layout.only.is_none());

        let patch = "@@ -1,2 +1,3 @@\n 标题\n-旧\n+新\n+又一行\n";
        let layout =
            compared_layout(&serde_json::json!({"old": {}, "new": {}, "patch": patch}).to_string());
        let file = &layout.text.unwrap().files[0];
        assert_eq!((file.added, file.removed, file.editable), (2, 1, false));
        assert_eq!(file.hunks[0].lines[1].t, "旧");
    }

    #[test]
    fn 编码照原样写回去() {
        for bytes in [
            &b"a\nb\n"[..],
            b"\xEF\xBB\xBFa\r\nb\r\n",
            b"\xD6\xD0\xCE\xC4\r\n",
        ] {
            let text = decode(bytes);
            assert!(!text.binary && text.readonly.is_none());
            assert_eq!(
                encode(&text.text, text.encoding, text.bom, text.crlf),
                bytes
            );
        }
        assert_eq!(decode(b"\xEF\xBB\xBFa").label, "UTF-8 BOM");
        assert_eq!(decode(b"\xD6\xD0\xCE\xC4").label, "GB18030");
        assert!(decode(b"MZ\0\0\x03").binary);
        let utf16 = decode(b"\xFF\xFEa\0b\0");
        assert!(utf16.readonly.is_some());
        assert_eq!(utf16.label, "UTF-16 LE BOM");
    }

    #[test]
    fn 过滤_目录不算_名字和所在目录分开给() {
        let index = Index::new(vec![
            "src/components/Card.tsx".into(),
            "src/card/".into(),
            "src/card/index.ts".into(),
            "README.md".into(),
        ]);
        assert_eq!(index.len(), 3);
        let found = index.filter("card", &[]);
        assert_eq!(
            found[0],
            Match {
                path: "src/components/Card.tsx",
                name: "Card.tsx",
                dir: "src/components",
                ignored: false,
            }
        );
        assert_eq!(found[1].path, "src/card/index.ts");
    }

    #[test]
    fn 过滤_树上列着的被忽略的也搜_不重复() {
        let index = Index::new(vec!["src/main.rs".into()]);
        let shown = [
            ("src/main.rs".to_string(), false),
            ("target/debug/app.exe".to_string(), true),
        ];
        let found = index.filter("app.exe", &shown);
        assert_eq!(
            (found[0].path, found[0].ignored),
            ("target/debug/app.exe", true)
        );
        assert_eq!(index.filter("main", &shown).len(), 1);
    }

    #[test]
    fn 标记_上级目录带点_删除的不带() {
        let entry = |path: &str, staged, unstaged| Entry {
            path: path.into(),
            orig_path: None,
            staged,
            unstaged,
            submodule: false,
            index: None,
        };
        let status = Status {
            entries: vec![
                entry("src/a/x.rs", None, Some(Kind::Modified)),
                entry("src/new.rs", None, Some(Kind::Untracked)),
                entry("docs/old.md", Some(Kind::Deleted), None),
                entry("lib/add.rs", Some(Kind::Added), Some(Kind::Modified)),
                entry("clash.txt", None, Some(Kind::Conflicted)),
            ],
            ..Status::default()
        };
        let marks = marks(&status);
        assert_eq!(marks.files["src/a/x.rs"], "M");
        assert_eq!(marks.files["src/new.rs"], "U");
        assert_eq!(marks.files["docs/old.md"], "D");
        assert_eq!(marks.files["lib/add.rs"], "A");
        assert_eq!(marks.files["clash.txt"], "!");
        let dirs: Vec<&str> = marks.dirs.iter().map(String::as_str).collect();
        assert_eq!(dirs, ["lib", "src", "src/a"]);
    }
}
