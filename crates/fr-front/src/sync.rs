//! 各台主机共用的设置写给人看：「主机」页的名单、还没换上的几条，预设和插件用在哪几台。算法在
//! [`fr_core::sync_view`]。

use fr_core::i18n::tr;
use fr_core::lack::Lack;
use fr_core::span::Span;
use fr_core::store::Store;
use fr_core::sync::Status;
use fr_core::sync_view::{self, SyncRow, Tag, Used};
use fr_core::tf;
use serde::Serialize;

/// 「主机」页的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostLine {
    /// 名单里的编号；本机还没登记的是空的
    pub server: String,
    /// 机器标识；空着的还没连上过
    pub machine: String,
    pub name: String,
    pub sub: String,
    /// 上次没连上的原因，悬停、点开看
    pub why: String,
    pub me: bool,
    /// 点是实心的（这台、和这台一样的）
    pub full: bool,
    /// 要先更新它的 Kuai
    pub old: bool,
}

/// 还没换上的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SyncOdd {
    /// 交给 `sync.retry`；`plg:名字` 是插件
    pub key: String,
    pub name: String,
    pub text: String,
    /// 没换成，给「重试」；不然是正在做
    pub failed: bool,
}

/// 「主机」页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostsBoard {
    /// 不止一台：只有一台时，和共用、主机有关的字都不写
    pub shared: bool,
    /// 设置左上角的一句：几台主机共用
    pub note: String,
    pub hosts: Vec<HostLine>,
    pub odds: Vec<SyncOdd>,
    /// 有主机和另一台的标识相同（[`crate::roll::RollView::twin`]）；没有是空的
    pub twin: String,
}

/// 一台主机的标签。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostTag {
    pub machine: String,
    pub name: String,
    pub on: bool,
    /// 在那台上用不了：缺什么，几个字
    pub why: String,
    /// 选了也没用，不让选
    pub never: bool,
}

/// 预设、插件用在哪几台：一行右边的标签和点开的菜单。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HostTags {
    /// 所有主机，以后添加的也有
    pub all: bool,
    /// 一台都没有
    pub none: bool,
    /// 写成一句：所有主机、未启用、均不可用，或各台的名称
    pub label: String,
    /// 一行右边的标签：都有的、一台都没有的是空的，写 [`Self::label`]；`why` 不空的调淡
    pub shows: Vec<HostTag>,
    /// 悬停写的：各台缺什么，一台一行；都不缺是空的
    pub tip: String,
    /// 连着的这台缺什么，写在开关旁边（[`Lack::aside`]）；选了它才写
    pub lack: String,
    /// [`Self::lack`] 在「AI 程序」页能补上：点它过去
    pub fix: bool,
    /// 能选的各台，连着的那台在前
    pub tags: Vec<HostTag>,
}

/// 现在的时刻（Unix 毫秒）、所在时区比 UTC 快几分钟。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    pub now: u64,
    pub offset: i32,
}

impl Clock {
    /// 毫秒时刻写成「刚刚」「14:05」「昨天 21:10」「12-13 09:00」（同电脑版）。
    pub fn when(self, at: u64) -> String {
        if at.abs_diff(self.now) < 60_000 {
            return tr("刚刚").to_string();
        }
        let local = |ms: u64| ms as i64 / 1000 + i64::from(self.offset) * 60;
        let (secs, today) = (local(at), local(self.now).div_euclid(86_400));
        let day = secs.div_euclid(86_400);
        let minutes = secs.rem_euclid(86_400) / 60;
        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
        match today - day {
            0 => time,
            1 => tf!("昨天 {time}", time),
            _ => {
                let (_, month, date) = civil(day);
                format!("{month:02}-{date:02} {time}")
            }
        }
    }
}

/// 1970-01-01 以来第 `days` 天的年、月、日（Howard Hinnant 的 civil_from_days）。
pub fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// 「主机」页的全部；`status` 是 `sync.status` 的结果。
pub fn board(store: &Store, status: &Status, clock: Clock) -> HostsBoard {
    let rows = sync_view::rows(store, status);
    let shared = rows.len() > 1;
    let line = |row: SyncRow| HostLine {
        sub: sync_view::sub(&row, |at| clock.when(at)),
        full: row.synced,
        server: row.server,
        machine: row.machine,
        name: row.name,
        why: row.why,
        me: row.me,
        old: row.old,
    };
    let odds = (status.items.iter()).map(|item| SyncOdd {
        key: item.key.clone(),
        name: sync_view::called(status, item),
        text: sync_view::told(item),
        failed: !item.error.is_empty(),
    });
    HostsBoard {
        shared,
        note: match shared {
            true => tf!("{n} 台主机共用", n = rows.len()),
            false => String::new(),
        },
        odds: odds.collect(),
        hosts: rows.into_iter().map(line).collect(),
        twin: crate::roll::twin(store, status),
    }
}

/// `span` 写成标签；`me` 是连着的那台，`key` 是这一条在账上的键。
pub fn host_tags(store: &Store, me: &str, key: &str, span: &Span) -> HostTags {
    let tags = sync_view::tags(store, me, key, span);
    let one = |tag: Tag| HostTag {
        why: tag.lack.as_ref().map(Lack::short).unwrap_or_default(),
        never: tag.lack.as_ref().is_some_and(Lack::never),
        machine: tag.machine,
        name: tag.name,
        on: tag.on,
    };
    let here = tags.iter().find(|tag| tag.machine == me && span.on(me));
    let lack = here.and_then(|tag| tag.lack.clone());
    HostTags {
        all: span.hosts().is_none(),
        none: span.is_none(),
        label: sync_view::used_on(&tags, span),
        shows: match sync_view::used(&tags, span) {
            Used::Some(tags) => tags.into_iter().map(one).collect(),
            _ => Vec::new(),
        },
        tip: sync_view::lacking(&tags, span).join("\n"),
        fix: lack.as_ref().is_some_and(|lack| lack.in_programs(key)),
        lack: lack.as_ref().map(Lack::aside).unwrap_or_default(),
        tags: tags.into_iter().map(one).collect(),
    }
}

/// 删除的确认里多写的一句：和别的主机共用着的，各台一起删；只有一台时是空的。
pub fn also_gone(store: &Store, me: &str) -> String {
    match sync_view::tags(store, me, "", &Span::default()).len() > 1 {
        true => tr("所有主机一起删除。").to_string(),
        false => String::new(),
    }
}

/// 菜单里点了一项以后用在哪几台：`all`、`none`，或者一台的机器标识。
pub fn picked(store: &Store, me: &str, span: &Span, pick: &str) -> Span {
    let all = sync_view::tags(store, me, "", span).into_iter();
    match pick {
        "all" => Span::every(),
        "none" => Span::none(),
        machine => span.toggled(machine, &all.map(|tag| tag.machine).collect::<Vec<_>>()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::store::Server;

    fn two() -> Store {
        let server = |id: &str, name: &str| Server {
            id: id.into(),
            name: name.into(),
            machine: Some(id.into()),
            ..Server::default()
        };
        Store {
            servers: vec![server("a", "desk"), server("b", "laptop")],
            ..Store::default()
        }
    }

    #[test]
    fn times_read_like_the_desktop() {
        // 2026-12-17 10:00 UTC，东八区是 18:00
        let now = 1_797_501_600_000;
        let when = |at: u64, offset: i32| Clock { now, offset }.when(at);
        assert_eq!(when(now - 30_000, 480), tr("刚刚"));
        assert_eq!(when(now - 3_600_000, 480), "17:00");
        // 前一天 21:10（东八区）
        let yesterday = now - (20 * 60 + 50) * 60_000;
        assert_eq!(when(yesterday, 480), tf!("昨天 {time}", time = "21:10"));
        assert_eq!(when(now - 3 * 86_400_000, 480), "12-14 18:00");
        // 同一刻在 UTC 还是今天
        assert_eq!(when(now - 9 * 3_600_000, 0), "01:00");
    }

    #[test]
    fn 只有一台的不提共用() {
        let clock = Clock { now: 0, offset: 0 };
        let status = Status {
            me: "a".into(),
            ..Status::default()
        };
        let one = board(&Store::default(), &status, clock);
        assert!(!one.shared && one.note.is_empty() && one.hosts.len() == 1);
        let both = board(&two(), &status, clock);
        assert!(both.shared && both.note.contains('2'));
        assert_eq!(both.hosts[0].name, "desk");
        assert!(both.hosts[0].full && !both.hosts[1].full);
    }

    #[test]
    fn 用不了的写明缺什么_所有主机的只列能用的() {
        use fr_core::lack::{Lack, Why};
        let mut store = two();
        let lacks = |one: Option<Lack>| fr_core::replica::Member {
            lacks: one
                .into_iter()
                .map(|one| ("pre:x".to_string(), one))
                .collect(),
            ..Default::default()
        };
        let unsigned = Lack::new(Why::Login, "~/.claude-work");
        (store.replica.members).insert("b".into(), lacks(Some(unsigned)));
        // 哪台都没登录过：刚加的账号，照样列
        let new = host_tags(&store, "a", "pre:x", &Span::every());
        assert_eq!((new.shows.len(), &*new.tip), (0, ""));
        (store.replica.members).insert("a".into(), lacks(None));
        let shows = |store: &Store, span: &Span| {
            let tags = host_tags(store, "a", "pre:x", span);
            let shows: Vec<_> = (tags.shows.into_iter())
                .map(|tag| (tag.name, !tag.why.is_empty()))
                .collect();
            (tags.label, shows, tags.tip)
        };
        let desk = ("desk".to_string(), false);
        let laptop = ("laptop".to_string(), true);
        let tip = tf!(
            "{host}：{why}",
            host = "laptop",
            why = tf!("未登录 {dir}", dir = "~/.claude-work")
        );
        // 选的是所有主机：只列能用的
        let all = shows(&store, &Span::every());
        assert_eq!(all, ("desk".into(), vec![desk.clone()], tip.clone()));
        // 点名选了它：调淡
        let one = shows(&store, &Span::only(["b".to_string()]));
        assert_eq!(one, ("laptop".into(), vec![laptop], tip));
        // 没选它的不提
        let other = shows(&store, &Span::only(["a".to_string()]));
        assert_eq!(other, ("desk".into(), vec![desk], String::new()));
        // 都用不了
        (store.replica.members).insert("b".into(), lacks(Some(Lack::new(Why::Program, "Codex"))));
        (store.replica.members).insert("a".into(), lacks(Some(Lack::new(Why::System, ""))));
        let none = shows(&store, &Span::every());
        assert_eq!((none.0, none.1), (tr("均不可用").into(), Vec::new()));
        let tags = host_tags(&store, "a", "pre:x", &Span::every());
        assert!(tags.tags[0].never && tags.lack == tr("系统不支持"));
    }

    #[test]
    fn 点一台只给它_都点上是所有主机() {
        let store = two();
        let tags = |span: &Span| {
            let tags = host_tags(&store, "a", "", span);
            let on: Vec<String> = (tags.tags.into_iter().filter(|tag| tag.on))
                .map(|tag| tag.name)
                .collect();
            (tags.all, tags.none, on.join(","))
        };
        let all = Span::every();
        assert_eq!(tags(&all), (true, false, String::new()));
        let one = picked(&store, "a", &all, "b");
        assert_eq!(tags(&one), (false, false, "laptop".into()));
        assert_eq!(host_tags(&store, "a", "", &one).label, "laptop");
        assert_eq!(picked(&store, "a", &one, "a"), all);
        assert_eq!(picked(&store, "a", &one, "all"), all);
        assert_eq!(
            tags(&picked(&store, "a", &one, "none")),
            (false, true, String::new())
        );
    }
}
