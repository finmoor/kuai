//! 「概览」的界面数据：走势三张图（[`trend`]），谁在占着（[`view`]：会话、进程、端口三栏，搜索、合并、排序）。
//! 各端只管画。

use std::collections::{HashMap, HashSet};

use fr_core::files::{human_size, size_pair};
use fr_core::i18n::tr;
use fr_core::protocol::TermInfo;
use fr_core::session_state::{self, Doing, Kind};
use fr_core::system::{Listening, Point, Running, Span, Trend, Usage, Uses, percent};
use fr_core::tf;
use fr_core::zone;
use serde::{Deserialize, Serialize};

// ---------- 走势 ----------

/// 一条线：各段的点（横、纵都是 0～1，纵向 0 在上面）。没量的地方断开，单独一个点的不画。
pub type Line = Vec<Vec<(f32, f32)>>;

/// 比这还慢的不撑满：几百字节的起伏不画成山。
const QUIET: u64 = 16 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TrendView {
    pub cpu: Line,
    pub mem: Line,
    pub down: Line,
    pub up: Line,
    /// 网络那张顶上的刻度：「1.2 MB/s」
    pub top: String,
    /// 横轴左边写的：「5 分钟前」「13:06」
    pub from: String,
    /// 各个点：指着的时候写它；没量的是 None
    pub spots: Vec<Option<Spot>>,
}

/// 走势里的一刻。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spot {
    /// 「现在」「40 秒前」「14:05」
    pub when: String,
    pub cpu: u32,
    pub mem: Option<u32>,
    /// 「9.4 / 32 GB」
    pub size: String,
    pub down: String,
    pub up: String,
    /// 四条线在这一刻的纵向位置，同 [`Line`]：CPU、内存、下行、上行
    pub at: [f32; 4],
}

impl TrendView {
    /// 指着横向的 `aim` 处（0～1）是哪一刻：它在哪（0～1）、写什么。
    pub fn near(&self, aim: f32) -> Option<(f32, &Spot)> {
        let last = self.spots.len().checked_sub(1)?.max(1) as f32;
        let index = (aim.clamp(0., 1.) * last).round();
        let spot = self.spots.get(index as usize)?.as_ref()?;
        Some((index / last, spot))
    }
}

pub fn rate(bytes: u64) -> String {
    format!("{}/s", human_size(bytes))
}

/// `total`：内存一共多少，还不知道是 0。
pub fn trend(trend: &Trend, span: Span, total: u64) -> TrendView {
    let points = &trend.points;
    let last = points.len().saturating_sub(1).max(1);
    let most = (points.iter().flatten())
        .map(|Point(_, _, down, up)| *down.max(up))
        .max()
        .unwrap_or(0);
    // 留一点空，最高的不贴着边
    let top = (most + most / 8).max(QUIET);
    let mine = zone::mine();
    let clock = |secs: u64| {
        let wall = mine.wall_at(secs as i64);
        let today = mine.wall_at(trend.end as i64);
        let time = format!("{:02}:{:02}", wall.hour, wall.minute);
        match (wall.year, wall.month, wall.day) == (today.year, today.month, today.day) {
            true => time,
            false => format!("{} {time}", tr("昨天")),
        }
    };
    let down_to = |part: u64, all: u64| match all {
        0 => 1.,
        _ => 1. - (part.min(all) as f32 / all as f32),
    };
    let spots: Vec<Option<Spot>> = (points.iter().enumerate())
        .map(|(index, point)| {
            let Point(cpu, mem, down, up) = (*point)?;
            let back = (points.len() - 1 - index) as u64 * trend.every;
            let when = match (span, back) {
                (_, 0) => tr("现在").to_string(),
                (Span::Minutes, 1..60) => tf!("{n} 秒前", n = back),
                (Span::Minutes, _) => tf!("{m} 分 {s} 秒前", m = back / 60, s = back % 60),
                _ => clock(trend.end - back),
            };
            let known = total > 0;
            Some(Spot {
                when,
                cpu,
                mem: (known.then(|| percent(mem, total.saturating_sub(mem)))).flatten(),
                size: match known {
                    true => size_pair(mem, total),
                    false => human_size(mem),
                },
                down: rate(down),
                up: rate(up),
                at: [
                    down_to(u64::from(cpu), 100),
                    down_to(mem, total),
                    down_to(down, top),
                    down_to(up, top),
                ],
            })
        })
        .collect();
    let line = |part: usize| -> Line {
        let mut runs: Line = vec![Vec::new()];
        for (index, spot) in spots.iter().enumerate() {
            match (spot, runs.last_mut()) {
                (Some(spot), Some(run)) => run.push((index as f32 / last as f32, spot.at[part])),
                _ => runs.push(Vec::new()),
            }
        }
        runs.retain(|run| run.len() > 1);
        runs
    };
    TrendView {
        cpu: line(0),
        mem: line(1),
        down: line(2),
        up: line(3),
        top: rate(top),
        from: match span {
            Span::Minutes => tr("5 分钟前").to_string(),
            _ => clock(trend.end.saturating_sub(span.secs())),
        },
        spots,
    }
}

/// 「5 分钟」「1 小时」「24 小时」。
pub fn span_name(span: Span) -> &'static str {
    match span {
        Span::Minutes => tr("5 分钟"),
        Span::Hour => tr("1 小时"),
        Span::Day => tr("24 小时"),
    }
}

/// 隔多少毫秒再要一次：来了新的点就要。
pub fn again(span: Span) -> u64 {
    span.every().min(60) * 1000
}

// ---------- 谁在占着 ----------

/// 人选的。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Look {
    /// 进程、端口两栏搜什么
    #[serde(default)]
    pub query: String,
    /// 进程照内存排，不是就照 CPU
    #[serde(default)]
    pub by_mem: bool,
    /// 点开着的行（[`UseRow::key`]、会话的编号）
    #[serde(default)]
    pub open: Vec<String>,
}

/// 一个会话叫什么、在做什么，照会话列表。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionTag {
    pub term: String,
    pub title: String,
    /// 哪个仓库、目录；临时会话、SSH 会话是空的
    pub place: String,
    /// 图标和它的颜色，同 [`crate::board::SideLook`]
    pub icon: String,
    pub color: String,
    /// 「等待确认」「闲置」；干着活的、普通终端是空的
    pub state: String,
    /// 等人处理：换颜色
    pub ask: bool,
    /// 能马上休眠（闲着的 AI 会话）
    pub sleep: bool,
}

impl SessionTag {
    /// `can`：主机有这个能力。图标由各端自己填。
    pub fn of(info: &TermInfo, title: String, place: String, can: impl Fn(&str) -> bool) -> Self {
        let doing = session_state::doing(info);
        let ai = matches!(session_state::kind_of_info(info), Kind::Agent(_));
        SessionTag {
            term: info.term.clone(),
            title,
            place,
            state: match (doing, ai) {
                (Doing::Waiting, _) => tr("等待确认").into(),
                (Doing::Idle, true) => tr("闲置").into(),
                _ => String::new(),
            },
            ask: doing == Doing::Waiting,
            sleep: doing == Doing::Idle && session_state::sleep_items(info, can).sleep,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsesView {
    /// 内存各占多少：会话、其他程序、可用；还不知道一共多少时是空的
    pub split: Vec<Share>,
    /// 占内存多的在前
    pub sessions: Vec<SessionUse>,
    pub procs: Found,
    pub ports: Found,
}

/// 内存条上的一段。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Share {
    pub name: String,
    pub size: String,
    /// 占整条的多少（0～1）
    pub part: f32,
}

/// 一个会话占了多少。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SessionUse {
    pub tag: SessionTag,
    pub cpu: String,
    pub mem: String,
    /// 它起的进程，占内存多的在前；没点开的是空的
    pub procs: Vec<UseRow>,
}

/// 一栏里搜到的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Found {
    pub rows: Vec<UseRow>,
    /// 一共多少个
    pub all: u32,
    /// 搜着的时候：「6 / 250」
    pub count: String,
}

/// 一段字：前面的、搜到的、后面的。没搜到的后两段是空的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Text {
    pub before: String,
    pub hit: String,
    pub after: String,
}

impl Text {
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.hit.is_empty()
    }

    pub fn whole(&self) -> String {
        format!("{}{}{}", self.before, self.hit, self.after)
    }
}

/// 进程、端口两栏的一行，会话点开后的一行也是。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct UseRow {
    pub key: String,
    /// 合成一行的：点开没有；单个的是 None
    pub open: Option<bool>,
    /// 合成一行的里面的一个
    pub sub: bool,
    pub name: Text,
    /// 运行的脚本
    pub script: Text,
    /// PID；合成一行的是「38 个」
    pub note: Text,
    /// 在听着的端口：「:3000」；端口那一栏是「3000」
    pub port: Text,
    /// 哪个会话起的
    pub by: Option<SessionTag>,
    pub cpu: String,
    pub mem: String,
    /// 访问范围：「仅此主机」「不限」（端口那一栏才有）
    pub scope: String,
    /// 别的电脑也连得上（端口那一栏才有）
    pub anywhere: bool,
    /// 能在浏览器中打开的端口
    pub web: Option<u16>,
    /// 能结束的
    pub end: Option<Ending>,
}

/// 结束一个进程要问的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Ending {
    pub pid: u32,
    pub started: u64,
    /// 「结束 node？」
    pub title: String,
    /// 一句一行
    pub lines: Vec<String>,
}

/// 进程名去掉 `.exe`。
fn plain(name: &str) -> &str {
    let cut = name.len().saturating_sub(4);
    match name.get(cut..) {
        Some(end) if cut > 0 && end.eq_ignore_ascii_case(".exe") => &name[..cut],
        _ => name,
    }
}

/// 合成一行时叫什么：内核线程（不占内存，名字是 `kworker/3:1`）只要前一段。
fn family(one: &Running) -> &str {
    let name = plain(&one.name);
    match one.mem == 0 && one.fixed {
        true => name.split(['/', ':']).next().unwrap_or(name),
        false => name,
    }
}

fn cpu(part: f64) -> String {
    match part < 0.05 {
        true => "0%".into(),
        false => format!("{part:.1}%"),
    }
}

/// 不是网页的端口：远程登录、文件共享、数据库这些。
const NOT_WEB: [u16; 34] = [
    21, 22, 23, 25, 53, 110, 111, 135, 139, 143, 389, 445, 465, 587, 636, 993, 995, 1433, 1521,
    2049, 2375, 2376, 3306, 3389, 5040, 5432, 5672, 5900, 5985, 6379, 9092, 11211, 27017, 33060,
];

/// Windows 自己的几个：听着的都不是网页。
const NOT_WEB_BY: [&str; 7] = [
    "svchost", "lsass", "wininit", "services", "spoolsv", "system", "kuaid",
];

fn web(one: &Listening) -> bool {
    !NOT_WEB.contains(&one.port) && !NOT_WEB_BY.contains(&&plain(&one.by.name).to_lowercase()[..])
}

/// 搜的几个词，小写。
struct Query(Vec<String>);

impl Query {
    fn new(text: &str) -> Query {
        Query(text.split_whitespace().map(str::to_lowercase).collect())
    }

    /// 几个词都要有。
    fn hits(&self, parts: &[&str]) -> bool {
        let parts: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
        (self.0.iter()).all(|word| parts.iter().any(|part| part.contains(word.as_str())))
    }

    /// 标出搜到的：最长的那个词。
    fn mark(&self, text: &str) -> Text {
        let lower = text.to_lowercase();
        let found = (self.0.iter())
            // 大小写换了长度的字（少见的几个文字）对不上位置，不标
            .filter(|_| lower.len() == text.len())
            .filter_map(|word| Some((lower.find(word.as_str())?, word.len())))
            .max_by_key(|(_, len)| *len)
            .filter(|(at, len)| text.is_char_boundary(*at) && text.is_char_boundary(at + len));
        match found {
            Some((at, len)) => Text {
                before: text[..at].into(),
                hit: text[at..at + len].into(),
                after: text[at + len..].into(),
            },
            None => Text {
                before: text.into(),
                ..Default::default()
            },
        }
    }
}

/// 一份占用排成三栏。`mem`：此主机的内存；`tag_of`：会话叫什么，不认识的是 None（刚结束）。
pub fn view(
    uses: &Uses,
    mem: Option<Usage>,
    look: &Look,
    tag_of: impl Fn(&str) -> Option<SessionTag>,
) -> UsesView {
    let terms: HashSet<&str> = (uses
        .procs
        .iter()
        .chain(uses.ports.iter().map(|one| &one.by)))
    .map(|one| one.term.as_str())
    .filter(|term| !term.is_empty())
    .collect();
    let tags: HashMap<&str, SessionTag> = (terms.into_iter())
        .filter_map(|term| Some((term, tag_of(term)?)))
        .collect();
    let mut ports: HashMap<u32, Vec<u16>> = HashMap::new();
    for one in uses.ports.iter().filter(|one| one.by.pid != 0) {
        ports.entry(one.by.pid).or_default().push(one.port);
    }
    let draw = Draw {
        query: Query::new(&look.query),
        tags: &tags,
        ports: &ports,
    };
    let sessions = draw.sessions(uses, look);
    let own: u64 = (uses.procs.iter())
        .filter(|one| !one.term.is_empty())
        .map(|one| one.mem)
        .sum();
    UsesView {
        split: mem.map(|mem| split(own, mem)).unwrap_or_default(),
        sessions,
        procs: draw.procs(uses, look),
        ports: draw.listening(&uses.ports),
    }
}

/// 内存条：会话、其他程序、可用。
fn split(own: u64, mem: Usage) -> Vec<Share> {
    if mem.total == 0 {
        return Vec::new();
    }
    let own = own.min(mem.used);
    let one = |name: &'static str, size: u64| Share {
        name: name.into(),
        size: human_size(size),
        part: size as f32 / mem.total as f32,
    };
    vec![
        one(tr("会话"), own),
        one(tr("其他程序"), mem.used - own),
        one(tr("可用"), mem.total.saturating_sub(mem.used)),
    ]
}

struct Draw<'a> {
    query: Query,
    tags: &'a HashMap<&'a str, SessionTag>,
    ports: &'a HashMap<u32, Vec<u16>>,
}

impl Draw<'_> {
    fn sessions(&self, uses: &Uses, look: &Look) -> Vec<SessionUse> {
        let mut by: HashMap<&str, Vec<&Running>> = HashMap::new();
        for one in uses.procs.iter().filter(|one| !one.term.is_empty()) {
            by.entry(&one.term).or_default().push(one);
        }
        let mut all: Vec<(u64, SessionUse)> = (by.into_iter())
            .filter_map(|(term, mut procs)| {
                let tag = self.tags.get(term)?.clone();
                let mem = procs.iter().map(|one| one.mem).sum();
                let used: f64 = procs.iter().map(|one| one.cpu).sum();
                procs.sort_by_key(|one| (std::cmp::Reverse(one.mem), one.pid));
                let none = Query(Vec::new());
                let open = look.open.iter().any(|key| key == term);
                let rows = match open {
                    true => (procs.into_iter())
                        .map(|one| self.row(one, true, &none))
                        .collect(),
                    false => Vec::new(),
                };
                let row = SessionUse {
                    tag,
                    cpu: cpu(used),
                    mem: human_size(mem),
                    procs: rows,
                };
                Some((mem, row))
            })
            .collect();
        all.sort_by(|(a, one), (b, two)| b.cmp(a).then(one.tag.term.cmp(&two.tag.term)));
        all.into_iter().map(|(_, row)| row).collect()
    }

    /// 搜得到这一个吗。
    fn hits(&self, one: &Running, ports: &[u16]) -> bool {
        let tag = self.tags.get(one.term.as_str());
        let mut parts = vec![one.pid.to_string()];
        parts.extend(ports.iter().map(|port| format!(":{port}")));
        let mut parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        parts.extend([&one.name[..], &one.script]);
        parts.extend(tag.iter().flat_map(|tag| [&tag.title[..], &tag.place]));
        self.query.hits(&parts)
    }

    fn of(&self, pid: u32) -> &[u16] {
        self.ports.get(&pid).map_or(&[], Vec::as_slice)
    }

    /// 全部进程：同一个程序、同一个脚本、同一个会话的合成一行。
    fn procs(&self, uses: &Uses, look: &Look) -> Found {
        let mut groups: HashMap<(&str, &str, &str), Vec<&Running>> = HashMap::new();
        let mut found = 0;
        for one in &uses.procs {
            if self.hits(one, self.of(one.pid)) {
                found += 1;
                let key = (family(one), &one.script[..], &one.term[..]);
                groups.entry(key).or_default().push(one);
            }
        }
        let used = |procs: &[&Running]| procs.iter().map(|one| one.cpu).sum::<f64>();
        let held = |procs: &[&Running]| procs.iter().map(|one| one.mem).sum::<u64>();
        let mut groups: Vec<_> = groups.into_iter().collect();
        groups.sort_by(|(one, a), (two, b)| {
            let by_cpu = used(b).total_cmp(&used(a));
            let by_mem = held(b).cmp(&held(a));
            let first = match look.by_mem {
                true => by_mem.then(by_cpu),
                false => by_cpu.then(by_mem),
            };
            first.then_with(|| one.cmp(two))
        });
        let mut rows = Vec::new();
        for ((name, script, term), mut procs) in groups {
            if let [one] = procs[..] {
                rows.push(self.row(one, false, &self.query));
                continue;
            }
            let key = format!("{name}|{script}|{term}");
            let open = look.open.contains(&key);
            rows.push(UseRow {
                key,
                open: Some(open),
                name: self.query.mark(name),
                script: self.query.mark(script),
                note: Text {
                    before: tf!("{n} 个", n = procs.len()),
                    ..Default::default()
                },
                by: self.tags.get(term).cloned(),
                cpu: cpu(used(&procs)),
                mem: human_size(held(&procs)),
                ..Default::default()
            });
            if open {
                procs.sort_by(|a, b| {
                    let by_cpu = b.cpu.total_cmp(&a.cpu);
                    let by_mem = b.mem.cmp(&a.mem);
                    let first = match look.by_mem {
                        true => by_mem.then(by_cpu),
                        false => by_cpu.then(by_mem),
                    };
                    first.then(a.pid.cmp(&b.pid))
                });
                rows.extend(
                    procs
                        .into_iter()
                        .map(|one| self.row(one, true, &self.query)),
                );
            }
        }
        self.found(rows, found, uses.count)
    }

    fn listening(&self, ports: &[Listening]) -> Found {
        let mut all: Vec<&Listening> = ports.iter().collect();
        // 会话的在前
        all.sort_by_key(|one| (one.by.term.is_empty(), one.port, one.by.pid));
        let rows: Vec<UseRow> = (all.into_iter())
            .filter(|one| self.hits(&one.by, &[one.port]))
            .map(|one| UseRow {
                key: format!("{}|{}", one.port, one.by.pid),
                port: self.port(&one.port.to_string()),
                name: match one.by.pid {
                    0 => Text {
                        before: tr("其他用户的程序").into(),
                        ..Default::default()
                    },
                    _ => self.query.mark(plain(&one.by.name)),
                },
                note: match one.by.pid {
                    0 => Text::default(),
                    pid => self.query.mark(&pid.to_string()),
                },
                scope: match one.local {
                    true => tr("仅此主机"),
                    false => tr("不限"),
                }
                .into(),
                anywhere: !one.local,
                web: web(one).then_some(one.port),
                ..self.row(&one.by, false, &self.query)
            })
            .collect();
        let found = rows.len() as u32;
        self.found(rows, found, ports.len() as u32)
    }

    fn found(&self, rows: Vec<UseRow>, found: u32, all: u32) -> Found {
        Found {
            rows,
            all,
            count: match self.query.0.is_empty() {
                true => String::new(),
                false => format!("{found} / {all}"),
            },
        }
    }

    /// 标出端口：搜的时候可以带冒号。
    fn port(&self, text: &str) -> Text {
        let words = self.query.0.iter();
        let bare = words.map(|word| word.trim_start_matches(':').to_string());
        Query(bare.filter(|word| !word.is_empty()).collect()).mark(text)
    }

    /// 单个进程。`sub`：合成一行的、会话的里面的一个。
    fn row(&self, one: &Running, sub: bool, query: &Query) -> UseRow {
        let ports = self.of(one.pid);
        let listed: Vec<String> = ports
            .iter()
            .take(3)
            .map(|port| format!(":{port}"))
            .collect();
        let port = match query.0.is_empty() {
            true => Text {
                before: listed.join(" "),
                ..Default::default()
            },
            false => self.port(&listed.join(" ")),
        };
        let tag = self.tags.get(one.term.as_str());
        UseRow {
            key: one.pid.to_string(),
            open: None,
            sub,
            name: query.mark(plain(&one.name)),
            script: query.mark(&one.script),
            note: query.mark(&one.pid.to_string()),
            port,
            by: tag.cloned(),
            cpu: cpu(one.cpu),
            mem: human_size(one.mem),
            scope: String::new(),
            anywhere: false,
            web: None,
            end: (!one.fixed).then(|| ending(one, tag, ports)),
        }
    }
}

fn ending(one: &Running, tag: Option<&SessionTag>, ports: &[u16]) -> Ending {
    let who = match tag {
        Some(tag) => tf!(
            "PID {pid}，由会话「{name}」启动。",
            pid = one.pid,
            name = tag.title
        ),
        None => tf!("PID {pid}。", pid = one.pid),
    };
    let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
    let lost = match ports.is_empty() {
        true => tr("未保存的内容会丢失。").to_string(),
        false => tf!(
            "端口 {port} 会释放，未保存的内容会丢失。",
            port = ports.join(", ")
        ),
    };
    Ending {
        pid: one.pid,
        started: one.started,
        title: tf!("结束 {name}？", name = plain(&one.name)),
        lines: vec![who, lost],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn one(pid: u32, name: &str, cpu: f64, mem: u64, term: &str) -> Running {
        Running {
            pid,
            started: 9,
            name: name.into(),
            cpu,
            mem: mem * MB,
            term: term.into(),
            ..Default::default()
        }
    }

    fn uses() -> Uses {
        let mut procs = vec![
            one(10, "pwsh.exe", 0., 60, "t1"),
            one(11, "node.exe", 2.14, 300, "t1"),
            one(12, "claude.exe", 3., 500, "t2"),
            one(20, "chrome.exe", 1., 400, ""),
            one(21, "chrome.exe", 4., 100, ""),
            one(30, "sshd", 0., 9, ""),
            one(31, "kworker/0:1", 0., 0, ""),
            one(32, "kworker/u8:2-events", 0.02, 0, ""),
        ];
        procs[1].script = "vite".into();
        for at in 5..8 {
            procs[at].fixed = true;
        }
        let listen = |port: u16, local: bool, by: &Running| Listening {
            port,
            local,
            by: by.clone(),
        };
        let ports = vec![
            listen(22, false, &procs[5]),
            listen(5173, true, &procs[1]),
            listen(
                8443,
                false,
                &Running {
                    fixed: true,
                    ..Default::default()
                },
            ),
        ];
        Uses {
            count: 8,
            procs,
            ports,
        }
    }

    fn tag(term: &str) -> Option<SessionTag> {
        let (title, place) = match term {
            "t1" => ("日期范围", "web"),
            "t2" => ("发布", "api"),
            _ => return None,
        };
        Some(SessionTag {
            term: term.into(),
            title: title.into(),
            place: place.into(),
            ..Default::default()
        })
    }

    fn seen(look: &Look) -> UsesView {
        let mem = Usage {
            used: 2000 * MB,
            total: 4000 * MB,
        };
        view(&uses(), Some(mem), look, tag)
    }

    fn names(found: &Found) -> Vec<String> {
        let name = |row: &UseRow| match row.open {
            Some(_) => format!("{} {}", row.name.whole(), row.note.whole()),
            None if row.sub => format!("  {}", row.note.whole()),
            None => row.name.whole(),
        };
        found.rows.iter().map(name).collect()
    }

    #[test]
    fn 会话各占多少_点开看它起的() {
        let all = seen(&Look::default());
        let sizes: Vec<(&str, &str)> = (all.split.iter())
            .map(|one| (&one.name[..], &one.size[..]))
            .collect();
        assert_eq!(
            sizes,
            [("会话", "860 MB"), ("其他程序", "1.1 GB"), ("可用", "2 GB")]
        );
        assert!((all.split.iter().map(|one| one.part).sum::<f32>() - 1.).abs() < 1e-3);
        let rows: Vec<(&str, &str, &str)> = (all.sessions.iter())
            .map(|one| (&one.tag.title[..], &one.cpu[..], &one.mem[..]))
            .collect();
        assert_eq!(
            rows,
            [("发布", "3.0%", "500 MB"), ("日期范围", "2.1%", "360 MB")]
        );
        assert!(all.sessions.iter().all(|one| one.procs.is_empty()));
        let look = Look {
            open: vec!["t1".into()],
            // 会话那一栏不搜
            query: "没有的".into(),
            ..Default::default()
        };
        let opened = seen(&look);
        let inner = &opened.sessions[1].procs;
        assert_eq!(inner.len(), 2);
        assert_eq!(
            (inner[0].name.whole(), inner[0].port.whole()),
            ("node".into(), ":5173".into())
        );
        let end = inner[0].end.as_ref().unwrap();
        assert_eq!(
            (end.pid, end.started, &end.title[..]),
            (11, 9, "结束 node？")
        );
        assert_eq!(
            end.lines,
            [
                "PID 11，由会话「日期范围」启动。",
                "端口 5173 会释放，未保存的内容会丢失。"
            ]
        );
    }

    #[test]
    fn 进程合成一行_点开_照哪样排() {
        let all = seen(&Look::default());
        assert_eq!(
            names(&all.procs),
            [
                "chrome 2 个",
                "claude",
                "node",
                "kworker 2 个",
                "pwsh",
                "sshd"
            ]
        );
        assert_eq!((all.procs.all, &all.procs.count[..]), (8, ""));
        // 合成一行的不能一次全结束；系统的不能结束
        assert!(all.procs.rows[0].end.is_none() && all.procs.rows[5].end.is_none());
        assert_eq!(all.procs.rows[0].cpu, "5.0%");
        let look = Look {
            by_mem: true,
            open: vec!["chrome||".into()],
            ..Default::default()
        };
        let by_mem = seen(&look);
        assert_eq!(
            names(&by_mem.procs),
            [
                "chrome 2 个",
                "  20",
                "  21",
                "claude",
                "node",
                "pwsh",
                "sshd",
                "kworker 2 个"
            ]
        );
        assert!(by_mem.procs.rows[1].end.is_some());
    }

    #[test]
    fn 搜名称_脚本_编号_端口_会话() {
        let search = |query: &str| {
            seen(&Look {
                query: query.into(),
                ..Default::default()
            })
        };
        assert_eq!(names(&search("CHR").procs), ["chrome 2 个"]);
        assert_eq!(search("chr").procs.count, "2 / 8");
        assert_eq!(names(&search("vite").procs), ["node"]);
        assert_eq!(names(&search("12").procs), ["claude"]);
        assert_eq!(names(&search(":5173").procs), ["node"]);
        assert_eq!(names(&search("日期").procs), ["node", "pwsh"]);
        // 几个词都要有
        assert_eq!(names(&search("web node").procs), ["node"]);
        assert!(search("web claude").procs.rows.is_empty());
        let found = search("rom");
        let name = &found.procs.rows[0].name;
        assert_eq!(
            (&name.before[..], &name.hit[..], &name.after[..]),
            ("ch", "rom", "e")
        );
        let port = &search(":517").ports.rows[0].port;
        assert_eq!((&port.hit[..], &port.after[..]), ("517", "3"));
    }

    #[test]
    fn 端口_会话的在前() {
        let ports = seen(&Look::default()).ports;
        let rows: Vec<(String, String, &str, Option<u16>)> = (ports.rows.iter())
            .map(|row| (row.port.whole(), row.name.whole(), &row.scope[..], row.web))
            .collect();
        assert_eq!(
            rows,
            [
                ("5173".into(), "node".into(), "仅此主机", Some(5173)),
                ("22".into(), "sshd".into(), "不限", None),
                ("8443".into(), "其他用户的程序".into(), "不限", Some(8443)),
            ]
        );
        assert!(ports.rows[0].end.is_some() && ports.rows[2].end.is_none());
        assert_eq!(ports.rows[2].note, Text::default());
    }

    #[test]
    fn 走势断开的地方不连_指着写那一刻() {
        let point = |cpu: u32| Some(Point(cpu, 1024 * MB, 2 * MB, 1024));
        let given = Trend {
            end: 1_000_000,
            every: 5,
            points: vec![
                point(0),
                point(50),
                None,
                point(100),
                None,
                point(10),
                point(20),
            ],
        };
        let seen = trend(&given, Span::Minutes, 4096 * MB);
        let sizes: Vec<usize> = seen.cpu.iter().map(Vec::len).collect();
        assert_eq!(sizes, [2, 2], "单独一个点的不画");
        assert_eq!(seen.cpu[0], [(0., 1.), (1. / 6., 0.5)]);
        assert_eq!(seen.from, "5 分钟前");
        let (at, spot) = seen.near(0.97).unwrap();
        assert_eq!((at, &spot.when[..], spot.cpu), (1., "现在", 20));
        assert_eq!((spot.mem, &spot.size[..]), (Some(25), "1 / 4 GB"));
        assert_eq!((&spot.down[..], &spot.up[..]), ("2 MB/s", "1 KB/s"));
        assert_eq!(seen.near(0.).unwrap().1.when, "30 秒前");
        assert!(seen.near(0.34).is_none(), "那会儿没量");
        assert!(seen.down[0].iter().all(|(_, y)| (0. ..0.2).contains(y)));
        assert!(trend(&Trend::default(), Span::Day, 0).near(0.5).is_none());
    }

    #[test]
    fn 长的范围写几点() {
        let _zone = zone::scoped("Asia/Shanghai");
        let given = Trend {
            // 2027-01-01 00:10（上海）
            end: 1_798_733_400,
            every: 300,
            points: vec![Some(Point(1, 0, 0, 0)); 4],
        };
        let seen = trend(&given, Span::Day, 0);
        let when: Vec<&str> = (seen.spots.iter().flatten())
            .map(|spot| &spot.when[..])
            .collect();
        assert_eq!(when, ["昨天 23:55", "00:00", "00:05", "现在"]);
        assert_eq!(seen.from, "昨天 00:10");
    }
}
