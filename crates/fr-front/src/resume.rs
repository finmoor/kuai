//! 「继续对话」：在原目录新开一个会话，接着归档的、外部的那次对话。三端共用。

use fr_core::claude_code::valid_session;
use fr_core::preset::{Preset, resume_command};
use fr_core::program::Program;
use fr_core::protocol::{Archived, SessionStart, TermLaunch, TermOpen};
use fr_core::session_name::split_key;
use fr_core::task::{Launch, PromptVia, next_number, term_key};

use crate::talks::Outside;

/// 继续主机 `host` 上的一条归档，交给 `term.open`；继续不了的是 None。`taken` 是主机上已有会话的名字（键）。
/// 归档由 kuaid 在接上以后删掉。
pub fn archived(
    host: &str,
    info: &Archived,
    presets: &[Preset],
    taken: &[String],
    (cols, rows): (u16, u16),
) -> Option<TermOpen> {
    let dir = match split_key(&info.key).0 {
        "" => &info.cwd,
        dir => dir,
    };
    // 为它新建的工作树：开在那里，删了的由 kuaid 照分支建回来
    let cwd = (info.made.as_ref()).map_or(&info.cwd, |made| &made.path);
    Some(TermOpen {
        key: term_key(dir, next_number(taken, dir)),
        cwd: cwd.clone(),
        made: info.made.clone(),
        cols,
        rows,
        archive: Some(info.id.clone()),
        ..open(
            host,
            &info.program,
            info.resume.as_deref()?,
            info.resume_start(host, presets)?,
        )?
    })
}

/// 继续主机 `host` 上的一个外部对话：开在它的目录里，先显示对话。
pub fn outside(
    host: &str,
    talk: &Outside,
    taken: &[String],
    (cols, rows): (u16, u16),
) -> Option<TermOpen> {
    let start = SessionStart {
        chat: true,
        ..talk.start.clone()?
    };
    let program = Program::by_id(&talk.program)?;
    Some(TermOpen {
        key: term_key(&talk.cwd, next_number(taken, &talk.cwd)),
        cwd: talk.cwd.clone(),
        cols,
        rows,
        ..open(host, program.bin(), &talk.conversation, start)?
    })
}

/// 主机 `host` 上的程序 `bin` 接着会话 `id`。
fn open(host: &str, bin: &str, id: &str, start: SessionStart) -> Option<TermOpen> {
    let id = Some(id).filter(|id| valid_session(id))?;
    let command = resume_command(host, bin, &start.command, id)?;
    Some(TermOpen {
        launch: Some(TermLaunch {
            launch: Launch {
                command: command.clone(),
                prompt: PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            prompt: String::new(),
            repo_vars: false,
        }),
        start: Some(SessionStart { command, ..start }),
        ..TermOpen::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 外部对话开在它的目录_先显示对话() {
        let talk = Outside {
            program: "codex".into(),
            conversation: "0199a213-81c0-7800-8aa1-bbab2a035a53".into(),
            cwd: "/work/shop".into(),
            start: Some(SessionStart::command("codex")),
            ..Outside::default()
        };
        let taken = ["/work/shop".to_string()];
        let open = outside("", &talk, &taken, (120, 40)).unwrap();
        assert_eq!(open.key, term_key("/work/shop", 2));
        assert_eq!((open.cwd.as_str(), open.cols), ("/work/shop", 120));
        let start = open.start.unwrap();
        assert!(start.chat);
        assert!(start.command.contains(&talk.conversation), "{start:?}");
        assert_eq!(open.launch.unwrap().launch.command, start.command);
        // 不知道怎么起的、会话号不像会话号的
        let none = Outside {
            start: None,
            ..talk.clone()
        };
        assert!(outside("", &none, &taken, (80, 24)).is_none());
        let bad = Outside {
            conversation: "x; rm".into(),
            ..talk
        };
        assert!(outside("", &bad, &taken, (80, 24)).is_none());
    }

    #[test]
    fn 归档为它新建的工作树_开在那里() {
        let made = fr_core::worktree::Made {
            path: "/work/shop.worktrees/fix".into(),
            ..Default::default()
        };
        let info = Archived {
            id: "a1".into(),
            key: "/work/shop".into(),
            cwd: "/work/shop".into(),
            program: "claude".into(),
            resume: Some("8f0f5c0e-1f5c-4f0e-9d58-1c1d2b7f0a11".into()),
            start: Some(SessionStart::command("claude")),
            made: Some(made.clone()),
            ..Archived::default()
        };
        let open = archived("", &info, &[], &[], (80, 24)).unwrap();
        assert_eq!((&open.cwd, &open.made), (&made.path, &Some(made.clone())));
        assert_eq!(open.key, "/work/shop");
        assert_eq!(open.archive.as_deref(), Some("a1"));
        let shell = Archived {
            resume: None,
            ..info
        };
        assert!(archived("", &shell, &[], &[], (80, 24)).is_none());
    }
}
