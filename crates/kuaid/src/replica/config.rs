//! 「远程」页以外的几类：记账、并进别的主机给的、把在用的换好。规则见 [`fr_core::ledger`]，各类存在哪、怎么读
//! 写见 [`super::homes`]。
//!
//! 一次只有一个人在做（[`Config::lock`]），等别的主机回话时不占着。账存在 `sync.json`。手上有、还没用上的
//! 密码存在凭据管理器或 `sync-secrets.json`（[`crate::keyring`]），用上以后在各家自己那里，这里的删掉。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::ledger::{self, Class, Fields, Hand, Kind, Ledger, Part, Secret};
use fr_core::replica::Stamp;
use fr_core::store::{Store, now_ms};
use fr_core::sync::{self, Digests, Item, Status};
use serde::{Deserialize, Serialize};

use super::homes::{self, Held, Mark, Swap};
use super::keys::{self, Key};
use crate::conn::Shared;
use crate::keyring::{Kept as Filed, Kepts, Keyring};
use crate::private::Stored;
use crate::sync::LockExt as _;

const FILE: &str = "sync.json";
const KEY: &str = "sync-key.json";
const SECRETS: &str = "sync-secrets.json";
const RING: Keyring = Keyring::new("kuai:sync:");

/// 换过、或者换的时候在用的又变了：重新记账再看，最多这么几轮
const ROUNDS: usize = 5;
/// 这几类的账，和做到哪了。
#[derive(Default)]
pub struct Config(Mutex<Kept>);

impl Config {
    pub fn lock(&self, shared: &Shared) -> MutexGuard<'_, Kept> {
        let mut kept = self.0.locked();
        if !kept.opened {
            let beside = |name| shared.workspaces.path().with_file_name(name);
            let fresh = !beside(FILE).exists() && !beside(super::unify::MARK).exists();
            kept.file = Stored::open(beside(FILE));
            // 新装的没有要升级的
            if fresh {
                kept.file.apply(|file| file.one = true);
            }
            kept.key_file = Stored::open(beside(KEY));
            kept.filed = Stored::open(beside(SECRETS));
            kept.halfway = kept.file.get().doing.clone();
            kept.opened = true;
        }
        kept
    }
}

/// `sync.json`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    /// 已经升级成各台共用一份（见 [`super::unify`]）
    one: bool,
    /// 这台是升级上来的：别处写着各台原来用没用着的，这台没有的也写上
    was: bool,
    ledger: Ledger,
    /// 名单里各台（编号）连上时说自己是哪台：允许它连接其他主机时认公钥（见 [`crate::let_in`]）
    direct: BTreeMap<String, Direct>,
    /// 手上有、还没用上的密码（[`Secret::digest`]）
    spare: BTreeSet<String>,
    /// 正在换的几条：进程死在半路，下次起来在用的可能是换到一半的，不能当成这台改的。换完了不急着去掉
    /// （[`Kept::save`]），这次运行里以 [`Kept::halfway`] 为准
    doing: BTreeSet<String>,
    presets: Mark,
    look: Mark,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Direct {
    machine: String,
    key: String,
}

/// 别的主机给的。
pub struct Got<'a> {
    pub from: &'a str,
    pub key: &'a str,
    /// 这台登录过去的，是名单里的哪台（编号）；它登录这台来的是 None
    pub server: Option<&'a str>,
    pub part: Option<&'a Part>,
}

/// 这台的标识和密钥。
struct Own {
    me: String,
    key: Arc<Key>,
}

impl Own {
    fn act<T>(&self, run: impl FnOnce(&Hand) -> T) -> T {
        let sign = |text: &str| self.key.sign(text);
        run(&Hand {
            me: &self.me,
            wall: now_ms(),
            sign: &sign,
        })
    }
}

impl File {
    /// 记下名单里的哪台说自己是谁。
    fn meet(&mut self, own: &Own, got: &Got) {
        if let Some(server) = got.server
            && !got.key.is_empty()
            && got.from != own.me
        {
            let now = Direct {
                machine: got.from.into(),
                key: got.key.into(),
            };
            self.direct.insert(server.into(), now);
        }
    }

    /// 主机名单里没有了的，记着的公钥去掉。
    fn tidy(&mut self, store: &Store) {
        self.ledger.regroup();
        self.direct.retain(|id, _| store.server(id).is_some());
    }

    /// 除了 [`Self::doing`] 都和 `other` 一样。
    fn same(&self, other: &File) -> bool {
        let File {
            one,
            was,
            ledger,
            direct,
            spare,
            doing: _,
            presets,
            look,
        } = self;
        (*ledger == other.ledger)
            && (one, was) == (&other.one, &other.was)
            && (direct, spare) == (&other.direct, &other.spare)
            && (presets, look) == (&other.presets, &other.look)
    }
}

/// 这台登录过去时 `machine` 自己报的公钥。名单里有几台说自己是它、报的却不一样：有一台是冒充的，不知道是哪台。
fn own_word<'a>(direct: &'a BTreeMap<String, Direct>, machine: &str) -> Option<&'a String> {
    let mut keys = (direct.values())
        .filter(|one| one.machine == machine)
        .map(|one| &one.key);
    let key = keys.next()?;
    keys.all(|other| other == key).then_some(key)
}

#[derive(Default)]
pub struct Kept {
    opened: bool,
    file: Stored<File>,
    key_file: Stored<keys::Kept>,
    key: Option<Arc<Key>>,
    /// 凭据管理器存不下的（[`File::spare`]）
    filed: Stored<Kepts>,
    /// 各家在用的密码，按 [`Secret::digest`]。每次记账重新读
    values: BTreeMap<String, Secret>,
    /// 上次记账读成了的几类
    ready: BTreeSet<Class>,
    /// 这次运行读成过的几类
    read: BTreeSet<Class>,
    /// 读不成的几类和原因（只报一次）
    unread: BTreeMap<Class, String>,
    /// 还没换上的：键 → 原因，空着是正在做
    errors: BTreeMap<String, String>,
    /// 换过了，读回来还不一样的：键 → 换成的是什么。没变就不反复换
    odd: BTreeMap<String, Option<Fields>>,
    /// 可能换到一半的几条，下次记账不算这台改的：上次死在半路的、换插件时连带要换的
    halfway: BTreeSet<String>,
}

impl Kept {
    fn own(&mut self, shared: &Shared) -> Result<Own> {
        self.file.ready()?;
        let key = match &self.key {
            Some(key) => key.clone(),
            None => {
                let key = Arc::new(Key::open(&mut self.key_file)?);
                self.key.insert(key).clone()
            }
        };
        Ok(Own {
            me: shared.workspaces.machine().to_string(),
            key,
        })
    }

    /// 记账；`got` 是别的主机给的，并进来；然后照账上的把在用的换好。没换成的记下原因，下次再换。
    pub fn settle(&mut self, shared: &Shared, got: Option<&Got>) -> Result<()> {
        let own = self.own(shared)?;
        let mut file = self.file.get().clone();
        let upgrading = !file.one;
        if upgrading {
            let old = super::unify::old(shared);
            file.ledger.reopen(&old.off, &old.alone);
            super::unify::spread(shared, &own.me)?;
            (file.one, file.was) = (true, true);
        }
        file.tidy(&shared.workspaces.get());
        if let Some(got) = got {
            file.meet(&own, got);
        }
        for round in 0..ROUNDS {
            self.record(shared, &own, &mut file);
            if round == 0
                && let Some(got) = got
            {
                self.merge(&own, &mut file, got);
            }
            if !self.follow(shared, &mut file)? {
                break;
            }
        }
        self.sweep(&mut file);
        file.doing = self.halfway.clone();
        self.save(&file)?;
        if upgrading {
            super::unify::done(shared);
        }
        Ok(())
    }

    /// 只是换完了几条的不另写一遍：有一条一直换不上时，每次记账都要写两遍盘。
    fn save(&mut self, file: &File) -> Result<()> {
        let now = self.file.get();
        match now.same(file) && now.doing.is_superset(&file.doing) {
            true => Ok(()),
            false => self.file.change(|now| *now = file.clone()),
        }
    }

    /// 读各家现在在用的，记账。
    fn record(&mut self, shared: &Shared, own: &Own, file: &mut File) {
        self.values.clear();
        self.ready.clear();
        for class in homes::CLASSES {
            let home = match homes::read(shared, class, &file.ledger) {
                Ok(home) => home,
                Err(err) => {
                    if self.unread.get(&class) != Some(&err) {
                        crate::daemon::log(&format!("Sync: could not read {}: {err}", class.id()));
                        self.unread.insert(class, err);
                    }
                    continue;
                }
            };
            self.unread.remove(&class);
            let first = self.read.insert(class);
            file.ledger.aside(class, home.aside);
            match home.mark {
                Some(mark) => {
                    let kept = match class {
                        Class::Look => &mut file.look,
                        _ => &mut file.presets,
                    };
                    if kept.is_after(&mark) {
                        crate::daemon::log(&format!(
                            "Sync: older state file detected, restoring {} from ledger",
                            class.id()
                        ));
                        file.ledger.recover(class, &home.items, true);
                        *kept = mark;
                    } else if kept.digest != mark.digest {
                        *kept = mark;
                    }
                }
                None if first => file.ledger.recover(class, &home.items, false),
                None => {}
            }
            let ours = |key: &String| Kind::of(key).is_none_or(|kind| kind.class == class);
            let halfway: BTreeSet<String> = self.halfway.extract_if(.., |key| ours(key)).collect();
            file.ledger.retake(&halfway, &home.items);
            own.act(|hand| file.ledger.record(class, &home.items, hand));
            self.values.extend(home.secrets);
            self.ready.insert(class);
        }
    }

    /// 并进别的主机给的。
    fn merge(&mut self, own: &Own, file: &mut File, got: &Got) {
        let Some(part) = got.part else {
            return;
        };
        own.act(|hand| {
            file.ledger.merge(&self.ready, part, hand);
            if file.was {
                file.ledger.attest(hand);
            }
        });
        let used = file.ledger.wanted();
        for (digest, secret) in &part.secrets {
            let missing = used.contains(digest) && !self.values.contains_key(digest);
            if missing && secret.digest() == *digest && !file.spare.contains(digest) {
                self.keep(file, digest, secret);
            }
        }
    }

    /// 照账上的换。回要不要重新记账再来一轮：换过的要记下文件改到了第几次（[`Mark`]）。
    fn follow(&mut self, shared: &Shared, file: &mut File) -> Result<bool> {
        let steps = file.ledger.steps(&self.ready);
        (self.errors).retain(|key, _| steps.iter().any(|step| step.key == *key));
        (self.odd).retain(|key, to| steps.iter().any(|step| step.key == *key && step.to == *to));
        homes::wanted(shared, &steps);
        if steps.is_empty() {
            return Ok(false);
        }
        // 先存账再换
        file.doing = steps.iter().map(|step| step.key.clone()).collect();
        file.doing.extend(self.halfway.iter().cloned());
        self.save(file)?;
        let mut again = false;
        for mut step in steps {
            let Some(kind) = Kind::of(&step.key).filter(|_| !self.odd.contains_key(&step.key))
            else {
                continue;
            };
            // 插件换了来源，原来那个存的密码它读不到：靠它做的几条接着换一遍
            let source = |fields: &Option<Fields>| fields.as_ref()?.get("source").cloned();
            let leaning = match kind.id == ledger::PLUGIN && source(&step.from) != source(&step.to)
            {
                true => file.ledger.leaning(ledger::id_of(&step.key)),
                false => Vec::new(),
            };
            self.spare_all(file, &leaning);
            let wanted: Vec<String> = (step.to.iter().flat_map(ledger::hidden))
                .map(|(_, digest)| digest.to_string())
                .collect();
            let secrets: BTreeMap<String, Secret> = (wanted.iter())
                .filter_map(|digest| Some((digest.clone(), self.value(digest)?)))
                .collect();
            let done = match wanted.iter().all(|digest| secrets.contains_key(digest)) {
                false => Err(Held::Failed(tr("尚未收到密码、令牌").to_string())),
                true => homes::apply(
                    shared,
                    &Swap {
                        step: &step,
                        secrets: &secrets,
                        folded: &|key| file.ledger.folded(key),
                    },
                ),
            };
            if let Ok(_) | Err(Held::Part(_)) = done {
                self.halfway.extend(leaning);
                // 加上、去掉一个预设会连着动先后和默认的那个：不是这台改的
                if kind.id == ledger::PRESET {
                    self.halfway.insert(ledger::key(ledger::DEFAULT, "default"));
                }
            }
            match done {
                Ok(now) => {
                    self.errors.remove(&step.key);
                    if now != step.to {
                        crate::daemon::log(&format!(
                            "Sync: {} differs from ledger after applying update",
                            step.key
                        ));
                        let why = tr("更新后仍与其他主机不同").to_string();
                        self.errors.insert(step.key.clone(), why);
                        self.odd.insert(step.key.clone(), step.to);
                    }
                    step.to = now;
                    file.ledger.applied(&step);
                    again = true;
                }
                Err(Held::Part(now)) => {
                    step.to = now;
                    file.ledger.applied(&step);
                    again = true;
                }
                Err(Held::Moved) => again = true,
                Err(Held::Busy) => drop(self.errors.insert(step.key, String::new())),
                Err(Held::Failed(why)) => {
                    if self.errors.get(&step.key) != Some(&why) {
                        crate::daemon::log(&format!("Sync: could not apply {}: {why}", step.key));
                    }
                    self.errors.insert(step.key, why);
                }
            }
        }
        Ok(again)
    }

    // ---------- 还没用上的密码 ----------

    /// 这几条在用的密码另存一份。
    fn spare_all(&mut self, file: &mut File, keys: &[String]) {
        let used = (keys.iter()).filter_map(|key| file.ledger.used(key));
        let used: BTreeSet<String> = (used.flat_map(ledger::hidden))
            .map(|(_, digest)| digest.to_string())
            .filter(|digest| !file.spare.contains(digest))
            .collect();
        for digest in used {
            if let Some(secret) = self.values.get(&digest).cloned() {
                self.keep(file, &digest, &secret);
            }
        }
    }

    fn keep(&mut self, file: &mut File, digest: &str, secret: &Secret) {
        let mut all = self.filed.get().clone();
        let account = ("", secret.binding.as_str());
        let stored = match RING.put(&mut all, digest, account, &secret.value) {
            true => self.filed.change(|now| *now = all),
            false => Ok(()),
        };
        match stored {
            Ok(()) => drop(file.spare.insert(digest.to_string())),
            Err(err) => {
                crate::daemon::log(&format!("Sync: could not store received password: {err:#}"))
            }
        }
    }

    /// 手上有的：各家在用的，或者存在这里的。
    fn value(&mut self, digest: &str) -> Option<Secret> {
        if let Some(secret) = self.values.get(digest) {
            return Some(secret.clone());
        }
        let secret = match self.filed.get().get(digest) {
            Some(Filed::Bound { secret, binding }) => Secret {
                value: secret.clone(),
                binding: binding.clone(),
            },
            Some(Filed::Legacy(_)) => return None,
            None => {
                let entry = RING.stored(digest).ok()?.into_iter().next()?;
                Secret {
                    value: entry.secret,
                    binding: entry.binding.unwrap_or_default(),
                }
            }
        };
        (secret.digest() == digest).then_some(secret)
    }

    /// 用上了的、没人要了的，这里不留。
    fn sweep(&mut self, file: &mut File) {
        let used = file.ledger.wanted();
        let idle = |digest: &&String| !used.contains(*digest) || self.values.contains_key(*digest);
        let idle: Vec<String> = file.spare.iter().filter(idle).cloned().collect();
        for digest in idle {
            let gone =
                RING.forget(&digest)
                    .and_then(|()| match self.filed.get().contains_key(&digest) {
                        true => self.filed.change(|all| drop(all.remove(&digest))),
                        false => Ok(()),
                    });
            match gone {
                Ok(()) => drop(file.spare.remove(&digest)),
                Err(err) => crate::daemon::log(&format!(
                    "Sync: could not delete obsolete password: {err:#}"
                )),
            }
        }
    }

    // ---------- 给别的主机的 ----------

    /// 这台的公钥；密钥读不出来的是空的。
    pub fn public(&mut self, shared: &Shared) -> String {
        self.own(shared)
            .map(|own| own.key.public())
            .unwrap_or_default()
    }

    /// 签名用的密钥。
    pub fn signer(&mut self, shared: &Shared) -> Result<Arc<Key>> {
        Ok(self.own(shared)?.key)
    }

    /// `machine` 的公钥，这台登录过去时亲自问到的。
    pub fn direct_key_of(&mut self, machine: &str) -> Option<String> {
        own_word(&self.file.get().direct, machine).cloned()
    }

    /// `classes` 里记过账的几类的摘要。
    pub fn digests(&mut self, classes: &BTreeSet<Class>) -> Digests {
        let ledger = &self.file.get().ledger;
        (self.ready.intersection(classes))
            .map(|class| (class.id().to_string(), ledger.digest(*class)))
            .collect()
    }

    /// 给对方的一份：`whole` 几类整份，连同用到的密码；`need` 是它缺的。
    pub fn part(&mut self, whole: &BTreeSet<Class>, need: &BTreeSet<String>) -> Option<Part> {
        let ledger = &self.file.get().ledger;
        let mut part = ledger.part(whole);
        let mut digests = ledger.secrets(whole);
        digests.extend(
            ledger
                .secrets(&Class::ALL.into())
                .intersection(need)
                .cloned(),
        );
        for digest in digests {
            if let Some(secret) = self.value(&digest) {
                part.secrets.insert(digest, secret);
            }
        }
        (part != Part::default()).then_some(part)
    }

    /// 账上有、手上没有的密码。
    pub fn need(&mut self) -> BTreeSet<String> {
        let used = self.file.get().ledger.secrets(&Class::ALL.into());
        (used.into_iter())
            .filter(|digest| self.value(digest).is_none())
            .collect()
    }

    /// 这几类和别的主机的一样了。
    pub fn met(&mut self, classes: &BTreeSet<Class>) -> Result<()> {
        let mut file = self.file.get().clone();
        for class in classes {
            file.ledger.met(*class);
        }
        self.save(&file)
    }

    /// `key` 换过了还不一样的，再换一次。
    pub fn retry(&mut self, key: &str) {
        self.odd.remove(key);
    }

    // ---------- 给各端看的 ----------

    /// 填进 `status` 里归这几类的。
    pub fn fill(&mut self, shared: &Shared, status: &mut Status) {
        let Ok(own) = self.own(shared) else {
            return;
        };
        let ledger = &self.file.get().ledger;
        status.code = sync::code(&own.key.public());
        for step in ledger.steps(&self.ready) {
            let at = match (ledger.rows.get(&step.key), ledger.gone.get(&step.key)) {
                (Some(row), _) => row.latest().clone(),
                (None, Some(grave)) => grave.seal.at.clone(),
                (None, None) => Stamp::default(),
            };
            let fields = step.to.as_ref().or(step.from.as_ref());
            status.items.push(Item {
                name: ledger::called(&step.key, &fields.map(ledger::name_of).unwrap_or_default()),
                at,
                used: step.from.as_ref().map(sync::shown),
                agreed: step.to.as_ref().map(sync::shown),
                error: self.errors.get(&step.key).cloned().unwrap_or_default(),
                key: step.key,
            });
        }
        let ready = self.ready.clone();
        status.digests.extend(self.digests(&ready));
    }
}
