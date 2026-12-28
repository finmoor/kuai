//! 「搜索对话」页（`session.search`，见 [`fr_core::talk_search`]）：输入的字、选着哪家、搜到的，和画什么。
//! 三端共用。
//!
//! 界面做的：字、程序变了调 [`TalkFinder::set`]；拿 [`TalkFinder::next`] 去问，回来的交给
//! [`TalkFinder::came`]，没成的交给 [`TalkFinder::broke`]。一页可能一条也没有、后面还有：一直问到够 `want`
//! 个对话，或者搜完。

use std::collections::BTreeMap;

use fr_core::i18n::{tr, trc};
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::protocol::{Archived, SessionStart, TermInfo};
use fr_core::talk_search::{Ask, Found, Talk, Word};
use fr_core::tasks::Run;
use fr_core::{session_name, tf};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::board::{Board, GroupKind, icon_color, program_icon};
use crate::runner::RunnerMark;

/// 一个对话先列几处，别的点「另有 N 处」再列。
pub const SHOWN: usize = 3;
/// 一页要几个对话。
pub const PAGE: usize = 20;

#[derive(Default)]
enum Phase {
    /// 没有要搜的
    #[default]
    Idle,
    /// 头一页还没去问
    Fresh,
    Asking,
    /// 后面还有
    More,
    Done,
    /// 没搜成
    Broken(String),
}

/// 一次搜索。
#[derive(Default)]
pub struct TalkFinder {
    query: String,
    /// 只搜这一家；空的是全部
    program: String,
    /// 每重新搜一次加一：上一次晚到的不要
    turn: u32,
    phase: Phase,
    /// 头一页到了没有：没到之前还画着上一次的
    begun: bool,
    /// 手上这些是照哪几个字搜到的
    word: Option<Word>,
    talks: Vec<Talk>,
    cursor: Option<String>,
    failed: BTreeMap<String, String>,
    /// 这台主机上搜得了的几家；还没问过是 None
    programs: Option<Vec<String>>,
}

/// 要去问的一页：`ask` 是 `session.search` 的参数，`turn` 连同结果交回来。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TalkAsk {
    pub turn: u32,
    pub ask: Ask,
}

/// 页面上画的。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TalkPage {
    /// 搜哪几家：头一个是「全部」。只有一家的不用列，是空的
    pub programs: Vec<TalkProgram>,
    pub cards: Vec<TalkCard>,
    /// 没搜成的，一家一句：「Codex 搜索失败：…」。旁边给「重试」（[`TalkFinder::again`]）
    pub failed: Vec<String>,
    /// 列表末尾的一行：「正在搜索…」「没有匹配的对话」；空的没有
    pub end: String,
    /// 正在搜：末尾那一行前面转圈
    pub busy: bool,
    /// 后面还有：滚到底时接着搜
    pub more: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TalkProgram {
    /// 程序编号；空的是全部
    pub id: String,
    pub name: String,
    pub icon: String,
    pub icon_color: String,
    pub on: bool,
    /// 选不了的原因；空的能选
    pub blocked: String,
}

/// 一个有命中的对话。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TalkCard {
    /// 是哪一张：「程序/会话号」
    pub key: String,
    /// 程序的图标，同 [`crate::board::ArchivedRow::icon`]
    pub icon: String,
    pub icon_color: String,
    /// 程序的名字
    pub program: String,
    pub title: String,
    /// 在哪个运行环境里；在主机上的没有
    pub runner: Option<RunnerMark>,
    /// 「已归档」「定时任务」「外部对话」；正开着的是空的
    pub tag: String,
    pub tag_tip: String,
    /// 哪个仓库、目录
    pub kind: GroupKind,
    pub place: String,
    /// 开在的目录，写给人看的（主目录是 `~`）
    pub dir: String,
    /// 最近一次写（1970 年以来的秒数）
    pub updated: u64,
    pub hits: Vec<TalkHit>,
    /// 这个对话里还有几处没给出来
    pub more: u32,
    pub open: TalkOpen,
}

/// 点开去哪。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TalkOpen {
    Session {
        id: String,
    },
    Archive {
        id: String,
    },
    /// 任务 `task` 结束了的一次运行 `id`，读得出它的对话
    Run {
        task: String,
        id: String,
    },
    /// 会话、归档、任务的运行里都没有（在别处开的、`/clear` 以前的、归档删了的）：[`TalkFinder::outside`] 那一页
    Outside,
}

/// 命中的一处：一句话、一段回答里头一处命中前后的字。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TalkHit {
    /// 对话里的哪一条
    pub item: String,
    pub parts: Vec<TalkPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct TalkPart {
    pub text: String,
    /// 命中的字
    pub hit: bool,
}

/// 外部对话那一页要的，搜索页没了（刷新）也照它画：界面原样存着。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Outside {
    /// 指这个对话，原样带给 `chat.read`、`chat.find`
    #[serde(rename = "ref")]
    pub reference: Value,
    pub program: String,
    pub conversation: String,
    pub cwd: String,
    pub title: String,
    /// 最近一次写（1970 年以来的秒数）
    pub updated: u64,
    /// 「继续对话」照哪个预设起；不知道怎么起的没有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<SessionStart>,
}

/// `program` 的对话 `conversation` 现在在哪：正开着它的会话、它的归档、任务的运行（几条的取最近的），都没有是
/// 外部对话。
pub fn opened(board: &Board, program: &str, conversation: &str) -> TalkOpen {
    let shows = |info: &&TermInfo| {
        (info.talk.as_ref())
            .is_some_and(|talk| talk.session == conversation && talk.agent.id == program)
    };
    let kept = |info: &&Archived| {
        info.resume.as_deref() == Some(conversation)
            && Program::by_bin(&info.program).is_some_and(|one| one.id == program)
    };
    if conversation.is_empty() {
        return TalkOpen::Outside;
    }
    if let Some(info) = board.infos().find(shows) {
        return TalkOpen::Session {
            id: info.term.clone(),
        };
    }
    if let Some(info) = board.archives().filter(kept).max_by_key(|info| info.ended) {
        return TalkOpen::Archive {
            id: info.id.clone(),
        };
    }
    let ran = |run: &&Run| {
        run.ended.is_some()
            && run.resume.as_deref() == Some(conversation)
            && run.talk().is_some_and(|one| one.id == program)
            && board.task_def(&run.task).is_some()
    };
    let runs = board.task_file().runs.iter();
    match runs.filter(ran).max_by_key(|run| run.started) {
        Some(run) => TalkOpen::Run {
            task: run.task.clone(),
            id: run.id.clone(),
        },
        None => TalkOpen::Outside,
    }
}

/// `talk` 现在在哪：搜到以后又开了、关了、归档了的照现在的。
pub(crate) fn spot(board: &Board, talk: &Talk) -> TalkOpen {
    let now = opened(board, &talk.program, &talk.conversation);
    if now != TalkOpen::Outside {
        return now;
    }
    // 休眠的会话不带对话的编号：搜的时候认出来的还在就是它
    let session = talk.session.as_deref();
    let archive = talk.archive.as_deref();
    match (session, archive) {
        (Some(id), _) if !board.arrived() || board.info(id).is_some_and(|i| i.talk.is_none()) => {
            TalkOpen::Session { id: id.to_string() }
        }
        (_, Some(id)) if board.archive(id).is_some() => TalkOpen::Archive { id: id.to_string() },
        _ => TalkOpen::Outside,
    }
}

pub(crate) fn key_of(talk: &Talk) -> String {
    format!("{}/{}", talk.program, talk.conversation)
}

fn named(program: &str) -> String {
    Program::by_id(program).map_or(program.to_string(), |program| program.name.to_string())
}

pub(crate) fn title_of(title: &str) -> String {
    match title.trim() {
        "" => tr("未命名的对话").to_string(),
        title => title.to_string(),
    }
}

impl TalkFinder {
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn program(&self) -> &str {
        &self.program
    }

    /// 要搜的字、只搜哪一家（空的是全部）。和现在的一样是 `false`，不重新搜。
    pub fn set(&mut self, query: &str, program: &str) -> bool {
        let query = query.trim();
        if query == self.query && program == self.program {
            return false;
        }
        self.query = query.to_string();
        self.program = program.to_string();
        self.again();
        true
    }

    /// 照原样再搜一次（「重试」）。
    pub fn again(&mut self) {
        self.turn += 1;
        self.begun = false;
        self.cursor = None;
        self.phase = Phase::Fresh;
        if self.query.is_empty() {
            self.phase = Phase::Idle;
            self.talks.clear();
            self.failed.clear();
        }
    }

    /// 要去问的下一页；够 `want` 个对话了、正在问、搜完了是 None。
    pub fn next(&mut self, want: usize) -> Option<TalkAsk> {
        let go = match self.phase {
            Phase::Fresh => true,
            Phase::More => self.talks.len() < want,
            _ => false,
        };
        go.then(|| {
            self.phase = Phase::Asking;
            let programs = (!self.program.is_empty()).then(|| self.program.clone());
            TalkAsk {
                turn: self.turn,
                ask: Ask {
                    query: self.query.clone(),
                    programs: programs.into_iter().collect(),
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
        if !self.begun {
            self.begun = true;
            self.talks.clear();
            self.word = Word::new(&self.query);
        }
        for talk in found.talks {
            let key = key_of(&talk);
            if !self.talks.iter().any(|one| key_of(one) == key) {
                self.talks.push(talk);
            }
        }
        // 慢的那家晚一页才到
        (self.talks).sort_by_key(|talk| std::cmp::Reverse(talk.updated));
        self.failed = found.failed;
        self.programs = Some(found.programs);
        self.phase = match found.cursor.is_some() {
            true => Phase::More,
            false => Phase::Done,
        };
        self.cursor = found.cursor;
    }

    /// 没问成：`why` 是原因。
    pub fn broke(&mut self, turn: u32, why: &str) {
        if turn == self.turn {
            if !self.begun {
                self.talks.clear();
            }
            self.phase = Phase::Broken(why.to_string());
        }
    }

    /// 不等了（离开了这一页）：回来时从这里接着。
    pub fn pause(&mut self) {
        if matches!(self.phase, Phase::Asking) {
            // 上一页的不要了
            self.turn += 1;
            self.phase = match self.begun {
                true => Phase::More,
                false => Phase::Fresh,
            };
        }
    }

    pub fn page(&self, board: &Board) -> TalkPage {
        let presets = board.presets();
        let cards: Vec<TalkCard> = (self.talks.iter())
            .map(|talk| self.card(board, &presets, talk))
            .collect();
        let mut failed: Vec<String> = Vec::new();
        if self.begun {
            failed.extend(self.failed.iter().map(|(program, why)| {
                tf!(
                    "{program} 搜索失败：{err}",
                    program = named(program),
                    err = why.as_str()
                )
            }));
        }
        if let Phase::Broken(why) = &self.phase {
            failed = vec![tf!("搜索失败：{err}", err = why.as_str())];
        }
        let busy = matches!(self.phase, Phase::Fresh | Phase::Asking);
        let end = match (&self.phase, cards.is_empty()) {
            (Phase::Fresh | Phase::Asking, true) => tr("正在搜索…"),
            (Phase::Fresh | Phase::Asking, false) if self.begun => tr("正在继续搜索…"),
            // 搜的几家都没搜成：上面写了
            (Phase::Done, true) if !self.all_failed() => tr("没有匹配的对话"),
            _ => "",
        };
        TalkPage {
            programs: self.programs(board, &presets),
            cards,
            failed,
            end: end.to_string(),
            busy: busy && !end.is_empty(),
            more: matches!(self.phase, Phase::More),
        }
    }

    /// 这次搜的几家一家也没搜成。
    fn all_failed(&self) -> bool {
        let failed = |id: &str| self.failed.contains_key(id);
        match (self.program.as_str(), &self.programs) {
            ("", Some(all)) => !all.is_empty() && all.iter().all(|id| failed(id)),
            ("", None) => false,
            (one, _) => failed(one),
        }
    }

    /// 能选的几家：主机上搜得了的，加上搜不了、但有它的会话、归档的（灰着，写原因）。
    fn programs(&self, board: &Board, presets: &[Preset]) -> Vec<TalkProgram> {
        // 还没问过的照能不能开成对话
        let can = |program: Program| match &self.programs {
            Some(all) => all.iter().any(|id| id == program.id),
            None => program.talks_on(board.machine()),
        };
        let mut all: Vec<TalkProgram> = Program::all_on(board.machine())
            .filter(|program| *program != Program::OTHER && (can(*program) || board.uses(*program)))
            .map(|program| {
                let icon = program_icon(presets, &[program.bin().to_string()]).unwrap_or_default();
                TalkProgram {
                    id: program.id.to_string(),
                    name: program.name.to_string(),
                    icon_color: icon_color(&icon, None),
                    icon,
                    on: program.id == self.program,
                    blocked: match can(program) {
                        true => String::new(),
                        false => tf!("{program} 不支持搜索对话", program = program.name),
                    },
                }
            })
            .collect();
        if all.len() < 2 {
            return Vec::new();
        }
        let whole = TalkProgram {
            name: tr("全部").to_string(),
            on: self.program.is_empty(),
            ..TalkProgram::default()
        };
        all.insert(0, whole);
        all
    }

    fn card(&self, board: &Board, presets: &[Preset], talk: &Talk) -> TalkCard {
        let program = Program::by_id(&talk.program);
        let bin = match program {
            Some(program) => program.bin(),
            None => talk.program.as_str(),
        };
        let icon = program_icon(presets, &[bin.to_string()]).unwrap_or_default();
        let open = spot(board, talk);
        let (tag, tip) = match &open {
            TalkOpen::Session { .. } => ("", ""),
            TalkOpen::Archive { .. } => (tr("已归档"), ""),
            TalkOpen::Run { .. } => (trc("标签", "定时任务"), ""),
            TalkOpen::Outside => (tr("外部对话"), tr("不在会话、归档和定时任务中")),
        };
        let ran = match &open {
            TalkOpen::Run { task, id } => board.task_def(task).zip(board.task_run(id)),
            _ => None,
        };
        let home = ran.map(|(_, run)| board.run_dirs(run).0);
        let info = match &open {
            TalkOpen::Session { id } => board.info(id),
            _ => None,
        };
        let archived = match &open {
            TalkOpen::Archive { id } => board.archive(id),
            _ => None,
        };
        // 在 Kuai 里叫什么就写什么
        let (title, key, start) = match (info, archived) {
            (Some(info), _) => (session_name::shown(info), &info.key, &info.start),
            (_, Some(info)) => (
                session_name::archived(info, presets),
                &info.key,
                &info.start,
            ),
            _ => match (ran, &home) {
                (Some((task, _)), Some(home)) => (task.name.clone(), home, &None),
                _ => (title_of(&talk.title), &talk.cwd, &None),
            },
        };
        let (kind, place) = board.spot_of(key, &talk.cwd);
        let runner = start.as_ref().and_then(|start| start.runner.as_ref());
        let runner = runner.or(ran.and_then(|(_, run)| run.runner.as_ref()));
        TalkCard {
            key: key_of(talk),
            icon_color: icon_color(&icon, None),
            icon,
            program: named(&talk.program),
            title,
            runner: board.runner_mark(runner),
            tag: tag.to_string(),
            tag_tip: tip.to_string(),
            place: board.name_of(kind, &place),
            kind,
            dir: fr_core::dir::spell(&talk.cwd, board.home(), board.windows()),
            updated: talk.updated / 1000,
            hits: (talk.hits.iter())
                .map(|hit| TalkHit {
                    item: hit.item.clone(),
                    parts: self.parts(&hit.text),
                })
                .collect(),
            more: u32::try_from(talk.more).unwrap_or(u32::MAX),
            open,
        }
    }

    fn parts(&self, text: &str) -> Vec<TalkPart> {
        let mut parts = Vec::new();
        let mut from = 0;
        let mut add = |text: &str, hit: bool| {
            if !text.is_empty() {
                parts.push(TalkPart {
                    text: text.to_string(),
                    hit,
                });
            }
        };
        for (start, end) in (self.word.iter()).flat_map(|word| word.marks(text)) {
            add(&text[from..start], false);
            add(&text[start..end], true);
            from = end;
        }
        add(&text[from..], false);
        parts
    }

    /// 卡片 `key` 那个外部对话。
    pub fn outside(&self, key: &str) -> Option<Outside> {
        let talk = self.talks.iter().find(|talk| key_of(talk) == key)?;
        Some(Outside::of(talk))
    }
}

impl Outside {
    pub fn of(talk: &Talk) -> Outside {
        Outside {
            reference: talk.reference.clone(),
            program: talk.program.clone(),
            conversation: talk.conversation.clone(),
            cwd: talk.cwd.clone(),
            title: title_of(&talk.title),
            updated: talk.updated / 1000,
            start: talk.start.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use fr_core::agent::Brief;
    use fr_core::talk_search::Hit;

    use super::*;

    fn talk(program: &str, conversation: &str, updated: u64) -> Talk {
        Talk {
            program: program.into(),
            conversation: conversation.into(),
            title: format!("对话 {conversation}"),
            cwd: "/home/me/webapp".into(),
            updated,
            hits: vec![Hit {
                item: "u1".into(),
                text: "先重试一次，再重试".into(),
                ..Hit::default()
            }],
            ..Talk::default()
        }
    }

    fn found(talks: Vec<Talk>, cursor: Option<&str>) -> Found {
        Found {
            talks,
            cursor: cursor.map(str::to_string),
            programs: vec!["claude".into(), "codex".into()],
            ..Found::default()
        }
    }

    fn board() -> Board {
        let mut board = Board::new(false);
        board.set_home("/home/me".into());
        board
    }

    #[test]
    fn 一页页要到够_晚到的不要_换了字先画着原来的() {
        let board = board();
        let mut finder = TalkFinder::default();
        assert_eq!(finder.next(PAGE), None, "没有字不搜");
        assert_eq!(finder.page(&board).end, "");
        assert!(finder.set(" 重试 ", ""));
        assert!(!finder.set("重试", ""), "空白不算");
        assert_eq!(finder.page(&board).end, "正在搜索…");
        let ask = finder.next(2).unwrap();
        assert_eq!(ask.ask.query, "重试");
        assert_eq!(finder.next(2), None, "正在问");
        // 一条也没有、后面还有：接着问
        finder.came(ask.turn, found(vec![], Some("a")));
        assert_eq!(finder.page(&board).end, "", "没在问、也没搜完");
        let ask = finder.next(2).unwrap();
        assert_eq!(ask.ask.cursor.as_deref(), Some("a"));
        assert_eq!(finder.page(&board).end, "正在搜索…");
        let page = vec![talk("codex", "1", 5_000), talk("claude", "2", 4_000)];
        finder.came(ask.turn, found(page, Some("b")));
        assert_eq!(finder.next(2), None, "够了");
        assert!(finder.page(&board).more);
        // 往下滚：慢的那家晚到，照时间插进去；给过的不重复
        let ask = finder.next(3).unwrap();
        assert_eq!(finder.page(&board).end, "正在继续搜索…");
        let page = vec![talk("claude", "3", 6_000), talk("codex", "1", 5_000)];
        finder.came(ask.turn, found(page, None));
        let page = finder.page(&board);
        let keys: Vec<&str> = page.cards.iter().map(|card| card.key.as_str()).collect();
        assert_eq!(keys, ["claude/3", "codex/1", "claude/2"]);
        assert_eq!((page.end.as_str(), page.more), ("", false));
        assert_eq!(page.cards[0].updated, 6);
        let parts: Vec<(&str, bool)> = (page.cards[0].hits[0].parts.iter())
            .map(|part| (part.text.as_str(), part.hit))
            .collect();
        assert_eq!(
            parts,
            [
                ("先", false),
                ("重试", true),
                ("一次，再", false),
                ("重试", true)
            ]
        );
        // 换了字：头一页到之前还画着原来的，照原来的字标
        finder.set("一次", "codex");
        let old = finder.next(9).unwrap();
        assert_eq!(old.ask.programs, ["codex"]);
        assert_eq!(finder.page(&board).cards.len(), 3);
        assert_eq!(finder.page(&board).end, "");
        finder.set("没有的字", "codex");
        finder.came(old.turn, found(vec![talk("codex", "9", 1)], None));
        assert_eq!(finder.page(&board).cards.len(), 3, "上一次晚到的不要");
        let ask = finder.next(9).unwrap();
        finder.came(ask.turn, found(vec![], None));
        let page = finder.page(&board);
        assert_eq!((page.cards.len(), page.end.as_str()), (0, "没有匹配的对话"));
        // 字清空了
        finder.set("", "codex");
        assert_eq!(finder.page(&board).end, "");
        assert_eq!(finder.next(9), None);
    }

    #[test]
    fn 离开了再回来_接着搜() {
        let mut finder = TalkFinder::default();
        finder.set("重试", "");
        let ask = finder.next(PAGE).unwrap();
        finder.pause();
        finder.came(ask.turn, found(vec![talk("codex", "1", 1)], None));
        let again = finder.next(PAGE).unwrap();
        assert_eq!(again.ask.cursor, None, "头一页还没到：从头");
        finder.came(
            again.turn,
            found(vec![talk("codex", "1", 1_000)], Some("a")),
        );
        let ask = finder.next(PAGE).unwrap();
        finder.pause();
        let again = finder.next(PAGE).unwrap();
        assert_eq!(again.ask, ask.ask, "同一页再问一次");
        assert_eq!(finder.page(&board()).cards.len(), 1, "手上的留着");
    }

    #[test]
    fn 没搜成的写原因_搜不了的灰着() {
        let mut board = board();
        board.set_archives(vec![Archived {
            id: "a1".into(),
            program: "agy".into(),
            ..Archived::default()
        }]);
        let mut finder = TalkFinder::default();
        let names = |finder: &TalkFinder| {
            let page = finder.page(&board);
            let of = |one: TalkProgram| format!("{}{}", one.name, one.blocked);
            page.programs.into_iter().map(of).collect::<Vec<_>>()
        };
        let agy = "Antigravity CLIAntigravity CLI 不支持搜索对话";
        assert_eq!(
            names(&finder),
            ["全部", "Claude Code", "Codex", "OpenCode", agy],
            "没问过：能开成对话的都能选"
        );
        finder.set("重试", "");
        let ask = finder.next(PAGE).unwrap();
        let mut page = found(vec![], None);
        page.failed.insert("codex".into(), "权限不足".into());
        finder.came(ask.turn, page.clone());
        assert_eq!(names(&finder), ["全部", "Claude Code", "Codex", agy]);
        let shown = finder.page(&board);
        assert_eq!(shown.failed, ["Codex 搜索失败：权限不足"]);
        assert_eq!(shown.end, "没有匹配的对话", "别家搜完了");
        // 只搜没搜成的那一家：不说没有
        finder.set("重试", "codex");
        let ask = finder.next(PAGE).unwrap();
        finder.came(ask.turn, page);
        assert_eq!(finder.page(&board).end, "");
        // 没选哪一家的，几家都没搜成也一样
        let mut all = found(vec![], None);
        for program in ["claude", "codex"] {
            all.failed.insert(program.into(), "权限不足".into());
        }
        finder.set("重试", "");
        let ask = finder.next(PAGE).unwrap();
        finder.came(ask.turn, all);
        let shown = finder.page(&board);
        assert_eq!((shown.failed.len(), shown.end.as_str()), (2, ""));
        // 整个没问成
        finder.again();
        let ask = finder.next(PAGE).unwrap();
        finder.broke(ask.turn, "连接已断开");
        let shown = finder.page(&board);
        assert_eq!(shown.failed, ["搜索失败：连接已断开"]);
        assert_eq!((shown.end.as_str(), shown.busy), ("", false));
        assert_eq!(finder.next(PAGE), None, "点「重试」才再搜");
    }

    #[test]
    fn 任务结束了的那次运行_归到它_接着开了会话的看会话() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let mut board = board();
        let id = "11111111-2222-3333-4444-555555555555";
        let ran = |run: &str, task: &str| Run {
            id: run.into(),
            task: task.into(),
            started: 10,
            ended: Some(20),
            outcome: fr_core::tasks::Outcome::Started,
            program: "claude".into(),
            resume: Some(id.into()),
            ..Run::default()
        };
        let task = serde_json::json!({
            "id": "k1", "name": "每日检查", "prompt": "看看", "repo": "/home/me/webapp",
            "preset": { "id": "claude", "name": "Claude Code", "command": "claude" },
            "schedule": { "kind": "manual" }, "launch": { "command": "claude", "prompt": "arg" },
        });
        let mut file = fr_core::tasks::TaskFile {
            tasks: vec![serde_json::from_value(task).unwrap()],
            // 任务删了的不算
            runs: vec![ran("r1", "k1"), ran("r2", "没了的")],
            ..Default::default()
        };
        board.set_tasks(&file);
        let mut finder = TalkFinder::default();
        finder.set("重试", "");
        let ask = finder.next(PAGE).unwrap();
        let one = Talk {
            cwd: "/home/me/.kuai/trees/webapp-1".into(),
            ..talk("claude", id, 3_000)
        };
        finder.came(ask.turn, found(vec![one], None));
        let card = finder.page(&board).cards.remove(0);
        let run = TalkOpen::Run {
            task: "k1".into(),
            id: "r1".into(),
        };
        assert_eq!(card.open, run);
        assert_eq!(
            (&*card.title, &*card.tag, &*card.place),
            ("每日检查", "定时任务", "webapp")
        );
        assert_eq!(opened(&board, "codex", id), TalkOpen::Outside);
        // 还没结束的由它的会话说
        file.runs[0].ended = None;
        board.set_tasks(&file);
        assert_eq!(opened(&board, "claude", id), TalkOpen::Outside);
    }

    #[test]
    fn 开着的_归档的_外部的() {
        let mut board = board();
        board.set_sessions(vec![TermInfo {
            term: "t1".into(),
            key: "/home/me/webapp".into(),
            cwd: "/home/me/webapp".into(),
            label: "修登录".into(),
            alive: true,
            ..TermInfo::default()
        }]);
        board.set_archives(vec![Archived {
            id: "a1".into(),
            key: "/home/me/docs".into(),
            cwd: "/home/me/docs".into(),
            name: "改说明".into(),
            ..Archived::default()
        }]);
        let mut finder = TalkFinder::default();
        finder.set("重试", "");
        let ask = finder.next(PAGE).unwrap();
        let open = Talk {
            session: Some("t1".into()),
            ..talk("claude", "1", 3_000)
        };
        let archived = Talk {
            archive: Some("a1".into()),
            cwd: "/home/me/docs".into(),
            ..talk("claude", "2", 2_000)
        };
        let outside = Talk {
            reference: serde_json::json!({ "x": 1 }),
            title: " ".into(),
            more: 7,
            ..talk("codex", "3", 1_000)
        };
        finder.came(ask.turn, found(vec![open, archived, outside], None));
        let cards = finder.page(&board).cards;
        let row = |card: &TalkCard| format!("{} {} {}", card.title, card.tag, card.place);
        assert_eq!(row(&cards[0]), "修登录  webapp");
        assert_eq!(cards[0].dir, "~/webapp");
        assert_eq!(cards[0].open, TalkOpen::Session { id: "t1".into() });
        assert_eq!(row(&cards[1]), "改说明 已归档 docs");
        assert_eq!(cards[1].open, TalkOpen::Archive { id: "a1".into() });
        assert_eq!(row(&cards[2]), "未命名的对话 外部对话 webapp");
        assert_eq!(
            (cards[2].open.clone(), cards[2].more),
            (TalkOpen::Outside, 7)
        );
        let kept = finder.outside("codex/3").unwrap();
        let again: Outside = serde_json::from_value(serde_json::json!(kept)).unwrap();
        assert_eq!(again, kept);
        assert_eq!(again.reference["x"], 1);
        assert_eq!(finder.outside("codex/4"), None);
        // 搜到以后：外部的那个接着开了，归档的删了，开着的换了对话
        let talking = |term: &str, session: &str| TermInfo {
            term: term.into(),
            alive: true,
            talk: Some(Brief {
                agent: Program::CODEX,
                session: session.into(),
                ..Brief::default()
            }),
            ..TermInfo::default()
        };
        board.set_sessions(vec![talking("t1", "9"), talking("t2", "3")]);
        board.set_archives(vec![]);
        let open: Vec<TalkOpen> = (finder.page(&board).cards.into_iter())
            .map(|card| card.open)
            .collect();
        let now = TalkOpen::Session { id: "t2".into() };
        assert_eq!(open, [TalkOpen::Outside, TalkOpen::Outside, now]);
        // 归档了
        let kept = |id: &str, ended: u64| Archived {
            id: id.into(),
            program: "codex".into(),
            resume: Some("3".into()),
            ended,
            ..Archived::default()
        };
        board.set_sessions(vec![]);
        board.set_archives(vec![kept("a1", 1), kept("a2", 2)]);
        let last = TalkOpen::Archive { id: "a2".into() };
        assert_eq!(opened(&board, "codex", "3"), last);
        assert_eq!(opened(&board, "claude", "3"), TalkOpen::Outside);
    }
}
