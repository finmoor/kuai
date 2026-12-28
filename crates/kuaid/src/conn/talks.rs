//! 搜对话（`session.search`）：交给 [`crate::native`] 去搜，给各个对话补上点了它做什么——正开着的切过去，
//! 归档了的继续那条归档，别的照预设开。「恢复会话」列的（`session.past`）、「在此对话中搜索」
//! （`chat.find`）也在这里。

use std::path::{Path, PathBuf};

use fr_core::agent::HistoryAsk;
use fr_core::preset::Preset;
use fr_core::program::Program;
use fr_core::protocol::{Archived, SessionStart};
use fr_core::talk_search::{Ask, FindAsk, Finds, Found, PastAsk, ReadAsk, Talk, Word};

use super::*;

pub(super) fn search(shared: &Shared, ask: &Ask) -> Result<Found> {
    let presets = fr_core::preset::resolved("", &shared.workspaces.get());
    let archived = shared.archive.list();
    // 预设删了，归档里还记着它的配置目录
    let commands = |program: Program| -> Vec<String> {
        let of = |preset: &&Preset| preset.program() == Some(program);
        let kept = (archived.iter().filter_map(|one| one.start.as_ref()))
            .filter(|start| Program::of_command(&start.command) == Some(program))
            .map(|start| start.command.clone());
        (presets.iter().filter(of).map(Preset::run))
            .chain(kept)
            .collect()
    };
    (shared.native).search(ask, commands, |talks| {
        fill(shared, &presets, &archived, talks)
    })
}

/// `session.past`：一家程序有过的对话。
pub(super) fn past(shared: &Shared, ask: &PastAsk) -> Result<Found> {
    let presets = fr_core::preset::resolved("", &shared.workspaces.get());
    let mut found = shared.native.past(ask)?;
    fill(shared, &presets, &shared.archive.list(), &mut found.talks);
    Ok(found)
}

/// 「在此对话中搜索」一次往前看几条。
const FIND_PAGE: usize = 500;

/// `chat.find`：开着的看连着的那份；休眠、归档的，和 `ref` 指的，读程序存着的。
pub(super) fn find(shared: &Shared, ask: &FindAsk) -> Result<Finds> {
    let Some(word) = Word::new(&ask.query).filter(|_| ask.before > 0) else {
        return Ok(Finds::default());
    };
    let history = HistoryAsk {
        id: ask.id.clone(),
        sub: ask.sub.clone(),
        before: ask.before,
        limit: FIND_PAGE,
    };
    let page = match &ask.reference {
        Some(reference) => shared.native.read(&ReadAsk {
            reference: reference.clone(),
            sub: ask.sub.clone(),
            before: ask.before,
            limit: FIND_PAGE,
        })?,
        None if shared.native.term_reference(&ask.id).is_some() => {
            shared.native.history(&history)?
        }
        None => term_transcript(shared, &history)?,
    };
    Ok(Finds::of(&word, &page))
}

fn fill(shared: &Shared, presets: &[Preset], archived: &[Archived], talks: &mut [Talk]) {
    if talks.is_empty() {
        return;
    }
    let id_of = |bin: &str| Program::by_bin(bin).map(|program| program.id);
    // 正显示着的对话，没有的（休眠了）用记下来的
    let open: Vec<(String, String, String)> = (shared.terms.all().iter())
        .filter_map(|session| {
            let (program, id) = match shared.native.term_reference(&session.id) {
                Some(shown) => (shown.program, shown.conversation),
                None => {
                    let (bin, id) = shared.resume_of(session)?;
                    (id_of(&bin)?.to_string(), id?)
                }
            };
            Some((session.id.clone(), program, id))
        })
        .collect();
    for talk in talks {
        talk.session = (open.iter())
            .find(|(_, program, id)| *program == talk.program && *id == talk.conversation)
            .map(|(term, ..)| term.clone());
        // 归档过几次的用最近的
        talk.archive = (archived.iter())
            .filter(|one| one.resume.as_deref() == Some(&talk.conversation))
            .filter(|one| id_of(&one.program) == Some(&talk.program))
            .max_by_key(|one| one.ended)
            .map(|one| one.id.clone());
        // 开着的、归档的也带：搜到以后关了、删了的还能接着
        talk.start = start(presets, talk);
    }
}

/// 用的是这套配置的头一个预设。没有这样的预设：默认的配置照程序自己的名字起，别的不知道怎么起。
fn start(presets: &[Preset], talk: &Talk) -> Option<SessionStart> {
    let program = Program::by_id(&talk.program)?;
    let real = |dir: &Path| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let dir = (talk.reference["origin"]["config_dir"].as_str())
        .filter(|dir| !dir.is_empty())
        .map(|dir| real(Path::new(dir)));
    let same = |command: &str| {
        let of = crate::homes::dir_of(program, command).map(|dir: PathBuf| real(&dir));
        dir.is_none() || of.is_none() || of == dir
    };
    (presets.iter())
        .find(|preset| preset.program() == Some(program) && same(&preset.run()))
        .map(SessionStart::of)
        .or_else(|| same(program.bin()).then(|| SessionStart::command(program.bin())))
}
