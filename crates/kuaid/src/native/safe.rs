//! 插件的保密项：设置、通知的去处、主机来源里密码类的值，和插件自己存的（`host.keep.*`）。存法见
//! [`crate::keyring`]，和它们一起的别的值照旧在各自的文件里。
//!
//! 归哪个插件按名字加来源（git 地址或目录）认：换一个来源、同名的插件读不到原来那个存的。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::form::{self, Field, Kind, Values};
use serde_json::Value;

use crate::keyring::{self, Kept, Kepts, Keyring};
use crate::private;

const FILE: &str = "plugin-secrets.json";
const RING: Keyring = Keyring::new("kuai:plugin:");

/// 一个插件：名字和它从哪来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner(String);

impl Owner {
    /// `source` 是 git 地址或目录；随 Kuai 提供的是空的。
    pub fn new(name: &str, source: &str) -> Owner {
        use sha2::{Digest as _, Sha256};
        let source = source.trim().replace('\\', "/");
        let source = source.trim_end_matches('/');
        let source = source.strip_suffix(".git").unwrap_or(source);
        let from: String = (Sha256::digest(source).iter().take(8))
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Owner(format!("{name}:{from}:"))
    }

    fn key(&self, id: &str) -> String {
        format!("{}{id}", self.0)
    }
}

/// `path` 是文件在哪；没有（单元测试）时只在内存里。
#[derive(Default)]
pub struct Safe(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    path: Option<PathBuf>,
    memory: Kepts,
}

impl Inner {
    fn all(&self) -> Result<Kepts> {
        match &self.path {
            Some(path) => private::read(path),
            None => Ok(self.memory.clone()),
        }
    }

    fn save(&mut self, all: Kepts) -> Result<()> {
        match &self.path {
            Some(path) => keyring::save(path, &all),
            None => {
                self.memory = all;
                Ok(())
            }
        }
    }
}

fn secrets(fields: &[Field]) -> impl Iterator<Item = &Field> {
    fields.iter().filter(|field| field.kind == Kind::Secret)
}

impl Safe {
    /// `root` 是 `~/.kuai`。
    pub fn load(&self, root: &Path) {
        self.inner().path = Some(root.join(FILE));
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, owner: &Owner, id: &str) -> Result<Option<String>> {
        let name = owner.key(id);
        let stored = RING.stored(&name).unwrap_or_default().into_iter().next();
        if let Some(entry) = stored {
            return Ok(Some(entry.secret));
        }
        let kept = self.inner().all()?.remove(&name);
        Ok(kept.map(|kept| match kept {
            Kept::Bound { secret, .. } | Kept::Legacy(secret) => secret,
        }))
    }

    /// 空的是删掉。
    pub fn set(&self, owner: &Owner, id: &str, secret: &str) -> Result<()> {
        let name = owner.key(id);
        let mut inner = self.inner();
        let mut all = inner.all()?;
        let changed = match secret.is_empty() {
            true => {
                RING.forget(&name)?;
                all.remove(&name).is_some()
            }
            false => RING.put(&mut all, &name, ("Kuai", ""), secret),
        };
        match changed {
            true => inner.save(all),
            false => Ok(()),
        }
    }

    /// 叫 `plugin` 的插件（不管从哪来、还装没装着）存着的、编号以 `start` 开头的都删掉；空的是全部。
    pub fn forget(&self, plugin: &str, start: &str) -> Result<()> {
        let head = format!("{plugin}:");
        let hit = |name: &str| {
            (name.strip_prefix(&head))
                .and_then(|rest| rest.split_once(':'))
                .is_some_and(|(_, id)| id.starts_with(start))
        };
        for name in RING.names(&head).iter().filter(|name| hit(name)) {
            RING.forget(name)?;
        }
        let mut inner = self.inner();
        let mut all = inner.all()?;
        let before = all.len();
        all.retain(|name, _| !hit(name));
        match all.len() == before {
            true => Ok(()),
            false => inner.save(all),
        }
    }

    /// 一份值（`what`：设置是 `setting`）合起来的样子：`kept` 是文件里的，密码类的从这里取。
    pub fn whole(&self, owner: &Owner, what: &str, fields: &[Field], kept: &Values) -> Values {
        let mut values = form::declared(fields, kept);
        for field in secrets(fields).filter(|field| !kept.contains_key(&field.id)) {
            match self.get(owner, &format!("{what}/{}", field.id)) {
                Ok(Some(secret)) => {
                    values.insert(field.id.clone(), Value::from(secret));
                }
                Ok(None) => {}
                Err(err) => crate::daemon::log(&format!("读不了插件存着的密码：{err:#}")),
            }
        }
        values
    }

    /// 存一份值里密码类的（没有的删掉），返回剩下的：写进文件的是它。
    pub fn put(
        &self,
        owner: &Owner,
        what: &str,
        fields: &[Field],
        mut values: Values,
    ) -> Result<Values> {
        for field in secrets(fields) {
            let secret = values.remove(&field.id);
            let secret = secret.as_ref().and_then(Value::as_str).unwrap_or_default();
            self.set(owner, &format!("{what}/{}", field.id), secret)?;
        }
        Ok(values)
    }

    /// 以前写在文件里的密码类搬过来，搬成了的从 `kept` 里去掉。返回 `kept` 变没变，变了由调用的人写
    /// 回去。
    pub fn take_in(&self, owner: &Owner, what: &str, fields: &[Field], kept: &mut Values) -> bool {
        let mut changed = false;
        for field in secrets(fields) {
            let Some(secret) = kept.get(&field.id).and_then(Value::as_str) else {
                continue;
            };
            match self.set(owner, &format!("{what}/{}", field.id), secret) {
                Ok(()) => {
                    kept.remove(&field.id);
                    changed = true;
                }
                Err(err) => crate::daemon::log(&format!("搬不了插件存着的密码：{err:#}")),
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields() -> Vec<Field> {
        let field = |id: &str, kind| Field {
            id: id.into(),
            kind,
            ..Field::default()
        };
        vec![field("url", Kind::Text), field("token", Kind::Secret)]
    }

    #[test]
    fn 密码类的不进文件_合起来又是全的_换了来源的读不到() {
        let (safe, fields) = (Safe::default(), fields());
        let one = Owner::new("ntfy", "https://example.com/a/ntfy.git");
        assert_eq!(one, Owner::new("ntfy", "https://example.com/a/ntfy/"));
        let values: Values = [
            ("url".to_string(), json!("http://a")),
            ("token".to_string(), json!("s3")),
        ]
        .into();
        let kept = safe.put(&one, "setting", &fields, values.clone()).unwrap();
        assert!(!kept.contains_key("token"));
        assert_eq!(safe.whole(&one, "setting", &fields, &kept), values);
        let other = Owner::new("ntfy", "https://example.com/b/ntfy");
        assert_eq!(safe.whole(&other, "setting", &fields, &kept), kept);
        // 别的一份（通知的去处）各存各的，删只删它自己的
        safe.put(&one, "notify/n1", &fields, values.clone())
            .unwrap();
        safe.forget("ntfy", "notify/n1/").unwrap();
        assert_eq!(safe.whole(&one, "notify/n1", &fields, &kept), kept);
        assert_eq!(safe.whole(&one, "setting", &fields, &kept), values);
        safe.forget("ntfy-two", "").unwrap();
        assert_eq!(safe.whole(&one, "setting", &fields, &kept), values);
        safe.forget("ntfy", "").unwrap();
        assert_eq!(safe.whole(&one, "setting", &fields, &kept), kept);
    }

    #[test]
    fn 以前写在文件里的_搬过来() {
        let (safe, fields) = (Safe::default(), fields());
        let owner = Owner::new("ntfy", "");
        let old: Values = [
            ("url".to_string(), json!("http://a")),
            ("token".to_string(), json!("s3")),
        ]
        .into();
        let mut kept = old.clone();
        // 还没搬的也读得到
        assert_eq!(safe.whole(&owner, "setting", &fields, &kept), old);
        assert!(safe.take_in(&owner, "setting", &fields, &mut kept));
        assert!(!kept.contains_key("token"));
        assert_eq!(safe.whole(&owner, "setting", &fields, &kept), old);
        assert!(!safe.take_in(&owner, "setting", &fields, &mut kept));
    }
}
