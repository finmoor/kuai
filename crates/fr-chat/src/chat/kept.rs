//! 没发出去的草稿存盘：各会话的输入框、各主机的新建会话页里写着的字和附的文件的路径，退出、重启以后
//! 还在。剪贴板贴的图只在内存里，不存。
//!
//! 存在设置文件旁边（`settings.drafts.json`）：改了隔一秒写一次，退出时写完再走（[`flush`]）。会话没了的
//! （[`tidy`]）、放了超过 [`MAX_AGE`] 的清掉。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use fr_term::term_board::TermId;
use fr_term::terminal::Attachment;
use gpui_kit::{App, EntityId, Global};
use serde::{Deserialize, Serialize};

use super::attach::Draft;

/// 改了以后等这么久再写
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// 刚写的先留着：新开的会话列进来要一会儿（毫秒）
const FRESH: u64 = 60 * 1000;
/// 放了这么久没动的不要了（毫秒）
const MAX_AGE: u64 = 30 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<PathBuf>,
    /// 最后一次改的时刻（Unix 毫秒）
    #[serde(default)]
    at: u64,
}

impl Kept {
    fn of(text: &str, drafts: &[Draft]) -> Option<Kept> {
        let files: Vec<PathBuf> = (drafts.iter())
            .filter_map(|draft| match &draft.attachment {
                Attachment::File(path) => Some(path.clone()),
                Attachment::Image { .. } => None,
            })
            .collect();
        let blank = text.trim().is_empty() && files.is_empty();
        (!blank).then(|| Kept {
            text: text.to_string(),
            files,
            at: super::now_ms(),
        })
    }

    fn same(&self, other: &Kept) -> bool {
        self.text == other.text && self.files == other.files
    }

    fn back(&self) -> (String, Vec<PathBuf>) {
        (self.text.clone(), self.files.clone())
    }
}

/// 存着的文字、文件放回输入框。
fn restored((text, files): (String, Vec<PathBuf>), cx: &mut App) -> (String, Vec<Draft>) {
    let files = files.into_iter().map(Attachment::File);
    (text, files.map(|file| Draft::new(file, cx)).collect())
}

/// 盘上的样子。
#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    /// 主机的键 → 会话的编号 → 输入框里的
    #[serde(default)]
    sessions: BTreeMap<String, BTreeMap<String, Kept>>,
    /// 主机的键 → 新建会话页里的
    #[serde(default)]
    fresh: BTreeMap<String, Kept>,
}

impl Book {
    fn load(path: &Path, now: u64) -> Book {
        let mut book: Book = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let young = |kept: &Kept| now.saturating_sub(kept.at) <= MAX_AGE;
        for list in book.sessions.values_mut() {
            list.retain(|_, kept| young(kept));
        }
        book.sessions.retain(|_, list| !list.is_empty());
        book.fresh.retain(|_, kept| young(kept));
        book
    }

    /// 写进去（先写临时文件再改名）。失败只记日志：手上的还在，下次改了再写。
    fn save(&self, path: &Path) {
        let tmp = path.with_extension(format!("json.tmp-{}", std::process::id()));
        let written = serde_json::to_vec(self)
            .map_err(std::io::Error::other)
            .and_then(|bytes| std::fs::write(&tmp, bytes))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(err) = written {
            let _ = std::fs::remove_file(&tmp);
            log::warn!("Could not save draft: {err}");
        }
    }

    /// 换上 `next`（None 是去掉），返回有没有变。
    fn put<K: Ord + Clone>(list: &mut BTreeMap<K, Kept>, key: &K, next: Option<Kept>) -> bool {
        match (list.get(key), next) {
            (None, None) => false,
            (Some(old), Some(next)) if old.same(&next) => false,
            (_, Some(next)) => {
                list.insert(key.clone(), next);
                true
            }
            (Some(_), None) => list.remove(key).is_some(),
        }
    }

    fn put_session(&mut self, id: &TermId, next: Option<Kept>) -> bool {
        let list = self.sessions.entry(id.machine.clone()).or_default();
        let changed = Self::put(list, &id.term, next);
        if list.is_empty() {
            self.sessions.remove(&id.machine);
        }
        changed
    }

    /// 去掉主机 `machine` 上不在 `listed` 里的会话的（[`FRESH`] 以内写的先留着）。
    fn tidy(&mut self, machine: &str, listed: &HashSet<&str>, now: u64) -> bool {
        let Some(list) = self.sessions.get_mut(machine) else {
            return false;
        };
        let before = list.len();
        let fresh = |kept: &Kept| now.saturating_sub(kept.at) <= FRESH;
        // 子任务的（[`super::box_of`]）跟着它的会话
        let lives = |term: &str| listed.contains(super::main_of(term));
        list.retain(|term, kept| lives(term) || fresh(kept));
        let changed = list.len() != before;
        if list.is_empty() {
            self.sessions.remove(machine);
        }
        changed
    }
}

/// 第一次用时从盘上读。
struct Store {
    path: PathBuf,
    book: Book,
    dirty: bool,
    /// 已经等着写了
    soon: bool,
    /// 各主机的新建会话页里写着的是哪一页的（两个窗口可以各开着一页）
    pages: HashMap<String, EntityId>,
}

impl Global for Store {}

fn file() -> PathBuf {
    let settings = fr_ui::settings::file();
    let stem = (settings.file_stem()).map_or("settings".into(), |stem| stem.to_string_lossy());
    settings.with_file_name(format!("{stem}.drafts.json"))
}

fn store(cx: &mut App) -> &mut Store {
    if !cx.has_global::<Store>() {
        let path = file();
        let book = Book::load(&path, super::now_ms());
        cx.set_global(Store {
            path,
            book,
            dirty: false,
            soon: false,
            pages: HashMap::new(),
        });
    }
    cx.global_mut::<Store>()
}

/// 改 [`Book`]；`change` 说变了的，隔一会儿写。
fn edit(cx: &mut App, change: impl FnOnce(&mut Store) -> bool) {
    if !change(store(cx)) {
        return;
    }
    let kept = store(cx);
    kept.dirty = true;
    // 接着改的一起写，不往后推
    if !std::mem::replace(&mut kept.soon, true) {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            cx.update(|cx| {
                store(cx).soon = false;
                flush(cx)
            });
        })
        .detach();
    }
}

/// 有改动的这就写盘：退出前调。
pub fn flush(cx: &mut App) {
    if !cx.has_global::<Store>() {
        return;
    }
    let store = store(cx);
    if std::mem::take(&mut store.dirty) {
        store.book.save(&store.path);
    }
}

/// 会话 `id` 的输入框里现在是这些。
pub fn note(id: &TermId, text: &str, drafts: &[Draft], cx: &mut App) {
    let next = Kept::of(text, drafts);
    edit(cx, |store| store.book.put_session(id, next));
}

/// 会话 `id` 存着的。
pub fn saved(id: &TermId, cx: &mut App) -> Option<(String, Vec<Draft>)> {
    let list = store(cx).book.sessions.get(&id.machine)?;
    let back = list.get(&id.term)?.back();
    Some(restored(back, cx))
}

/// 主机 `host` 的新建会话页 `page` 里现在是这些。空着的页不动别的窗口里那一页写着的。
pub fn note_new(host: &str, page: EntityId, text: &str, drafts: &[Draft], cx: &mut App) {
    let next = Kept::of(text, drafts);
    let mine = |store: &Store| store.pages.get(host).is_none_or(|owner| *owner == page);
    edit(cx, |store| {
        match &next {
            None if !mine(store) => return false,
            None => drop(store.pages.remove(host)),
            Some(_) => drop(store.pages.insert(host.to_string(), page)),
        }
        Book::put(&mut store.book.fresh, &host.to_string(), next)
    });
}

/// 主机 `host` 的新建会话页存着的：别的窗口正写着的不算。
pub fn saved_new(host: &str, cx: &mut App) -> Option<(String, Vec<Draft>)> {
    let store = store(cx);
    if store.pages.contains_key(host) {
        return None;
    }
    let back = store.book.fresh.get(host)?.back();
    Some(restored(back, cx))
}

/// 新建会话页 `page` 没了（窗口关了）：写着的留在盘上，下一页接着写。
pub fn leave_new(host: &str, page: EntityId, cx: &mut App) {
    let pages = &mut store(cx).pages;
    if pages.get(host) == Some(&page) {
        pages.remove(host);
    }
}

/// 主机 `machine` 上现在有这些会话：别的会话的不要了。一个都没有的不算数（主机刚起来时列表会空一下）。
pub fn tidy<'a>(machine: &str, listed: impl Iterator<Item = &'a str>, cx: &mut App) {
    if !store(cx).book.sessions.contains_key(machine) {
        return;
    }
    let listed: HashSet<&str> = listed.collect();
    if !listed.is_empty() {
        let now = super::now_ms();
        edit(cx, |store| store.book.tidy(machine, &listed, now));
    }
}

#[cfg(test)]
mod tests {
    // 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
    use super::{Attachment, Book, Draft, FRESH, HashSet, Kept, MAX_AGE, TermId};

    fn id(term: &str) -> TermId {
        TermId {
            machine: "srv".to_string(),
            term: term.to_string(),
        }
    }

    #[test]
    fn 存盘再读回来_太久的_会话没了的不要() {
        let dir = std::env::temp_dir().join(format!("kuai-drafts-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.drafts.json");
        let files = [Draft {
            attachment: Attachment::File(dir.join("a.txt")),
            name: "a.txt".into(),
            preview: None,
        }];

        let mut book = Book::default();
        assert!(book.put_session(&id("t1"), Kept::of("一", &files)));
        assert!(!book.put_session(&id("t1"), Kept::of("一", &files)), "没变");
        assert!(book.put_session(&id("t2"), Kept::of("二", &[])));
        assert!(!book.put_session(&id("t3"), Kept::of("  \n", &[])), "空的");
        book.save(&path);

        let now = crate::chat::now_ms();
        let mut read = Book::load(&path, now);
        let (text, files) = read.sessions["srv"]["t1"].back();
        assert_eq!((text.as_str(), files.len()), ("一", 1));
        assert!(
            Book::load(&path, now + MAX_AGE + 60_000)
                .sessions
                .is_empty()
        );

        let later = now + FRESH + 60_000;
        assert!(!read.tidy("other", &HashSet::from(["t9"]), later));
        assert!(!read.tidy("srv", &HashSet::from(["t1"]), now), "刚写的");
        assert!(read.tidy("srv", &HashSet::from(["t1"]), later));
        assert!(!read.sessions["srv"].contains_key("t2"));
        assert!(read.put_session(&id("t1"), None));
        assert!(read.sessions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
