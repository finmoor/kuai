//! 插件的保密项：设置、通知的去处、主机来源里密码类的值，和插件自己存的（`host.keep.*`）。存法见
//! [`crate::keyring`]，和它们一起的别的值照旧在各自的文件里。
//!
//! 归哪个插件按名字加来源（git 地址或目录）认：换一个来源、同名的插件读不到原来那个存的。表单里密码类的
//! 只对存的时候连的那里作数（[`form::endpoint`]），地址改了就不再交出去。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use fr_core::form::{self, Field, Kind, Values};
use fr_core::i18n::tr;
use fr_core::ledger::Secret;
use fr_core::secrets::{self, SecretRef};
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
        let source = source.trim().replace('\\', "/");
        let source = source.trim_end_matches('/');
        let source = source.strip_suffix(".git").unwrap_or(source);
        Owner(format!("{name}:{}:", digest(source)))
    }

    fn key(&self, id: &str) -> String {
        format!("{}{id}", self.0)
    }
}

/// `path` 是文件在哪；没有（单元测试）时只在内存里。
#[derive(Default)]
pub struct Safe(Mutex<Inner>);

/// 存着的全部（[`Safe::all`]）。
#[derive(Default)]
pub struct Chest {
    all: BTreeMap<String, Secret>,
    /// 都读到了。经 ssh 用密钥登录进来的会话用不了凭据管理器，存在那里的读不到
    pub whole: bool,
}

impl Chest {
    /// `owner` 的 `what` 那一份：格子 → 值。
    pub fn of(&self, owner: &Owner, what: &str) -> BTreeMap<String, Secret> {
        let start = owner.key(&format!("{what}/"));
        (self.all.range(start.clone()..))
            .take_while(|(name, _)| name.starts_with(&start))
            .map(|(name, secret)| (name[start.len()..].to_string(), secret.clone()))
            .collect()
    }
}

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

fn kept(one: Kept) -> Secret {
    let (value, binding) = match one {
        Kept::Bound { secret, binding } => (secret, binding),
        Kept::Legacy(secret) => (secret, String::new()),
    };
    Secret { value, binding }
}

/// 存着的文字还原成值：引用是对象。
fn back(secret: String) -> Value {
    SecretRef::read(&secret).map_or(Value::from(secret), |one| one.value())
}

fn hidden(fields: &[Field]) -> impl Iterator<Item = &Field> {
    fields.iter().filter(|field| field.kind == Kind::Secret)
}

fn of_entry(entry: secrets::Entry) -> Secret {
    Secret {
        value: entry.secret,
        binding: entry.binding.unwrap_or_default(),
    }
}

/// 照 `values` 连的是哪里，写成一小段（凭据管理器里看得到，不写地址本身）；不分的是空的。
fn binding(fields: &[Field], values: &Values) -> String {
    let endpoint = form::endpoint(fields, values);
    match endpoint.is_empty() {
        true => String::new(),
        false => digest(&serde_json::json!(endpoint).to_string()),
    }
}

/// 摘要的头 8 个字节。
fn digest(text: &str) -> String {
    use sha2::{Digest as _, Sha256};
    (Sha256::digest(text).iter().take(8))
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
        Ok(self.bound(owner, id)?.map(|secret| secret.value))
    }

    /// 存着的和它对哪里作数（不分的是空的）。
    fn bound(&self, owner: &Owner, id: &str) -> Result<Option<Secret>> {
        let name = owner.key(id);
        // 文件里有就是后存的：凭据管理器收下的不留在文件里
        let filed = (self.inner().all()).map(|mut all| all.remove(&name).map(kept));
        if let Ok(Some(secret)) = filed {
            return Ok(Some(secret));
        }
        match RING.stored(&name).unwrap_or_default().into_iter().next() {
            Some(entry) => Ok(Some(of_entry(entry))),
            None => filed,
        }
    }

    /// 存着的全部，连同各自对哪里作数。
    pub fn all(&self) -> Chest {
        let mut chest = Chest {
            all: BTreeMap::new(),
            whole: true,
        };
        let names = RING.names("").unwrap_or_else(|_| {
            chest.whole = false;
            Vec::new()
        });
        for name in names {
            match RING.stored(&name) {
                Ok(found) => {
                    let first = found.into_iter().next();
                    chest.all.extend(first.map(|entry| (name, of_entry(entry))));
                }
                Err(_) => chest.whole = false,
            }
        }
        match self.inner().all() {
            Ok(all) => (chest.all).extend(all.into_iter().map(|(name, one)| (name, kept(one)))),
            Err(_) => chest.whole = false,
        }
        chest
    }

    /// `what` 那一份：`gone` 几格删掉，`wanted` 照给的放进去（对哪里作数也照给的）。
    pub fn place(
        &self,
        owner: &Owner,
        what: &str,
        gone: &[&str],
        wanted: &BTreeMap<String, Secret>,
    ) -> Result<()> {
        for field in gone {
            self.bind(owner, &format!("{what}/{field}"), "", "")?;
        }
        for (field, secret) in wanted {
            let id = format!("{what}/{field}");
            self.bind(owner, &id, &secret.value, &secret.binding)?;
        }
        Ok(())
    }

    /// 叫 `plugin` 的插件（不管从哪来）存着的，编号以 `from` 开头的改成以 `to` 开头。
    pub fn rename(&self, plugin: &str, from: &str, to: &str) -> Result<()> {
        let chest = self.all();
        anyhow::ensure!(chest.whole, tr("无法访问 Windows 凭据管理器"));
        for (name, secret) in &chest.all {
            let mut parts = name.splitn(3, ':');
            let (Some(one), Some(source), Some(id)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let Some(rest) = id.strip_prefix(from).filter(|_| one == plugin) else {
                continue;
            };
            let owner = Owner(format!("{one}:{source}:"));
            self.bind(
                &owner,
                &format!("{to}{rest}"),
                &secret.value,
                &secret.binding,
            )?;
            self.bind(&owner, id, "", "")?;
        }
        Ok(())
    }

    /// `from` 存着的也记到 `to` 名下；`to` 已经有的不动。有读不了的报错。
    pub fn share(&self, from: &Owner, to: &Owner) -> Result<()> {
        let Chest { all, whole } = self.all();
        anyhow::ensure!(whole, tr("无法访问 Windows 凭据管理器"));
        let start = from.key("");
        let own = |(name, _): &(&String, &Secret)| name.starts_with(&start);
        for (name, secret) in all.range(start.clone()..).take_while(own) {
            let id = &name[start.len()..];
            if !all.contains_key(&to.key(id)) {
                self.bind(to, id, &secret.value, &secret.binding)?;
            }
        }
        Ok(())
    }

    /// 空的是删掉。
    pub fn set(&self, owner: &Owner, id: &str, secret: &str) -> Result<()> {
        self.bind(owner, id, secret, "")
    }

    /// 同 [`Self::set`]，写上它对哪里作数。
    fn bind(&self, owner: &Owner, id: &str, secret: &str, binding: &str) -> Result<()> {
        let name = owner.key(id);
        let mut inner = self.inner();
        let mut all = inner.all()?;
        let changed = match secret.is_empty() {
            true => {
                RING.forget(&name)?;
                all.remove(&name).is_some()
            }
            false => RING.put(&mut all, &name, ("Kuai", binding), secret),
        };
        match changed {
            true => inner.save(all),
            false => Ok(()),
        }
    }

    /// 叫 `plugin` 的插件（不管从哪来、还装没装着）存着的、编号以 `start` 开头的都删掉；空的是全部。删到了的
    /// 是真。
    pub fn forget(&self, plugin: &str, start: &str) -> Result<bool> {
        let head = format!("{plugin}:");
        let hit = |name: &str| {
            (name.strip_prefix(&head))
                .and_then(|rest| rest.split_once(':'))
                .is_some_and(|(_, id)| id.starts_with(start))
        };
        let mut found = false;
        for name in RING.readable(&head).iter().filter(|name| hit(name)) {
            RING.forget(name)?;
            found = true;
        }
        let mut inner = self.inner();
        let mut all = inner.all()?;
        let before = all.len();
        all.retain(|name, _| !hit(name));
        if all.len() < before {
            inner.save(all)?;
            found = true;
        }
        Ok(found)
    }

    /// 一份值（`what`：设置是 `setting`）合起来的样子：`kept` 是文件里的（或正在填的），密码类的从这里取。
    pub fn whole(&self, owner: &Owner, what: &str, fields: &[Field], kept: &Values) -> Values {
        let mut values = form::declared(fields, kept);
        let here = binding(fields, kept);
        for field in hidden(fields).filter(|field| !kept.contains_key(&field.id)) {
            match self.bound(owner, &format!("{what}/{}", field.id)) {
                Ok(Some(one)) if one.binding.is_empty() || one.binding == here => {
                    values.insert(field.id.clone(), back(one.value));
                }
                Ok(_) => {}
                Err(err) => {
                    crate::daemon::log(&format!("Could not read saved plugin password: {err:#}"))
                }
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
        let here = binding(fields, &values);
        for field in hidden(fields) {
            let secret = values.remove(&field.id);
            let secret = secret.as_ref().and_then(secrets::given).unwrap_or_default();
            self.bind(owner, &format!("{what}/{}", field.id), &secret, &here)?;
        }
        Ok(values)
    }

    /// 以前写在文件里的密码类搬过来，搬成了的从 `kept` 里去掉。返回 `kept` 变没变，变了由调用的人写
    /// 回去。
    pub fn take_in(&self, owner: &Owner, what: &str, fields: &[Field], kept: &mut Values) -> bool {
        let mut changed = false;
        let here = binding(fields, kept);
        for field in hidden(fields) {
            let Some(secret) = kept.get(&field.id).and_then(secrets::given) else {
                continue;
            };
            match self.bind(owner, &format!("{what}/{}", field.id), &secret, &here) {
                Ok(()) => {
                    kept.remove(&field.id);
                    changed = true;
                }
                Err(err) => {
                    crate::daemon::log(&format!("Could not migrate saved plugin password: {err:#}"))
                }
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
        // 写成引用的，取出来还是引用
        let mut refs = values.clone();
        refs.insert("token".into(), json!({ "from": "a/b", "name": "x" }));
        assert_eq!(
            safe.put(&one, "other", &fields, refs.clone()).unwrap(),
            kept
        );
        assert_eq!(safe.whole(&one, "other", &fields, &kept), refs);
        safe.forget("ntfy", "other/").unwrap();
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
    fn 整份读出来_照原样放进别处_换编号() {
        let (safe, fields) = (Safe::default(), fields());
        let owner = Owner::new("ntfy", "https://example.com/a/ntfy");
        let values: Values = [
            ("url".to_string(), json!("http://a")),
            ("token".to_string(), json!("s3")),
        ]
        .into();
        let kept = safe
            .put(&owner, "notify/n1", &fields, values.clone())
            .unwrap();
        let chest = safe.all();
        assert!(chest.whole);
        let taken = chest.of(&owner, "notify/n1");
        assert_eq!(taken.keys().collect::<Vec<_>>(), ["token"]);
        // `n10` 不是 `n1` 的
        safe.put(&owner, "notify/n10", &fields, values.clone())
            .unwrap();
        assert_eq!(safe.all().of(&owner, "notify/n1"), taken);

        let there = Safe::default();
        there.place(&owner, "notify/n1", &[], &taken).unwrap();
        assert_eq!(there.whole(&owner, "notify/n1", &fields, &kept), values);
        there.rename("ntfy", "notify/n1/", "notify/x/").unwrap();
        assert_eq!(there.whole(&owner, "notify/n1", &fields, &kept), kept);
        assert_eq!(there.whole(&owner, "notify/x", &fields, &kept), values);
        there
            .place(&owner, "notify/x", &["token"], &BTreeMap::new())
            .unwrap();
        assert_eq!(there.whole(&owner, "notify/x", &fields, &kept), kept);
    }

    #[test]
    fn 密码只对存的时候那个地址作数() {
        let (safe, mut fields) = (Safe::default(), fields());
        let owner = Owner::new("ntfy", "");
        let values = |url: &str| Values::from([("url".to_string(), json!(url))]);
        let mut whole = values("http://a");
        whole.insert("token".into(), json!("s3"));
        // 清单没标哪一格是地址的：不分
        safe.put(&owner, "setting", &fields, whole.clone()).unwrap();
        let token = |fields: &[Field], url: &str| {
            (safe
                .whole(&owner, "setting", fields, &values(url))
                .get("token"))
            .cloned()
        };
        assert_eq!(token(&fields, "http://b"), Some(json!("s3")));
        fields[0].endpoint = true;
        fields[0].default = Some(json!("http://a"));
        safe.put(&owner, "setting", &fields, whole).unwrap();
        assert_eq!(token(&fields, " http://a "), Some(json!("s3")));
        assert_eq!(token(&fields, "http://b"), None);
        // 没填就是默认的那个
        assert_eq!(token(&fields, ""), Some(json!("s3")));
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
