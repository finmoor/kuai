//! 丢弃、覆盖前后文件的样子（[`Snap`]）：kuaid 记下，撤销时核对、放回。

/// 一个文件在某一刻的样子（丢弃、覆盖前后，kuaid 记下的，撤销时核对、放回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Snap {
    /// 普通文件，内容的散列
    Blob(String),
    /// 不存在
    Absent,
    /// 存不了（符号链接、目录、名字里有换行）
    Unknown,
}

impl Snap {
    /// 序列化的写法：散列，`-` 不存在，`?` 存不了。
    pub fn arg(&self) -> &str {
        match self {
            Snap::Blob(hash) => hash,
            Snap::Absent => "-",
            Snap::Unknown => "?",
        }
    }
}

impl serde::Serialize for Snap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.arg())
    }
}

impl<'de> serde::Deserialize<'de> for Snap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Ok(match text.as_str() {
            "-" => Snap::Absent,
            "?" => Snap::Unknown,
            hash if !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Snap::Blob(text)
            }
            _ => return Err(serde::de::Error::custom("snap")),
        })
    }
}

/// 比 [`Snap`] 细的样子：普通文件带可执行位，符号链接存的是它指向的路径（进对象库后的散列）。
/// 旧版只认 [`Snap`]：[`crate::write::Overwritten`] 里两样都写，旧版照 `before`、`after` 做。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shot {
    /// 普通文件：内容的散列、是不是可执行
    File { hash: String, exec: bool },
    /// 符号链接：指向的路径的散列
    Link(String),
    /// 不存在
    Absent,
    /// 存不了（目录、读不了的）
    Unknown,
}

impl Shot {
    /// 旧版的写法：链接存不了。
    pub fn snap(&self) -> Snap {
        match self {
            Shot::File { hash, .. } => Snap::Blob(hash.clone()),
            Shot::Absent => Snap::Absent,
            Shot::Link(_) | Shot::Unknown => Snap::Unknown,
        }
    }

    /// 只知道旧版写法时的样子（不知道可执行位）。
    pub fn from_snap(snap: &Snap) -> Shot {
        match snap {
            Snap::Blob(hash) => Shot::File {
                hash: hash.clone(),
                exec: false,
            },
            Snap::Absent => Shot::Absent,
            Snap::Unknown => Shot::Unknown,
        }
    }
}

/// 写法：`-` 不存在，`?` 存不了，散列是普通文件，`x:散列` 可执行文件，`l:散列` 符号链接。
impl serde::Serialize for Shot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Shot::File { hash, exec: false } => serializer.serialize_str(hash),
            Shot::File { hash, exec: true } => serializer.serialize_str(&format!("x:{hash}")),
            Shot::Link(hash) => serializer.serialize_str(&format!("l:{hash}")),
            Shot::Absent => serializer.serialize_str("-"),
            Shot::Unknown => serializer.serialize_str("?"),
        }
    }
}

impl<'de> serde::Deserialize<'de> for Shot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        let hex = |hash: &str| !hash.is_empty() && hash.bytes().all(|b| b.is_ascii_hexdigit());
        Ok(match text.as_str() {
            "-" => Shot::Absent,
            "?" => Shot::Unknown,
            hash if hex(hash) => Shot::File {
                hash: text,
                exec: false,
            },
            _ => match text.split_once(':') {
                Some(("x", hash)) if hex(hash) => Shot::File {
                    hash: hash.to_string(),
                    exec: true,
                },
                Some(("l", hash)) if hex(hash) => Shot::Link(hash.to_string()),
                _ => return Err(serde::de::Error::custom("shot")),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 细的样子的写法() {
        for (shot, text) in [
            (
                Shot::File {
                    hash: "0a".into(),
                    exec: false,
                },
                "\"0a\"",
            ),
            (
                Shot::File {
                    hash: "0a".into(),
                    exec: true,
                },
                "\"x:0a\"",
            ),
            (Shot::Link("0b".into()), "\"l:0b\""),
            (Shot::Absent, "\"-\""),
            (Shot::Unknown, "\"?\""),
        ] {
            assert_eq!(serde_json::to_string(&shot).unwrap(), text);
            assert_eq!(serde_json::from_str::<Shot>(text).unwrap(), shot);
        }
        assert!(serde_json::from_str::<Shot>("\"l:zz\"").is_err());
        // 旧版写法：链接存不了
        assert_eq!(Shot::Link("0b".into()).snap(), Snap::Unknown);
    }

    #[test]
    fn 快照的写法() {
        for (snap, text) in [
            (Snap::Blob("0a1b".into()), "\"0a1b\""),
            (Snap::Absent, "\"-\""),
            (Snap::Unknown, "\"?\""),
        ] {
            assert_eq!(serde_json::to_string(&snap).unwrap(), text);
            assert_eq!(serde_json::from_str::<Snap>(text).unwrap(), snap);
        }
        assert!(serde_json::from_str::<Snap>("\"not hex\"").is_err());
    }
}
