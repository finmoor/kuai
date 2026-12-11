//! 新建终端的预设：开一个终端替人输入的一条命令（Claude Code、Codex，或者自己加的 `npm run dev`）。
//!
//! 存在主机上（[`crate::store::Store::presets`]）：命令是在主机上运行的，装没装、怎么写都
//! 随主机；连着这台主机的电脑、手机看到、改的是同一份。内置的那几个和界面在客户端（fr-ui 的
//! `presets.rs`）；主机上没改过时不存列表，各客户端用自己内置的。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;

/// 一个预设。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    /// 认它用的：内置的是 `claude` 这些，自己加的是 `custom-` 开头的。复制到别的主机时不变：
    /// 给它设的快捷键、记住的模型在两台主机上都认
    pub id: String,
    pub name: String,
    /// 在 shell 里输入的命令
    pub command: String,
    /// 「继续上次的对话」输入的命令；空着是没有
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume: String,
    /// 图标的名字（客户端认）
    #[serde(default)]
    pub icon: String,
    /// 颜色：工作区那一组里的第几种；None 是默认的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hue: Option<usize>,
    /// 在新建终端的菜单里列出来
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub shown: bool,
    /// 还出现在哪些右键菜单里（提交、分支、文件）：命令里可以用 `$sha`、`$branch`、`$file`、`$repo`、
    /// `$remote`，点的时候换成点的那个对象
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<Place>,
    /// 从右键菜单运行时不开终端，在后台运行、输出显示在底部的「输出」里
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// 一条命令还出现在哪种对象的右键菜单里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    #[serde(rename = "commit")]
    Commit,
    #[serde(rename = "branch")]
    Branch,
    #[serde(rename = "file")]
    File,
}

impl Place {
    pub const ALL: [Place; 3] = [Place::Commit, Place::Branch, Place::File];

    pub fn label(self) -> &'static str {
        match self {
            Place::Commit => tr("提交"),
            Place::Branch => tr("分支"),
            Place::File => tr("文件"),
        }
    }
}

/// 内置的预设。命令核对过的版本和出处见 `docs/design/terminal-presets/product-facts.md`。
pub fn builtins() -> Vec<Preset> {
    let preset = |id: &str, name: &str, command: &str, resume: &str, icon: &str| Preset {
        id: id.to_string(),
        name: name.to_string(),
        command: command.to_string(),
        resume: resume.to_string(),
        icon: icon.to_string(),
        hue: None,
        shown: true,
        places: Vec::new(),
        background: false,
    };
    vec![
        preset(
            "claude",
            "Claude Code",
            "claude",
            "claude -c",
            "claude-code",
        ),
        preset(
            "codex",
            "Codex",
            "codex --no-alt-screen",
            "codex resume --last --no-alt-screen",
            "openai",
        ),
        // 完整的界面（用备用屏）：`opencode mini` 不占满屏幕，可是进去以后换不了模型
        preset(
            "opencode",
            "OpenCode",
            "opencode",
            "opencode -c",
            "opencode",
        ),
        preset("agy", "Antigravity CLI", "agy", "agy -c", "antigravity"),
    ]
}

/// 内置预设换过的命令：(id, 以前的命令, 以前的继续命令, 现在的命令, 现在的继续命令)。
const RETIRED: [(&str, &str, &str, &str, &str); 1] = [(
    "opencode",
    "opencode mini",
    "opencode mini -c",
    "opencode",
    "opencode -c",
)];

/// 改过预设列表的设置里还存着内置预设以前的命令（[`RETIRED`]）：还是原样的换成现在的，自己改过的
/// 不动。读设置时调用。
pub fn upgrade_builtins(list: &mut [Preset]) {
    for preset in list {
        for (id, command, resume, new_command, new_resume) in RETIRED {
            if preset.id != id {
                continue;
            }
            if preset.command == command {
                preset.command = new_command.to_string();
            }
            if preset.resume == resume {
                preset.resume = new_resume.to_string();
            }
        }
    }
}

/// 命令运行的程序：程序那个词（跳过前面的环境变量赋值和 `env`；带空格的路径加了引号的，是引号里的）
/// 去掉目录、`.exe` `.cmd` 这类后缀，小写，和定时任务、kuaid 认程序的规则一样
/// （[`crate::task::program_word`]、[`crate::task::program_name`]）。`npm run dev` 是 `npm`，
/// `C:\bin\claude.cmd` 是 `claude`，`CLAUDE_CONFIG_DIR=~/x claude` 是 `claude`。
pub fn program_of(command: &str) -> String {
    crate::task::program_word(command)
        .map(crate::task::program_name)
        .unwrap_or_default()
}

/// 接着 `program`（`claude` 这样）的会话 `id` 运行的命令：`command` 是平时启动它的命令，里面原来的
/// 「继续」参数先去掉（[`without_resume`]）。认不出的程序是 None。归档的「继续」、定时任务的「继续
/// 对话」、休眠的终端恢复都用它。
pub fn resume_command(program: &str, command: &str, id: &str) -> Option<String> {
    let command = without_resume(program, command.trim());
    let command = command.trim();
    match program {
        "claude" => Some(format!("{command} --resume {id}")),
        // `codex resume <会话号>` 紧跟程序那个词（前面的环境变量、带引号的路径不拆开），后面照带预设里
        // 的参数（`--no-alt-screen`）
        "codex" => {
            let end = crate::task::program_span(command).map_or(command.len(), |(_, end)| end);
            let (exe, rest) = command.split_at(end);
            Some(match rest.trim() {
                "" => format!("{exe} resume {id}"),
                rest => format!("{exe} resume {id} {rest}"),
            })
        }
        "opencode" => Some(format!("{command} --session {id}")),
        "agy" => Some(format!("{command} --conversation {id}")),
        _ => None,
    }
}

/// 去掉命令里原来的「继续」参数（`claude -c`、`codex resume --last`、`--session <会话号>` 这些）：继续时
/// 换成指名会话号的。别的参数、写法原样留着。
pub fn without_resume(program: &str, command: &str) -> String {
    let words = crate::task::word_spans(command);
    let Some((_, end)) = crate::task::program_span(command) else {
        return command.to_string();
    };
    let Some(at) = (words.iter()).position(|(_, word_end, _)| *word_end == end) else {
        return command.to_string();
    };
    // 不带值的、带一个值的（值写在后面一个词里，或者用等号连着）
    let (flags, valued): (&[&str], &[&str]) = match program {
        "claude" => (&["-c", "--continue", "--fork-session"], &["--session-id"]),
        "opencode" => (&["-c", "--continue", "--fork"], &["-s", "--session"]),
        "agy" => (&["-c", "--continue"], &["--conversation"]),
        _ => (&[], &[]),
    };
    let mut drop = vec![false; words.len()];
    let mut i = at + 1;
    // Codex 的子命令：`codex resume [会话号 | --last]`、`codex fork …`
    if program == "codex"
        && let Some((_, _, sub)) = words.get(i)
        && (sub == "resume" || sub == "fork")
    {
        drop[i] = true;
        i += 1;
        while let Some((_, _, word)) = words.get(i) {
            if word == "--last" || word == "--all" {
                drop[i] = true;
            } else if !word.starts_with('-') && crate::claude_code::valid_session(word) {
                drop[i] = true;
                break;
            } else if !word.starts_with('-') {
                break;
            }
            i += 1;
        }
    }
    while let Some((_, _, word)) = words.get(i) {
        let name = word.split_once('=').map_or(word.as_str(), |(name, _)| name);
        if flags.contains(&word.as_str()) {
            drop[i] = true;
        } else if program == "claude" && (name == "-r" || name == "--resume") {
            // 会话号可以不写
            drop[i] = true;
            if !word.contains('=')
                && let Some((_, _, next)) = words.get(i + 1)
                && !next.starts_with('-')
                && crate::claude_code::valid_session(next)
            {
                drop[i + 1] = true;
                i += 1;
            }
        } else if valued.contains(&name) {
            drop[i] = true;
            if !word.contains('=') && words.get(i + 1).is_some() {
                drop[i + 1] = true;
                i += 1;
            }
        }
        i += 1;
    }
    // 去掉一个词连同它前面的空白
    let mut out = String::new();
    let mut from = 0;
    for (index, (start, end, _)) in words.iter().enumerate() {
        if drop[index] {
            let before = index.checked_sub(1).map_or(*start, |prev| words[prev].1);
            out.push_str(&command[from..before]);
            from = *end;
        }
    }
    out.push_str(&command[from..]);
    out
}

/// 主机上现在的预设：没改过（`presets` 为 None）用内置的；内置预设以前的命令换成现在的。
pub fn resolved(store: &crate::store::Store) -> Vec<Preset> {
    let mut presets = store.presets.clone().unwrap_or_else(builtins);
    upgrade_builtins(&mut presets);
    presets
}

/// 存之前查一遍：名称、命令不能空着（菜单里成了没名字、点了只开 shell 的一项）。返回原因。
pub fn check(preset: &Preset) -> Result<(), &'static str> {
    if preset.name.trim().is_empty() {
        return Err(tr("名称不能为空"));
    }
    if preset.command.trim().is_empty() {
        return Err(tr("命令不能为空"));
    }
    Ok(())
}

/// 自己加的预设的 id 的开头。
pub const CUSTOM: &str = "custom-";

/// `list` 里还没用过的 `custom-N`。
pub fn free_id(list: &[Preset]) -> String {
    (1..)
        .map(|n| format!("{CUSTOM}{n}"))
        .find(|id| !list.iter().any(|preset| preset.id == *id))
        .unwrap_or_default()
}

/// 新加的预设的 id：`custom-` 加六个随机的字。不按序号起：各台主机各起各的，复制到别的主机时会和
/// 那边的撞上（复制过去的要留着原来的 id，快捷键、记住的模型两边都认）。
pub fn new_id(list: &[Preset]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64);
    let mut seed = (nanos ^ (u64::from(std::process::id()) << 32)) | 1;
    loop {
        // xorshift
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let mut rest = seed;
        let tail: String = (0..6)
            .map(|_| {
                let digit = DIGITS[(rest % 36) as usize] as char;
                rest /= 36;
                digit
            })
            .collect();
        let id = format!("{CUSTOM}{tail}");
        if !list.iter().any(|preset| preset.id == id) {
            return id;
        }
    }
}

/// 把 `incoming`（一台电脑旧设置里的预设）并进 `list`：名称和命令都一样的算同一个，不重复加；id 被
/// 别的预设占了的，自己加的换一个 id 加进来，内置的（两边各改了一样）留着 `list` 里的。
pub fn merge(list: &mut Vec<Preset>, incoming: &[Preset]) {
    for preset in incoming {
        if list
            .iter()
            .any(|have| have.name == preset.name && have.command == preset.command)
        {
            continue;
        }
        let mut preset = preset.clone();
        if list.iter().any(|have| have.id == preset.id) {
            if !preset.id.starts_with(CUSTOM) {
                continue;
            }
            preset.id = free_id(list);
        }
        list.push(preset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 继续命令_环境变量和带引号的路径不拆开_原来的继续参数换掉() {
        let id = "0199a2b3-c4d5";
        assert_eq!(
            resume_command("codex", "CODEX_HOME=~/.codex2 codex --no-alt-screen", id).unwrap(),
            format!("CODEX_HOME=~/.codex2 codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("codex", r#""C:\Program Files\codex.cmd" -m gpt"#, id).unwrap(),
            format!(r#""C:\Program Files\codex.cmd" resume {id} -m gpt"#)
        );
        // 预设里本来带着继续参数：换成这个会话号，不叠加
        assert_eq!(
            resume_command("codex", "codex resume --last --no-alt-screen", id).unwrap(),
            format!("codex resume {id} --no-alt-screen")
        );
        assert_eq!(
            resume_command("claude", "claude -c --model opus", id).unwrap(),
            format!("claude --model opus --resume {id}")
        );
        assert_eq!(
            resume_command("opencode", "opencode --session abc", id).unwrap(),
            format!("opencode --session {id}")
        );
    }

    fn preset(id: &str, name: &str, command: &str) -> Preset {
        Preset {
            id: id.into(),
            name: name.into(),
            command: command.into(),
            resume: String::new(),
            icon: String::new(),
            hue: None,
            shown: true,
            places: Vec::new(),
            background: false,
        }
    }

    #[test]
    fn 名称命令空着的预设不能存() {
        assert!(check(&preset("custom-1", "开发服务器", "npm run dev")).is_ok());
        assert!(check(&preset("custom-1", " ", "npm run dev")).is_err());
        assert!(check(&preset("custom-1", "开发服务器", "")).is_err());
    }

    #[test]
    fn 并进来的预设不重复_撞了_id_的换一个() {
        let mut list = vec![
            preset("claude", "Claude Code", "claude"),
            preset("custom-1", "开发服务器", "npm run dev"),
        ];
        merge(
            &mut list,
            &[
                // 一样的：不加
                preset("custom-3", "开发服务器", "npm run dev"),
                // 内置的两边改得不一样：留着原来的
                preset("claude", "Claude Code", "claude --verbose"),
                // 自己加的撞了 id：换一个
                preset("custom-1", "单元测试", "cargo test"),
                preset("custom-9", "格式化", "cargo fmt"),
            ],
        );
        let got: Vec<(&str, &str)> = list
            .iter()
            .map(|preset| (preset.id.as_str(), preset.command.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("claude", "claude"),
                ("custom-1", "npm run dev"),
                ("custom-2", "cargo test"),
                ("custom-9", "cargo fmt"),
            ]
        );
    }

    #[test]
    fn 存下的写法和原来设置里的一样() {
        let text = r#"{"id":"custom-1","name":"评审","command":"claude $sha","icon":"play","shown":false,"places":["commit"]}"#;
        let preset: Preset = serde_json::from_str(text).unwrap();
        assert_eq!(preset.places, vec![Place::Commit]);
        assert!(!preset.shown && !preset.background);
        assert_eq!(serde_json::to_string(&preset).unwrap(), text);
    }
}
