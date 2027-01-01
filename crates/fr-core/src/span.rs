//! 预设、插件用在哪几台主机上：代替各台各自的「显示」「启用」。各台共用一份，在哪台改都一样。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::Fields;

/// 用在哪几台。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Span {
    /// None 是所有主机，以后添加的也有；不然是一张名单（机器标识），空的是哪台都不用
    #[serde(skip_serializing_if = "Option::is_none")]
    hosts: Option<BTreeSet<String>>,
    /// 选了「所有主机」。还没升级的主机之后带来的 `was` 不算；没选过的（默认）也是所有主机，但照 `was` 算
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    every: bool,
    /// 升级成共用以前，各台自己用没用着（机器标识）。没人选过的照它算，选过就没有了
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    was: BTreeMap<String, bool>,
}

/// 同步时的字段：名单，和 [`Span::was`] 每台一格（名字后面是机器标识），各台写各台的，合并时凑齐。
pub const HOSTS: &str = "hosts";
/// [`HOSTS`] 那一格写的「所有主机」
const EVERY: &str = "all";
pub const WAS: &str = "was.";

impl Span {
    /// 选的是所有主机。
    pub fn every() -> Span {
        Span {
            every: true,
            ..Span::default()
        }
    }

    /// 哪台都不用。
    pub fn none() -> Span {
        Span::only([])
    }

    pub fn only(hosts: impl IntoIterator<Item = String>) -> Span {
        Span {
            hosts: Some(hosts.into_iter().collect()),
            ..Span::default()
        }
    }

    /// 升级以前 `machine` 这台用没用着。
    pub fn before(machine: &str, on: bool) -> Span {
        Span {
            was: BTreeMap::from([(machine.to_string(), on)]),
            ..Span::default()
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Span::default()
    }

    /// 升级以后才加的，没选过就是所有主机：写明了，之后升级的主机上原来有同名的也不改它。
    pub fn settled(&self) -> Span {
        match self.is_default() {
            true => Span::every(),
            false => self.clone(),
        }
    }

    /// 用在哪几台；None 是所有主机。
    pub fn hosts(&self) -> Option<BTreeSet<&str>> {
        match &self.hosts {
            Some(hosts) => Some(hosts.iter().map(String::as_str).collect()),
            // 原来各台都用着的就是所有主机
            None if self.every || self.was.values().all(|on| *on) => None,
            None => {
                let on = self.was.iter().filter(|(_, on)| **on);
                Some(on.map(|(machine, _)| machine.as_str()).collect())
            }
        }
    }

    pub fn is_none(&self) -> bool {
        self.hosts().is_some_and(|hosts| hosts.is_empty())
    }

    /// 用在 `machine` 这台上。
    pub fn on(&self, machine: &str) -> bool {
        self.hosts().is_none_or(|hosts| hosts.contains(machine))
    }

    /// 点了 `machine` 这台：原来是所有主机的只留它，不然加上、去掉它。`all` 是名单里的各台，都点上了就是所有主机。
    pub fn toggled(&self, machine: &str, all: &[String]) -> Span {
        let mut hosts: BTreeSet<String> = match self.hosts() {
            None => BTreeSet::new(),
            Some(hosts) => hosts.into_iter().map(str::to_string).collect(),
        };
        if !hosts.remove(machine) {
            hosts.insert(machine.to_string());
        }
        match all.iter().all(|one| hosts.contains(one)) {
            true => Span::every(),
            false => Span::only(hosts),
        }
    }

    /// 在 `machine` 这台上启用：已经用着的不变，哪台都不用的改成所有主机，不然加上它。
    pub fn with(&self, machine: &str) -> Span {
        match self.hosts() {
            Some(hosts) if hosts.is_empty() => Span::every(),
            Some(hosts) if !hosts.contains(machine) => {
                let hosts = hosts.into_iter().chain([machine]);
                Span::only(hosts.map(str::to_string))
            }
            _ => self.settled(),
        }
    }

    /// 把 `from` 这台换成 `to`：重装了系统，新的接替原来的。返回变没变。
    pub fn succeed(&mut self, from: &str, to: &str) -> bool {
        let mut hosts = self.hosts.iter_mut();
        let listed = hosts.any(|all| all.remove(from) && all.insert(to.to_string()));
        let was = self.was.remove(from).map(|on| {
            self.was.insert(to.to_string(), on);
        });
        listed || was.is_some()
    }

    /// 移除了 `machine` 这台，由 `heir` 接替（空的是没有）。返回变没变。
    pub fn hand_on(&mut self, machine: &str, heir: &str) -> bool {
        match heir.is_empty() {
            true => self.forget(machine),
            false => self.succeed(machine, heir),
        }
    }

    /// 移除了 `machine` 这台。返回变没变。
    pub fn forget(&mut self, machine: &str) -> bool {
        let listed = self.hosts.as_mut().is_some_and(|all| all.remove(machine));
        self.was.remove(machine).is_some() || listed
    }

    /// 写进同步的字段里。
    pub fn put(&self, fields: &mut Fields) {
        if self.every {
            fields.insert(HOSTS.into(), EVERY.into());
        } else if let Some(hosts) = &self.hosts {
            let hosts: Vec<Value> = hosts.iter().map(|one| one.as_str().into()).collect();
            fields.insert(HOSTS.into(), hosts.into());
        }
        for (machine, on) in &self.was {
            fields.insert(format!("{WAS}{machine}"), (*on).into());
        }
    }

    /// [`Self::put`] 反过来：拿走这几个字段。
    pub fn take(fields: &mut Fields) -> Span {
        let hosts = fields.remove(HOSTS);
        let every = hosts.as_ref().is_some_and(|hosts| hosts == EVERY);
        let hosts = hosts.and_then(|hosts| {
            let names = hosts.as_array()?.iter();
            Some(
                names
                    .filter_map(|one| Some(one.as_str()?.to_string()))
                    .collect(),
            )
        });
        let mut was = BTreeMap::new();
        fields.retain(|name, value| match name.strip_prefix(WAS) {
            Some(machine) => {
                was.insert(machine.to_string(), value.as_bool().unwrap_or_default());
                false
            }
            None => true,
        });
        Span { hosts, every, was }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts(span: &Span) -> Option<Vec<&str>> {
        span.hosts().map(|hosts| hosts.into_iter().collect())
    }

    #[test]
    fn 点一台就只给它_都点上了就是所有主机() {
        let all = ["a", "b", "c"].map(String::from);
        let one = Span::default().toggled("b", &all);
        assert_eq!(hosts(&one), Some(vec!["b"]));
        let two = one.toggled("a", &all);
        assert_eq!(hosts(&two), Some(vec!["a", "b"]));
        assert!(two.on("a") && !two.on("c") && !two.on("以后加的"));
        assert_eq!(two.toggled("c", &all), Span::every());
        assert!(one.toggled("b", &all).is_none());
        assert!(Span::default().on("以后加的"));
    }

    #[test]
    fn 升级以前各台用没用着_凑起来算() {
        let mut fields = Fields::new();
        Span::before("a", true).put(&mut fields);
        assert_eq!(Span::take(&mut fields.clone()).hosts(), None);
        Span::before("b", false).put(&mut fields);
        let span = Span::take(&mut fields);
        assert!(fields.is_empty());
        assert_eq!(hosts(&span), Some(vec!["a"]));
        // 选过以后就照选的
        let all = ["a", "b"].map(String::from);
        assert_eq!(span.toggled("b", &all), Span::every());
        assert_eq!(span.toggled("a", &all), Span::none());
    }

    #[test]
    fn 选了所有主机的_之后升级的主机原来没用着也不变() {
        for span in [Span::every(), Span::default().settled()] {
            let mut fields = Fields::new();
            span.put(&mut fields);
            Span::before("c", false).put(&mut fields);
            assert_eq!(Span::take(&mut fields).hosts(), None);
        }
        // 没选过的照各台原来的算
        assert!(Span::before("c", false).settled().is_none());
        assert_eq!(Span::none().with("a"), Span::every());
        assert!(!Span::every().is_default());
    }

    #[test]
    fn 接替和移除() {
        let mut span = Span::only(["a".into(), "b".into()]);
        assert!(span.succeed("a", "z") && !span.succeed("a", "y"));
        assert_eq!(hosts(&span), Some(vec!["b", "z"]));
        assert!(span.forget("b") && !span.forget("b"));
        assert_eq!(hosts(&span), Some(vec!["z"]));
    }

    #[test]
    fn 同步的字段来回一样_空名单也写着() {
        for span in [
            Span::default(),
            Span::every(),
            Span::none(),
            Span::only(["a".into()]),
            Span::before("a", false),
        ] {
            let mut fields = Fields::from([("name".to_string(), "x".into())]);
            span.put(&mut fields);
            assert_eq!(Span::take(&mut fields), span);
            assert_eq!(fields.len(), 1);
        }
    }
}
