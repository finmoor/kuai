//! zip 包里的文件：取出来、解析成 XML。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read as _, Seek as _};
use std::path::Path;

use fr_plugin::rpc::RpcError;
use roxmltree::Node;

pub type Fallible<T> = Result<T, RpcError>;

/// 文件坏了，或不是这种格式。
pub fn broken() -> RpcError {
    RpcError::new(RpcError::BROKEN, "文件已损坏或不是这种格式")
        .en("The file is damaged or not in this format")
}

fn too_big() -> RpcError {
    RpcError::new(RpcError::TOO_BIG, "文件过大").en("The file is too large")
}

fn other(err: impl ToString) -> RpcError {
    RpcError::other(err.to_string())
}

/// 包里的一个文件解开以后最多这么大（再大的不读：一张几十万行的表）
const ENTRY_MAX: u64 = 64 * 1024 * 1024;
/// 一个 XML 最多这么多个节点：一个占几十字节，全是空标签的几十 MB 能把内存吃光
const NODES_MAX: u32 = 8_000_000;

/// 复合文档（老格式的 Office 文件、加了密的新格式）开头的几个字节
const COMPOUND: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub struct Pack {
    archive: zip::ZipArchive<File>,
}

impl Pack {
    pub fn open(path: &Path) -> Fallible<Pack> {
        let mut file = File::open(path).map_err(other)?;
        // 加了密的不是 zip，是老格式的复合文档
        let mut magic = [0u8; 8];
        let size = file.read(&mut magic).map_err(other)?;
        if magic[..size] == COMPOUND {
            return Err(RpcError::new(RpcError::LOCKED, "文件加了密").en("The file is encrypted"));
        }
        file.rewind().map_err(other)?;
        let archive = zip::ZipArchive::new(file).map_err(|_| broken())?;
        Ok(Pack { archive })
    }

    /// 包里各个文件的名字。
    pub fn names(&self) -> impl Iterator<Item = String> {
        (self.archive.file_names().flatten()).map(|name| name.replace('\\', "/"))
    }

    /// 包里的一个文件原样读出来：比 `most` 大的不读，回它多大；没有是 None。
    pub fn bytes(&mut self, name: &str, most: usize) -> Fallible<Option<Result<Vec<u8>, u64>>> {
        let Some(mut entry) = self.entry(name)? else {
            return Ok(None);
        };
        let most = most as u64;
        if entry.size() > most {
            return Ok(Some(Err(entry.size())));
        }
        let mut bytes = Vec::new();
        // 写着的大小可以是假的
        (&mut entry)
            .take(most + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| broken())?;
        Ok(Some(match bytes.len() as u64 > most {
            true => Err(bytes.len() as u64),
            false => Ok(bytes),
        }))
    }

    /// 包里的一个文件；没有是 None。
    fn entry(&mut self, name: &str) -> Fallible<Option<zip::read::ZipFile<'_, File>>> {
        let name = name.trim_start_matches('/');
        // 名字不分大小写；有的程序写出来还是反斜杠
        let same = |known: &str| known.replace('\\', "/").eq_ignore_ascii_case(name);
        let known = match self.archive.index_for_name(name) {
            Some(_) => name.to_string(),
            None => match self
                .archive
                .file_names()
                .flatten()
                .find(|known| same(known))
            {
                Some(known) => known.into_owned(),
                None => return Ok(None),
            },
        };
        match self.archive.by_name(&known) {
            Ok(entry) => Ok(Some(entry)),
            Err(zip::result::ZipError::FileNotFound) => Ok(None),
            Err(_) => Err(broken()),
        }
    }

    /// 包里的一个文件的内容；没有是 None。
    pub fn read(&mut self, name: &str) -> Fallible<Option<String>> {
        let Some(mut entry) = self.entry(name)? else {
            return Ok(None);
        };
        if entry.size() > ENTRY_MAX {
            return Err(too_big());
        }
        let mut bytes = Vec::new();
        (&mut entry)
            .take(ENTRY_MAX)
            .read_to_end(&mut bytes)
            .map_err(|_| broken())?;
        // 有的程序写出来带着 BOM
        let text = String::from_utf8_lossy(&bytes);
        Ok(Some(text.trim_start_matches('\u{feff}').to_string()))
    }

    /// 一定要有的那个文件。
    pub fn must(&mut self, name: &str) -> Fallible<String> {
        (self.read(name)?).ok_or_else(broken)
    }
}

/// 解析 XML。
pub fn parse(text: &str) -> Fallible<roxmltree::Document<'_>> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        nodes_limit: NODES_MAX,
        ..roxmltree::ParsingOptions::default()
    };
    roxmltree::Document::parse_with_options(text, options).map_err(|err| match err {
        roxmltree::Error::NodesLimitReached => too_big(),
        _ => broken(),
    })
}

/// 关系文件里指到包外面的（链接的地址）：编号 → 地址原样。
pub fn external(text: &str) -> HashMap<String, String> {
    let Ok(doc) = parse(text) else {
        return HashMap::new();
    };
    (doc.descendants())
        .filter(|node| {
            named(node, "Relationship") && node.attribute("TargetMode") == Some("External")
        })
        .filter_map(|node| {
            Some((
                node.attribute("Id")?.into(),
                node.attribute("Target")?.into(),
            ))
        })
        .collect()
}

/// 关系文件（`_rels/*.rels`）：编号 → 指到哪（照 `base` 这个目录算成包里的完整路径）。
pub fn rels(text: &str, base: &str) -> Vec<(String, String)> {
    let Ok(doc) = parse(text) else {
        return Vec::new();
    };
    (doc.descendants())
        .filter(|node| named(node, "Relationship"))
        .filter_map(|node| {
            let target = node.attribute("Target")?;
            let full = match target.strip_prefix('/') {
                Some(absolute) => absolute.to_string(),
                None => join(base, target),
            };
            Some((node.attribute("Id")?.to_string(), full))
        })
        .collect()
}

/// `base/target`，把 `..` 走掉。
fn join(base: &str, target: &str) -> String {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// 只看标签的名字、不看名字空间（这几种格式里前缀各家写法不一）。
pub fn named(node: &Node, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name
}

/// 不看名字空间取属性（`w:val`、`r:id` 这类）。
pub fn attr<'a>(node: &Node<'a, '_>, name: &str) -> Option<&'a str> {
    (node.attributes())
        .find(|attribute| attribute.name() == name)
        .map(|attribute| attribute.value())
}

/// 名字是 `name` 的子节点。
pub fn kids<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |child| named(child, name))
}

pub fn kid<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    kids(node, name).next()
}

/// 名字是 `name` 的后代节点（各层都算）。
pub fn all<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.descendants().filter(move |child| named(child, name))
}

#[cfg(test)]
pub mod tests {
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// 测试用：把几个文件打成一个 zip，放在临时目录里。各条测试同时跑，文件名各不相同。
    pub fn pack(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let files: Vec<(&str, &[u8])> = (files.iter())
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        pack_bytes(name, &files)
    }

    /// 同 [`pack`]，内容不一定是字。
    pub fn pack_bytes(name: &str, files: &[(&str, &[u8])]) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "plugin-office-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for (name, bytes) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn 包里的名字不分大小写_反斜杠也认() {
        let path = pack("n.zip", &[("xl\\SharedStrings.xml", "<sst/>")]);
        let mut pack = super::Pack::open(&path).unwrap();
        assert_eq!(
            pack.read("xl/sharedStrings.xml").unwrap().as_deref(),
            Some("<sst/>")
        );
        assert_eq!(pack.read("xl/styles.xml").unwrap(), None);
        drop(pack);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn 加了密的说加密_不说坏了() {
        let path = std::env::temp_dir().join(format!("plugin-office-{}.xlsx", std::process::id()));
        let mut bytes = super::COMPOUND.to_vec();
        bytes.extend([0; 600]);
        std::fs::write(&path, bytes).unwrap();
        let locked = crate::convert(&path, 1 << 20).unwrap_err();
        std::fs::write(&path, b"PK").unwrap();
        let broken = crate::convert(&path, 1 << 20).unwrap_err();
        let _ = std::fs::remove_file(&path);
        assert!(locked.is(super::RpcError::LOCKED), "{locked:?}");
        assert!(broken.is(super::RpcError::BROKEN), "{broken:?}");
    }

    #[test]
    fn 太大的_节点太多的不读() {
        // 压得很小、解开很大
        let bomb = vec![0u8; 70 * 1024 * 1024];
        let path = pack_bytes(
            "bomb.docx",
            &[("word/document.xml", &bomb), ("a.bin", &[7; 9])],
        );
        assert!(std::fs::metadata(&path).unwrap().len() < 200_000);
        let err = crate::convert(&path, 1 << 20).unwrap_err();
        assert!(err.is(super::RpcError::TOO_BIG), "{err:?}");
        let mut pack = super::Pack::open(&path).unwrap();
        assert_eq!(pack.bytes("a.bin", 9).unwrap(), Some(Ok(vec![7; 9])));
        assert_eq!(pack.bytes("a.bin", 8).unwrap(), Some(Err(9)));
        assert_eq!(pack.bytes("none", 8).unwrap(), None);
        drop(pack);
        let _ = std::fs::remove_file(&path);

        let many = format!("<a>{}</a>", "<b/>".repeat(super::NODES_MAX as usize + 1));
        let err = super::parse(&many).unwrap_err();
        assert!(err.is(super::RpcError::TOO_BIG), "{err:?}");
    }

    #[test]
    fn 关系文件里的路径_照所在的目录算() {
        let text = r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
            <Relationship Id="rId2" Target="/xl/worksheets/sheet2.xml"/>
            <Relationship Id="rId3" Target="../media/a.png"/></Relationships>"#;
        assert_eq!(
            super::rels(text, "xl"),
            [
                ("rId1".to_string(), "xl/worksheets/sheet1.xml".to_string()),
                ("rId2".to_string(), "xl/worksheets/sheet2.xml".to_string()),
                ("rId3".to_string(), "media/a.png".to_string()),
            ]
        );
    }
}
