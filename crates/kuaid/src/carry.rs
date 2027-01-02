//! 起 AI 程序的命令最后经过的一处。新建、转交、归档「继续」、休眠恢复、定时任务的启动和继续、重新启动：往终端里
//! 输入的一行、直接运行的那一行，都在这里拼（[`Carried::line`]）。
//!
//! **漏不了**：输入一行、直接运行的只收 [`Line`]，它只有这里造得出来。加新的入口时，会话要带什么不用再想一遍。
//!
//! 现在带上的：状态钩子（[`crate::hooks`]）、MCP 服务和会话所在的项目（[`crate::mcp::launch`]，带不上的照没带的命令起）。运行环境
//! 包好的看不出里面是哪家了，照原样：包以前已经带上了（[`crate::native::runners`]）。
//!
//! 真要输入的那一刻才拼：等代理、运行准备命令的时候，设置可能改了。

use serde::{Deserialize, Serialize};

use fr_core::program::Program;
use fr_core::task::{Launch, PromptVia, Shell};

/// 能往终端里输入、能直接运行的一行。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Line(String);

impl Line {
    /// 不起 AI 程序的：新工作树的准备命令。
    pub fn plain(line: String) -> Line {
        Line(line)
    }

    /// 包好的参数表 `outer` 照原样。`shell` 里没有可靠写法的词是 Err(那个词)。
    pub fn wrapped(outer: &[String], shell: Shell, prefix: &str) -> Result<Line, String> {
        Ok(Line(prefix.to_string() + &shell.argv_line(outer)?))
    }

    pub fn text(&self) -> &str {
        &self.0
    }

    /// 输入它要写进终端的字节：后面跟着回车。
    pub fn keys(&self) -> Vec<u8> {
        format!("{}\r", self.0).into_bytes()
    }
}

/// 命令从哪来，决定还要不要改它。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// 用户的命令
    Own,
    /// 运行环境包好的
    Boxed,
}

/// 替谁起。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum For<'a> {
    /// 这个终端
    Term(&'a str),
    /// 终端还没开出来：开好了用 [`crate::mcp::attach`] 说是哪个（[`Carried::key`]）
    Later,
    /// 只看命令是什么样，不起：不发凭条
    Nobody,
}

/// 带好了的命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Carried {
    launch: Launch,
    way: Way,
    /// 起它以前设的变量
    env: Vec<(String, Option<String>)>,
    key: String,
}

/// 给要起的命令 `launch` 带上该带的。`cwd`：终端的目录。
pub(crate) fn prepare(launch: &Launch, cwd: &str, way: Way, who: For) -> Carried {
    // 运行环境里没有项目的别的目录
    let bound = (crate::folders::here())
        .filter(|_| way == Way::Own)
        .zip(Program::of_command(&launch.command))
        .and_then(|(folders, program)| folders.bound(cwd, program.id));
    let mut launch = match way {
        Way::Own => crate::hooks::adjust(launch, cwd, bound.as_ref()),
        Way::Boxed => launch.clone(),
    };
    let term = match who {
        For::Term(term) => Some(term),
        For::Later | For::Nobody => None,
    };
    let carried = (crate::mcp::hub())
        .filter(|_| way != Way::Boxed && who != For::Nobody)
        .and_then(|hub| hub.carry(&launch.command, cwd, term, bound))
        .unwrap_or_default();
    if !carried.command.is_empty() {
        launch.command = carried.command;
    }
    Carried {
        launch,
        way,
        env: (carried.env.into_iter())
            .map(|(name, value)| (name, Some(value)))
            .collect(),
        key: carried.key,
    }
}

impl Carried {
    pub fn launch(&self) -> &Launch {
        &self.launch
    }

    /// 哪次启动；没带什么的是空的。
    pub fn key(&self) -> &str {
        &self.key
    }

    /// 带着提示词 `prompt`（见 [`Launch::carrying`]）。末尾附着图的也改成粘贴：写进命令的只是一行路径，图没附上。
    pub fn carrying(mut self, prompt: &str) -> Carried {
        self.launch = self.launch.carrying(prompt);
        let attach =
            Program::of_command(&self.launch.command).is_some_and(|program| program.term.attach);
        if attach && !self.launch.exits && !crate::native::apart(prompt).1.is_empty() {
            return self.pasted();
        }
        self
    }

    /// 提示词等程序起来以后粘贴。
    pub fn pasted(mut self) -> Carried {
        self.launch.prompt = PromptVia::Paste;
        self
    }

    /// 拼成 `shell` 里的一行。`full`：加上界面上不写的参数（[`Launch::typed_line`]），包好的里面已经有了；
    /// `lifted`：已经设进终端环境的，不再写（[`crate::launch_env::typed`]）；`prefix`：换环境变量的一句，写在前面。
    pub fn line(
        &self,
        shell: Shell,
        full: bool,
        lifted: &[(String, String)],
        prefix: &str,
    ) -> Line {
        let line = match full && self.way != Way::Boxed {
            true => self.launch.typed_line(shell),
            false => self.launch.line(shell),
        };
        let set = shell.env_prefix(&self.env);
        Line(format!(
            "{prefix}{set}{}",
            crate::launch_env::typed(&line, lifted)
        ))
    }
}

#[cfg(test)]
impl From<&str> for Line {
    fn from(line: &str) -> Line {
        Line(line.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(command: &str) -> Launch {
        Launch {
            command: command.to_string(),
            prompt: PromptVia::Arg,
            prompt_flag: String::new(),
            exits: false,
        }
    }

    #[test]
    fn 用户的命令带上钩子_包好的照原样() {
        let own = prepare(&launch("claude --model opus"), "/w", Way::Own, For::Nobody);
        let line = own.line(Shell::Posix, true, &[], "");
        assert!(line.text().contains("--settings"), "{}", line.text());
        assert!(line.text().contains("--model opus"));
        let boxed = "docker run --rm node:22 claude --model opus";
        let kept = prepare(&launch(boxed), "/w", Way::Boxed, For::Nobody);
        assert_eq!(kept.launch().command, boxed);
        let line = kept.carrying("").line(Shell::Posix, true, &[], "");
        assert_eq!(line.text(), boxed, "界面上不写的参数包之前就加过了");
    }

    #[test]
    fn 界面上不写的参数_只运行命令的不加() {
        let codex = prepare(&launch("codex"), "/w", Way::Own, For::Nobody).carrying("");
        let typed = |full| {
            codex
                .line(Shell::Posix, full, &[], "")
                .text()
                .contains("check_for_update")
        };
        assert!(typed(true) && !typed(false));
    }

    #[test]
    fn 设进环境的不再写_换环境的写在最前面() {
        let lifted = vec![("CLAUDE_CONFIG_DIR".to_string(), "/home/me/.c2".to_string())];
        let own = launch("CLAUDE_CONFIG_DIR=/home/me/.c2 aider --yes");
        let line = prepare(&own, "/w", Way::Own, For::Nobody)
            .carrying("")
            .line(Shell::Posix, true, &lifted, "A=1 ");
        assert_eq!(line.text(), "A=1 aider --yes");
        assert_eq!(line.keys(), b"A=1 aider --yes\r");
    }

    #[test]
    fn 附着图的提示词改成粘贴() {
        let own = prepare(&launch("claude"), "/w", Way::Own, For::Nobody);
        assert_eq!(own.clone().carrying("你好").launch().prompt, PromptVia::Arg);
        assert_eq!(own.pasted().launch().prompt, PromptVia::Paste);
    }

    #[test]
    fn 包好的参数表写不成一行的说是哪个词() {
        let argv = |last: &str| vec!["docker".to_string(), last.to_string()];
        let made = Line::wrapped(&argv("a b"), Shell::Posix, "").unwrap();
        assert_eq!(made.text(), "docker 'a b'");
        let bad = Line::wrapped(&argv("a\nb"), Shell::Posix, "");
        assert_eq!(bad, Err("a\nb".to_string()));
    }

    /// 别处不许自己拼：漏了带的东西，会话照样起得来，没人看得出。
    #[test]
    fn 只有这里拼要输入的一行() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root];
        let mut bad = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("carry.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                for call in ["hooks::adjust(", ".typed_line("] {
                    if text.contains(call) {
                        bad.push(format!("{}: {call}", path.display()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "改成经 carry::prepare：{bad:#?}");
    }
}
