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

#[cfg(test)]
mod tests {
    use super::*;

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
