//! 运行环境：把程序放进容器这样的地方运行（插件清单里的 `[[runner]]`）。
//!
//! 选在预设、新建会话、定时任务里（[`Picked`]），跟着会话登记、归档、任务的运行记录走：恢复、「继续」时照它再
//! 包一次。包的是程序和参数，不是一行 shell：命令要拆得开（[`parts`]）。

use serde::{Deserialize, Serialize};

use crate::form::{self, Field, Values};
use crate::i18n::tr;
use crate::task::{PROGRAM_ENV, is_env_name};
use crate::tf;

/// 列出能用的运行环境（[`Kinds`]）。
pub const KINDS: &str = "runner.kinds";

/// 选了哪一种、填了什么。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picked {
    /// 哪一种：「插件/编号」；空的是说明了不用（预设里选了的也不用）
    #[serde(default)]
    pub runner: String,
    /// 填的（清单里的 `[[runner.field]]`）
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub values: Values,
    /// 包好以后插件给的一句（`node:22-bookworm`），写在小牌、详情里；还没包过的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl Picked {
    /// 说明了不用。
    pub fn none() -> Picked {
        Picked::default()
    }

    /// 插件、清单里的编号。
    pub fn split(&self) -> (&str, &str) {
        self.runner.split_once('/').unwrap_or((&self.runner, ""))
    }

    pub fn plugin(&self) -> &str {
        self.split().0
    }

    /// 给人看的一句：包过的写插件给的，没包过的写编号。
    pub fn shown(&self) -> &str {
        match self.label.is_empty() {
            true => &self.runner,
            false => &self.label,
        }
    }
}

/// 用哪一种：`own` 是这一次说的（空的编号是不用），没说的照预设的 `preset`。
pub fn chosen(own: Option<&Picked>, preset: Option<&Picked>) -> Option<Picked> {
    (own.or(preset))
        .filter(|picked| !picked.runner.is_empty())
        .cloned()
}

/// 一种运行环境。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kind {
    /// 「插件/编号」
    pub key: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
}

/// [`KINDS`] 回的。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kinds {
    #[serde(default)]
    pub runners: Vec<Kind>,
}

impl Kinds {
    pub fn get(&self, key: &str) -> Option<&Kind> {
        self.runners.iter().find(|kind| kind.key == key)
    }

    /// 一句话：「Docker 容器 · 镜像 node:22」。
    pub fn text(&self, picked: &Picked) -> String {
        let Some(kind) = self.get(&picked.runner) else {
            return picked.runner.clone();
        };
        let filled: Vec<String> = (kind.fields.iter())
            .filter(|field| picked.values.contains_key(&field.id))
            .map(|field| {
                let value = form::value_text(field, picked.values.get(&field.id));
                format!("{} {value}", field.shown())
            })
            .collect();
        match filled.is_empty() {
            true => kind.name.clone(),
            false => format!("{} · {}", kind.name, filled.join(tr("、"))),
        }
    }
}

/// 命令拆成的变量、程序和参数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    pub env: Vec<(String, String)>,
    pub argv: Vec<String>,
}

/// 把命令 `command` 拆成变量、程序、参数，`~`、`$HOME` 换成 `home`。拆不开的说为什么：要 shell 才懂的（管道、
/// 重定向、命令替换、别的变量、几条命令）放不进运行环境。
pub fn parts(command: &str, home: &str, windows: bool) -> Result<Parts, String> {
    let mut words = words(command.trim(), home, windows)
        .ok_or_else(|| {
            tf!(
                "运行环境中只能运行单条命令，不能包含管道、重定向或变量：{command}",
                command = command.trim()
            )
        })?
        .into_iter()
        .peekable();
    let mut env: Vec<(String, String)> = Vec::new();
    while let Some(word) = words.peek() {
        let assigned = (word.assign).map(|at| (&word.text[..at], &word.text[at + 1..]));
        match assigned {
            Some((name, value)) => {
                if name != PROGRAM_ENV {
                    env.retain(|(have, _)| have != name);
                    env.push((name.to_string(), value.to_string()));
                }
            }
            None if word.text == "env" => {}
            None => break,
        }
        words.next();
    }
    let argv: Vec<String> = words.map(|word| word.text).collect();
    match argv.first().is_none_or(|program| program.is_empty()) {
        true => Err(tr("未写明要运行的程序").to_string()),
        false => Ok(Parts { env, argv }),
    }
}

struct Word {
    text: String,
    /// `名字=值` 的等号在哪；不是的是 None
    assign: Option<usize>,
}

/// 照 shell 的读法分词。有一处要 shell 才懂的就是 None。
fn words(line: &str, home: &str, windows: bool) -> Option<Vec<Word>> {
    let mut out = Vec::new();
    let mut rest = line.chars().peekable();
    loop {
        while rest.next_if(|c| matches!(c, ' ' | '\t')).is_some() {}
        if rest.peek().is_none() {
            return Some(out);
        }
        let mut text = String::new();
        let mut assign = None;
        // 引号外面、词的开头（或 `名字=` 后面）的 `~` 才展开
        let mut opening = true;
        while let Some(&c) = rest.peek() {
            if matches!(c, ' ' | '\t') {
                break;
            }
            rest.next();
            let first = std::mem::replace(&mut opening, false);
            match c {
                '\'' => loop {
                    match rest.next()? {
                        '\'' => break,
                        c => text.push(c),
                    }
                },
                '"' => loop {
                    match rest.next()? {
                        '"' => break,
                        '`' => return None,
                        '\\' if rest.peek().is_none_or(|c| "\"\\$`\n".contains(*c)) => {
                            // Windows 上只是个反斜杠；引号前面的各种 shell 读法不一样
                            if !windows || rest.peek() == Some(&'"') {
                                return None;
                            }
                            text.push('\\');
                        }
                        '$' => dollar(&mut rest, &mut text, home)?,
                        c => text.push(c),
                    }
                },
                '$' => dollar(&mut rest, &mut text, home)?,
                '~' if first => {
                    if !rest.peek().is_none_or(|c| " \t/\\".contains(*c)) {
                        return None;
                    }
                    text.push_str(home);
                }
                '\\' if !windows => return None,
                '#' if first && text.is_empty() => return None,
                '=' if assign.is_none() && is_env_name(&text) => {
                    assign = Some(text.len());
                    text.push('=');
                    opening = true;
                }
                c if "|&;<>()`{}*?\n\r".contains(c) => return None,
                c => text.push(c),
            }
        }
        out.push(Word { text, assign });
    }
}

/// `$` 后面：`$HOME` 换成主目录，后面不是名字的就是个 `$`，别的不知道是什么。
fn dollar(
    rest: &mut std::iter::Peekable<std::str::Chars>,
    text: &mut String,
    home: &str,
) -> Option<()> {
    let mut name = String::new();
    while let Some(c) = rest.next_if(|c| c.is_ascii_alphanumeric() || *c == '_') {
        name.push(c);
    }
    match (name.as_str(), rest.peek()) {
        ("HOME", _) => text.push_str(home),
        ("", None) => text.push('$'),
        ("", Some(c)) if !"({['\"$?!#*@-".contains(*c) => text.push('$'),
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(command: &str) -> Option<(Vec<(String, String)>, Vec<String>)> {
        let parts = parts(command, "/home/me", false).ok()?;
        Some((parts.env, parts.argv))
    }

    fn list(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn 命令拆成变量_程序_参数() {
        let set = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            split("claude --model opus[1m]"),
            Some((vec![], list(&["claude", "--model", "opus[1m]"])))
        );
        assert_eq!(
            split(r#"env CLAUDE_CONFIG_DIR=~/.claude-two A="$HOME/a b" claude --x="a b" '$X * y'"#),
            Some((
                vec![
                    set("CLAUDE_CONFIG_DIR", "/home/me/.claude-two"),
                    set("A", "/home/me/a b")
                ],
                list(&["claude", "--x=a b", "$X * y"])
            ))
        );
        // 指定程序的那一个只是给 Kuai 认的
        assert_eq!(
            split("KUAI_PROGRAM=claude ~/bin/work --dir=~/x 'it''s' 5$"),
            Some((
                vec![],
                list(&["/home/me/bin/work", "--dir=~/x", "its", "5$"])
            ))
        );
        // 第二个等号、后面的 `名字=值` 是参数
        assert_eq!(
            split("A=b=c x B=1"),
            Some((vec![set("A", "b=c")], list(&["x", "B=1"])))
        );
    }

    #[test]
    fn 要_shell_才懂的拆不开() {
        for command in [
            "npm ci && npm test",
            "npm test | tee log",
            "npm test > log",
            "npm test 2>&1",
            "npm test &",
            "a; b",
            "a\nb",
            "echo $(date)",
            "echo \"$(date)\"",
            "echo `date`",
            "echo \"`date`\"",
            "echo $USER",
            "echo ${HOME}",
            "echo \"$USER\"",
            "echo $$",
            "echo $'a'",
            "ls *.rs",
            "ls a?",
            "(a)",
            "{ a; }",
            "~me/bin/x",
            r"a\ b",
            r#"echo "a\"b""#,
            "echo 'a",
            "echo \"a",
            "npm test # 注释",
            "A=1",
            "env",
            "''",
            "",
        ] {
            assert_eq!(split(command), None, "{command}");
        }
    }

    #[test]
    fn windows_的路径不当转义() {
        let parts = |command: &str| parts(command, r"C:\Users\me", true).map(|parts| parts.argv);
        assert_eq!(
            parts(r#""C:\Program Files\a\x.cmd" ~\work C:\b\"#).unwrap(),
            list(&[r"C:\Program Files\a\x.cmd", r"C:\Users\me\work", r"C:\b\"])
        );
        // 引号前面的反斜杠：各种 shell 读法不一样
        assert!(parts(r#"x "C:\a\" b"#).is_err());
    }

    #[test]
    fn 这一次说的盖过预设的_空的是不用() {
        let one = Picked {
            runner: "box/one".into(),
            ..Picked::default()
        };
        let two = Picked {
            runner: "box/two".into(),
            ..Picked::default()
        };
        assert_eq!(chosen(None, Some(&one)), Some(one.clone()));
        assert_eq!(chosen(Some(&two), Some(&one)), Some(two));
        assert_eq!(chosen(Some(&Picked::none()), Some(&one)), None);
        assert_eq!(chosen(None, None), None);
        assert_eq!(one.split(), ("box", "one"));
    }
}
