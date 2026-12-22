//! 定时任务可选的模型（`models.list`）：各台主机装的版本、登录的账号不一样，所以在
//! 主机上读。
//!
//! - Codex：读它自己记下的账号可用模型 `~/.codex/models_cache.json`（设了 `CODEX_HOME` 的在那里），
//!   `visibility` 是 `hide` 的不列，按 `priority` 排。
//! - OpenCode：运行 `opencode models`，一行一个 `提供方/模型`（约 4.5 秒）。
//! - Antigravity CLI：运行 `agy models`，先打一行 `Fetching available models...`，之后一行一个
//!   `名字<Tab>显示名`（约 7 秒）。
//! - Claude Code 没有列模型的命令，客户端列它内置的别名，不来问。
//! - Qwen Code：读它的设置 `~/.qwen/settings.json` 里配的各家模型（`modelProviders`）。
//! - 对话由插件做的程序（CodeBuddy Code、插件带来的）：问它的插件（`caps`）。
//!
//! 命令照定时任务的终端里那样运行（见 [`crate::launch_env`]）。读到的存 10 分钟，`refresh` 时重新读。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::program::{Models, Program};
use fr_core::task;
use fr_core::tasks::{ModelAsk, ModelInfo, ModelList};
use fr_core::tf;
use serde_json::Value;

use crate::launch_env::Env;

/// 读到的存多久
const KEPT: Duration = Duration::from_secs(600);
/// 运行 `models` 最多等多久（agy 要去服务器上取，本机 7 秒）
const WAIT: Duration = Duration::from_secs(45);

type Key = (Program, String);

static CACHE: Mutex<Option<HashMap<Key, (Instant, ModelList)>>> = Mutex::new(None);

/// 所选程序在这台主机上能用的模型（程序表的 [`Models`]）。`plugin`：问这家的插件能选什么
/// （[`crate::native::Native::caps`]），没有插件做的是 None。
pub fn list(
    ask: &ModelAsk,
    plugin: impl Fn(Program, &str, bool) -> Option<Result<fr_core::agent::Caps>>,
) -> Result<ModelList> {
    let prefix = task::program_prefix(&ask.command)
        .context(tr("预设命令为空"))?
        .to_string();
    let program = Program::with_args(&ask.command).context(tr("无法列出该程序的模型"))?;
    let source = (program.spec().term.args.as_ref()).map(|args| args.models);
    // 连哪个服务（命令里写的、主机的代理设置要它用自己的）不同，模型也不同：分开存
    let server = match task::server_args(&ask.command) {
        server if !server.is_empty() => server,
        _ => match program.spec().term.server.as_ref() {
            Some(own) if crate::proxy::opencode_standalone() => format!(" {}", own.standalone),
            _ => String::new(),
        },
    };
    let key = (program, format!("{prefix}{server}"));
    if !ask.refresh
        && let Some(list) = cached(&key)
    {
        return Ok(list);
    }
    let list = match source {
        Some(Models::CodexCache) => codex(&ask.command)?,
        Some(Models::OpenCode) => {
            let args = format!("models{server}");
            run_models(program, &ask.command, &args, parse_opencode)?
        }
        Some(Models::Agy) => run_models(program, &ask.command, "models", parse_agy)?,
        Some(Models::QwenSettings) => qwen(&ask.command)?,
        Some(Models::Plugin) => {
            let caps = plugin(program, &ask.command, ask.refresh)
                .with_context(|| tf!("{program} 不支持列出模型", program = program.name))??;
            ModelList {
                models: (caps.models.iter())
                    .map(|model| ModelInfo {
                        id: model.id.clone(),
                        name: match model.name == model.id {
                            true => String::new(),
                            false => model.name.clone(),
                        },
                    })
                    .collect(),
                fetched: now_secs(),
            }
        }
        Some(Models::ClaudeAliases) | None => {
            bail!(
                "{}",
                tf!("{program} 不支持列出模型", program = program.name)
            )
        }
    };
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache
        .get_or_insert_default()
        .insert(key, (Instant::now(), list.clone()));
    Ok(list)
}

fn cached(key: &Key) -> Option<ModelList> {
    let cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let (at, list) = cache.as_ref()?.get(key)?;
    (at.elapsed() < KEPT).then(|| list.clone())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Qwen Code 设置里配的模型。没配的（只用它默认的）是空的。
fn qwen(command: &str) -> Result<ModelList> {
    let env = Env::for_command(command);
    env.check()?;
    let path = env.home().join(".qwen").join("settings.json");
    let models = match std::fs::read_to_string(&path) {
        Ok(text) => {
            parse_qwen(&text).with_context(|| tf!("{path} 格式错误", path = path.display()))?
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display())),
    };
    Ok(ModelList {
        models,
        fetched: now_secs(),
    })
}

/// 设置里 `modelProviders` 各家的模型：`{"openai": [{"id": …, "name": …}], …}`。
fn parse_qwen(text: &str) -> Result<Vec<ModelInfo>> {
    let value: Value = serde_json::from_str(text)?;
    let mut models: Vec<ModelInfo> = Vec::new();
    let providers = value.get("modelProviders").and_then(Value::as_object);
    for model in (providers
        .into_iter()
        .flat_map(|providers| providers.values()))
    .filter_map(Value::as_array)
    .flatten()
    {
        let Some(id) = model.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() || models.iter().any(|one| one.id == id) {
            continue;
        }
        let name = model
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        models.push(ModelInfo {
            id: id.to_string(),
            name: name.trim().to_string(),
        });
    }
    Ok(models)
}

/// Codex 记下的模型。
fn codex(command: &str) -> Result<ModelList> {
    let env = Env::for_command(command);
    env.check()?;
    let path = env
        .dir("CODEX_HOME")?
        .unwrap_or_else(|| env.home().join(".codex"))
        .join("models_cache.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bail!(tr("未找到 Codex 的模型记录。请先在此主机上登录 Codex。"))
        }
        Err(err) => return Err(err).with_context(|| tf!("无法读取 {path}", path = path.display())),
    };
    let fetched = std::fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or_else(now_secs, |since| since.as_secs());
    let models =
        parse_codex(&text).with_context(|| tf!("{path} 格式错误", path = path.display()))?;
    if models.is_empty() {
        bail!(tr("未找到模型"));
    }
    Ok(ModelList { models, fetched })
}

fn parse_codex(text: &str) -> Result<Vec<ModelInfo>> {
    let value: Value = serde_json::from_str(text)?;
    let mut listed: Vec<(i64, ModelInfo)> = value
        .get("models")
        .and_then(Value::as_array)
        .context(tr("模型记录缺少有效的 models 字段"))?
        .iter()
        .filter(|model| model.get("visibility").and_then(Value::as_str) != Some("hide"))
        .filter_map(|model| {
            let id = model.get("slug").and_then(Value::as_str)?.trim();
            let name = model
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let priority = model
                .get("priority")
                .and_then(Value::as_i64)
                .unwrap_or(i64::MAX);
            (!id.is_empty()).then(|| {
                (
                    priority,
                    ModelInfo {
                        id: id.to_string(),
                        name: name.trim().to_string(),
                    },
                )
            })
        })
        .collect();
    listed.sort_by_key(|(priority, _)| *priority);
    Ok(listed.into_iter().map(|(_, model)| model).collect())
}

/// 运行 `<程序> <args>`（`models`），按 `parse` 读出模型。
fn run_models(
    program: Program,
    command: &str,
    args: &str,
    parse: fn(&str) -> Vec<ModelInfo>,
) -> Result<ModelList> {
    let asked = crate::programs::ask(program, command, args, WAIT);
    let program = task::program_word(command)
        .map(task::program_name)
        .unwrap_or_default();
    let out =
        asked.with_context(|| tf!("运行 {program} models 失败", program = program.as_str()))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let models = parse(&strip_ansi(&text));
    // 找不到命令：sh 是 127，cmd 是 9009
    if matches!(out.code, Some(127 | 9009)) {
        bail!(
            "{}",
            tf!("未找到 {program} 命令", program = program.as_str())
        );
    }
    if models.is_empty() {
        match out.stderr.is_empty() {
            true => bail!(tr("未找到模型")),
            false => bail!(
                "{}",
                tf!(
                    "运行 {program} models 失败：{err}",
                    program = program.as_str(),
                    err = out.stderr.as_str()
                )
            ),
        }
    }
    Ok(ModelList {
        models,
        fetched: now_secs(),
    })
}

/// 像模型名的一个词：没有空白，只有字母、数字和几个符号。
fn model_like(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || "-_./:@+#[]".contains(c))
}

/// `opencode models`：一行一个 `提供方/模型`，别的行（提示、警告）不要。
fn parse_opencode(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .map(str::trim)
        .filter(|line| model_like(line) && line.contains('/'))
        .map(|line| ModelInfo {
            id: line.to_string(),
            name: String::new(),
        })
        .collect()
}

/// `agy models`：一行一个 `名字<Tab>显示名`，`Fetching available models...` 这种不要。
fn parse_agy(text: &str) -> Vec<ModelInfo> {
    text.lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t').unwrap_or((line, ""));
            let id = id.trim();
            model_like(id).then(|| ModelInfo {
                id: id.to_string(),
                name: name.trim().to_string(),
            })
        })
        .collect()
}

/// 去掉颜色这类控制序列（`ESC [ … 字母`、`ESC ] … BEL`）。
pub(crate) fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if c != '\r' {
                out.push(c);
            }
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(models: &[ModelInfo]) -> Vec<&str> {
        models.iter().map(|model| model.id.as_str()).collect()
    }

    #[test]
    fn qwen_列设置里配的各家模型() {
        let text = r#"{"modelProviders":{
            "openai":[{"id":"acme-coder","name":"[Plan] acme-coder","envKey":"K"},{"id":"acme-max"}],
            "anthropic":[{"id":"acme-coder"},{"name":"没有编号的"}]},
            "model":{"name":"acme-coder"}}"#;
        let models = parse_qwen(text).unwrap();
        assert_eq!(ids(&models), ["acme-coder", "acme-max"]);
        assert_eq!(models[0].name, "[Plan] acme-coder");
        // 没配各家模型的：空的
        assert!(
            parse_qwen(r#"{"model":{"name":"coder-model"}}"#)
                .unwrap()
                .is_empty()
        );
        assert!(parse_qwen("not json").is_err());
    }

    #[test]
    fn codex_不列藏起来的_按它排的先后() {
        let text = r#"{"fetched_at":"2026-11-30T09:11:44Z","models":[
            {"slug":"gpt-6.2-astra","display_name":"GPT-6.2-Astra","visibility":"list","priority":2},
            {"slug":"gpt-reserve","display_name":"GPT-Reserve","visibility":"hide","priority":4},
            {"slug":"gpt-6.2-sol","display_name":"GPT-6.2-Sol","visibility":"list","priority":1},
            {"slug":"no-priority","visibility":"list"}]}"#;
        let models = parse_codex(text).unwrap();
        assert_eq!(
            ids(&models),
            ["gpt-6.2-sol", "gpt-6.2-astra", "no-priority"]
        );
        assert_eq!(models[0].name, "GPT-6.2-Sol");
        assert!(parse_codex("[]").is_err());
    }

    #[test]
    fn opencode_一行一个() {
        let text = "\u{1b}[33mwarning: config\u{1b}[0m\nopencode/big-pickle\r\nopenai/gpt-6.2-sol\n\nnot a model line\n";
        assert_eq!(
            ids(&parse_opencode(&strip_ansi(text))),
            ["opencode/big-pickle", "openai/gpt-6.2-sol"]
        );
    }

    #[test]
    fn antigravity_名字和显示名() {
        let text = "Fetching available models...\ngemini-4-hydrogen-xhigh\tGemini 4 Hydrogen (XHigh)\ngemini-4-hydrogen-low\tGemini 4 Hydrogen (Low)\n";
        let models = parse_agy(text);
        assert_eq!(
            ids(&models),
            ["gemini-4-hydrogen-xhigh", "gemini-4-hydrogen-low"]
        );
        assert_eq!(models[1].name, "Gemini 4 Hydrogen (Low)");
    }

    #[test]
    fn 去掉控制序列() {
        assert_eq!(
            strip_ansi("\u{1b}]0;title\u{7}a\u{1b}[1;32mb\u{1b}[0m"),
            "ab"
        );
    }
}
