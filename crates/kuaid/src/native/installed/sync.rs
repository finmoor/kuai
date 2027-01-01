//! 几台主机之间同步（[`crate::replica`]）要用到的那一半：确认过的是哪一份，照别的主机确认过的那一份换上。

use super::*;

/// 插件的一份代码：别的主机照它取得到同样的一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Code {
    /// 插件源或 git 地址，不带登录
    pub source: String,
    /// 从插件源装的：在仓库里的哪个目录、那个目录在 git 里的编号；单独装的两个都是空的
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub tree: String,
    pub commit: String,
    /// 给人看的
    pub version: String,
}

impl Code {
    /// 内容和 `other` 是同一份：仓库里别处改过，它没变。
    pub fn alike(&self, other: &Code) -> bool {
        let same =
            (&self.source, &self.path, &self.tree) == (&other.source, &other.path, &other.tree);
        same && (!self.tree.is_empty() || self.commit == other.commit)
    }
}

/// 确认过的那一份。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agreed {
    #[serde(flatten)]
    pub code: Code,
    /// 什么时候确认的（Unix 毫秒）
    #[serde(default)]
    pub at: u64,
}

impl Entry {
    /// 现在装着的是哪一份。
    pub(super) fn code(&self, version: &str) -> Code {
        Code {
            source: self.source.clone(),
            path: self.path.clone(),
            tree: self.taken.clone(),
            commit: self.commit.clone(),
            version: version.to_string(),
        }
    }

    pub(super) fn agree(&mut self, code: Code) {
        if self
            .agreed
            .as_ref()
            .is_none_or(|agreed| agreed.code != code)
        {
            let at = fr_core::store::now_ms();
            self.agreed = Some(Agreed { code, at });
        }
    }
}

/// 装着的一个。
pub struct Noted {
    pub name: String,
    pub owner: Owner,
    /// 确认过的是哪一份；没确认过是 None
    pub agreed: Option<Agreed>,
    /// 现在装着的是哪一份
    pub code: Code,
    /// 是这台主机自己的：开发中的、从别的主机复制来的
    pub own: bool,
}

impl Installed {
    /// 记着的各个。读不了的报错，不当成没有。
    pub fn noted(&self) -> Result<Vec<Noted>, String> {
        self.root()?;
        let entries = {
            let mut file = self.file.locked();
            file.ready().map_err(text)?;
            file.get().plugins.clone()
        };
        let noted = entries.into_iter().map(|(name, entry)| Noted {
            owner: entry.owner(&name),
            code: entry.code(""),
            own: !entry.dev.is_empty() || !entry.from.is_empty(),
            agreed: entry
                .agreed
                .clone()
                .or_else(|| self.agreed_before(&name, &entry)),
            name,
        });
        Ok(noted.collect())
    }

    /// 2.24 确认过的没记是哪一份：现在的还是那一份就补上。
    fn agreed_before(&self, name: &str, entry: &Entry) -> Option<Agreed> {
        if entry.confirmed.is_empty() || !entry.dev.is_empty() {
            return None;
        }
        let found = self.one(name)?;
        if !matches!(found.state, State::Enabled | State::Disabled) {
            return None;
        }
        let version = found.manifest.ok()?.version;
        // 装过以后更新过的，没记什么时候更新的
        let at = (std::fs::metadata(found.dir.join(MANIFEST)).ok())
            .and_then(|meta| meta.modified().ok())
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(entry.added, |since| since.as_millis() as u64);
        let agreed = Agreed {
            code: entry.code(&version),
            at,
        };
        self.file.locked().apply(|file| {
            if let Some(entry) = file.plugins.get_mut(name) {
                entry.agreed = Some(agreed.clone());
            }
        });
        Some(agreed)
    }

    /// 取来的 `staged` 是 `name`，这台主机装得了。
    pub fn check(&self, name: &str, staged: &Staged) -> Result<(), String> {
        let manifest = runnable(staged.dir())?;
        if manifest.name != name {
            return Err(renamed(&manifest.name));
        }
        blocked(&manifest.listed()).map_or(Ok(()), Err)
    }

    /// 换成取来的 `staged`（`code` 那一份），没装着的装上。还要确认才能用。
    pub fn put(&self, name: &str, staged: Staged, code: &Code, taken: Taken) -> Result<(), String> {
        if self.one(name).is_some() {
            return self.swap(name, staged, Some(code));
        }
        let entry = Entry {
            source: code.source.clone(),
            commit: code.commit.clone(),
            path: code.path.clone(),
            taken: code.tree.clone(),
            ..Entry::default()
        };
        self.place(&self.made_dir()?, staged, entry, taken)
            .map(drop)
    }

    /// 同 [`Self::put`]，这一份已经有人确认过了。没在这台确认过的一起启用，停用着的照旧。
    pub fn settle(
        &self,
        name: &str,
        staged: Staged,
        code: &Code,
        taken: Taken,
    ) -> Result<(), String> {
        self.put(name, staged, code, taken)?;
        let found = self.one(name).ok_or_else(|| gone(name))?;
        if found.state == State::Broken {
            return Err(found.note);
        }
        // 刚换上的比读过的插件源新：照那一份说的有没有新版不算数了
        let source = library::key(&code.source);
        (self.updates.locked().shelves).insert(source, fr_core::store::now_ms());
        let mut file = self.file.locked();
        file.change(|file| {
            let on = (file.spans.get(name)).is_none_or(|span| span.on(self.me()));
            let entry = file.plugins.entry(name.to_string()).or_default();
            entry.enabled = on && (entry.enabled || entry.agreed.is_none());
            entry.confirmed = found.digest;
            entry.agree(code.clone());
        })
        .map_err(text)
    }

    /// 确认过的改记成 `code`：内容和原来的是同一份。
    pub fn restate(&self, name: &str, code: &Code) -> Result<(), String> {
        let mut file = self.file.locked();
        file.change(|file| {
            if let Some(entry) = file.plugins.get_mut(name) {
                if entry.code(&code.version).alike(code) {
                    entry.commit = code.commit.clone();
                }
                entry.agree(code.clone());
            }
        })
        .map_err(text)
    }
}
