//! 对话页的「详情」：mod 的面板，上下文的明细，指令、记忆、MCP 服务，目录。画什么在 [`fr_front::mods`]，这里管
//! 问主机；指令、记忆的正文照文件读写（[`Core::read_note`]、[`Core::write_note`]）。都要等主机回话：在后台线程上调。

use fr_channel::Channel;
use fr_core::i18n::tr;
use fr_core::protocol::{CAP_SIDE, FsExpect, FsStat, FsWrite, TermOpen};
use fr_core::task::{next_number, term_key};
use fr_core::textfile::{self, Decoded, Encoding};
use fr_front::board::Board;
use fr_front::mods::{self, AboutView, ContextView, MemoryPage, ModTree};
use serde::{Deserialize, Serialize};

use crate::app::{Core, CoreError};
use crate::md::{self, MdBlock};
use crate::ssh::runtime;

/// 一个面板现在的画面。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PaneDraw {
    pub rev: u64,
    pub tree: ModTree,
}

/// 会话的目录。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SidePlace {
    /// 在哪里干活（[`Board::work_of`]）：名字、上一层（写给人看的，主目录是 `~`）、完整路径
    pub name: String,
    pub above: String,
    pub dir: String,
    /// 启动时的目录，不跟着 `cd` 变：带哪个项目的记忆照它定
    pub home: String,
}

/// 一份指令、一条记忆的原文。
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NoteText {
    pub text: String,
    pub exists: bool,
    /// 改不了的原因；能改的是空的
    pub readonly: String,
    /// 读的时候文件是什么样，保存时原样带回（[`Core::write_note`]）
    pub stamp: String,
}

/// [`NoteText::stamp`]：磁盘上的还是不是这一份，写回去照什么编码。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    exists: bool,
    mtime: u64,
    size: u64,
    #[serde(default)]
    sum: u64,
    gb: bool,
    bom: bool,
    crlf: bool,
}

impl Stamp {
    fn of(stat: &FsStat, decoded: Option<&Decoded>) -> Stamp {
        Stamp {
            exists: stat.exists,
            mtime: stat.mtime,
            size: stat.size,
            sum: stat.sum,
            gb: decoded.is_some_and(|one| one.encoding == Encoding::Gb18030),
            bom: decoded.is_some_and(|one| one.bom),
            crlf: decoded.is_some_and(|one| one.crlf),
        }
    }

    fn write(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn encode(&self, text: &str) -> Vec<u8> {
        let encoding = match self.gb {
            true => Encoding::Gb18030,
            false => Encoding::Utf8,
        };
        textfile::encode(text, encoding, self.bom, self.crlf)
    }
}

fn note(stat: &FsStat, bytes: &[u8]) -> NoteText {
    let decoded = textfile::decode(bytes);
    let readonly = match &decoded {
        Some(decoded) if stat.size <= bytes.len() as u64 => match stat.readonly {
            true => tr("文件只读。"),
            false => decoded.readonly.unwrap_or_default(),
        },
        _ => tr("无法读取：不是文本文件，或文件过大。"),
    };
    NoteText {
        exists: stat.exists,
        readonly: readonly.to_string(),
        stamp: Stamp::of(stat, decoded.as_ref()).write(),
        text: decoded.map(|decoded| decoded.text).unwrap_or_default(),
    }
}

/// 一条记忆去掉头上 `---` 之间的。
fn body(text: &str) -> &str {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.split_inclusive('\n');
    let mut at = match lines.next() {
        Some(first) if first.trim_end() == "---" => first.len(),
        _ => return text,
    };
    for line in lines {
        at += line.len();
        if line.trim_end() == "---" {
            return &text[at..];
        }
    }
    text
}

#[uniffi::export]
impl Core {
    /// 主机给得出指令、记忆、MCP 服务，接得住「恢复会话」。
    pub fn can_side(&self, host: String) -> bool {
        (self.inner.conn_of(&host)).is_some_and(|conn| conn.can(CAP_SIDE))
    }

    /// 上下文的明细（[`fr_front::chat::ChatInfo::parts`] 是真才有）。
    pub fn chat_context(&self, host: String, session: String) -> Result<ContextView, CoreError> {
        let conn = self.live(&host)?;
        let usage = runtime().block_on(conn.chat_context(&session))?;
        Ok(mods::context(&usage))
    }

    pub fn chat_pane(
        &self,
        host: String,
        session: String,
        key: String,
    ) -> Result<PaneDraw, CoreError> {
        let conn = self.live(&host)?;
        let view = runtime().block_on(conn.chat_pane(&session, &key))?;
        Ok(PaneDraw {
            rev: view.rev,
            tree: ModTree::of(&view.tree),
        })
    }

    /// 关掉一个面板，要一两秒。
    pub fn close_pane(&self, host: String, session: String, key: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.chat_pane_close(&session, &key))?)
    }

    pub fn chat_about(&self, host: String, session: String) -> Result<AboutView, CoreError> {
        let conn = self.live(&host)?;
        let about = runtime().block_on(conn.chat_about(&session))?;
        Ok(mods::about(&about))
    }

    pub fn chat_memories(&self, host: String, session: String) -> Result<MemoryPage, CoreError> {
        let conn = self.live(&host)?;
        let list = runtime().block_on(conn.chat_memory(&session))?;
        Ok(mods::memories(&list))
    }

    pub fn delete_memory(
        &self,
        host: String,
        session: String,
        file: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.chat_memory_delete(&session, &file))?)
    }

    /// 重新连接 MCP 服务 `name`。
    pub fn reconnect_server(
        &self,
        host: String,
        session: String,
        name: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.chat_reconnect(&session, &name))?)
    }

    /// 会话在哪个目录；不在列表里的是 None。
    pub fn session_place(&self, host: String, session: String) -> Option<SidePlace> {
        (self.inner)
            .read_board(&host, |board| place(board, &session))
            .flatten()
    }

    /// 目录 `dir` 里的 `name` 怎么写给人看：主目录是 `~`。
    pub fn note_path(&self, host: String, dir: String, name: String) -> String {
        let path = format!("{}/{name}", dir.trim_end_matches(['/', '\\']));
        (self.inner)
            .read_board(&host, |board| {
                fr_core::dir::spell(&path, board.home(), board.windows())
            })
            .unwrap_or(path)
    }

    /// 在目录 `dir` 新开一个只有 shell 的终端，返回它的编号。
    pub fn open_shell(&self, host: String, dir: String) -> Result<String, CoreError> {
        let conn = self.live(&host)?;
        let taken = self.taken(&host, &conn);
        let (cols, rows) = crate::term::last_view();
        let open = TermOpen {
            key: term_key(&dir, next_number(&taken, &dir)),
            cwd: dir,
            cols,
            rows,
            ..TermOpen::default()
        };
        let id = runtime().block_on(crate::start::open_term(&conn, &open))?;
        self.await_listed(&host, &id);
        Ok(id)
    }

    /// 读目录 `dir` 里的 `name`（一份指令、一条记忆）；没有的是空的，保存时新建。
    pub fn read_note(
        &self,
        host: String,
        dir: String,
        name: String,
    ) -> Result<NoteText, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let (stat, bytes) = runtime().block_on(async {
            let read = channel.fs_read(&dir, &name, 0, fr_core::files::READ_MAX, None);
            match read.await {
                Ok(read) => Ok(read),
                // 没有这个文件的也读不了
                Err(err) => match channel.fs_stat(&dir, &name).await {
                    Ok(stat) if !stat.exists => Ok((stat, Vec::new())),
                    _ => Err(err),
                },
            }
        })?;
        Ok(note(&stat, &bytes))
    }

    /// 存下，返回新的 [`NoteText::stamp`]；读了以后别处改过、删了的不写，是 None。`force`：不管，直接换掉。
    pub fn write_note(
        &self,
        host: String,
        dir: String,
        name: String,
        text: String,
        stamp: String,
        force: bool,
    ) -> Result<Option<String>, CoreError> {
        let channel = Channel::Remote(self.live(&host)?);
        let was: Stamp = serde_json::from_str(&stamp).unwrap_or_default();
        let create = !was.exists && !force;
        let written = runtime().block_on(async {
            if create && channel.fs_stat(&dir, &name).await?.exists {
                return anyhow::Ok(None);
            }
            let params = FsWrite {
                repo: dir,
                path: name,
                create,
                expect: (was.exists && !force).then_some(FsExpect {
                    mtime: was.mtime,
                    size: was.size,
                    sum: was.sum,
                }),
            };
            Ok(Some(channel.fs_write(params, was.encode(&text)).await?))
        })?;
        Ok(written.filter(|one| !one.conflict).map(|one| {
            let now = Stamp {
                exists: true,
                mtime: one.stat.mtime,
                size: one.stat.size,
                sum: one.stat.sum,
                ..was
            };
            now.write()
        }))
    }
}

/// 会话 `id` 的目录怎么写；没有的是 None。
fn place(board: &Board, id: &str) -> Option<SidePlace> {
    let dir = board.work_of(id).filter(|dir| !dir.is_empty())?;
    let trimmed = dir.trim_end_matches(['/', '\\']);
    let shown = fr_core::dir::spell(trimmed, board.home(), board.windows());
    let (above, name) = match shown.rfind(['/', '\\']) {
        Some(at) if at + 1 < shown.len() => (&shown[..at.max(1)], &shown[at + 1..]),
        _ => ("", shown.as_str()),
    };
    Some(SidePlace {
        name: match name.is_empty() {
            true => dir.clone(),
            false => name.to_string(),
        },
        above: above.to_string(),
        home: board.info(id)?.cwd.clone(),
        dir,
    })
}

/// 一条记忆的正文排成块：头上 `---` 之间的不画。
#[uniffi::export]
pub fn memory_blocks(text: String) -> Vec<MdBlock> {
    md::parse(body(&text))
}

/// 颜色的名字在深色、浅色下是什么（见 [`mods::color`]）。
#[uniffi::export]
pub fn mod_color(name: String, dark: bool) -> String {
    mods::color(&name, dark)
}

/// 方块字画成的矩形：从上往下从千分之几处开始、有多高。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct ModBlock {
    pub top: u32,
    pub high: u32,
}

/// 格子图里的字 `glyph` 是方块的给怎么画（见 [`mods::block`]）；照字画的是 None。
#[uniffi::export]
pub fn mod_block(glyph: String) -> Option<ModBlock> {
    let (top, high) = mods::block(glyph.chars().next()?)?;
    Some(ModBlock { top, high })
}

#[cfg(test)]
mod tests {
    use fr_core::agent::Brief;
    use fr_core::protocol::TermInfo;

    use super::*;

    #[test]
    fn 记忆的正文不带头() {
        assert_eq!(
            body("---\nname: a\n---\n\n正文\n---\n后"),
            "\n正文\n---\n后"
        );
        assert_eq!(body("---\r\nname: a\r\n---\r\n正文"), "正文");
        assert_eq!(body("# 没有头\n---\n"), "# 没有头\n---\n");
        // 没收尾的不是头
        assert_eq!(body("---\nname: a\n"), "---\nname: a\n");
    }

    #[test]
    fn 读了再存_编码和换行照原样() {
        let stat = |bytes: &[u8]| FsStat {
            exists: true,
            size: bytes.len() as u64,
            mtime: 7,
            ..FsStat::default()
        };
        let gb = encoding("约定\r\n一\r\n");
        for bytes in ["\u{feff}a\r\nb\r\n".as_bytes(), "a\nb\n".as_bytes(), &gb] {
            let note = note(&stat(bytes), bytes);
            assert!(note.exists && note.readonly.is_empty() && !note.text.contains('\r'));
            let stamp: Stamp = serde_json::from_str(&note.stamp).unwrap();
            assert_eq!((stamp.mtime, stamp.size), (7, bytes.len() as u64));
            assert_eq!(stamp.encode(&note.text), bytes);
        }
        // 没有的：空的，能写
        let none = note(&FsStat::default(), b"");
        assert_eq!((none.exists, none.text.as_str()), (false, ""));
        assert!(none.readonly.is_empty());
        // 二进制、没读全的、只读的不能改
        let locked = FsStat {
            readonly: true,
            ..stat(b"a")
        };
        assert!(!note(&locked, b"a").readonly.is_empty());
        assert!(!note(&stat(b"a\0b"), b"a\0b").readonly.is_empty());
        assert!(!note(&stat(b"abcd"), b"ab").readonly.is_empty());
    }

    fn encoding(text: &str) -> Vec<u8> {
        textfile::encode(text, Encoding::Gb18030, false, true)
    }

    /// 一个开在 `cwd` 的会话 `t1`。
    fn board(cwd: &str, home: &str, windows: bool) -> Board {
        let mut board = Board::new(windows);
        board.set_home(home.into());
        board.set_sessions(vec![TermInfo {
            term: "t1".into(),
            key: term_key(cwd, 1),
            cwd: cwd.into(),
            ..TermInfo::default()
        }]);
        board
    }

    #[test]
    fn 目录写名字和上一层() {
        let said = |dir: &str, home: &str, windows: bool| {
            let place = place(&board(dir, home, windows), "t1").unwrap();
            (place.name, place.above)
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            said("/home/me/code/api", "/home/me", false),
            pair("api", "~/code")
        );
        assert_eq!(said("/srv", "/home/me", false), pair("srv", "/"));
        assert_eq!(
            said("C:/work/api", "C:\\Users\\me", true),
            pair("api", "C:\\work")
        );
        assert_eq!(said("/", "/home/me", false), pair("/", ""));
        assert_eq!(place(&board("", "/home/me", false), "t1"), None);
        assert_eq!(place(&board("/srv", "/home/me", false), "t2"), None);
    }

    /// 写在哪里干活；记忆照启动时的目录找，和它干活的工作树、AI `cd` 到哪都没有关系。
    #[test]
    fn 在工作树里干活的_目录写那个_记忆照启动时的() {
        let mut one = board("/src/app", "/home/me", false)
            .info("t1")
            .unwrap()
            .clone();
        one.talk = Some(Brief {
            work: "/src/app-fix".into(),
            ..Brief::default()
        });
        let mut board = Board::new(false);
        board.set_sessions(vec![one]);
        let place = place(&board, "t1").unwrap();
        assert_eq!((&*place.dir, &*place.home), ("/src/app-fix", "/src/app"));
    }
}
