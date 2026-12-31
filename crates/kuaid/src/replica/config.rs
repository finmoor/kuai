//! 「远程」页以外的几类：记账、并进别的主机给的、把在用的换好。规则见 [`fr_core::ledger`]，各类存在哪、怎么读
//! 写见 [`super::homes`]。
//!
//! 一次只有一个人在做（[`Config::lock`]），等别的主机回话时不占着。账存在 `sync.json`。手上有、还没用上的
//! 密码存在凭据管理器或 `sync-secrets.json`（[`crate::keyring`]），用上以后在各家自己那里，这里的删掉。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::ledger::{
    self, Claim, Class, Doubt, Fields, Hand, Kind, Ledger, Part, Secret, Trusts,
};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::replica::{Member, Stamp};
use fr_core::store::{Store, now_ms};
use fr_core::sync::{self, Digests, Item, State, Status, Vouch};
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

/// 登录这台来同步过的，它改的直接用；隔这么久没再来就不了（毫秒）
const LOGIN_KEPT: u64 = 30 * 24 * 60 * 60 * 1000;
/// 它又来了，隔这么久才重记一次时刻
const LOGIN_NOTED: u64 = 24 * 60 * 60 * 1000;
/// 用户在别的主机的窗口里改了以后，等那处改动传来的时限
const VOUCHED: Duration = Duration::from_secs(10 * 60);
/// 换过、或者换的时候在用的又变了：重新记账再看，最多这么几轮
const ROUNDS: usize = 5;
/// 各类最近的更改给各端几处
const CHANGES: usize = 20;

/// 这几类的账，和做到哪了。
#[derive(Default)]
pub struct Config(Mutex<Kept>);

impl Config {
    pub fn lock(&self, shared: &Shared) -> MutexGuard<'_, Kept> {
        let mut kept = self.0.locked();
        if !kept.opened {
            let beside = |name| shared.workspaces.path().with_file_name(name);
            kept.file = Stored::open(beside(FILE));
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
    ledger: Ledger,
    /// 登录这台来同步过的，它们改的直接用。这台登录过去的（[`Self::direct`]）也是
    logins: BTreeMap<String, Login>,
    /// 核对过设备码的：机器标识 → 公钥
    trusted: BTreeMap<String, String>,
    /// 用户说了不直接采用的，直接连过的也一样；改回来的时候照这里记的
    refused: BTreeMap<String, Login>,
    /// 名单里各台（编号）连上时说自己是哪台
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
struct Login {
    key: String,
    /// 最近一次来的时刻（Unix 毫秒），隔 [`LOGIN_NOTED`] 记一次
    at: u64,
}

impl Login {
    fn is_kept(&self) -> bool {
        now_ms() < self.at + LOGIN_KEPT
    }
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
    /// 用这台的身份动账；`run` 的最后一项说信得过谁。
    fn act<T>(&mut self, own: &Own, run: impl FnOnce(&mut Ledger, &Hand, Trusts) -> T) -> T {
        let File {
            ledger,
            logins,
            trusted,
            refused,
            direct,
            ..
        } = self;
        let public = own.key.public();
        let trusts = |claim: &Claim| {
            let login = logins.get(claim.by).filter(|login| login.is_kept());
            let dialed = (!refused.contains_key(claim.by)).then(|| own_word(direct, claim.by));
            let keys = match claim.by == own.me {
                true => [Some(&public), None, None],
                false => [
                    trusted.get(claim.by),
                    login.map(|login| &login.key),
                    dialed.flatten(),
                ],
            };
            (keys.into_iter().flatten()).any(|key| keys::verify(key, claim.text, claim.sig))
        };
        own.act(|hand| run(ledger, hand, &trusts))
    }

    /// `claim` 真是它说的那台写的：那台的公钥是它自己报的，或者用户核对过。信不信得过是另一回事。
    fn is_known(&self, own: &Own, claim: &Claim) -> bool {
        let public = own.key.public();
        let logins = [&self.logins, &self.refused].map(|all| Some(&all.get(claim.by)?.key));
        let keys = match claim.by == own.me {
            true => vec![&public],
            false => ([self.trusted.get(claim.by), self.direct_key(claim.by)].into_iter())
                .chain(logins)
                .flatten()
                .collect(),
        };
        (keys.into_iter()).any(|key| keys::verify(key, claim.text, claim.sig))
    }

    fn direct_key(&self, machine: &str) -> Option<&String> {
        own_word(&self.direct, machine)
    }

    fn direct_keys(&self, machine: &str) -> impl Iterator<Item = &String> {
        words(&self.direct, machine)
    }

    /// 记下是谁给的。回它给的是不是直接用：登录这台来的，用户没说不行的。
    fn meet(&mut self, own: &Own, got: &Got) -> bool {
        let refused = self.refused.contains_key(got.from);
        let known = !got.key.is_empty() && got.from != own.me;
        if let Some(server) = got.server {
            let now = Direct {
                machine: got.from.into(),
                key: got.key.into(),
            };
            if known {
                self.direct.insert(server.into(), now);
            }
            return false;
        }
        if known {
            let login = match refused {
                true => self.refused.entry(got.from.into()).or_default(),
                false => self.logins.entry(got.from.into()).or_default(),
            };
            let now = now_ms();
            if login.key != got.key || now >= login.at + LOGIN_NOTED {
                *login = Login {
                    key: got.key.into(),
                    at: now,
                };
            }
        }
        !refused
    }

    /// 主机名单里没有了的、从同步里去掉了的，记着的公钥都去掉。用户说了不直接采用的留着：它再来也还是不。
    fn tidy(&mut self, store: &Store) {
        self.ledger.regroup();
        self.direct.retain(|id, _| store.server(id).is_some());
        let members = &store.replica.members;
        let gone = |machine: &String| members.get(machine).is_some_and(Member::is_gone);
        self.trusted.retain(|machine, _| !gone(machine));
        self.logins.retain(|machine, _| !gone(machine));
    }

    /// 除了 [`Self::doing`] 都和 `other` 一样。
    fn same(&self, other: &File) -> bool {
        let File {
            ledger,
            logins,
            trusted,
            refused,
            direct,
            spare,
            doing: _,
            presets,
            look,
        } = self;
        (*ledger == other.ledger)
            && (logins, trusted, refused) == (&other.logins, &other.trusted, &other.refused)
            && (direct, spare) == (&other.direct, &other.spare)
            && (presets, look) == (&other.presets, &other.look)
    }
}

/// 这台登录过去时 `machine` 自己报的公钥。名单里有几台说自己是它、报的却不一样：有一台是冒充的，不知道是哪台。
fn own_word<'a>(direct: &'a BTreeMap<String, Direct>, machine: &str) -> Option<&'a String> {
    let mut keys = words(direct, machine);
    let key = keys.next()?;
    keys.all(|other| other == key).then_some(key)
}

fn words<'a>(
    direct: &'a BTreeMap<String, Direct>,
    machine: &str,
) -> impl Iterator<Item = &'a String> {
    (direct.values())
        .filter(move |one| one.machine == machine)
        .map(|one| &one.key)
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
    vouched: Vec<(Instant, Vouch)>,
    /// 等人确认启用的插件：启用以后连它的设置一起采用
    adopting: BTreeMap<String, Stamp>,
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
        file.tidy(&shared.workspaces.get());
        let login = got.is_some_and(|got| file.meet(&own, got));
        // 并的时候对上了就不算没对过了，先记下来
        let mut fresh = BTreeSet::new();
        for round in 0..ROUNDS {
            self.record(shared, &own, &mut file);
            if round == 0 {
                fresh = homes::CLASSES.into();
                fresh.retain(|class| file.ledger.is_fresh(*class));
                if let Some(got) = got {
                    self.merge(shared, &own, &mut file, (got, login));
                }
            }
            self.confirm(&own, &mut file);
            if !self.follow(shared, &own, &mut file, &fresh)? {
                break;
            }
        }
        self.sweep(&mut file);
        file.doing = self.halfway.clone();
        self.save(&file)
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

    /// 并进别的主机给的，两台都开着的几类。`login`：它给的直接用。
    fn merge(&mut self, shared: &Shared, own: &Own, file: &mut File, (got, login): (&Got, bool)) {
        let Some(part) = got.part else {
            return;
        };
        let replica = shared.workspaces.get().replica;
        let classes: BTreeSet<Class> = (sync::both(&replica, &own.me, got.from).into_iter())
            .filter(|class| self.ready.contains(class))
            .collect();
        own.act(|hand| file.ledger.merge(&classes, part, login, hand));
        let used = file.ledger.wanted();
        for (digest, secret) in &part.secrets {
            let missing = used.contains(digest) && !self.values.contains_key(digest);
            if missing && secret.digest() == *digest && !file.spare.contains(digest) {
                self.keep(file, digest, secret);
            }
        }
    }

    /// 用户在别处已经点过头的，直接采用。
    fn confirm(&mut self, own: &Own, file: &mut File) {
        self.vouched.retain(|(at, _)| at.elapsed() < VOUCHED);
        (self.vouched).retain(|(_, one)| !file.ledger.vouch(&one.key, &one.by, one.now.as_ref()));
        if self.adopting.is_empty() {
            return;
        }
        file.act(own, |ledger, hand, trusts| {
            let doubts = ledger.doubts(trusts);
            self.adopting.retain(|key, seen| {
                let Some(doubt) = doubts.iter().find(|doubt| doubt.key == *key) else {
                    return true;
                };
                // 代码还等着确认；或者后来又改了，不是看到的那次
                if doubt.groups.contains(&ledger::CODE) || doubt.at > *seen {
                    return true;
                }
                !ledger.adopt(key, &doubt.at, hand, trusts)
            });
        });
    }

    /// 照账上的换。回要不要重新记账再来一轮：换过的要记下文件改到了第几次（[`Mark`]）。`fresh`：这几类原来就有的
    /// 还没和别的主机对过。
    fn follow(
        &mut self,
        shared: &Shared,
        own: &Own,
        file: &mut File,
        fresh: &BTreeSet<Class>,
    ) -> Result<bool> {
        let replica = shared.workspaces.get().replica;
        let classes: BTreeSet<Class> = (self.ready.iter().copied())
            .filter(|class| replica.on(*class, &own.me))
            .collect();
        let steps = file.act(own, |ledger, _, trusts| ledger.steps(&classes, trusts));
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
                        fresh: fresh.contains(&kind.class),
                        folded: &|key| file.ledger.folded(key),
                        foreign: (file.ledger.rows.get(&step.key))
                            .is_some_and(|row| row.meta.born().by != own.me),
                    },
                ),
            };
            if let Ok(_) | Err(Held::Part(_)) = done {
                self.halfway.extend(leaning);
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
        self.file.get().direct_key(machine).cloned()
    }

    /// `classes` 里记过账的几类的摘要。
    pub fn digests(&mut self, classes: &BTreeSet<Class>) -> Digests {
        let ledger = &self.file.get().ledger;
        (self.ready.intersection(classes))
            .map(|class| (class.id().to_string(), ledger.digest(*class)))
            .collect()
    }

    /// 给对方的一份：`whole` 几类整份，连同用到的密码；`need` 是它缺的，只给 `may` 几类里用到的。
    pub fn part(
        &mut self,
        whole: &BTreeSet<Class>,
        may: &BTreeSet<Class>,
        need: &BTreeSet<String>,
    ) -> Option<Part> {
        let ledger = &self.file.get().ledger;
        let mut part = ledger.part(whole);
        let mut digests = ledger.secrets(whole);
        digests.extend(ledger.secrets(may).intersection(need).cloned());
        for digest in digests {
            if let Some(secret) = self.value(&digest) {
                part.secrets.insert(digest, secret);
            }
        }
        (part != Part::default()).then_some(part)
    }

    /// 账上有、手上没有的密码。
    pub fn need(&mut self, classes: &BTreeSet<Class>) -> BTreeSet<String> {
        let used = self.file.get().ledger.secrets(classes);
        (used.into_iter())
            .filter(|digest| self.value(digest).is_none())
            .collect()
    }

    /// 这台没在用的几条（[`Part::doubt`]）。
    pub fn doubt(&mut self, classes: &BTreeSet<Class>) -> BTreeSet<String> {
        self.file.get().ledger.part(classes).doubt
    }

    /// 这几类和别的主机的一样了。
    pub fn met(&mut self, classes: &BTreeSet<Class>) -> Result<()> {
        let mut file = self.file.get().clone();
        for class in classes {
            file.ledger.met(*class);
        }
        self.save(&file)
    }

    // ---------- 人来定的 ----------

    /// 先记到最新，照 `run` 改账，再照账上的换。`run` 回 false 是看到的已经不是现在的了。
    pub fn decide(
        &mut self,
        shared: &Shared,
        run: impl FnOnce(&mut Ledger, &Hand, Trusts) -> bool,
    ) -> Result<()> {
        self.settle(shared, None)?;
        let own = self.own(shared)?;
        let mut file = self.file.get().clone();
        if !file.act(&own, run) {
            return Err(moved());
        }
        self.save(&file)?;
        self.settle(shared, None)
    }

    /// `fields` 里的密码，手上有的（摘要 → 值）。
    pub fn secrets_of(&mut self, fields: &Fields) -> BTreeMap<String, Secret> {
        (ledger::hidden(fields))
            .filter_map(|(_, digest)| Some((digest.to_string(), self.value(digest)?)))
            .collect()
    }

    /// `key` 换过了还不一样的，再换一次。
    pub fn retry(&mut self, key: &str) {
        self.odd.remove(key);
    }

    /// 等人采用的 `key`，改动是 `seen` 那次的。
    pub fn doubt_of(&mut self, shared: &Shared, key: &str, seen: &Stamp) -> Result<Doubt> {
        self.settle(shared, None)?;
        let own = self.own(shared)?;
        let mut file = self.file.get().clone();
        let doubts = file.act(&own, |ledger, _, trusts| ledger.doubts(trusts));
        (doubts.into_iter())
            .find(|doubt| doubt.key == key && doubt.at == *seen)
            .ok_or_else(moved)
    }

    /// `key` 的插件拿来了，等人确认启用：启用以后连设置一起采用。
    pub fn adopting(&mut self, key: &str, seen: &Stamp) {
        self.adopting.insert(key.into(), seen.clone());
    }

    /// 用户在 `by` 那台的窗口里亲手改的。
    pub fn vouch(&mut self, one: Vouch) {
        self.vouched.push((Instant::now(), one));
    }

    /// `machine` 的更改以后直接采用（`on`），或者不直接采用：它登录这台来的也一样。
    ///
    /// 和它直接连过的，信它自己报的公钥。经别的主机转来认识的，公钥是 `known`（名单里写的），谁都写得出来，
    /// 要和用户看到的设备码 `code` 对得上；写了设备码的一定核对。
    pub fn trust(&mut self, machine: &str, on: bool, known: &str, code: &str) -> Result<()> {
        self.file.ready()?;
        let mut file = self.file.get().clone();
        let login = (file.refused.remove(machine)).or(file.logins.remove(machine));
        if !on {
            (file.refused).insert(machine.into(), login.unwrap_or_default());
            file.trusted.remove(machine);
            return self.save(&file);
        }
        let login = login.filter(Login::is_kept);
        let key = match code.trim() {
            "" => file.direct_key(machine).cloned(),
            code => {
                let plain = |code: &str| -> String {
                    let code = code.chars().filter(char::is_ascii_alphanumeric);
                    code.map(|c| c.to_ascii_uppercase()).collect()
                };
                let keys: BTreeSet<&str> = (file.direct_keys(machine).map(String::as_str))
                    .chain(login.iter().map(|login| login.key.as_str()))
                    .chain([known])
                    .filter(|key| !key.is_empty())
                    .collect();
                anyhow::ensure!(!keys.is_empty(), tr("尚未收到该主机的设备码"));
                let key = (keys.into_iter()).find(|key| plain(&sync::code(key)) == plain(code));
                Some(key.ok_or_else(|| bad(tr("设备码不一致")))?.to_string())
            }
        };
        if key.is_none() && login.is_none() {
            return Err(bad(tr("请填写该主机的设备码")));
        }
        (file.trusted).extend(key.map(|key| (machine.to_string(), key)));
        (file.logins).extend(login.map(|login| (machine.to_string(), login)));
        self.save(&file)
    }

    /// 用户说了不直接采用 `machine` 的更改。
    pub fn refuses(&mut self, machine: &str) -> bool {
        self.file.get().refused.contains_key(machine)
    }

    // ---------- 给各端看的 ----------

    /// 填进 `status` 里归这几类的。
    pub fn fill(&mut self, shared: &Shared, status: &mut Status) {
        let Ok(own) = self.own(shared) else {
            return;
        };
        let mut file = self.file.get().clone();
        let replica = shared.workspaces.get().replica;
        let on: BTreeSet<Class> = (self.ready.iter().copied())
            .filter(|class| replica.on(*class, &own.me))
            .collect();
        let (doubts, steps) = file.act(&own, |ledger, _, trusts| {
            (ledger.doubts(trusts), ledger.steps(&on, trusts))
        });
        status.code = sync::code(&own.key.public());
        status.digests.extend(self.digests(&on));
        let ledger = &file.ledger;
        let knows = |claim: &Claim| file.is_known(&own, claim);
        let within = |key: &str| Kind::of(key).is_some_and(|kind| on.contains(&kind.class));
        let named = |key: &str| {
            let fields = ledger
                .used(key)
                .or(ledger.rows.get(key).map(|row| &row.fields));
            ledger::called(key, &fields.map(ledger::name_of).unwrap_or_default())
        };
        let mut items: BTreeMap<String, Item> = BTreeMap::new();
        for step in steps {
            let at = match (ledger.rows.get(&step.key), ledger.gone.get(&step.key)) {
                (Some(row), _) => row.latest().clone(),
                (None, Some(grave)) => grave.seal.at.clone(),
                (None, None) => Stamp::default(),
            };
            let one = Item {
                name: named(&step.key),
                state: State::Working,
                at,
                used: step.from.as_ref().map(sync::shown),
                agreed: step.to.as_ref().map(sync::shown),
                error: self.errors.get(&step.key).cloned().unwrap_or_default(),
                unsure: false,
                key: step.key,
            };
            items.insert(one.key.clone(), one);
        }
        for doubt in doubts.into_iter().filter(|doubt| within(&doubt.key)) {
            let one = Item {
                name: named(&doubt.key),
                state: State::Pending,
                unsure: !ledger.signed(&doubt, &knows),
                at: doubt.at,
                used: doubt.used.as_ref().map(sync::shown),
                agreed: doubt.offered.as_ref().map(sync::shown),
                error: String::new(),
                key: doubt.key,
            };
            items.insert(one.key.clone(), one);
        }
        for key in ledger.alone.iter().filter(|key| within(key)) {
            let agreed = ledger.rows.get(key);
            let one = Item {
                key: key.clone(),
                name: named(key),
                state: State::Alone,
                at: agreed.map(|row| row.latest().clone()).unwrap_or_default(),
                used: ledger.used(key).map(sync::shown),
                agreed: agreed.map(|row| sync::shown(&row.fields)),
                error: String::new(),
                unsure: false,
            };
            items.insert(key.clone(), one);
        }
        status.items = items.into_values().collect();
        for (key, fields) in ledger.in_use() {
            let Some(kind) = Kind::of(key) else {
                continue;
            };
            *status.counts.entry(kind.id.to_string()).or_default() += 1;
            let secrets = status.secrets.entry(kind.class.id().to_string());
            *secrets.or_default() += ledger::hidden(fields).count();
        }
        for class in homes::CLASSES {
            let changes = ledger.changes(class, CHANGES);
            if !changes.is_empty() {
                status.changes.insert(class.id().to_string(), changes);
            }
        }
        let dialed = (file.direct.values())
            .map(|one| &one.machine)
            .filter(|machine| !file.refused.contains_key(*machine))
            .filter(|machine| file.direct_key(machine).is_some());
        status.logins = (file.logins.iter())
            .filter(|(_, login)| login.is_kept())
            .map(|(machine, _)| machine)
            .chain(dialed)
            .cloned()
            .collect();
        // 它换了密钥的，之后改的对不上了，要重新点
        status.trusted = (file.trusted.iter())
            .filter(|(machine, key)| file.direct_key(machine).is_none_or(|now| now == *key))
            .map(|(machine, _)| machine.clone())
            .collect();
    }
}

fn bad(why: &str) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, why).into()
}

fn moved() -> anyhow::Error {
    ApiError::new(ErrorCode::Conflict, tr("数据已被修改。请刷新后重试。")).into()
}
