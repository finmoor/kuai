//! 登录权：名单里的哪台能登录哪台（界面上是每台主机的「可连接其他主机」）。
//!
//! 登录权是签了名的字据（[`Pass`]），跟着名单在各台之间传，谁转来的都一样。一台只听自己放行了的主机（[`Admitted`]，只存在
//! 本机）和自己签的：没放行的签什么都不作数，加过的服务器被攻破了，也不能让谁登录这台。
//!
//! - 放行是逐条落地的，落地了不回算：撤掉一台，不影响它先前引荐的；撤掉以后它再签的、补签成以前的，都不作数。
//! - 撤掉过又放回来的，只听它放回来以后签的（[`Admit::since`]）：不然两台互相移除过，放回来一台，它当时签的又把另一台
//!   踢了出去。
//! - 签名公钥跟着放行一起记下（[`Admit::key`]），以后只认它：名单里各台自报的公钥谁都能转，不能拿来验字据。
//! - 自己给自己签的只有两种用处：说自己退出，算数；说自己可登录，是一次请求（[`Passes::asks`]），等别的主机允许。
//!
//! 这里只算，不碰文件、不联网；签名由调的一方验（`kuaid` 的 `let_in`）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::replica::Stamp;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PassState {
    /// 可以登录其他主机
    Login,
    /// 不能登录其他主机
    #[default]
    None,
    /// 从名单里移除了
    Removed,
}

impl PassState {
    pub fn id(self) -> &'static str {
        match self {
            PassState::Login => "login",
            PassState::None => "none",
            PassState::Removed => "removed",
        }
    }
}

/// 一台主机的登录权，由另一台签。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    pub state: PassState,
    /// 它签名用的公钥
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// 它登录用的公钥（`authorized_keys` 里的类型和内容）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
    /// 移除的：由哪台（机器标识）接替，重装系统的新、旧两台。指着它的改指那台
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub heir: String,
    /// 什么时候定的；`by` 是签的那台
    pub at: Stamp,
    pub sig: String,
}

impl Pass {
    /// 签的是这一段。
    pub fn text(&self, machine: &str) -> String {
        let Pass {
            key,
            login,
            heir,
            at,
            ..
        } = self;
        let state = self.state.id();
        format!(
            "kuai-pass\n{machine}\n{key}\n{login}\n{state}\n{heir}\n{}\n{}",
            at.at, at.by
        )
    }

    /// 还没签的一份。
    pub fn of(state: PassState) -> Pass {
        Pass {
            state,
            ..Pass::default()
        }
    }

    /// 可登录，两把公钥是 `key`、`login`。还没签。
    pub fn login(key: &str, login: &str) -> Pass {
        Pass {
            key: key.into(),
            login: login.into(),
            ..Pass::of(PassState::Login)
        }
    }
}

/// 放行了的一台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Admit {
    /// 它签名用的公钥：验它签的字据只认这一把
    pub key: String,
    /// 它登录用的公钥
    pub login: String,
    /// 照哪一刻定的放行的
    pub at: u64,
    /// 它这一刻以前签的不作数；没撤掉过的是 0
    #[serde(default, skip_serializing_if = "is_zero")]
    pub since: u64,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// 本机放行了哪几台（键是机器标识）。只归本机，不同步。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Admitted {
    pub hosts: BTreeMap<String, Admit>,
    /// 撤掉过的，和照哪一刻定的撤的
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub out: BTreeMap<String, u64>,
}

impl Admitted {
    /// `by` 在 `at` 签的作数。
    fn hears(&self, by: &str, at: u64) -> bool {
        (self.hosts.get(by)).is_some_and(|one| at >= one.since)
    }

    /// `pass` 是撤掉 `machine` 之前签的「可登录」：不作数，要重新允许。
    fn past(&self, machine: &str, pass: &Pass) -> bool {
        let out = self.out.get(machine);
        pass.state == PassState::Login && out.is_some_and(|out| pass.at.at <= *out)
    }
}

/// 各台的登录权：机器标识 → 签的那台 → 字据。分开存，谁也盖不掉别人签的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Passes(pub BTreeMap<String, BTreeMap<String, Pass>>);

/// 听了新来的字据以后，本机要改的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settled {
    /// 新放行的、换了登录公钥的
    pub admit: Vec<String>,
    /// 不再放行的
    pub drop: Vec<String>,
}

impl Settled {
    pub fn is_empty(&self) -> bool {
        self.admit.is_empty() && self.drop.is_empty()
    }
}

/// 验签名：公钥、那段文字、签名。
pub type Verify<'a> = &'a dyn Fn(&str, &str, &str) -> bool;

impl Passes {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn put(&mut self, machine: &str, pass: Pass) {
        let by = pass.at.by.clone();
        self.0.entry(machine.into()).or_default().insert(by, pass);
    }

    /// 并进别处给的：各取后签的，时间戳晚过 `limit` 的不收。放行了的那台签的当场验，不对的不收；还没放行的先存着，放行了
    /// 再验（[`Self::settle`]）。返回变没变。
    pub fn merge(
        &mut self,
        theirs: &Passes,
        (me, admitted): (&str, &Admitted),
        limit: u64,
        verify: Verify,
    ) -> bool {
        let mut changed = false;
        for (machine, signed) in &theirs.0 {
            for (by, pass) in signed {
                // 自己签的只有自己写得了
                let known = by == me || pass.at.by != *by || pass.at.at > limit;
                let false_one = (admitted.hosts.get(by))
                    .is_some_and(|one| !verify(&one.key, &pass.text(machine), &pass.sig));
                let kept = self.0.get(machine).and_then(|kept| kept.get(by));
                if known || false_one || kept.is_some_and(|kept| kept.at >= pass.at) {
                    continue;
                }
                self.put(machine, pass.clone());
                changed = true;
            }
        }
        changed
    }

    /// 照现在手上的字据，本机该放行谁、不该再放行谁，改好 `admitted`。同一批里先签的先算：两台互相撤，先撤的算数。
    pub fn settle(&mut self, me: &str, admitted: &mut Admitted, verify: Verify) -> Settled {
        let before = admitted.clone();
        // 本机自己退出过：和别处一样，之前的都不作数
        let own = self.0.get(me).and_then(|signed| signed.get(me));
        if let Some(own) = own.filter(|own| own.state != PassState::Login) {
            let out = admitted.out.entry(me.into()).or_default();
            *out = own.at.at.max(*out);
        }
        loop {
            // 刚放行的那台以前签的，这时才验得了
            for (machine, signed) in &mut self.0 {
                signed.retain(|by, pass| {
                    (admitted.hosts.get(by))
                        .is_none_or(|one| verify(&one.key, &pass.text(machine), &pass.sig))
                });
            }
            self.0.retain(|_, signed| !signed.is_empty());
            let mut all: Vec<(&Stamp, &String, &Pass)> = (self.0.iter())
                .filter(|(machine, _)| *machine != me)
                .flat_map(|(machine, signed)| {
                    signed.values().map(move |one| (&one.at, machine, one))
                })
                .collect();
            all.sort_by_key(|(at, machine, _)| (*at, *machine));
            let next = all.into_iter().find_map(|(at, machine, pass)| {
                let kept = admitted.hosts.get(machine);
                let heard = at.by == me || admitted.hears(&at.by, at.at);
                // 说自己可登录只是请求；别的要比放行它的那一刻晚
                let fresh = kept.is_none_or(|kept| at.at > kept.at);
                let latest = self
                    .standing(machine, me, admitted)
                    .is_some_and(|one| one.at == *at);
                match pass.state {
                    PassState::Login => {
                        let same =
                            kept.is_some_and(|one| one.login == pass.login && one.key == pass.key);
                        let sound = !pass.login.is_empty() && !pass.key.is_empty();
                        (heard && at.by != *machine && fresh && latest && sound && !same)
                            .then(|| (machine.clone(), Ok(pass.clone())))
                    }
                    _ => {
                        let heard = heard || at.by == *machine;
                        (heard && kept.is_some() && fresh).then(|| (machine.clone(), Err(at.at)))
                    }
                }
            });
            let Some((machine, pass)) = next else {
                break;
            };
            match pass {
                Ok(pass) => {
                    // 只是换了登录公钥的，照原来的
                    let since = match admitted.hosts.get(&machine) {
                        Some(kept) => kept.since,
                        None if admitted.out.contains_key(&machine) => pass.at.at,
                        None => 0,
                    };
                    let admit = Admit {
                        key: pass.key,
                        login: pass.login,
                        at: pass.at.at,
                        since,
                    };
                    admitted.hosts.insert(machine, admit);
                }
                Err(at) => {
                    admitted.hosts.remove(&machine);
                    admitted.out.insert(machine, at);
                }
            }
        }
        Settled {
            admit: (admitted.hosts.iter())
                .filter(|(machine, one)| {
                    (before.hosts.get(*machine)).is_none_or(|was| was.login != one.login)
                })
                .map(|(machine, _)| machine.clone())
                .collect(),
            drop: (before.hosts.keys())
                .filter(|machine| !admitted.hosts.contains_key(*machine))
                .cloned()
                .collect(),
        }
    }

    /// `machine` 现在的登录权：本机放行了的、本机自己签的里面最新的；它自己签的只听退出。没有作数的是 None。
    pub fn standing(&self, machine: &str, me: &str, admitted: &Admitted) -> Option<&Pass> {
        (self.0.get(machine)?.iter())
            .filter(|(by, pass)| match *by == machine {
                true => pass.state != PassState::Login,
                false => *by == me || admitted.hears(by, pass.at.at),
            })
            .filter(|(_, pass)| !admitted.past(machine, pass))
            .map(|(_, pass)| pass)
            .max_by_key(|pass| &pass.at)
    }

    /// `machine` 现在能不能登录其他主机。撤掉以后没人重新允许的（又请求了也一样）还是不能；从没人说过是 None。
    pub fn state(&self, machine: &str, me: &str, admitted: &Admitted) -> Option<PassState> {
        let standing = self.standing(machine, me, admitted).map(|pass| pass.state);
        let out = admitted.out.contains_key(machine);
        standing.or_else(|| out.then_some(PassState::None))
    }

    /// 移除了的几台（不算 `me`），和各由哪台接替（没有的是空的）。
    pub fn removed(&self, me: &str, admitted: &Admitted) -> BTreeMap<String, String> {
        (self.0.keys())
            .filter(|machine| *machine != me)
            .filter_map(|machine| {
                let one = self.standing(machine, me, admitted)?;
                (one.state == PassState::Removed).then(|| (machine.clone(), one.heir.clone()))
            })
            .collect()
    }

    /// 有别的主机（不是它自己、不是 `me`）说 `machine` 可登录，不管本机听不听那台的：它本来就在登录别的主机，不能当成刚添加
    /// 的服务器。只用来决定要不要替它定默认，不放行谁。
    pub fn vouched(&self, machine: &str, me: &str) -> bool {
        (self.0.get(machine).into_iter().flatten())
            .any(|(by, pass)| by != machine && by != me && pass.state == PassState::Login)
    }

    /// `machine` 请求登录其他主机，还没人答复。
    pub fn asks(&self, machine: &str, me: &str, admitted: &Admitted) -> bool {
        let own = self.0.get(machine).and_then(|signed| signed.get(machine));
        let answered = self.standing(machine, me, admitted);
        own.is_some_and(|own| {
            own.state == PassState::Login && answered.is_none_or(|one| own.at > one.at)
        })
    }
}

/// `host.enter` 的参数：登录进来的主机说自己是谁，以后凭 `login` 那把钥匙登录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enter {
    /// 机器标识
    pub machine: String,
    /// 签名用的公钥
    pub key: String,
    /// 登录用的公钥
    pub login: String,
}

/// `host.enter` 的回答。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entered {
    /// 公钥已经写好，可以凭钥匙登录了；没有的要在那台上以管理员身份写
    pub ready: bool,
    /// 回答的这台自己能登录其他主机
    #[serde(default)]
    pub can: bool,
}

/// `host.pass` 的参数：允许、不允许 `machine` 登录其他主机，或者从名单里移除它。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassAsk {
    pub machine: String,
    /// `machine` 空着时：名单里的编号。刚添加、还没连上的那台不知道是哪台机器，允许先记着，连上了再办
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    pub state: PassState,
    /// 用户核对过的设备码（[`crate::sync::code`]）：这台没亲自连过 `machine` 时要
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
}

#[cfg(test)]
#[path = "pass_tests.rs"]
mod tests;
