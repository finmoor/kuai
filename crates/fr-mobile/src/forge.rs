//! 「改动」页顶上当前分支的合并请求和检查，点进去的那一页：只查看。配哪个合并请求、隔多久问、写什么由公用层算
//! （[`fr_front::forge`]，和网页端、电脑版同一套），这里照它问主机，读到了告诉界面。一个仓库一份，留着最近几个
//! （[`KEPT`]）：换回来不用从头读。

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use fr_channel::{Channel, Connection};
use fr_core::forge::State;
use fr_core::i18n::tr;
use fr_core::protocol::CAP_FORGES;
use fr_core::repo::{Head, Snapshot};
use fr_core::schedule::Wall;
use fr_core::status::Status;
use fr_core::task_text;
use fr_front::board::now_ms;
use fr_front::forge::{
    CheckKind, CheckList, Clock, ForgeAsk, ForgeBook, ForgeFix, ForgeMark, ForgeNotice,
    RequestKind, RequestLine, checks_text,
};
use futures::StreamExt as _;
use futures::stream::FuturesUnordered;
use serde_json::Value;
use tokio::sync::Notify;

use crate::app::{Core, Inner};
use crate::ssh::runtime;

/// 界面看得见时隔多久看一眼有没有该问的
const BEAT: Duration = Duration::from_secs(10);
/// 没连着、仓库读不了，这么久再试
const AGAIN: Duration = Duration::from_secs(2);
/// 留着最近几个仓库的
const KEPT: usize = 6;

/// 界面实现：内容变了，重新要一遍来画。
#[uniffi::export(with_foreign)]
pub trait ForgeListener: Send + Sync {
    fn changed(&self);
}

/// 「改动」页顶上的一条。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct ForgeStrip {
    pub title: String,
    pub sub: String,
    /// 画合并请求的图标；没有合并请求的画检查的
    pub kind: Option<RequestKind>,
    pub checks: CheckKind,
    /// 读不到，写着原因：画这个图标（Lucide 的名字）；读得到的是空的
    pub trouble: String,
    /// 点了重试；正在读的 `busy`
    pub retry: bool,
    pub busy: bool,
    /// 点了打开这一个（[`RepoForge::page`]）：合并请求的编号（没有的是空的）、提交；都空着的点不动
    pub request: String,
    pub commit: String,
}

/// 一个合并请求，或者一个提交的检查。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct ForgePage {
    pub request: Option<RequestLine>,
    /// 平台的主机名
    pub site: String,
    /// 还没读到过
    pub loading: bool,
    /// 「打开 · dev-a · 14:05」
    pub about: String,
    /// 平台没有检查的不画那一组
    pub has_checks: bool,
    pub checks: CheckList,
    /// 一项检查也没有时写的
    pub no_checks: String,
    /// 读不到新的：下面是上次读到的
    pub trouble: Option<ForgeTrouble>,
    /// 正在读
    pub busy: bool,
}

#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct ForgeTrouble {
    pub icon: String,
    pub title: String,
    pub text: String,
    /// 能重试；不能的写着要去哪里设置
    pub retry: bool,
}

/// 一个仓库的合并请求和检查。
#[derive(uniffi::Object)]
pub struct RepoForge {
    inner: Weak<Inner>,
    host: String,
    /// 仓库里的哪个目录
    dir: String,
    /// 有事要马上看一眼：点了刷新、换了看的
    nudge: Notify,
    state: Mutex<Watch>,
}

#[derive(Default)]
struct Watch {
    book: ForgeBook,
    listener: Option<Arc<dyn ForgeListener>>,
    pump: Option<tokio::task::JoinHandle<()>>,
    /// 问着的：停下来时要说没问成
    flying: BTreeSet<u64>,
    /// 点进去看着的：合并请求的编号、提交；没有是在「改动」页
    at: Option<(String, String)>,
    /// 仓库上次的分支、改动，变过几次
    last: Option<(Head, Status)>,
    moved: u32,
}

/// 要去设置的：手机上没有那几页。
fn elsewhere() -> String {
    tr("请在电脑版或网页版中设置。").to_string()
}

fn joined(parts: &[&str]) -> String {
    let parts = parts.iter().filter(|part| !part.is_empty());
    parts.copied().collect::<Vec<_>>().join(" · ")
}

impl From<ForgeNotice> for ForgeTrouble {
    fn from(notice: ForgeNotice) -> ForgeTrouble {
        let retry = notice.fix == ForgeFix::Retry;
        let there = matches!(
            notice.fix,
            ForgeFix::Pick | ForgeFix::Token | ForgeFix::Plugins
        );
        ForgeTrouble {
            icon: notice.icon,
            title: notice.title,
            text: if there { elsewhere() } else { notice.text },
            retry,
        }
    }
}

/// 当前分支的一条：合并请求，没有的写检查。`count`：读到了各项检查的，通过了几个。
fn strip_of(mark: &ForgeMark, count: &str) -> ForgeStrip {
    let Some(line) = &mark.request else {
        return ForgeStrip {
            title: checks_text(mark.checks, count),
            sub: mark.commit.chars().take(8).collect(),
            checks: mark.checks,
            commit: mark.commit.clone(),
            ..ForgeStrip::default()
        };
    };
    // 合并了、关闭了的检查没人看了，写状态
    let said = match line.kind {
        RequestKind::Open => "",
        _ => &line.state,
    };
    let checks = match line.marked {
        true => line.checks,
        false => CheckKind::None,
    };
    ForgeStrip {
        title: line.title.clone(),
        sub: joined(&[&line.id, said, &checks_text(checks, count)]),
        kind: Some(line.kind),
        checks,
        request: line.id.clone(),
        commit: line.head.clone(),
        ..ForgeStrip::default()
    }
}

impl Watch {
    fn mark(&self) -> Option<&ForgeMark> {
        self.book.marks().head.as_ref()
    }

    /// 要看哪个提交的各项检查：点进去的那个（合并请求推了新的，跟着它），不然是当前分支的。
    fn focus(&self) -> String {
        let commit = match &self.at {
            Some((request, commit)) => {
                (self.book.request(request)).map_or_else(|| commit.clone(), |line| line.head)
            }
            None => self
                .mark()
                .map_or(String::new(), |mark| mark.commit.clone()),
        };
        // 平台没有检查的不问
        let checks = self.book.spot().is_some_and(|spot| spot.checks);
        if checks { commit } else { String::new() }
    }

    fn strip(&self, clock: Clock) -> Option<ForgeStrip> {
        if let Some(mark) = self.mark() {
            let card = self.book.card(&mark.commit, "");
            return Some(strip_of(mark, &card.checks.count));
        }
        // 平台看不了合并请求的不说
        self.book.spot().filter(|spot| spot.page)?;
        let list = self.book.list(State::Open, "", clock);
        let notice = list.notice?;
        // 没登录过平台的、有上次读到的过一会儿自己会好的不说：没有合并请求就是没有
        let quiet = notice.banner || notice.fix == ForgeFix::Token;
        if notice.fix == ForgeFix::None || quiet && !self.book.blocked() {
            return None;
        }
        let trouble = ForgeTrouble::from(notice);
        Some(ForgeStrip {
            title: trouble.title,
            sub: trouble.text,
            retry: trouble.retry,
            busy: list.busy,
            trouble: trouble.icon,
            ..ForgeStrip::default()
        })
    }

    fn page(&self, request: &str, commit: &str, clock: Clock) -> Option<ForgePage> {
        let list = self.book.list(State::Open, "", clock);
        let spot = self.book.spot();
        let line = self.book.request(request);
        // 仓库、合并请求都还没读到，或者一直没读成
        let loading = spot.is_none() || list.loading;
        let failed = list.notice.as_ref().is_some_and(|notice| !notice.banner);
        if line.is_none() && !request.is_empty() && !loading && !failed {
            return None;
        }
        let commit = line.as_ref().map_or(commit, |line| &line.head);
        let card = self.book.card(commit, request);
        let at = |at: u64| Wall::from_minutes((at / 60_000) as i64 + i64::from(clock.zone));
        Some(ForgePage {
            about: line.as_ref().map_or(String::new(), |line| {
                let time = match line.updated {
                    0 => String::new(),
                    updated => task_text::short_when(&at(updated), Some(&at(clock.now))),
                };
                joined(&[&line.state, &line.author, &time])
            }),
            request: line,
            site: spot.map_or(String::new(), |spot| spot.host.clone()),
            has_checks: spot.is_some_and(|spot| spot.checks),
            loading,
            no_checks: match (card.known, card.trouble.is_empty()) {
                _ if !card.checks.items.is_empty() => String::new(),
                (false, false) => card.trouble,
                (true, _) => tr("暂无检查").to_string(),
                (false, true) => tr("正在读取…").to_string(),
            },
            checks: card.checks,
            trouble: list.notice.map(ForgeTrouble::from),
            busy: card.reading || list.busy,
        })
    }

    /// 到点该问的；`seen` 是仓库现在的样子，还没读到是 None。
    fn asks(&mut self, seen: Option<&Snapshot>, machine: &str, now: u64) -> Vec<ForgeAsk> {
        if let Some(seen) = seen {
            let upstream = seen.head.upstream.as_deref();
            (self.book).sync(&seen.refs, &seen.remotes, upstream, machine, now);
        }
        let focus = self.focus();
        self.book.focus(&focus);
        let asks = self.book.asks(now);
        self.flying.extend(asks.iter().map(|ask| ask.id));
        asks
    }

    /// 仓库现在的样子。
    fn saw(&mut self, seen: &Snapshot) {
        let now = (seen.head.clone(), seen.status.clone());
        if self.last.as_ref() != Some(&now) {
            self.moved += u32::from(self.last.is_some());
            self.last = Some(now);
        }
    }

    /// 停下来：问着的不会有结果了。
    fn ground(&mut self) {
        for id in std::mem::take(&mut self.flying) {
            self.book.failed(id, "", now_ms());
        }
    }
}

impl RepoForge {
    fn change<T>(&self, change: impl FnOnce(&mut Watch) -> T) -> T {
        let (got, listener) = {
            let mut state = self.state.lock().unwrap();
            let got = change(&mut state);
            (got, state.listener.clone())
        };
        if let Some(listener) = listener {
            listener.changed();
        }
        got
    }

    fn conn(&self) -> Option<Arc<Connection>> {
        self.inner.upgrade()?.conn_of(&self.host)
    }

    async fn pump(self: Arc<Self>) {
        loop {
            if let Some(conn) = self.conn() {
                // 主机上的太旧，没有托管平台
                if !conn.can(CAP_FORGES) {
                    return;
                }
                self.follow(conn).await;
                self.change(Watch::ground);
            }
            tokio::time::sleep(AGAIN).await;
        }
    }

    /// 仓库变了跟着变，到点了问；断了、仓库读不了就回来。
    async fn follow(&self, conn: Arc<Connection>) {
        let machine = conn.hello.machine.clone();
        let mut repo = Channel::Remote(conn.clone()).repo_watch(&self.dir, false);
        let mut beat = tokio::time::interval(BEAT);
        let mut calls = FuturesUnordered::new();
        let mut seen: Option<Snapshot> = None;
        loop {
            tokio::select! {
                got = repo.next() => match got {
                    Some(Ok(snapshot)) => {
                        self.state.lock().unwrap().saw(&snapshot);
                        seen = Some(snapshot);
                    }
                    _ => return,
                },
                Some((id, got)) = calls.next() => {
                    let gone = !conn.is_alive();
                    self.change(|state| settle(state, id, got, gone));
                }
                _ = beat.tick() => {}
                () = self.nudge.notified() => {}
            }
            if !conn.is_alive() {
                return;
            }
            for ask in self.change(|state| state.asks(seen.as_ref(), &machine, now_ms())) {
                let params = serde_json::from_str(&ask.params).unwrap_or_default();
                let call = conn.plugin_forge(&ask.method, params);
                calls.push(async move { (ask.id, call.await) });
            }
        }
    }

    fn clock(zone: i32) -> Clock {
        Clock {
            now: now_ms(),
            zone,
        }
    }
}

/// 一个问的有了结果；`gone`：没成是因为断了。
fn settle(state: &mut Watch, id: u64, got: anyhow::Result<Value>, gone: bool) {
    state.flying.remove(&id);
    let now = now_ms();
    match got {
        Ok(value) => state.book.got(id, &value.to_string(), now),
        Err(_) if gone => state.book.failed(id, "", now),
        Err(err) => state.book.failed(id, &format!("{err:#}"), now),
    }
}

#[uniffi::export]
impl RepoForge {
    /// 界面看得见了：跟着仓库、到点了问，变了的告诉 `listener`。
    pub fn watch(self: Arc<Self>, listener: Arc<dyn ForgeListener>) {
        self.leave();
        let pump = runtime().spawn(self.clone().pump());
        let mut state = self.state.lock().unwrap();
        state.listener = Some(listener);
        state.pump = Some(pump);
    }

    /// 离开了、切到后台：不再问，读到的留着。
    pub fn leave(&self) {
        let mut state = self.state.lock().unwrap();
        state.listener = None;
        if let Some(pump) = state.pump.take() {
            pump.abort();
        }
        state.ground();
    }

    /// 顶上那一条；没有可看的是 None。`zone` 是比世界时早几分钟。
    pub fn strip(&self, zone: i32) -> Option<ForgeStrip> {
        self.state.lock().unwrap().strip(Self::clock(zone))
    }

    /// 点进去的一页，参数照 [`ForgeStrip`]；已经没有这个合并请求了是 None。
    pub fn page(&self, request: String, commit: String, zone: i32) -> Option<ForgePage> {
        let state = self.state.lock().unwrap();
        state.page(&request, &commit, Self::clock(zone))
    }

    /// 点进去看哪一个，回来了的是两个空的。
    pub fn look(&self, request: String, commit: String) {
        let home = request.is_empty() && commit.is_empty();
        self.state.lock().unwrap().at = (!home).then_some((request, commit));
        self.nudge.notify_one();
    }

    /// 分支、改动变过几次：和上次要的不一样时，「改动」页重新读。
    pub fn moved(&self) -> u32 {
        self.state.lock().unwrap().moved
    }

    /// 现在就再问一次平台。
    pub fn refresh(&self) {
        self.state.lock().unwrap().book.refresh();
        self.nudge.notify_one();
    }
}

#[uniffi::export]
impl Core {
    /// 主机 `host` 上目录 `dir` 所在仓库的合并请求和检查。
    pub fn repo_forge(&self, host: String, dir: String) -> Arc<RepoForge> {
        let mut forges = self.inner.forges.lock().unwrap();
        let known = (forges.iter()).position(|one| one.host == host && one.dir == dir);
        let one = match known {
            Some(at) => forges.remove(at),
            None => Arc::new(RepoForge {
                inner: Arc::downgrade(&self.inner),
                state: Mutex::new(Watch {
                    book: ForgeBook::new(&dir),
                    ..Watch::default()
                }),
                host,
                dir,
                nudge: Notify::new(),
            }),
        };
        // 最近用的排在最后
        forges.push(one.clone());
        if forges.len() > KEPT {
            forges.remove(0);
        }
        one
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::hosting::{Def, FEATURES};
    use fr_core::offers::{Offer, What};
    use fr_core::program::Hosted;
    use fr_core::refs::{Branch, Refs};
    use fr_core::repo::Remote;
    use serde_json::json;

    /// 2026-12-23 06:00（世界时）
    const NOW: u64 = 1_798_005_600_000;
    const CLOCK: Clock = Clock {
        now: NOW,
        zone: 480,
    };

    /// 装着托管平台插件的主机 `machine`，仓库的当前分支 `topic` 推送过。
    fn watch(machine: &str, features: &[&str]) -> (Watch, Snapshot) {
        let def = Def {
            hosts: vec!["git.example.com".into()],
            features: features.iter().map(|one| one.to_string()).collect(),
            ..Def::default()
        };
        let offer = Offer {
            plugin: "tickets".into(),
            id: "forge".into(),
            name: "代码站".into(),
            what: What::Forge(def),
            ..Offer::default()
        };
        let hosted = Hosted {
            offers: vec![offer],
            ..Hosted::default()
        };
        fr_core::program::hosted(machine, &hosted);
        let branch = |name: &str, current: bool| Branch {
            name: name.into(),
            target: "abcdef0123456789".into(),
            current,
            upstream: current.then(|| "origin/topic".into()),
            ahead: 0,
            behind: 0,
            gone: false,
        };
        let remote = Remote {
            url: Some("https://git.example.com/team/app.git".into()),
            ..Remote::default()
        };
        let mut seen = Snapshot::default();
        seen.refs = Refs {
            branches: vec![branch("topic", true)],
            remotes: vec![branch("origin/topic", false)],
            ..Refs::default()
        };
        seen.remotes = vec![("origin".to_string(), remote)];
        let watch = Watch {
            book: ForgeBook::new("/srv/app"),
            ..Watch::default()
        };
        (watch, seen)
    }

    /// 该问的都答上，直到没有要问的。
    fn answer(watch: &mut Watch, seen: &Snapshot, machine: &str, reply: impl Fn(&str) -> Value) {
        for _ in 0..4 {
            for ask in watch.asks(Some(seen), machine, NOW) {
                let what = match ask.params.contains("\"open\"") {
                    true => "open",
                    false if ask.method.ends_with("checks") => "checks",
                    false => "other",
                };
                watch.flying.remove(&ask.id);
                watch.book.got(ask.id, &reply(what).to_string(), NOW);
            }
        }
    }

    fn place() -> Value {
        json!({ "remote": "origin", "host": "git.example.com", "web": "", "forge": "x",
            "name": "代码站", "request": "合并请求" })
    }

    fn checks() -> Value {
        json!({ "place": place(), "checks": { "abcdef0123456789": { "state": "fail", "items": [
            { "name": "单元测试", "state": "pass", "ms": 64_000, "url": "https://git.example.com/1" },
            { "name": "界面测试", "state": "fail" },
        ] } } })
    }

    #[test]
    fn 顶上写当前分支的合并请求_点进去看各项检查() {
        let (mut watch, seen) = watch("forge-1", &FEATURES);
        assert_eq!(watch.strip(CLOCK), None);
        assert!(watch.page("!128", "", CLOCK).unwrap().loading);
        answer(&mut watch, &seen, "forge-1", |what| match what {
            "open" => json!({ "place": place(), "read": NOW, "requests": [{ "id": "!128",
                "title": "加上搜索框", "url": "https://git.example.com/128", "state": "open",
                "source": "topic", "target": "main", "head": "abcdef0123456789",
                "author": "dev-a", "updated": NOW, "checks": "fail", "review": "waiting" }] }),
            "checks" => checks(),
            _ => json!({ "place": place(), "read": NOW, "requests": [] }),
        });
        let strip = watch.strip(CLOCK).unwrap();
        assert_eq!(strip.title, "加上搜索框");
        assert_eq!(strip.sub, "!128 · 检查 1/2 通过");
        assert_eq!(
            (strip.kind, strip.checks),
            (Some(RequestKind::Open), CheckKind::Fail)
        );

        let page = watch.page(&strip.request, &strip.commit, CLOCK).unwrap();
        assert_eq!(page.about, "打开 · dev-a · 14:00");
        assert_eq!(page.site, "git.example.com");
        assert_eq!(page.checks.items[0].name, "界面测试");
        assert!(page.no_checks.is_empty() && page.trouble.is_none() && !page.loading);
        // 没有这个了
        assert_eq!(watch.page("!9", "", CLOCK), None);
    }

    #[test]
    fn 没有合并请求的只写检查() {
        let (mut watch, seen) = watch("forge-2", &FEATURES);
        answer(&mut watch, &seen, "forge-2", |what| match what {
            "checks" => checks(),
            _ => json!({ "place": place(), "read": NOW, "requests": [] }),
        });
        let strip = watch.strip(CLOCK).unwrap();
        assert_eq!(
            (strip.title.as_str(), strip.sub.as_str()),
            ("检查 1/2 通过", "abcdef01")
        );
        assert_eq!((strip.kind, strip.request.as_str()), (None, ""));
        let page = watch.page("", &strip.commit, CLOCK).unwrap();
        assert!(page.request.is_none() && page.checks.items.len() == 2);
    }

    #[test]
    fn 读不到的写原因_要设置的说去哪里() {
        let trouble = |why: &str| {
            let (mut watch, seen) = watch("forge-3", &FEATURES);
            answer(&mut watch, &seen, "forge-3", |_| {
                json!({ "place": place(), "read": 0, "requests": [], "checks": {},
                    "trouble": { "why": why, "message": "连接超时" } })
            });
            watch.strip(CLOCK)
        };
        let expired = trouble("expired").unwrap();
        assert_eq!(expired.title, "git.example.com 的令牌不可用");
        assert!(expired.sub.contains("请在电脑版或网页版中设置。"));
        assert_eq!(
            (expired.trouble.as_str(), expired.retry),
            ("key-round", false)
        );
        assert!(expired.request.is_empty() && expired.commit.is_empty());
        // 没登录过平台的不催
        assert_eq!(trouble("token"), None);
        let failed = trouble("failed").unwrap();
        assert_eq!(
            (failed.title.as_str(), failed.sub.as_str()),
            ("读取失败", "连接超时")
        );
        assert!(failed.retry);
    }

    #[test]
    fn 平台看不了的不出这一条() {
        let (mut watch, seen) = watch("forge-4", &[]);
        assert!(watch.asks(Some(&seen), "forge-4", NOW).is_empty());
        assert_eq!(watch.strip(CLOCK), None);
    }

    /// 头一次看到的不算变；换了分支、改了文件才算。
    #[test]
    fn 仓库变了_改动页重新读() {
        let (mut watch, seen) = watch("forge-5", &FEATURES);
        watch.saw(&seen);
        watch.saw(&seen);
        assert_eq!(watch.moved, 0);
        let mut other = seen.clone();
        other.head.branch = Some("main".into());
        watch.saw(&other);
        assert_eq!(watch.moved, 1);
        other.status.ahead += 1;
        watch.saw(&other);
        assert_eq!(watch.moved, 2);
    }
}
