//! 一个来源里的技能和 MCP 服务（认的规则在 [`fr_core::source`]）：仓库的从取来的那次提交里读，文件夹的当场读盘，
//! 网站的读清单，目录的搜的时候才问。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fr_core::i18n::tr;
use fr_core::mcp_market::{self, Listed as Server};
use fr_core::skills::{self, Listed as Skill};
use fr_core::source::{self as rules, Artifact, Items, Kind};
use fr_core::tf;
use fr_plugin::curl::{self, Answer, Ask};
use sha2::{Digest as _, Sha256};

use super::super::source::Staged;
use super::super::tree;
use super::{NOTES_MAX, READ, Repo, TEXT_MAX, entries, io, line};
use crate::sync::LockExt as _;

/// 问过的多久以内不再问
const FRESH: Duration = Duration::from_secs(600);
/// 记着几次问的
const KEPT: usize = 30;
const SLOW: Duration = Duration::from_secs(20);
/// 网页一次最多读多少
const PAGE_MAX: usize = 8 << 20;
/// 跟几次跳转
const HOPS: usize = 5;
/// 一个仓库里最多读几个文件
const FILES_MAX: usize = 2000;
/// 一个文件夹里最多进几个目录：选了主目录这样的，不走个没完
const DIRS_MAX: usize = 20_000;

impl Repo<'_> {
    /// 提交 `commit` 里的技能和服务；`work` 是一个能写的空目录。写得不对的不列，记进日志。
    pub(super) fn finds(&self, commit: &str, work: &Path) -> Result<Items, String> {
        let all = self.git(READ, &["ls-tree", "-r", "-z", commit])?;
        let wanted: Vec<(&str, &str)> = entries(&all)
            .into_iter()
            .filter(|one| one.kind == "blob" && one.mode != "120000")
            .filter(|one| rules::role(one.path).is_some())
            .map(|one| (one.path, one.id))
            .take(FILES_MAX)
            .collect();
        if wanted.is_empty() {
            return Ok(Items::default());
        }
        // 另拼一棵树一次取齐，名字自己编
        let mut tree = Vec::new();
        for (at, (_, id)) in wanted.iter().enumerate() {
            tree.extend(format!("100644 blob {id}\tf{at}\0").bytes());
        }
        let tree = line(self.with(READ, &["mktree", "-z", "--missing"], Some(tree))?);
        self.write_out(READ, &tree, work, NOTES_MAX)?;
        let files: Vec<(String, String)> = (wanted.iter().enumerate())
            .filter_map(|(at, (path, _))| {
                let text = tree::read(work, &format!("f{at}"), TEXT_MAX as u64).ok()?;
                Some((path.to_string(), text))
            })
            .collect();
        Ok(gathered(self.url, &files))
    }
}

fn gathered(url: &str, files: &[(String, String)]) -> Items {
    rules::gather(url, files, &mut |path, why| {
        crate::daemon::log(&format!("Skipping {path} in source {url}: {why}"));
    })
}

/// 文件夹 `dir` 里的：现在盘上的，没提交的也算。
pub fn in_dir(url: &str, dir: &Path) -> Items {
    let mut files = Vec::new();
    let mut dirs = VecDeque::from([(dir.to_path_buf(), String::new())]);
    let mut left = DIRS_MAX;
    while let Some((at, under)) = dirs.pop_front().filter(|_| left > 0) {
        left -= 1;
        for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = match under.is_empty() {
                true => name,
                false => format!("{under}/{name}"),
            };
            // 链接也跟进去：dotfiles 里常用；深度有上限，转不了圈
            let Ok(meta) = std::fs::metadata(entry.path()) else {
                continue;
            };
            if meta.is_dir() {
                // 这个目录里的 `SKILL.md` 都不要的，不用进去
                if rules::role(&format!("{path}/{}", skills::FILE)).is_some() {
                    dirs.push_back((entry.path(), path));
                }
            } else if rules::role(&path).is_some()
                && files.len() < FILES_MAX
                && let Ok(text) =
                    tree::read(&at, &entry.file_name().to_string_lossy(), TEXT_MAX as u64)
            {
                files.push((path, text));
            }
        }
    }
    gathered(url, &files)
}

/// 目录、网站要的请求头：名称、值。没有的都空着。
pub type Header = (String, String);

/// 取一个网页，跟着跳转。换了主机的不再带上请求头。
fn get(url: &str, header: &Header, most: usize) -> Result<Answer, String> {
    let mut url = url.to_string();
    let first = fr_core::mcp::origin(&url);
    for _ in 0..HOPS {
        let Some(at) = fr_core::mcp::origin(&url) else {
            return Err(tr("无法识别此地址").to_string());
        };
        let mut headers = vec![("Accept", "application/json, */*")];
        if !header.0.is_empty() && Some(&at) == first.as_ref() {
            headers.push((&header.0, &header.1));
        }
        let ask = Ask {
            url: &url,
            host: at.split_once("://").map_or(at.as_str(), |(_, host)| host),
            headers: &headers,
            body: None,
            limit: SLOW,
            most,
        };
        let got = curl::send(&ask).map_err(|err| err.said())?;
        match (got.status, got.headers.get("location")) {
            (301 | 302 | 303 | 307 | 308, Some(to)) => {
                url = match to.starts_with('/') {
                    true => format!("{at}{to}"),
                    false => to,
                }
            }
            (200, _) => return Ok(got),
            (status, _) => return Err(format!("HTTP {status}")),
        }
    }
    Err(tr("跳转次数过多").to_string())
}

fn unknown() -> String {
    tr("内容无法识别").to_string()
}

/// 当场问来的，十分钟内同样的不再问。
static ASKED: Mutex<VecDeque<(String, Instant, Items)>> = Mutex::new(VecDeque::new());

/// 在目录 `url` 里搜 `query`；没写搜什么的从头一页一页列。只发搜的那几个字。
pub fn ask(
    kind: Kind,
    url: &str,
    header: &Header,
    query: &str,
    next: &str,
) -> Result<Items, String> {
    let query = query.trim().to_lowercase();
    let key = format!("{url}\n{query}\n{next}");
    let known = (ASKED.locked().iter())
        .find(|(one, at, _)| *one == key && at.elapsed() < FRESH)
        .map(|(.., items)| items.clone());
    if let Some(items) = known {
        return Ok(items);
    }
    let made = match kind {
        Kind::Market => market(&query)?,
        _ => registry(url, header, &query, next)?,
    };
    let mut all = ASKED.locked();
    all.retain(|(one, ..)| *one != key);
    all.push_back((key, Instant::now(), made.clone()));
    while all.len() > KEPT {
        all.pop_front();
    }
    Ok(made)
}

/// 照 Generic Registry API 的 MCP 目录。
pub fn registry(url: &str, header: &Header, query: &str, next: &str) -> Result<Items, String> {
    let urls = mcp_market::searches(url, query, next);
    let got: Result<Vec<(Vec<Server>, String)>, String> = std::thread::scope(|scope| {
        let asked: Vec<_> = (urls.iter())
            .map(|url| {
                scope.spawn(move || {
                    let got = get(url, header, PAGE_MAX)?;
                    let list = mcp_market::read(&got.body).ok_or_else(unknown)?;
                    Ok((list, mcp_market::next(&got.body)))
                })
            })
            .collect();
        (asked.into_iter())
            .map(|one| one.join().unwrap_or_else(|_| Err(unknown())))
            .collect()
    });
    let mut pages = got?;
    for (list, _) in &mut pages {
        mcp_market::stamp(list, url);
    }
    // 搜的时候问了几遍，接不下去
    let next = match pages.as_mut_slice() {
        [(_, next)] if query.is_empty() => std::mem::take(next),
        _ => String::new(),
    };
    Ok(Items {
        servers: mcp_market::join(pages.into_iter().map(|(list, _)| list).collect()),
        next,
        ..Items::default()
    })
}

/// 目录里 `id` 最新的一版。
pub fn latest(url: &str, header: &Header, id: &str) -> Option<Vec<Server>> {
    let got = get(&mcp_market::latest(url, id), header, PAGE_MAX).ok()?;
    mcp_market::read_latest(&got.body)
}

/// skills.sh：不搜不列，它没有「全部」；要搜的至少两个字。
fn market(query: &str) -> Result<Items, String> {
    if query.chars().count() < 2 {
        return Ok(Items::default());
    }
    let got = get(&skills::search(query), &Header::default(), 2 << 20)?;
    Ok(Items {
        skills: skills::listed(&got.body).ok_or_else(unknown)?,
        ..Items::default()
    })
}

/// 网站发布的技能。
pub fn site(url: &str, header: &Header) -> Result<Vec<Skill>, String> {
    let got = get(&rules::index_url(url), header, PAGE_MAX)?;
    let text = String::from_utf8_lossy(&got.body);
    rules::index(url, &text).ok_or_else(unknown)
}

/// 取网站 `site` 上的一个技能，放在 `beside` 里的一边：内容和清单写的摘要不一样的不要。请求头只给网站自己：清单里可以写
/// 别处的地址。
pub fn take_artifact(
    one: &Artifact,
    (site, header): (&str, &Header),
    beside: &Path,
) -> Result<Staged, String> {
    let own = fr_core::mcp::origin(&one.url) == fr_core::mcp::origin(site);
    let none = Header::default();
    let header = if own { header } else { &none };
    let got = get(&one.url, header, tree::COPY_MAX as usize)?;
    if format!("sha256:{:x}", Sha256::digest(&got.body)) != one.digest.to_lowercase() {
        return Err(tr("下载的内容与来源的清单不符").to_string());
    }
    let staged = Staged::new(beside);
    std::fs::create_dir_all(staged.dir()).map_err(io)?;
    if !one.archive {
        std::fs::write(staged.dir().join(skills::FILE), &got.body).map_err(io)?;
        return Ok(staged);
    }
    let packed = staged.dir().with_extension("packed");
    std::fs::write(&packed, &got.body).map_err(io)?;
    let done = plugin_office::archive::unpack(&packed, staged.dir(), tree::COPY_MAX);
    let _ = std::fs::remove_file(&packed);
    done.map_err(|err| tf!("解压失败：{err}", err = err.said()))?;
    Ok(staged)
}

/// `url` 是哪一种。看着像代码仓库的先当仓库；别的先看是不是目录、网站，两样都快，也不会问登录。
pub fn kind_of(url: &str, header: &Header) -> Kind {
    if Path::new(url).is_dir() {
        return Kind::Dir;
    }
    let forge = url.ends_with(".git") || !url.starts_with("http") || is_forge(url);
    if forge {
        return Kind::Git;
    }
    let (as_registry, as_site) = std::thread::scope(|scope| {
        let registry = scope.spawn(|| registry(url, header, "", "").is_ok());
        let site = scope.spawn(|| site(url, header).is_ok());
        (
            registry.join().unwrap_or(false),
            site.join().unwrap_or(false),
        )
    });
    match (as_registry, as_site) {
        (true, _) => Kind::Registry,
        (_, true) => Kind::Site,
        _ => Kind::Git,
    }
}

/// 大家都知道的托管平台上的仓库。
fn is_forge(url: &str) -> bool {
    let known = [
        "github.com",
        "gitlab.com",
        "bitbucket.org",
        "gitee.com",
        "codeberg.org",
    ];
    fr_core::hosting::web(url).is_some_and(|web| known.contains(&web.host.as_str()))
}
