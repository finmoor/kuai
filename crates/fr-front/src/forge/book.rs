//! 一个仓库的合并请求和检查读到了哪：接着该问什么、隔多久再问、没读成怎么说，各处小牌画什么。三端只管定时来取
//! [`ForgeBook::asks`] 发出去，把结果交回来（[`ForgeBook::got`]），变了就照它重画。

use std::collections::{BTreeMap, BTreeSet, HashMap};

use fr_core::forge::{
    self, Checks, ChecksAsk, Commits, Outcome, Place, Request, Requests, RequestsAsk, State,
    Trouble, Why, method,
};
use fr_core::i18n::tr;
use fr_core::refs::{Branch, Refs};
use fr_core::repo::Remote;
use fr_core::schedule::Wall;
use fr_core::task_text;
use fr_core::tf;

use super::{
    CheckKind, CheckList, ForgeNotice, ForgeSpot, Pushed, RequestLine, checks, home, line, marks,
    notice, pushed, source_key, sources, spots, tips,
};

/// 有检查在运行、刚推送过、没读成的，隔这么久再问（主机一分钟以内也不重复问平台）。
const SOON: u64 = 60_000;
/// 平时隔多久。
const LATER: u64 = 300_000;
/// 新出现的提交这么久以内还没有检查的，照 [`SOON`] 问：平台要过一会儿才开始。
const FRESH: u64 = 600_000;
/// 「已合并」「已关闭」一页几个；「打开」的一次读满，各处小牌要用。
const PAGE: usize = 50;

/// 现在几点。
#[derive(Debug, Clone, Copy, Default)]
pub struct Clock {
    /// 1970 年以来的毫秒数
    pub now: u64,
    /// 比世界时早几分钟
    pub zone: i32,
}

impl Clock {
    fn wall(&self, at: u64) -> Wall {
        Wall::from_minutes((at / 60_000) as i64 + i64::from(self.zone))
    }

    /// 「14:05」；不是今天的带日期。
    fn at(&self, at: u64) -> String {
        match at {
            0 => String::new(),
            at => task_text::short_when(&self.wall(at), Some(&self.wall(self.now))),
        }
    }
}

/// 要发的一个请求，结果照 `id` 交回来。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeAsk {
    pub id: u64,
    pub method: String,
    /// JSON
    pub params: String,
}

/// 分支、提交旁边的一处小牌：有合并请求的画合并请求，没有的只画检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeMark {
    pub request: Option<RequestLine>,
    /// 没有合并请求的
    pub checks: CheckKind,
    pub tip: String,
    /// 检查是哪个提交的
    pub commit: String,
}

/// 各处小牌。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeMarks {
    /// 当前分支的，画在顶栏
    pub head: Option<ForgeMark>,
    /// 本地分支：有合并请求的才有
    pub branches: HashMap<String, ForgeMark>,
    /// 远程分支（`origin/x`）
    pub remotes: HashMap<String, ForgeMark>,
    /// 提交
    pub commits: HashMap<String, ForgeMark>,
}

/// 「合并请求」页的一栏。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeList {
    pub rows: Vec<RequestLine>,
    /// 没过滤的有几个，没读完的带「+」；没读到过是空的
    pub count: String,
    /// 能「加载更多」
    pub more: bool,
    /// 正在读下一页
    pub paging: bool,
    /// 还没读到过，正在读
    pub loading: bool,
    /// 正在重读
    pub busy: bool,
    pub notice: Option<ForgeNotice>,
    /// 一行也没有时写的
    pub empty: String,
}

/// 点小牌弹出的卡片、详情里的检查。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ForgeCard {
    pub request: Option<RequestLine>,
    pub commit: String,
    pub checks: CheckList,
    /// 读到过检查
    pub known: bool,
    pub reading: bool,
    /// 没读成的原因
    pub trouble: String,
}

/// 读到的一栏。
#[derive(Debug, Default)]
struct List {
    requests: Vec<Request>,
    next: String,
    /// 读了几页
    pages: usize,
    /// 第一页什么时候读到的；没读到过是 0
    read: u64,
    place: Place,
    trouble: Option<Trouble>,
    /// 到这时候再问
    due: u64,
    /// 用户点的刷新
    forced: bool,
    asking: bool,
    /// 要下一页
    more: bool,
    /// 重读到一半：读过几页就重读几页，都读到了才换上
    pass: Option<(Vec<Request>, usize)>,
    /// 这一栏打开过
    used: bool,
}

/// 读到的一个提交的检查。
#[derive(Debug, Default)]
struct Read {
    at: u64,
    checks: Checks,
}

#[derive(Debug)]
enum Flight {
    List(State),
    Checks(Vec<String>),
}

#[derive(Debug, Default)]
pub struct ForgeBook {
    repo: String,
    /// 用户选的远程；空的照仓库定
    picked: String,
    spots: Vec<ForgeSpot>,
    spot: Option<ForgeSpot>,
    refs: Refs,
    remotes: Vec<(String, Remote)>,
    lists: [List; 3],
    checks: BTreeMap<String, Read>,
    /// 各分支最新的提交，合并请求没带着检查的
    tips: Vec<String>,
    /// 提交头一次见到的时候
    born: BTreeMap<String, u64>,
    /// 正看着哪个提交的检查
    focus: String,
    checks_due: u64,
    checks_forced: BTreeSet<String>,
    checks_trouble: Option<Trouble>,
    flights: BTreeMap<u64, Flight>,
    last: u64,
    marks: ForgeMarks,
}

fn slot(state: State) -> usize {
    match state {
        State::Open => 0,
        State::Merged => 1,
        State::Closed => 2,
    }
}

impl ForgeBook {
    /// `repo`：工作树的根。
    pub fn new(repo: &str) -> ForgeBook {
        ForgeBook {
            repo: repo.into(),
            ..ForgeBook::default()
        }
    }

    /// 仓库、平台变了：看哪个远程、小牌画在哪照现在的。`upstream`：当前分支的上游；`machine`：仓库在哪台
    /// 主机上。
    pub fn sync(
        &mut self,
        refs: &Refs,
        remotes: &[(String, Remote)],
        upstream: Option<&str>,
        machine: &str,
        now: u64,
    ) {
        let moved = refs.remotes != self.refs.remotes;
        self.refs = refs.clone();
        self.remotes = remotes.to_vec();
        self.spots = spots(remotes, machine);
        // 选过的那个平台看不了合并请求了：照仓库定
        let first = (self.spots.iter())
            .find(|one| one.remote == self.picked && one.page)
            .map(|one| one.remote.clone())
            .or_else(|| home(&self.spots, upstream));
        let spot = first.and_then(|name| self.spots.iter().find(|one| one.remote == name).cloned());
        if spot != self.spot {
            let same = match (&spot, &self.spot) {
                (Some(new), Some(old)) => {
                    (&new.web, &new.forge, new.page, new.checks)
                        == (&old.web, &old.forge, old.page, old.checks)
                }
                _ => false,
            };
            self.spot = spot;
            if !same {
                self.clear();
            }
        } else if moved {
            // 刚获取、推送过：主机上可能还是一分钟以内读的，过一分钟再问一次
            for list in &mut self.lists {
                list.due = list.due.min(now);
            }
        }
        self.mark(now);
    }

    fn clear(&mut self) {
        self.lists = Default::default();
        self.lists[0].used = true;
        self.lists[1].used = true;
        self.checks.clear();
        self.checks_due = 0;
        self.checks_forced.clear();
        self.checks_trouble = None;
        self.flights.clear();
    }

    /// 有托管平台的几个远程，能选看哪个的。
    pub fn spots(&self) -> &[ForgeSpot] {
        &self.spots
    }

    /// 看的是哪个远程的；没有托管平台是 None。
    pub fn spot(&self) -> Option<&ForgeSpot> {
        self.spot.as_ref()
    }

    /// 改看远程 `remote` 的（空的是照仓库定），接着要 [`ForgeBook::sync`]。
    pub fn pick(&mut self, remote: &str) {
        self.picked = remote.into();
    }

    /// 打开了哪一栏：太久没读的重读。
    pub fn show(&mut self, state: State, now: u64) {
        let list = &mut self.lists[slot(state)];
        list.used = true;
        if list.read > 0 && now >= list.read + SOON && list.trouble.is_none() {
            list.due = list.due.min(now);
        }
    }

    /// 正看着哪个提交的检查；空的是没有。
    pub fn focus(&mut self, commit: &str) {
        self.focus = commit.into();
    }

    pub fn more(&mut self, state: State) {
        let list = &mut self.lists[slot(state)];
        list.more = !list.next.is_empty();
    }

    /// 用户点了刷新、重试：现在就去问平台。
    pub fn refresh(&mut self) {
        for list in self.lists.iter_mut().filter(|list| list.used) {
            list.due = 0;
            list.forced = true;
        }
        self.checks_due = 0;
        self.checks_forced = self.wanted().into_iter().collect();
    }

    /// 用户刷新了一个提交的检查。
    pub fn refresh_checks(&mut self, commit: &str) {
        self.checks_due = 0;
        self.checks_forced.insert(commit.into());
    }

    /// 刚创建了一个：先放进来，平台上的一分钟后再读。
    pub fn created(&mut self, request: Request, now: u64) {
        let list = &mut self.lists[0];
        list.requests.retain(|one| one.id != request.id);
        list.requests.insert(0, request);
        list.due = now + SOON;
        self.mark(now);
    }

    /// 要发的请求；都在等着的、不到时候的不给。界面看得见时隔几秒来取一次，收到结果、仓库变了也来取。
    pub fn asks(&mut self, now: u64) -> Vec<ForgeAsk> {
        let Some(spot) = self.spot.clone() else {
            return Vec::new();
        };
        let mut asks = Vec::new();
        if spot.page {
            for state in State::ALL {
                let list = &mut self.lists[slot(state)];
                if list.asking || !list.used {
                    continue;
                }
                let page = match (&list.pass, list.more) {
                    (Some(_), _) => list.next.clone(),
                    (None, true) => list.next.clone(),
                    (None, false) if now >= list.due => {
                        list.pass = Some((Vec::new(), 0));
                        String::new()
                    }
                    _ => continue,
                };
                list.asking = true;
                let ask = RequestsAsk {
                    repo: self.repo.clone(),
                    remote: spot.remote.clone(),
                    state: Some(state),
                    limit: match state {
                        State::Open => forge::LIMIT,
                        _ => PAGE,
                    },
                    page,
                    refresh: std::mem::take(&mut list.forced),
                    ..RequestsAsk::default()
                };
                let params = serde_json::to_string(&ask).unwrap_or_default();
                asks.push(self.fly(Flight::List(state), method::REQUESTS, params));
            }
        }
        if let Some((commits, refresh)) = self.checks_wanted(&spot, now) {
            let ask = ChecksAsk {
                repo: self.repo.clone(),
                remote: spot.remote,
                commits: commits.clone(),
                refresh,
            };
            let params = serde_json::to_string(&ask).unwrap_or_default();
            asks.push(self.fly(Flight::Checks(commits), method::CHECKS, params));
        }
        asks
    }

    fn fly(&mut self, flight: Flight, method: &str, params: String) -> ForgeAsk {
        self.last += 1;
        self.flights.insert(self.last, flight);
        ForgeAsk {
            id: self.last,
            method: method.into(),
            params,
        }
    }

    /// 要知道检查的提交：正看着的在前，再是各分支最新的。
    fn wanted(&self) -> Vec<String> {
        let focus = (!self.focus.is_empty()).then(|| self.focus.clone());
        let rest = self.tips.iter().filter(|id| **id != self.focus).cloned();
        focus.into_iter().chain(rest).take(forge::COMMITS).collect()
    }

    /// 现在该问哪几个提交的检查，是不是用户点的刷新。
    fn checks_wanted(&mut self, spot: &ForgeSpot, now: u64) -> Option<(Vec<String>, bool)> {
        let busy = (self.flights.values()).any(|one| matches!(one, Flight::Checks(_)));
        // 合并请求自己带着检查，先读它
        let first = !spot.page || self.lists[0].read > 0;
        let failed = spot.page && self.lists[0].trouble.is_some();
        if !spot.checks || busy || !first || failed || now < self.checks_due {
            return None;
        }
        let wanted = self.wanted();
        if !self.checks_forced.is_empty() {
            let forced: Vec<String> = (std::mem::take(&mut self.checks_forced).into_iter())
                .filter(|id| wanted.contains(id))
                .collect();
            if !forced.is_empty() {
                return Some((forced, true));
            }
        }
        let due: Vec<String> = (wanted.into_iter())
            .filter(|id| {
                let Some(read) = self.checks.get(id) else {
                    return true;
                };
                let young = now < self.born.get(id).copied().unwrap_or(now) + FRESH;
                let wait = match read.checks.state {
                    Outcome::Running => SOON,
                    Outcome::None if young => SOON,
                    _ => LATER,
                };
                now >= read.at + wait
            })
            .collect();
        (!due.is_empty()).then_some((due, false))
    }

    /// 请求 `id` 的结果（JSON）。
    pub fn got(&mut self, id: u64, text: &str, now: u64) {
        let Some(flight) = self.flights.remove(&id) else {
            return;
        };
        let broken = |err: serde_json::Error| Trouble {
            message: err.to_string(),
            ..Trouble::default()
        };
        match flight {
            Flight::List(state) => match serde_json::from_str(text) {
                Ok(got) => self.got_list(state, got, now),
                Err(err) => self.list_failed(state, broken(err), now),
            },
            Flight::Checks(asked) => match serde_json::from_str(text) {
                Ok(got) => self.got_checks(&asked, got, now),
                Err(err) => self.checks_failed(broken(err), now),
            },
        }
        self.mark(now);
    }

    /// 请求 `id` 没成。`message` 空的是断线了：连上以后马上再问。
    pub fn failed(&mut self, id: u64, message: &str, now: u64) {
        let Some(flight) = self.flights.remove(&id) else {
            return;
        };
        if message.is_empty() {
            if let Flight::List(state) = flight {
                let list = &mut self.lists[slot(state)];
                (list.asking, list.more, list.pass) = (false, false, None);
                list.due = 0;
            }
            return;
        }
        let trouble = Trouble {
            message: message.into(),
            ..Trouble::default()
        };
        match flight {
            Flight::List(state) => self.list_failed(state, trouble, now),
            Flight::Checks(_) => self.checks_failed(trouble, now),
        }
    }

    fn got_list(&mut self, state: State, got: Requests, now: u64) {
        let list = &mut self.lists[slot(state)];
        list.place = got.place;
        if let Some(trouble) = got.trouble {
            // 主机上有上次读到的，这一端还没有
            if list.read == 0 && got.read > 0 {
                (list.requests, list.next) = (got.requests, got.next);
                (list.read, list.pages) = (got.read, 1);
            }
            return self.list_failed(state, trouble, now);
        }
        list.asking = false;
        list.trouble = None;
        let add = |all: &mut Vec<Request>, new: Vec<Request>| {
            let known: BTreeSet<String> = all.iter().map(|one| one.id.clone()).collect();
            all.extend(new.into_iter().filter(|one| !known.contains(&one.id)));
        };
        match list.pass.take() {
            Some((mut fresh, read)) => {
                if read == 0 {
                    list.read = got.read.max(1);
                }
                add(&mut fresh, got.requests);
                list.next = got.next;
                let read = read + 1;
                if read < list.pages && !list.next.is_empty() {
                    list.pass = Some((fresh, read));
                    return;
                }
                list.requests = fresh;
                list.pages = read;
            }
            None => {
                add(&mut list.requests, got.requests);
                list.next = got.next;
                list.pages += 1;
                list.more = false;
            }
        }
        let running = (list.requests.iter())
            .any(|one| one.state == State::Open && one.checks == Outcome::Running);
        list.due = now + if running { SOON } else { LATER };
    }

    fn list_failed(&mut self, state: State, trouble: Trouble, now: u64) {
        let list = &mut self.lists[slot(state)];
        (list.asking, list.more, list.pass) = (false, false, None);
        list.due = trouble.retry.max(now + SOON);
        list.trouble = Some(trouble);
    }

    fn got_checks(&mut self, asked: &[String], got: Commits, now: u64) {
        let failed = got.trouble.is_some();
        for id in asked {
            let checks = match got.checks.get(id) {
                Some(checks) => checks.clone(),
                // 平台上没有这个提交
                None if !failed => Checks::default(),
                None => continue,
            };
            self.checks.insert(id.clone(), Read { at: now, checks });
        }
        self.checks_due = 0;
        self.checks_trouble = None;
        if let Some(trouble) = got.trouble {
            self.checks_failed(trouble, now);
        }
    }

    fn checks_failed(&mut self, trouble: Trouble, now: u64) {
        self.checks_due = trouble.retry.max(now + SOON);
        self.checks_trouble = Some(trouble);
    }

    /// 小牌重新配一遍。
    fn mark(&mut self, now: u64) {
        self.marks = ForgeMarks::default();
        let Some(spot) = &self.spot else {
            self.tips = Vec::new();
            return;
        };
        let home = spot.remote.clone();
        let all: Vec<Request> = (self.lists.iter())
            .flat_map(|list| list.requests.iter().cloned())
            .collect();
        self.tips = tips(&all, &home, &self.refs, &self.remotes);
        for id in &self.tips {
            self.born.entry(id.clone()).or_insert(now);
        }
        let kept: BTreeSet<String> = (self.tips.iter().cloned())
            .chain(all.iter().map(|one| one.head.clone()))
            .chain([self.focus.clone()])
            .collect();
        self.checks.retain(|id, _| kept.contains(id));
        self.born.retain(|id, _| kept.contains(id));

        let rows = self.lines(&all);
        let of_request = |at: &usize| ForgeMark {
            tip: rows[*at].tip.clone(),
            commit: rows[*at].head.clone(),
            request: Some(rows[*at].clone()),
            checks: CheckKind::None,
        };
        let of_checks = |id: &str| {
            let list = checks(&self.checks.get(id)?.checks);
            (list.kind != CheckKind::None).then(|| ForgeMark {
                request: None,
                checks: list.kind,
                tip: list.tip,
                commit: id.to_string(),
            })
        };
        let got = marks(&all, &home, &self.refs, &self.remotes);
        let named = |map: &BTreeMap<String, usize>| -> HashMap<String, ForgeMark> {
            (map.iter())
                .map(|(name, at)| (name.clone(), of_request(at)))
                .collect()
        };
        let mut commits = named(&got.commits);
        for id in &self.tips {
            if !commits.contains_key(id)
                && let Some(mark) = of_checks(id)
            {
                commits.insert(id.clone(), mark);
            }
        }
        let head = self.current().and_then(|branch| {
            (got.branches.get(&branch.name).map(of_request)).or_else(|| {
                let to = pushed(branch, &self.refs, &self.remotes)?;
                (to.remote == home).then(|| of_checks(&to.tip)).flatten()
            })
        });
        self.marks = ForgeMarks {
            head,
            branches: named(&got.branches),
            remotes: named(&got.remotes),
            commits,
        };
    }

    fn current(&self) -> Option<&Branch> {
        self.refs.branches.iter().find(|branch| branch.current)
    }

    /// 当前分支推到了哪。
    fn mine(&self) -> Option<Pushed> {
        pushed(self.current()?, &self.refs, &self.remotes)
    }

    /// 写成一行行：另外读到的检查比列表新的用它。
    fn lines(&self, requests: &[Request]) -> Vec<RequestLine> {
        let home = self.spot.as_ref().map_or("", |spot| &spot.remote);
        let mine = (self.mine()).map_or(Vec::new(), |to| sources(&to, home, &self.remotes));
        (requests.iter())
            .map(|one| {
                let read = self.lists[slot(one.state)].read;
                let checks = (self.checks.get(&one.head)).filter(|checks| checks.at >= read);
                let current = mine.contains(&source_key(&one.source));
                line(one, checks.map(|read| &read.checks), current)
            })
            .collect()
    }

    pub fn marks(&self) -> &ForgeMarks {
        &self.marks
    }

    /// 左栏那一项的个数：打开着的；没读到过是空的。
    pub fn count(&self) -> String {
        count(&self.lists[0])
    }

    /// 一栏。`filter`：编号、标题、来源、作者里有它的。
    pub fn list(&self, state: State, filter: &str, clock: Clock) -> ForgeList {
        let list = &self.lists[slot(state)];
        let filter = filter.trim().to_lowercase();
        let mut rows = self.lines(&list.requests);
        if !filter.is_empty() {
            rows.retain(|one| {
                [&one.id, &one.title, &one.source, &one.author]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&filter))
            });
        }
        let request = self.spot.as_ref().map_or("", |spot| &spot.request);
        // 平台看不了的不去问主机
        let plain = self.spot.as_ref().filter(|spot| !spot.page);
        ForgeList {
            rows,
            count: count(list),
            more: !list.next.is_empty() && list.pass.is_none(),
            paging: list.more,
            loading: list.read == 0 && list.trouble.is_none() && plain.is_none(),
            busy: list.asking && list.read > 0 && !list.more,
            notice: (plain.map(super::plain)).or_else(|| {
                let trouble = list.trouble.as_ref()?;
                Some(notice(
                    &list.place,
                    trouble,
                    &clock.at(list.read),
                    clock.now,
                ))
            }),
            empty: match (filter.is_empty(), state) {
                (false, _) => tf!("没有匹配的{request}", request),
                (_, State::Open) => tf!("暂无打开的{request}", request),
                (_, State::Merged) => tf!("暂无已合并的{request}", request),
                (_, State::Closed) => tf!("暂无已关闭的{request}", request),
            },
        }
    }

    /// 编号是 `id` 的合并请求；没读到是 None。
    pub fn request(&self, id: &str) -> Option<RequestLine> {
        let one = (self.lists.iter())
            .flat_map(|list| &list.requests)
            .find(|one| one.id == id)?;
        self.lines(std::slice::from_ref(one)).pop()
    }

    /// 提交 `commit` 的检查，和它的合并请求 `request`（编号，空的是没有）。
    pub fn card(&self, commit: &str, request: &str) -> ForgeCard {
        let read = self.checks.get(commit);
        let asked = |flight: &Flight| matches!(flight, Flight::Checks(ids) if ids.iter().any(|id| id == commit));
        ForgeCard {
            request: self.request(request),
            commit: commit.into(),
            checks: read.map_or(CheckList::default(), |read| checks(&read.checks)),
            known: read.is_some(),
            reading: self.flights.values().any(asked),
            // 列表都读不到的，检查没去问：是同一个原因
            trouble: (self.checks_trouble.as_ref())
                .or(self.lists[0].trouble.as_ref())
                .map_or(String::new(), |trouble| trouble.message.clone()),
        }
    }

    /// 从 `source`（远程上的名字）到 `target` 打开着的合并请求。
    pub fn open(&self, source: &str, target: &str) -> Option<RequestLine> {
        let one = (self.lists[0].requests.iter())
            .find(|one| one.source == source && one.target == target)?;
        self.lines(std::slice::from_ref(one)).pop()
    }

    /// 读不到，去做点什么就能读到：左栏那一项画成要处理的。
    pub fn blocked(&self) -> bool {
        (self.lists[0].trouble.as_ref()).is_some_and(|trouble| {
            matches!(
                trouble.why,
                Why::Unset | Why::Plugin | Why::Token | Why::Expired
            )
        })
    }
}

fn count(list: &List) -> String {
    match (list.read, list.next.is_empty()) {
        (0, _) => String::new(),
        (_, true) => list.requests.len().to_string(),
        (_, false) => format!("{}+", list.requests.len()),
    }
}

/// 「合并请求」页各栏的名字。
pub fn tab_name(state: State) -> &'static str {
    use fr_core::i18n::trc;
    match state {
        State::Open => trc("合并请求", "打开"),
        State::Merged => tr("已合并"),
        State::Closed => trc("合并请求", "已关闭"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::hosting::{Def, FEATURES};
    use fr_core::offers::{Offer, What};
    use fr_core::program::Hosted;
    use serde_json::{Value, json};

    const MINUTE: u64 = 60_000;
    /// 2026-12-23 06:00（世界时）
    const NOW: u64 = 1_798_005_600_000;
    const CLOCK: Clock = Clock {
        now: NOW,
        zone: 480,
    };

    fn branch(name: &str, target: &str, current: bool) -> Branch {
        Branch {
            name: name.into(),
            target: target.into(),
            current,
            upstream: (!name.contains('/')).then(|| format!("origin/{name}")),
            ahead: 0,
            behind: 0,
            gone: false,
        }
    }

    fn refs(topic: &str) -> Refs {
        Refs {
            branches: vec![branch("main", "m", false), branch("topic", topic, true)],
            remotes: vec![
                branch("origin/main", "m", false),
                branch("origin/topic", topic, false),
            ],
            ..Refs::default()
        }
    }

    /// 装着托管平台插件的主机。
    const HOST: &str = "book-tests";

    fn remotes(repo: &str) -> Vec<(String, Remote)> {
        let remote = Remote {
            url: Some(format!("https://git.example.com/team/{repo}.git")),
            head: Some("main".into()),
            ..Remote::default()
        };
        vec![("origin".to_string(), remote)]
    }

    fn book() -> ForgeBook {
        let def = Def {
            hosts: vec!["git.example.com".into()],
            features: FEATURES.map(str::to_string).into(),
            ..Def::default()
        };
        let offer = Offer {
            plugin: "gitlab".into(),
            id: "gitlab".into(),
            name: "GitLab".into(),
            what: What::Forge(def),
            ..Offer::default()
        };
        let hosted = Hosted {
            offers: vec![offer],
            ..Hosted::default()
        };
        fr_core::program::hosted(HOST, &hosted);
        let mut book = ForgeBook::new("/srv/app");
        sync(&mut book, &refs("t"), NOW);
        book
    }

    fn sync(book: &mut ForgeBook, refs: &Refs, now: u64) {
        book.sync(refs, &remotes("app"), Some("origin/topic"), HOST, now);
    }

    fn request(id: &str, source: &str, head: &str, state: &str, checks: &str) -> Value {
        json!({ "id": id, "title": format!("标题{id}"), "url": "", "state": state,
            "source": source, "target": "main", "head": head, "updated": 5, "checks": checks })
    }

    fn page(requests: &[Value], next: &str) -> String {
        json!({ "place": { "remote": "origin", "host": "git.example.com", "web": "",
                "forge": "x", "name": "GitLab", "request": "合并请求" },
            "requests": requests, "next": next, "read": NOW })
        .to_string()
    }

    /// 发出去的请求写成短的：`打开 页`、`检查 提交…`，后面的 `!` 是用户点的刷新。
    fn said(asks: &[ForgeAsk]) -> Vec<String> {
        (asks.iter())
            .map(|ask| {
                let params: Value = serde_json::from_str(&ask.params).unwrap();
                let forced = if params["refresh"] == true { "!" } else { "" };
                let what = match params["commits"].as_array() {
                    Some(ids) => {
                        let ids: Vec<&str> = ids.iter().map(|id| id.as_str().unwrap()).collect();
                        format!("checks {}", ids.join(" "))
                    }
                    None => format!(
                        "{} {}",
                        params["state"].as_str().unwrap(),
                        params["page"].as_str().unwrap_or_default()
                    ),
                };
                format!("{}{forced}", what.trim())
            })
            .collect()
    }

    /// 都答上：`open`、`merged` 两栏。
    fn answer(book: &mut ForgeBook, now: u64, open: &[Value], merged: &[Value]) {
        for ask in book.asks(now) {
            let text = match ask.params.contains("\"open\"") {
                true => page(open, ""),
                false => page(merged, ""),
            };
            book.got(ask.id, &text, now);
        }
    }

    #[test]
    fn 先读合并请求_再问各分支的检查() {
        let mut book = book();
        assert!(book.list(State::Open, "", CLOCK).loading && book.count().is_empty());
        let asks = book.asks(NOW);
        assert_eq!(said(&asks), ["open", "merged"]);
        // 都在等着，不重复问
        assert!(book.asks(NOW).is_empty());
        let open = [request("!2", "topic", "t", "open", "running")];
        book.got(asks[0].id, &page(&open, ""), NOW);
        assert_eq!(book.count(), "1");
        // 带着检查的不另问，只问默认分支的
        let checks = book.asks(NOW);
        assert_eq!(said(&checks), ["checks m"]);
        let merged = [request("!1", "old", "o", "merged", "pass")];
        book.got(asks[1].id, &page(&merged, ""), NOW);
        let said = json!({ "place": Place::default(),
            "checks": { "m": { "state": "pass", "items": [{ "name": "a", "state": "pass" }] } } });
        book.got(checks[0].id, &said.to_string(), NOW);

        let marks = book.marks();
        let head = marks.head.as_ref().unwrap();
        assert_eq!(head.tip, "!2 标题!2 · 打开 · 检查进行中");
        assert!(head.request.as_ref().unwrap().current);
        assert_eq!(marks.branches.len(), 1);
        assert_eq!(marks.remotes["origin/topic"], marks.branches["topic"]);
        // 没有合并请求的提交只画检查
        assert_eq!(marks.commits["m"].tip, "检查通过 · 1/1");
        assert!(marks.commits["m"].request.is_none() && marks.commits.contains_key("o"));
        // 有在跑的一分钟后再问，已合并的不急
        assert!(book.asks(NOW + MINUTE - 1).is_empty());
        assert_eq!(super::tests::said(&book.asks(NOW + MINUTE)), ["open"]);
    }

    #[test]
    fn 推送以后接着问() {
        let mut book = book();
        answer(&mut book, NOW, &[], &[]);
        let ask = book.asks(NOW).remove(0);
        assert_eq!(said(std::slice::from_ref(&ask)), ["checks t m"]);
        let none = json!({ "place": Place::default(), "checks": {} }).to_string();
        book.got(ask.id, &none, NOW);
        assert_eq!(book.marks(), &ForgeMarks::default());
        // 新出现的提交先问得勤，过了十分钟还没有就不勤了
        assert_eq!(said(&book.asks(NOW + MINUTE)), ["checks t m"]);
        book.got(book.last, &none, NOW + 11 * MINUTE);
        let late = NOW + 12 * MINUTE;
        let asks = book.asks(late);
        assert_eq!(said(&asks), ["open", "merged"]);
        for ask in asks {
            book.got(ask.id, &page(&[], ""), late);
        }
        assert!(book.asks(late).is_empty());
        // 推送了新提交：合并请求、它的检查马上问
        sync(&mut book, &refs("t2"), late);
        assert_eq!(said(&book.asks(late)), ["open", "merged", "checks t2"]);
    }

    #[test]
    fn 翻页_重读时读过几页就读几页() {
        let mut book = book();
        let asks = book.asks(NOW);
        let one = |n: u32| request(&format!("!{n}"), "x", "h", "open", "none");
        book.got(asks[0].id, &page(&[one(9), one(8)], "P2"), NOW);
        let list = book.list(State::Open, "", CLOCK);
        assert!(list.more && list.count == "2+");
        book.more(State::Open);
        let more = book.asks(NOW);
        assert_eq!(said(&more[..1]), ["open P2"]);
        assert!(book.list(State::Open, "", CLOCK).paging);
        // 翻页中间来了新的，重复的不留两份
        book.got(more[0].id, &page(&[one(8), one(7)], "P3"), NOW);
        let ids = |book: &ForgeBook| -> Vec<String> {
            let list = book.list(State::Open, "", CLOCK);
            list.rows.into_iter().map(|row| row.id).collect()
        };
        assert_eq!(ids(&book), ["!9", "!8", "!7"]);
        // 重读：两页都读到才换上
        let later = NOW + 5 * MINUTE;
        let asks = book.asks(later);
        assert_eq!(said(&asks[..1]), ["open"]);
        book.got(asks[0].id, &page(&[one(10), one(9)], "Q2"), later);
        assert_eq!(ids(&book), ["!9", "!8", "!7"]);
        let asks = book.asks(later);
        assert_eq!(said(&asks[..1]), ["open Q2"]);
        book.got(asks[0].id, &page(&[one(8)], ""), later);
        assert_eq!(ids(&book), ["!10", "!9", "!8"]);
        assert_eq!(book.count(), "3");
        // 过滤
        let list = book.list(State::Open, "标题!1", CLOCK);
        assert_eq!((list.rows.len(), &*list.count), (1, "3"));
        assert_eq!(
            book.list(State::Open, "没有", CLOCK).empty,
            "没有匹配的合并请求"
        );
    }

    #[test]
    fn 没读成的留着上次的() {
        let mut book = book();
        answer(
            &mut book,
            NOW,
            &[request("!2", "topic", "t", "open", "pass")],
            &[],
        );
        let later = NOW + 5 * MINUTE;
        let asks = book.asks(later);
        let trouble = json!({ "place": { "remote": "origin", "host": "git.example.com", "web": "",
                "forge": "x", "name": "GitLab", "request": "合并请求" },
            "requests": [], "read": 0,
            "trouble": { "why": "limited", "message": "x", "retry": later + 12 * MINUTE } });
        book.got(asks[0].id, &trouble.to_string(), later);
        let clock = Clock {
            now: later,
            zone: 480,
        };
        let list = book.list(State::Open, "", clock);
        assert_eq!(list.rows.len(), 1);
        let notice = list.notice.unwrap();
        assert!(notice.banner);
        assert_eq!(notice.text, "12 分钟后重试 · 以下为 14:00 读取的内容");
        assert!(!book.blocked());
        // 平台说的时候之前不自己去问，用户点了才问
        assert!(
            !said(&book.asks(later + MINUTE))
                .iter()
                .any(|one| one == "open")
        );
        book.refresh();
        assert!(
            said(&book.asks(later + MINUTE))
                .iter()
                .any(|one| one == "open!")
        );

        // 断线了不算没读成，连上马上再问
        let mut book = super::tests::book();
        let asks = book.asks(NOW);
        book.failed(asks[0].id, "", NOW);
        assert!(book.list(State::Open, "", CLOCK).notice.is_none());
        assert_eq!(said(&book.asks(NOW)), ["open"]);
        // 头一次就没读成：居中写，左栏标出来
        let unset = json!({ "place": Place::default(), "requests": [],
            "trouble": { "why": "unset", "message": "x" } });
        book.got(book.last, &unset.to_string(), NOW);
        let list = book.list(State::Open, "", CLOCK);
        assert!(!list.loading && !list.notice.unwrap().banner && book.blocked());
        // 检查没去问，写的是同一个原因
        assert_eq!(book.card("t", "").trouble, "x");
    }

    #[test]
    fn 看着的提交_刚创建的() {
        let mut book = book();
        answer(
            &mut book,
            NOW,
            &[request("!2", "topic", "t", "open", "pass")],
            &[],
        );
        let id = book.asks(NOW)[0].id;
        book.got(id, "{\"place\":null}", NOW);
        assert!(!book.card("t", "!2").known);
        assert!(!book.card("t", "!2").trouble.is_empty());
        // 点开了：单独问它的各项，比列表里的新
        book.focus("t");
        book.refresh_checks("t");
        let asks = book.asks(NOW + 1);
        assert_eq!(said(&asks), ["checks t!"]);
        assert!(book.card("t", "").reading);
        let fail = json!({ "place": Place::default(),
            "checks": { "t": { "state": "fail", "items": [{ "name": "a", "state": "fail" }] } } });
        book.got(asks[0].id, &fail.to_string(), NOW + 1);
        let card = book.card("t", "!2");
        assert_eq!((&*card.checks.count, card.known), ("0/1", true));
        assert_eq!(card.request.unwrap().checks, CheckKind::Fail);
        assert_eq!(
            book.marks().head.as_ref().unwrap().tip,
            "!2 标题!2 · 打开 · 检查失败"
        );
        // 列表后来又读到的更新
        answer(
            &mut book,
            NOW + 5 * MINUTE,
            &[request("!2", "topic", "t", "open", "pass")],
            &[],
        );
        book.lists[0].read = NOW + 5 * MINUTE;
        book.mark(NOW + 5 * MINUTE);
        assert_eq!(book.request("!2").unwrap().checks, CheckKind::Pass);

        let made = Request {
            id: "!3".into(),
            source: "main".into(),
            target: "dev".into(),
            ..Request::default()
        };
        book.created(made, NOW);
        assert_eq!(book.count(), "2");
        assert_eq!(book.open("main", "dev").unwrap().id, "!3");
        assert!(book.open("main", "main").is_none());
    }

    #[test]
    fn 换了平台从头读() {
        let mut book = book();
        answer(
            &mut book,
            NOW,
            &[request("!2", "topic", "t", "open", "pass")],
            &[],
        );
        let ask = book.asks(NOW).remove(0);
        book.sync(&refs("t"), &remotes("other"), None, HOST, NOW);
        assert!(book.count().is_empty() && book.marks().head.is_none());
        // 原来那个的结果来晚了，不要
        book.got(ask.id, "{}", NOW);
        assert!(book.list(State::Open, "", CLOCK).loading);
        assert_eq!(said(&book.asks(NOW)), ["open", "merged"]);
        // 没有托管平台：什么都不问
        book.sync(&refs("t"), &[], None, HOST, NOW);
        assert!(book.spot().is_none() && book.asks(NOW).is_empty());
        // 平台看不了合并请求的也不问，说明原因
        let mut remotes = remotes("app");
        remotes[0].1.url = Some("https://github.com/team/app.git".into());
        book.sync(&refs("t"), &remotes, None, HOST, NOW);
        assert!(book.asks(NOW).is_empty());
        let list = book.list(State::Open, "", CLOCK);
        assert!(!list.loading);
        assert_eq!(list.notice.unwrap().title, "未安装支持 GitHub 的插件");
        // 选过看它的：有别的能看就看别的
        remotes.extend(
            self::remotes("app")
                .into_iter()
                .map(|(_, at)| ("mine".into(), at)),
        );
        book.pick("origin");
        book.sync(&refs("t"), &remotes, None, HOST, NOW);
        assert_eq!(book.spot().unwrap().remote, "mine");
    }
}
