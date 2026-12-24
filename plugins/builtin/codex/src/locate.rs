//! 认会话：这个终端里的 Codex 在写哪份记录。
//!
//! 记录在 `sessions/年/月/日/rollout-<建的时刻>-<会话号>.jsonl`，第一行 `session_meta` 写着会话号、目录、
//! 建的时刻。Codex 不按进程登记，而且**说第一句话之前不建这个文件**，所以：
//!
//! - 命令行里写了 `resume <会话号>`：就是它。
//! - 别的：找「目录是这个、这个进程起来以后建的、别的终端没认」的记录，有几份取最晚建的（在程序里
//!   `/new` 过）。还没有就是还认不出（没说过话）：对话页是空的，能发第一句。
//! - `resume` 没写会话号（在程序里挑的、`--last`）：接着写的是以前建的记录，等它变长了才认得出。
//! - 同一个目录里同时开着几个：一份记录归「在它建之前起来的终端里最晚起来的那个」。仍可能认错，
//!   `sure` 是 false。

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::claude_code::valid_session;
use fr_plugin::proto::{LocateState, Located};
use serde_json::{Value, json};

/// 时刻对不齐的余量（进程的启动时刻、记录里写的时刻各有各的取整）
const SLACK_MS: u64 = 3_000;
/// 第一行最多读这么多（里面带着整份系统提示）
const HEAD_MAX: u64 = 2 * 1024 * 1024;
/// 所有记录的大小隔这么久量一次（只在等「哪份变长了」时量）
const SIZES_EVERY: Duration = Duration::from_secs(5);
/// 找不到的会话号隔这么久再找
const MISS_EVERY: Duration = Duration::from_secs(5);

/// 一份记录的开头。
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub id: String,
    pub cwd: String,
    /// 建的时刻（1970 年以来的毫秒数）
    pub created: u64,
    pub version: String,
}

/// 命令行说的是哪个对话。
#[derive(Debug, Clone, PartialEq)]
pub enum How {
    /// 新开的（`fork` 也是：建一份新的）
    Fresh,
    /// `resume`：写了会话号的、没写的（挑的、`--last`）
    Resume(Option<String>),
}

impl How {
    pub fn of(argv: &[String]) -> How {
        let Some(at) = argv.iter().skip(1).position(|arg| arg == "resume") else {
            return How::Fresh;
        };
        let id = (argv[at + 2..].iter())
            .take_while(|arg| *arg != "--")
            .find(|arg| uuid_like(arg));
        How::Resume(id.cloned())
    }
}

fn uuid_like(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 认领了的那一份。
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub conversation: String,
    pub path: Option<PathBuf>,
    pub created: u64,
}

/// 读过的记着，下一次不重读。
#[derive(Default)]
pub struct Scan {
    /// 第一行不会变。不是终端里的主会话的是 None
    heads: HashMap<PathBuf, Option<Head>>,
    by_id: HashMap<String, PathBuf>,
    missed: HashMap<String, Instant>,
    /// 各份记录上一次量的大小、最近一次变长是什么时候
    sizes: HashMap<PathBuf, (u64, Option<u64>)>,
    sizes_at: Option<Instant>,
}

pub struct Ask<'a> {
    /// Codex 的目录
    pub home: &'a Path,
    pub cwd: &'a str,
    /// 这个进程什么时候起来的
    pub since: u64,
    pub how: &'a How,
    pub claim: Option<&'a Claim>,
    /// 别的终端认了的会话号
    pub taken: &'a HashSet<String>,
    /// 同一个目录里别的还没认出来的终端各是什么时候起来的
    pub rivals: &'a [u64],
    pub now: u64,
}

pub fn locate(scan: &mut Scan, ask: &Ask) -> (Located, Option<Claim>) {
    let place = place_key(ask.cwd);
    // 这个进程起来以后建的
    let mut fresh: Vec<(Head, PathBuf)> = Vec::new();
    for path in rollouts(
        ask.home,
        Some(day_key(ask.since.saturating_sub(86_400_000))),
    ) {
        let Some(head) = scan.head(&path) else {
            continue;
        };
        let mine = place_key(&head.cwd) == place
            && head.created + SLACK_MS >= ask.since
            && !ask.taken.contains(&head.id)
            // 更晚起来、还没认出来的另一个终端更像是它的主人
            && !(ask.rivals.iter()).any(|rival| *rival > ask.since && *rival <= head.created + SLACK_MS);
        if mine {
            fresh.push((head, path));
        }
    }
    fresh.sort_by_key(|(head, _)| head.created);
    let alone = fresh.len() <= 1 && ask.rivals.is_empty();
    let newest = fresh.pop();
    if let Some(claim) = ask.claim {
        return match newest {
            // 在程序里另开了一个
            Some((head, path)) if head.id != claim.conversation && head.created > claim.created => {
                bound(head, path, alone)
            }
            _ => {
                let path =
                    (claim.path.clone()).or_else(|| scan.find(ask.home, &claim.conversation));
                let claim = Claim {
                    path,
                    ..claim.clone()
                };
                let found = Located {
                    state: LocateState::Bound,
                    records: records(claim.path.as_deref(), ask.cwd),
                    conversation: Some(claim.conversation.clone()),
                    sure: true,
                    ..Located::default()
                };
                (found, Some(claim))
            }
        };
    }
    match (ask.how, newest) {
        (How::Resume(Some(id)), _) if !ask.taken.contains(id) => {
            let path = scan.find(ask.home, id);
            let head = path.as_ref().and_then(|path| scan.head(path));
            let claim = Claim {
                conversation: id.clone(),
                path,
                created: head.as_ref().map_or(0, |head| head.created),
            };
            let found = Located {
                state: LocateState::Bound,
                records: records(claim.path.as_deref(), ask.cwd),
                conversation: Some(id.clone()),
                sure: true,
                version: head.map(|head| head.version).filter(|v| !v.is_empty()),
                ..Located::default()
            };
            (found, Some(claim))
        }
        (_, Some((head, path))) => bound(head, path, alone),
        (How::Resume(None), None) => match scan.grown(ask, &place) {
            Some((head, path, alone)) => bound(head, path, alone),
            None => (Located::default(), None),
        },
        _ => (Located::default(), None),
    }
}

fn bound(head: Head, path: PathBuf, sure: bool) -> (Located, Option<Claim>) {
    let found = Located {
        state: LocateState::Bound,
        records: records(Some(&path), &head.cwd),
        conversation: Some(head.id.clone()),
        sure,
        version: Some(head.version.clone()).filter(|version| !version.is_empty()),
        ..Located::default()
    };
    let claim = Claim {
        conversation: head.id,
        path: Some(path),
        created: head.created,
    };
    (found, Some(claim))
}

fn records(path: Option<&Path>, cwd: &str) -> Value {
    json!({ "path": path.map(|path| path.to_string_lossy()), "cwd": cwd })
}

/// [`Located::records`] 里的记录文件。
pub fn records_path(records: &Value) -> Option<PathBuf> {
    records["path"].as_str().map(PathBuf::from)
}

impl Scan {
    /// 这份记录的开头。第一行还没写完、读不了的是 None（不记，下次再读）；不是终端里的主会话的也是
    /// None（记着）。
    pub fn head(&mut self, path: &Path) -> Option<Head> {
        if let Some(head) = self.heads.get(path) {
            return head.clone();
        }
        let head = read_head(path)?;
        self.heads.insert(path.to_path_buf(), head.clone());
        head
    }

    /// 会话号 `id` 的记录文件（各天的目录里找名字以它结尾的）。
    pub fn find(&mut self, home: &Path, id: &str) -> Option<PathBuf> {
        if !valid_session(id) {
            return None;
        }
        if let Some(path) = self.by_id.get(id).filter(|path| path.is_file()) {
            return Some(path.clone());
        }
        if (self.missed.get(id)).is_some_and(|at| at.elapsed() < MISS_EVERY) {
            return None;
        }
        let suffix = format!("-{id}.jsonl");
        let found = (rollouts(home, None).into_iter()).find(|path| {
            (path.file_name().and_then(|name| name.to_str()))
                .is_some_and(|name| name.ends_with(&suffix))
        });
        match &found {
            Some(path) => {
                self.missed.remove(id);
                self.by_id.insert(id.to_string(), path.clone());
            }
            None => {
                self.missed.insert(id.to_string(), Instant::now());
            }
        }
        found
    }

    /// 从上一次量到现在变长了的记录里，目录对得上、别人没认的那一份（最近变长的）；另给是不是只有
    /// 这一份。文件的修改时间不能用：Windows 上 Codex 写着记录时它不变。
    fn grown(&mut self, ask: &Ask, place: &str) -> Option<(Head, PathBuf, bool)> {
        if self.sizes_at.is_none_or(|at| at.elapsed() >= SIZES_EVERY) {
            let first = self.sizes.is_empty();
            self.sizes_at = Some(Instant::now());
            for path in rollouts(ask.home, None) {
                // 大小用文件自己的：目录项里的在 Windows 上写着时不更新
                let Ok(len) = std::fs::metadata(&path).map(|meta| meta.len()) else {
                    continue;
                };
                match self.sizes.get_mut(&path) {
                    Some((was, at)) if *was != len => (*was, *at) = (len, Some(ask.now)),
                    Some(_) => {}
                    // 头一次量：都当没变过；之后才出现的是新建的
                    None => {
                        let at = (!first).then_some(ask.now);
                        self.sizes.insert(path, (len, at));
                    }
                }
            }
        }
        let mut found: Vec<(u64, Head, PathBuf)> = Vec::new();
        let grown: Vec<(PathBuf, u64)> = (self.sizes.iter())
            .filter_map(|(path, (_, at))| Some((path.clone(), (*at)?)))
            .filter(|(_, at)| *at + SLACK_MS >= ask.since)
            .collect();
        for (path, at) in grown {
            if let Some(head) = self.head(&path)
                && place_key(&head.cwd) == place
                && !ask.taken.contains(&head.id)
            {
                found.push((at, head, path));
            }
        }
        found.sort_by_key(|(at, head, _)| (*at, head.created));
        let alone = found.len() == 1 && ask.rivals.is_empty();
        found.pop().map(|(_, head, path)| (head, path, alone))
    }
}

/// 同 [`Scan::head`]，读文件的时候不占着：列对话、搜索要看几千份，占着的话认会话、读记录都要等它。
pub fn head(scan: &Mutex<Scan>, path: &Path) -> Option<Head> {
    let scan = || scan.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(head) = scan().heads.get(path) {
        return head.clone();
    }
    let head = read_head(path)?;
    scan().heads.insert(path.to_path_buf(), head.clone());
    head
}

/// 读第一行。只认终端里的主会话：审核、子代理这些子线程带 `parent_thread_id`；`codex exec`、桌面版的
/// `source` 不是 `cli`，它们的号 `codex resume` 接不上或接错。旧版没有 `source` 的照认。
fn read_head(path: &Path) -> Option<Option<Head>> {
    let file = std::fs::File::open(path).ok()?;
    let mut line = Vec::new();
    BufReader::new(file.take(HEAD_MAX))
        .read_until(b'\n', &mut line)
        .ok()?;
    // 要整行写完了（后面有换行）才算
    if line.last() != Some(&b'\n') {
        return match line.len() as u64 >= HEAD_MAX {
            true => Some(None),
            false => None,
        };
    }
    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
        return Some(None);
    };
    if value["type"] != "session_meta" {
        return Some(None);
    }
    let payload = &value["payload"];
    let child = (payload["parent_thread_id"].as_str()).is_some_and(|id| !id.is_empty());
    let terminal = match &payload["source"] {
        Value::Null => true,
        Value::String(source) => source == "cli",
        _ => false,
    };
    let id = payload["id"].as_str().unwrap_or_default();
    if child || !terminal || !valid_session(id) {
        return Some(None);
    }
    let created = (payload["timestamp"].as_str())
        .or(value["timestamp"].as_str())
        .and_then(fr_core::quota::parse_time_ms)
        .unwrap_or(0);
    Some(Some(Head {
        id: id.to_string(),
        cwd: payload["cwd"].as_str().unwrap_or_default().to_string(),
        created,
        version: (payload["cli_version"].as_str())
            .unwrap_or_default()
            .to_string(),
    }))
}

/// 两个目录是不是同一个：Windows 上不分大小写、正反斜杠。
pub fn place_key(cwd: &str) -> String {
    match fr_core::dir::is_windows_path(cwd) {
        true => fr_core::dir::windows_key(cwd)
            .trim_end_matches('/')
            .to_string(),
        false => cwd.trim_end_matches('/').to_string(),
    }
}

/// `sessions` 下各天的记录文件，按名字排（就是按建的先后）。`from`：只要这一天（[`day_key`]）起的。
pub fn rollouts(home: &Path, from: Option<u32>) -> Vec<PathBuf> {
    let number = |path: &Path| -> Option<u32> { path.file_name()?.to_str()?.parse().ok() };
    let mut files = Vec::new();
    for year in sorted_dirs(&home.join("sessions")) {
        let Some(y) = number(&year) else { continue };
        if from.is_some_and(|from| y < from / 10_000) {
            continue;
        }
        for month in sorted_dirs(&year) {
            let Some(m) = number(&month) else { continue };
            if from.is_some_and(|from| y * 100 + m < from / 100) {
                continue;
            }
            for day in sorted_dirs(&month) {
                let Some(d) = number(&day) else { continue };
                if from.is_some_and(|from| y * 10_000 + m * 100 + d < from) {
                    continue;
                }
                let mut found: Vec<PathBuf> = std::fs::read_dir(&day)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| {
                        (path.file_name().and_then(|name| name.to_str())).is_some_and(|name| {
                            name.starts_with("rollout-") && name.ends_with(".jsonl")
                        })
                    })
                    .collect();
                found.sort();
                files.extend(found);
            }
        }
    }
    files
}

fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// 时刻是哪一天（世界时），写成 `年*10000 + 月*100 + 日`。各天的目录是照本地时间起的名字，差不出
/// 一天：找的时候往前多看一天。
pub fn day_key(ms: u64) -> u32 {
    let z = (ms / 86_400_000) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year * 10_000 + month * 100 + day) as u32
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("agent-codex-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 2026-12-20 09:00:00（世界时）
    pub const NINE: u64 = 1_797_757_200_000;

    /// 建一份记录：`at` 是 9 点以后第几秒建的。
    pub fn rollout(home: &Path, id: &str, cwd: &str, at: u64, extra: &str) -> PathBuf {
        let day = home.join("sessions").join("2026").join("12").join("20");
        std::fs::create_dir_all(&day).unwrap();
        let path = day.join(format!(
            "rollout-2026-12-20T17-{:02}-{:02}-{id}.jsonl",
            at / 60,
            at % 60
        ));
        let stamp = format!("2026-12-20T09:{:02}:{:02}.000Z", at / 60, at % 60);
        let meta = json!({
            "timestamp": stamp, "type": "session_meta",
            "payload": { "id": id, "cwd": cwd, "source": "cli", "cli_version": "0.179.0",
                         "timestamp": stamp },
        });
        std::fs::write(&path, format!("{meta}\n{extra}")).unwrap();
        path
    }

    const A: &str = "01900000-aaaa-7000-8000-000000000001";
    const B: &str = "01900000-bbbb-7000-8000-000000000002";

    fn ask<'a>(home: &'a Path, since: u64, how: &'a How, taken: &'a HashSet<String>) -> Ask<'a> {
        Ask {
            home,
            cwd: "C:\\work\\repo",
            since,
            how,
            claim: None,
            taken,
            rivals: &[],
            now: since,
        }
    }

    #[test]
    fn 命令行里的会话号_日期() {
        let argv = |text: &str| -> Vec<String> { text.split(' ').map(str::to_string).collect() };
        assert_eq!(How::of(&argv("codex --no-alt-screen -m x")), How::Fresh);
        assert_eq!(
            How::of(&argv(&format!("node codex.js resume {A} -m x"))),
            How::Resume(Some(A.into()))
        );
        assert_eq!(How::of(&argv("codex resume --last")), How::Resume(None));
        // 提示词里像会话号的不算
        assert_eq!(
            How::of(&argv(&format!("codex resume -- {A}"))),
            How::Resume(None)
        );
        assert_eq!(day_key(NINE), 2026_12_20);
        assert_eq!(day_key(0), 1970_01_01);
        assert_eq!(day_key(951_782_400_000), 2000_02_29);
    }

    #[test]
    fn 没说过话认不出_说了以后按目录和时刻认_程序里另开的跟过去() {
        let home = temp("locate");
        let (none, fresh) = (HashSet::new(), How::Fresh);
        let mut scan = Scan::default();
        // 起来以前别人建的、别的目录的都不是
        rollout(&home, B, "C:\\work\\repo", 10, "");
        rollout(
            &home,
            "01900000-cccc-7000-8000-000000000003",
            "C:\\elsewhere",
            70,
            "",
        );
        let since = NINE + 60_000;
        let (found, claim) = locate(&mut scan, &ask(&home, since, &fresh, &none));
        assert_eq!(found.state, LocateState::Pending);
        assert!(claim.is_none());
        // 说了第一句：记录建出来了，时刻是程序起来的时候
        let path = rollout(&home, A, "c:/work/repo/", 62, "");
        let (found, claim) = locate(&mut scan, &ask(&home, since, &fresh, &none));
        assert_eq!(found.state, LocateState::Bound);
        assert_eq!(found.conversation.as_deref(), Some(A));
        assert!(found.sure);
        assert_eq!(found.version.as_deref(), Some("0.179.0"));
        assert_eq!(records_path(&found.records), Some(path));
        let claim = claim.unwrap();
        // 别的终端认了的不抢
        let taken = HashSet::from([A.to_string()]);
        let (found, _) = locate(&mut scan, &ask(&home, since, &fresh, &taken));
        assert_eq!(found.state, LocateState::Pending);
        // 在程序里另开了一个：换过去
        let newer = "01900000-dddd-7000-8000-000000000004";
        rollout(&home, newer, "C:\\work\\repo", 300, "");
        let again = Ask {
            claim: Some(&claim),
            ..ask(&home, since, &fresh, &none)
        };
        let (found, _) = locate(&mut scan, &again);
        assert_eq!(found.conversation.as_deref(), Some(newer));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 同一个目录里两个_各认各的() {
        let home = temp("rivals");
        let (none, fresh) = (HashSet::new(), How::Fresh);
        let mut scan = Scan::default();
        // 先起来的那个还没说话，后起来的说了
        let (first, second) = (NINE + 60_000, NINE + 120_000);
        rollout(&home, B, "C:\\work\\repo", 122, "");
        let early = Ask {
            rivals: &[second],
            ..ask(&home, first, &fresh, &none)
        };
        assert_eq!(locate(&mut scan, &early).0.state, LocateState::Pending);
        let late = Ask {
            rivals: &[first],
            ..ask(&home, second, &fresh, &none)
        };
        let (found, _) = locate(&mut scan, &late);
        assert_eq!(found.conversation.as_deref(), Some(B));
        assert!(!found.sure);
        // 后起来的认了以后，先起来的说了话：认自己的
        rollout(&home, A, "C:\\work\\repo", 61, "");
        let taken = HashSet::from([B.to_string()]);
        let (found, _) = locate(&mut scan, &ask(&home, first, &fresh, &taken));
        assert_eq!(found.conversation.as_deref(), Some(A));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn 恢复_写了会话号的直接认_没写的等它变长() {
        let home = temp("resume");
        let none = HashSet::new();
        let mut scan = Scan::default();
        let old = rollout(&home, A, "C:\\work\\repo", 10, "");
        let since = NINE + 600_000;
        let by_id = How::Resume(Some(A.into()));
        let (found, claim) = locate(&mut scan, &ask(&home, since, &by_id, &none));
        assert_eq!(found.conversation.as_deref(), Some(A));
        assert!(found.sure);
        assert_eq!(claim.unwrap().path, Some(old.clone()));
        // 没写会话号：头一次量大小，还认不出
        let picked = How::Resume(None);
        let mut scan = Scan::default();
        let (found, _) = locate(&mut scan, &ask(&home, since, &picked, &none));
        assert_eq!(found.state, LocateState::Pending);
        // 接着说了一句：那份变长了
        let mut text = std::fs::read_to_string(&old).unwrap();
        text.push_str("{\"type\":\"event_msg\"}\n");
        std::fs::write(&old, text).unwrap();
        scan.sizes_at = None;
        let (found, _) = locate(&mut scan, &ask(&home, since, &picked, &none));
        assert_eq!(found.conversation.as_deref(), Some(A));
        // 子线程、`codex exec` 的不认
        let child = rollout(&home, B, "C:\\work\\repo", 700, "");
        let text = std::fs::read_to_string(&child).unwrap();
        std::fs::write(&child, text.replace("\"cli\"", "\"exec\"")).unwrap();
        let (found, _) = locate(&mut Scan::default(), &ask(&home, since, &How::Fresh, &none));
        assert_eq!(found.state, LocateState::Pending);
        let _ = std::fs::remove_dir_all(&home);
    }
}
