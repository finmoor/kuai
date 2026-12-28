//! 「恢复会话」：在对话里输入 `/resume` 弹出的那一页（`session.past`）。三端共用。
//!
//! 用法同 [`crate::talks`]：字、范围变了调 [`PastFinder::set`]；拿 [`PastFinder::next`] 去问，回来的交给
//! [`PastFinder::came`]，没成的交给 [`PastFinder::broke`]。标题、目录、分支照手上读到的找，不够 `want` 个就
//! 接着读。

use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::talk_search::{Found, PastAsk, Talk};
use fr_core::tf;
use serde::Serialize;

use crate::board::Board;
use crate::talks::{Outside, TalkOpen, key_of, spot, title_of};

/// 一页读几个。
pub const PAGE: usize = 60;
/// 找字时最多往前读这么多个：一个个要打开文件看标题
const MOST: usize = 1500;
const DAY: i64 = 24 * 3600;

/// 这家程序恢复会话的命令；别的字是 None。`/resume 限流` 后面带的字先填进搜索框。
pub fn command(program: Program, text: &str) -> Option<String> {
    let names: &[&str] = match program.id {
        "claude" => &["/resume", "/continue"],
        "codex" | "pi" | "agy" => &["/resume"],
        "opencode" => &["/sessions", "/resume", "/continue"],
        _ => return None,
    };
    let text = text.trim();
    let (head, rest) = match text.split_once(char::is_whitespace) {
        Some((head, rest)) => (head, rest.trim()),
        None => (text, ""),
    };
    let named = names.iter().any(|name| head.eq_ignore_ascii_case(name));
    // 带着几行字的是一段话
    (named && !rest.contains('\n')).then(|| rest.to_string())
}

/// 「/」菜单里列的那一条：命令的名字（不带斜杠）、说明。
pub fn menu(program: Program) -> Option<(&'static str, &'static str)> {
    let name = match program.id {
        "claude" | "codex" | "pi" | "agy" => "resume",
        "opencode" => "sessions",
        _ => return None,
    };
    Some((name, tr("恢复以前的会话")))
}

/// 列哪里的。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PastScope {
    All,
    #[default]
    Folder,
    Branch,
}

#[derive(Default)]
enum Phase {
    #[default]
    Fresh,
    Asking,
    More,
    Done,
    Broken(String),
}

#[derive(Default)]
pub struct PastFinder {
    /// 在哪个会话里问的、它的程序、目录、现在的对话
    session: String,
    program: String,
    cwd: String,
    conversation: String,
    scope: PastScope,
    query: String,
    turn: u32,
    phase: Phase,
    talks: Vec<Talk>,
    cursor: Option<String>,
    /// 会话的目录现在在哪个分支上
    branch: String,
}

/// 要去问的一页：`ask` 是 `session.past` 的参数，`turn` 连同结果交回来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PastCall {
    pub turn: u32,
    pub ask: PastAsk,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PastPage {
    pub scopes: Vec<PastScopeRow>,
    pub rows: Vec<PastRow>,
    /// 没读成的原因；旁边给「重试」（[`PastFinder::again`]）
    pub failed: String,
    /// 列表末尾的一行；空的没有
    pub end: String,
    pub busy: bool,
    /// 后面还有：滚到底时接着读
    pub more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PastScopeRow {
    pub scope: PastScope,
    pub name: String,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PastRow {
    /// 是哪一个：「程序/会话号」
    pub key: String,
    /// 这一天头一个：上面写的日子（「今天」「昨天」……）；别的是空的
    pub day: String,
    pub title: String,
    pub branch: String,
    /// 在哪个目录，写给人看的
    pub dir: String,
    /// 不是在这个会话的目录里的：列表里写上目录
    pub away: bool,
    /// 最近一次说话（1970 年以来的秒数）
    pub updated: u64,
    /// 「运行中」「已归档」；别的是空的
    pub tag: String,
    pub open: TalkOpen,
}

impl PastFinder {
    /// 会话 `session` 里打了恢复的命令：它的程序、目录、现在的对话，命令后面带的字。
    pub fn new(
        session: &str,
        program: &str,
        cwd: &str,
        conversation: &str,
        query: &str,
    ) -> PastFinder {
        PastFinder {
            session: session.to_string(),
            program: program.to_string(),
            cwd: cwd.to_string(),
            conversation: conversation.to_string(),
            query: query.trim().to_string(),
            ..PastFinder::default()
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn scope(&self) -> PastScope {
        self.scope
    }

    /// 要找的字、列哪里的。和现在的一样是 `false`。
    pub fn set(&mut self, query: &str, scope: PastScope) -> bool {
        let query = query.trim();
        if query == self.query && scope == self.scope {
            return false;
        }
        let whole = |scope: PastScope| scope == PastScope::All;
        let same = whole(scope) == whole(self.scope);
        self.query = query.to_string();
        self.scope = scope;
        if !same {
            self.talks.clear();
            self.again();
        }
        true
    }

    /// 从头再读一次。
    pub fn again(&mut self) {
        self.turn += 1;
        self.cursor = None;
        self.phase = Phase::Fresh;
    }

    /// 要去问的下一页；够 `want` 个了、正在读、读完了是 None。
    pub fn next(&mut self, want: usize) -> Option<PastCall> {
        let go = match self.phase {
            Phase::Fresh => true,
            Phase::More => self.talks.len() < MOST && self.shown().count() < want,
            _ => false,
        };
        go.then(|| {
            self.phase = Phase::Asking;
            PastCall {
                turn: self.turn,
                ask: PastAsk {
                    id: self.session.clone(),
                    program: self.program.clone(),
                    cwd: match self.scope {
                        PastScope::All => String::new(),
                        _ => self.cwd.clone(),
                    },
                    limit: PAGE,
                    cursor: self.cursor.clone(),
                },
            }
        })
    }

    pub fn came(&mut self, turn: u32, found: Found) {
        if turn != self.turn {
            return;
        }
        if self.cursor.is_none() {
            self.talks.clear();
        }
        for talk in found.talks {
            let key = key_of(&talk);
            if !self.talks.iter().any(|one| key_of(one) == key) {
                self.talks.push(talk);
            }
        }
        (self.talks).sort_by_key(|talk| std::cmp::Reverse(talk.updated));
        self.branch = found.branch;
        self.phase = match found.cursor.is_some() {
            true => Phase::More,
            false => Phase::Done,
        };
        self.cursor = found.cursor;
    }

    pub fn broke(&mut self, turn: u32, why: &str) {
        if turn == self.turn {
            self.phase = Phase::Broken(why.to_string());
        }
    }

    /// 范围和要找的字都对得上的；现在这个对话不列。
    fn shown(&self) -> impl Iterator<Item = &Talk> {
        let words: Vec<String> = (self.query.split_whitespace())
            .map(str::to_lowercase)
            .collect();
        (self.talks.iter())
            .filter(|talk| talk.conversation != self.conversation)
            .filter(|talk| self.scope != PastScope::Branch || talk.branch == self.branch)
            .filter(move |talk| {
                let text = format!("{}\n{}\n{}", talk.title, talk.cwd, talk.branch).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
    }

    /// `now` 是现在（1970 年以来的秒数），`zone` 是当地比世界时早几秒：分「今天」「昨天」用。
    pub fn page(&self, board: &Board, now: u64, zone: i32) -> PastPage {
        let mut day = String::new();
        let rows: Vec<PastRow> = (self.shown())
            .map(|talk| {
                let label = day_label(talk.updated / 1000, now, zone);
                let first = label != day;
                if first {
                    day.clone_from(&label);
                }
                let open = spot(board, talk);
                PastRow {
                    key: key_of(talk),
                    day: match first {
                        true => label,
                        false => String::new(),
                    },
                    title: title_of(&talk.title),
                    branch: talk.branch.clone(),
                    dir: fr_core::dir::spell(&talk.cwd, board.home(), board.windows()),
                    away: !fr_core::worktree::same_path(&talk.cwd, &self.cwd),
                    updated: talk.updated / 1000,
                    tag: match &open {
                        TalkOpen::Session { .. } => tr("已打开").to_string(),
                        TalkOpen::Archive { .. } => tr("已归档").to_string(),
                        _ => String::new(),
                    },
                    open,
                }
            })
            .collect();
        let busy = matches!(self.phase, Phase::Fresh | Phase::Asking);
        // 有的程序不记分支
        let branches =
            !self.branch.is_empty() && self.talks.iter().any(|talk| !talk.branch.is_empty());
        let scope = |scope: PastScope, name: &str| PastScopeRow {
            scope,
            name: name.to_string(),
            on: self.scope == scope,
        };
        let mut scopes = vec![
            scope(PastScope::Folder, tr("此目录")),
            scope(PastScope::All, tr("所有目录")),
        ];
        if branches || self.scope == PastScope::Branch {
            scopes.insert(1, scope(PastScope::Branch, tr("此分支")));
        }
        PastPage {
            scopes,
            failed: match &self.phase {
                Phase::Broken(why) => tf!("读取失败：{err}", err = why.as_str()),
                _ => String::new(),
            },
            end: match (&self.phase, rows.is_empty()) {
                _ if busy => tr("正在读取…"),
                (Phase::Done | Phase::More, true) if self.query.is_empty() => tr("暂无以前的会话"),
                (Phase::Done | Phase::More, true) => tr("没有匹配的会话"),
                _ => "",
            }
            .to_string(),
            rows,
            busy,
            more: matches!(self.phase, Phase::More) && self.talks.len() < MOST,
        }
    }

    /// `key` 那一个：预览、恢复都用它。
    pub fn outside(&self, key: &str) -> Option<Outside> {
        let talk = self.talks.iter().find(|talk| key_of(talk) == key)?;
        Some(Outside::of(talk))
    }
}

fn day_label(at: u64, now: u64, zone: i32) -> String {
    let day = |at: u64| (at as i64 + i64::from(zone)).div_euclid(DAY);
    match day(now) - day(at) {
        ..=0 => tr("今天"),
        1 => tr("昨天"),
        2..=6 => tr("最近 7 天"),
        7..=29 => tr("最近 30 天"),
        _ => tr("更早"),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(conversation: &str, title: &str, updated: u64, branch: &str, cwd: &str) -> Talk {
        Talk {
            program: "claude".into(),
            conversation: conversation.into(),
            title: title.into(),
            updated: updated * 1000,
            branch: branch.into(),
            cwd: cwd.into(),
            ..Talk::default()
        }
    }

    #[test]
    fn 认出恢复的命令() {
        assert_eq!(command(Program::CLAUDE, " /resume "), Some(String::new()));
        assert_eq!(
            command(Program::CLAUDE, "/Resume 限流 桶"),
            Some("限流 桶".into())
        );
        assert_eq!(command(Program::CLAUDE, "/resumed"), None);
        assert_eq!(command(Program::CLAUDE, "说说 /resume"), None);
        assert_eq!(
            command(Program::CLAUDE, "/resume\n别的"),
            Some("别的".into())
        );
        assert_eq!(command(Program::CLAUDE, "/resume a\nb"), None);
        assert_eq!(command(Program::CLAUDE, "/sessions"), None);
        let opencode = Program::by_id("opencode").unwrap();
        assert_eq!(command(opencode, "/sessions"), Some(String::new()));
        assert_eq!(command(Program::OTHER, "/resume"), None);
    }

    #[test]
    fn 按日子分_范围和字都要对上_不列现在这个() {
        const NOW: u64 = 1_798_400_000;
        let mut finder = PastFinder::new("t1", "claude", "/work/app", "now", "");
        let call = finder.next(20).unwrap();
        assert_eq!(
            (call.ask.cwd.as_str(), call.ask.id.as_str()),
            ("/work/app", "t1")
        );
        assert!(finder.next(20).is_none());
        let found = |talks, cursor: Option<&str>| Found {
            talks,
            cursor: cursor.map(str::to_string),
            branch: "main".into(),
            ..Found::default()
        };
        let day = DAY as u64;
        finder.came(
            call.turn,
            found(
                vec![
                    talk("now", "现在这个", NOW, "main", "/work/app"),
                    talk("a", "限流换令牌桶", NOW - 60, "main", "/work/app"),
                    talk("b", "修登录", NOW - 120, "feature/x", "/work/app"),
                    talk("c", "旧的", NOW - 40 * day, "", "/work/app"),
                ],
                Some("60"),
            ),
        );
        let board = Board::new(false);
        let page = finder.page(&board, NOW, 0);
        let rows: Vec<_> = (page.rows.iter())
            .map(|row| (&*row.day, &*row.title))
            .collect();
        assert_eq!(
            rows,
            [("今天", "限流换令牌桶"), ("", "修登录"), ("更早", "旧的")]
        );
        assert!(page.more && !page.busy && !page.rows[0].away);
        assert_eq!(page.scopes.len(), 3);
        // 不够要的那么多：接着读；晚到的旧一页不要
        assert!(finder.set("登录", PastScope::Folder));
        assert_eq!(finder.page(&board, NOW, 0).rows.len(), 1);
        let call = finder.next(20).unwrap();
        assert_eq!(call.ask.cursor.as_deref(), Some("60"));
        finder.came(
            call.turn + 7,
            found(vec![talk("z", "登录", 1, "", "/")], None),
        );
        finder.came(
            call.turn,
            found(
                vec![talk("d", "登录页", NOW - day, "main", "/work/app")],
                None,
            ),
        );
        assert_eq!(finder.page(&board, NOW, 0).rows.len(), 2);
        assert!(finder.next(20).is_none());
        // 此分支：照手上的挑，不用重读
        finder.set("", PastScope::Branch);
        let page = finder.page(&board, NOW, 0);
        assert_eq!(page.rows.len(), 2);
        assert!(!page.busy);
        // 所有目录：重读
        finder.set("", PastScope::All);
        assert!(finder.page(&board, NOW, 0).busy);
        let call = finder.next(20).unwrap();
        assert_eq!((call.ask.cwd.as_str(), call.ask.cursor.clone()), ("", None));
        finder.came(
            call.turn,
            found(vec![talk("e", "别处的", NOW, "", "/work/other")], None),
        );
        assert!(finder.page(&board, NOW, 0).rows[0].away);
        assert_eq!(finder.outside("claude/e").unwrap().cwd, "/work/other");
        finder.again();
        let call = finder.next(20).unwrap();
        finder.broke(call.turn, "连不上");
        assert_eq!(finder.page(&board, NOW, 0).failed, "读取失败：连不上");
    }

    #[test]
    fn 日子照当地的算() {
        // 世界时 23:00，东八区已经是第二天 7:00
        let at = 1_798_412_400 / DAY as u64 * DAY as u64 + 23 * 3600;
        assert_eq!(day_label(at - 8 * 3600, at, 0), "今天");
        assert_eq!(day_label(at - 8 * 3600, at, 8 * 3600), "昨天");
        assert_eq!(day_label(at - 3 * DAY as u64, at, 0), "最近 7 天");
        assert_eq!(day_label(at - 8 * DAY as u64, at, 0), "最近 30 天");
    }
}
