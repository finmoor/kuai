//! 新建会话（照电脑版的新建页 `fr-app/src/session_new.rs`）：开成对话还是终端、程序（主机上的预设）、
//! 模型、思考深度、仓库或目录、第一句话。按主机记住上次选的，各预设记各自的模型和思考深度。
//!
//! - 对话：运行 Claude Code、Codex、OpenCode、Antigravity CLI 的预设才能开（kuaid 直接驱动）；模型、
//!   思考深度、模式列程序报的（`chat.caps`）。
//! - 终端：照预设开，命令照定时任务的拼法（[`task::compose`]）带上模型、思考深度；写了第一句话的由
//!   kuaid 在程序起来后输入。不选预设是只开 shell。
//! - 不选仓库：请主机建一个临时目录。会话的名字（键）取这个目录里没用过的最小序号，终端和对话一起排。
//!
//! 要问主机的都会等一会儿，在 Kotlin 的 IO 线程上调。

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use fr_channel::TermItem;
use fr_core::agent::{self, Agent};
use fr_core::i18n::tr;
use fr_core::preset::{self, Preset};
use fr_core::protocol::{SessionStart, TermLaunch, TermOpen};
use fr_core::quota;
use fr_core::session_name::split_key;
use fr_core::task::{self, ArgStyle, Confirm, EFFORTS};
use fr_core::tasks::{ModelAsk, SessionDirAsk};
use futures::StreamExt as _;
use serde::{Deserialize, Serialize};

use crate::app::{Core, CoreError};
use crate::board::{Tool, tool_named};
use crate::ssh::runtime;

/// 记住上次选的（各主机）
const FORMS_FILE: &str = "forms.json";
/// 开好以后等会话出现在列表里，最多这么久
const LISTED: Duration = Duration::from_secs(5);

/// 新建页的选项和上次选的。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewForm {
    /// 主机上的预设，按排的先后（隐藏了的不列）
    pub presets: Vec<PresetView>,
    pub repos: Vec<RepoView>,
    /// 主机上的工作区（筛仓库用）
    pub workspaces: Vec<String>,
    /// 上次开成对话（没开过是对话）
    pub chat: bool,
    /// 上次选的预设；空着是只开 shell
    pub preset: String,
    /// 上次选的仓库或目录；空着是不选仓库
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PresetView {
    pub id: String,
    pub name: String,
    pub tool: Tool,
    /// 能开成对话
    pub chat: bool,
    /// 开成终端时能选模型、思考深度
    pub term_model: bool,
    /// 上次开对话、终端时选的（空的是默认）
    pub chat_pick: Pick,
    pub term_pick: Pick,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Pick {
    pub model: String,
    pub effort: String,
    /// 权限模式（只有对话有）
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[uniffi(default = "")]
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RepoView {
    pub path: String,
    pub name: String,
    /// 在哪个工作区里（在几个里的写第一个）；空的是未加入
    pub workspace: String,
}

/// 能选的模型。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelChoices {
    pub models: Vec<ModelView>,
    /// 模型选「默认」时能选的思考深度
    pub efforts: Vec<String>,
    /// 能选的权限模式（开对话、程序能切的有两种以上时）；`mode`：没选时用的
    pub modes: Vec<crate::chat::ModeView>,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ModelView {
    /// 交给程序的名字
    pub id: String,
    pub name: String,
    pub detail: String,
    /// 能选的思考深度，第一项空的是默认；空着是不能选
    pub efforts: Vec<String>,
    /// 程序默认用它
    pub default: bool,
}

/// 程序的订阅额度（电脑版左栏底部那一份）。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaView {
    pub windows: Vec<QuotaWindow>,
    /// 最早的一档什么时候重置（1970 年以来的秒数）；不知道是 0
    pub resets: u64,
    /// 最近一次没读到的原因；上面是之前读到的
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QuotaWindow {
    /// 「5 小时」「本周」
    pub label: String,
    /// 用了百分之多少
    pub used: u8,
}

/// 「开始」。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewRequest {
    pub chat: bool,
    /// 预设；空着是只开 shell（只能开终端）
    pub preset: String,
    pub model: String,
    pub effort: String,
    /// 权限模式（对话）；空着是 `ModelChoices::mode`
    #[uniffi(default = "")]
    pub mode: String,
    /// 仓库或目录；空着是不选仓库
    pub dir: String,
    /// 第一句话（可以空）
    pub text: String,
}

/// 一台主机上记着的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HostForm {
    #[serde(default = "yes")]
    chat: bool,
    #[serde(default)]
    preset: String,
    #[serde(default)]
    dir: String,
    #[serde(default)]
    chat_picks: BTreeMap<String, Pick>,
    #[serde(default)]
    term_picks: BTreeMap<String, Pick>,
}

fn yes() -> bool {
    true
}

fn load_forms(dir: &Path) -> HashMap<String, HostForm> {
    std::fs::read(dir.join(FORMS_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_forms(dir: &Path, forms: &HashMap<String, HostForm>) {
    if let Ok(bytes) = serde_json::to_vec_pretty(forms)
        && let Err(err) = std::fs::write(dir.join(FORMS_FILE), bytes)
    {
        log::warn!("新建会话：存不下上次选的：{err}");
    }
}

/// 新建页列哪些预设：显示着的，右键菜单里在后台跑的不算。
fn listed(presets: Vec<Preset>) -> Vec<Preset> {
    presets
        .into_iter()
        .filter(|preset| preset.shown && !preset.background)
        .collect()
}

/// 预设能开成哪家的对话会话。
fn agent_of(preset: &Preset) -> Option<Agent> {
    preset.chat_agent()
}

/// 开成终端时能不能指定模型、思考深度：Claude Code、Codex、Antigravity CLI 有参数；OpenCode 的交互
/// 界面没有模型参数（同电脑版）。
fn term_takes_model(style: Option<ArgStyle>) -> bool {
    matches!(
        style,
        Some(ArgStyle::Claude | ArgStyle::Codex | ArgStyle::Antigravity)
    )
}

/// 终端能选的思考深度：模型名里已经带着档位的（Antigravity CLI）不另选。
fn term_efforts(style: ArgStyle, model: &str) -> Vec<String> {
    match style.effort_in_model(model) {
        Some(_) => Vec::new(),
        None => std::iter::once("")
            .chain(EFFORTS)
            .map(str::to_string)
            .collect(),
    }
}

/// 这个目录里没用过的最小序号（`keys`：主机上现有的会话的名字）。
/// 开一个终端，拿到编号就放下流：会话留着，界面另外接上。
pub(crate) async fn open_term(
    conn: &fr_channel::Connection,
    open: &TermOpen,
) -> anyhow::Result<String> {
    let mut stream = conn.term_open(open);
    while let Some(item) = stream.next().await {
        if let TermItem::Opened { term, .. } = item? {
            return Ok(term);
        }
    }
    anyhow::bail!(tr("会话启动失败").to_string())
}

/// `dir` 里下一个空着的序号（Windows 路径不分大小写、两种斜杠一样）。
pub(crate) fn next_number(keys: &[String], dir: &str) -> u32 {
    let windows = dir.as_bytes().get(1) == Some(&b':');
    let same = |a: &str, b: &str| {
        let norm = |path: &str| {
            let path = path.replace('\\', "/");
            let path = path.trim_end_matches('/').to_string();
            match windows {
                true => path.to_lowercase(),
                false => path,
            }
        };
        norm(a) == norm(b)
    };
    free_number(keys, dir, same)
}

fn free_number(keys: &[String], dir: &str, same: impl Fn(&str, &str) -> bool) -> u32 {
    let used: Vec<u32> = keys
        .iter()
        .map(|key| split_key(key))
        .filter(|(path, _)| same(path, dir))
        .map(|(_, number)| number)
        .collect();
    (1..).find(|n| !used.contains(n)).unwrap_or(1)
}

/// 程序报的一个模型。
pub(crate) fn model_view(model: &agent::Model) -> ModelView {
    ModelView {
        id: model.id.clone(),
        name: model.label().to_string(),
        detail: model.detail.clone(),
        efforts: agent::effort_levels(model),
        default: model.default,
    }
}

/// 思考深度写成字（空的是默认）。
#[uniffi::export]
pub fn effort_name(level: String) -> String {
    fr_core::task_text::effort_label(&level)
}

#[uniffi::export]
impl Core {
    /// 新建页要的：预设、仓库、上次选的。主机还没连上过（不知道预设）是 None。
    pub fn new_form(&self, host: String) -> Option<NewForm> {
        let form = load_forms(&self.inner.dir)
            .remove(&host)
            .unwrap_or_else(|| HostForm {
                chat: true,
                ..HostForm::default()
            });
        self.inner.read_board(&host, |board| {
            let store = board.store();
            let presets = listed(preset::resolved(store));
            let views: Vec<PresetView> = presets
                .iter()
                .map(|preset| {
                    let style = ArgStyle::detect(&preset.command);
                    PresetView {
                        id: preset.id.clone(),
                        name: preset.name.clone(),
                        tool: tool_named(&preset::program_of(&preset.command))
                            .unwrap_or(Tool::Command),
                        chat: agent_of(preset).is_some(),
                        term_model: term_takes_model(style),
                        chat_pick: form.chat_picks.get(&preset.id).cloned().unwrap_or_default(),
                        term_pick: form.term_picks.get(&preset.id).cloned().unwrap_or_default(),
                    }
                })
                .collect();
            // 记着的预设删了：对话换成第一个能开对话的，终端换成只开 shell
            let preset = match views.iter().any(|view| view.id == form.preset) {
                true => form.preset.clone(),
                false if form.chat => views
                    .iter()
                    .find(|view| view.chat)
                    .map(|view| view.id.clone())
                    .unwrap_or_default(),
                false => String::new(),
            };
            let repos = board.repo_views();
            // 记着的目录：仓库还在，或者是别的目录（主机上可能还在，开的时候再说）
            let dir = match form.dir.is_empty() || fr_core::protocol::is_session_dir(&form.dir) {
                true => String::new(),
                false => form.dir.clone(),
            };
            NewForm {
                presets: views,
                workspaces: store.workspaces.iter().map(|ws| ws.name.clone()).collect(),
                repos,
                chat: form.chat,
                preset,
                dir,
            }
        })
    }

    /// 预设能选的模型：开对话列程序报的，开终端列主机上读到的（Claude Code 是内置的别名）。
    pub fn models(
        &self,
        host: String,
        preset: String,
        chat: bool,
    ) -> Result<ModelChoices, CoreError> {
        let (conn, preset) = self.target(&host, &preset)?;
        let preset = preset.ok_or_else(|| failed(tr("未选择程序")))?;
        let style = ArgStyle::detect(&preset.command);
        if chat {
            let agent = agent_of(&preset).ok_or_else(|| failed(tr("此程序只能在终端中运行")))?;
            let ask = agent::CapsAsk {
                agent,
                command: preset.chat_command(),
                refresh: false,
            };
            let caps = runtime().block_on(conn.agent_caps(&ask))?;
            let models: Vec<ModelView> = caps.models.iter().map(model_view).collect();
            let efforts = models
                .iter()
                .find(|model| model.default)
                .or(models.first())
                .map(|model| model.efforts.clone())
                .unwrap_or_default();
            let modes: Vec<_> = (fr_core::agent_view::MODES.iter())
                .filter(|mode| caps.modes.iter().any(|m| m.id == mode.id))
                .map(|mode| crate::chat::mode_view(agent, mode.id))
                .collect();
            let (modes, mode) = match modes.len() > 1 {
                true => (modes, agent::open_mode(agent, &caps.modes).to_string()),
                false => (Vec::new(), String::new()),
            };
            return Ok(ModelChoices {
                models,
                efforts,
                modes,
                mode,
            });
        }
        let Some(style) = style.filter(|style| term_takes_model(Some(*style))) else {
            return Ok(ModelChoices {
                models: Vec::new(),
                efforts: Vec::new(),
                modes: Vec::new(),
                mode: String::new(),
            });
        };
        let efforts = term_efforts(style, "");
        if !style.lists_models() {
            let models = fr_core::task_text::claude_aliases()
                .iter()
                .map(|(id, name, group)| ModelView {
                    id: id.to_string(),
                    name: name.to_string(),
                    detail: group.to_string(),
                    efforts: term_efforts(style, id),
                    default: false,
                })
                .collect();
            return Ok(ModelChoices {
                models,
                efforts,
                modes: Vec::new(),
                mode: String::new(),
            });
        }
        let ask = ModelAsk {
            style,
            command: preset.command.clone(),
            refresh: false,
        };
        let list = runtime().block_on(conn.task_models(&ask))?;
        let models = list
            .models
            .iter()
            .map(|model| ModelView {
                id: model.id.clone(),
                name: match model.name.is_empty() {
                    true => model.id.clone(),
                    false => model.name.clone(),
                },
                detail: String::new(),
                efforts: term_efforts(style, &model.id),
                default: false,
            })
            .collect();
        Ok(ModelChoices {
            models,
            efforts,
            modes: Vec::new(),
            mode: String::new(),
        })
    }

    /// 预设运行的程序的订阅额度；查不了额度的程序（OpenCode、别的命令）是 None。
    pub fn quota(&self, host: String, preset: String) -> Result<Option<QuotaView>, CoreError> {
        let (conn, chosen) = self.target(&host, &preset)?;
        let Some(chosen) = chosen else {
            return Ok(None);
        };
        if quota::Program::of(&preset::program_of(&chosen.command)).is_none() {
            return Ok(None);
        }
        let presets = self
            .inner
            .read_board(&host, |board| preset::resolved(board.store()))
            .unwrap_or_default();
        let ask = quota::QuotaAsk {
            sources: quota::sources(&presets),
            refresh: false,
        };
        let got = runtime().block_on(conn.agent_quota(&ask))?;
        let Some(account) = got
            .accounts
            .iter()
            .find(|account| account.name == chosen.name || account.also.contains(&chosen.name))
        else {
            return Ok(None);
        };
        Ok(Some(QuotaView {
            windows: account
                .windows
                .iter()
                .map(|window| QuotaWindow {
                    label: quota::window_label(window),
                    used: window.used,
                })
                .collect(),
            resets: account
                .windows
                .iter()
                .filter_map(|window| window.resets)
                .min()
                .unwrap_or(0),
            error: account.error.clone(),
        }))
    }

    /// 开始：开好会话、等它出现在列表里，返回它的编号。记住这次选的。
    pub fn start_session(&self, host: String, request: NewRequest) -> Result<String, CoreError> {
        let (conn, preset) = self.target(&host, &request.preset)?;
        let agent = preset.as_ref().and_then(agent_of);
        let chat = request.chat && agent.is_some();
        let command = preset
            .as_ref()
            .map(|preset| preset.command.trim().to_string())
            .unwrap_or_default();
        let text = request.text.trim().to_string();
        // 序号终端和对话一起排：`term.list` 只有终端，对话会话照列表里的算（同电脑版）
        let listed = self
            .inner
            .read_board(&host, |board| board.keys())
            .unwrap_or_default();
        let opened: anyhow::Result<String> = runtime().block_on(async {
            // 不选仓库：请主机建一个临时目录（照主机报的写，Windows 上也是正斜杠）
            let dir = match request.dir.is_empty() {
                true => {
                    let ask = SessionDirAsk {
                        command: command.clone(),
                    };
                    conn.session_dir(&ask).await?.path.replace('\\', "/")
                }
                false => request.dir.clone(),
            };
            let mut keys: Vec<String> = conn
                .term_list()
                .await?
                .into_iter()
                .map(|info| info.key)
                .collect();
            keys.extend(listed);
            let key = task::term_key(&dir, next_number(&keys, &dir));
            if let (true, Some(agent)) = (chat, agent) {
                let open = agent::Open {
                    agent,
                    command: preset
                        .as_ref()
                        .map(Preset::chat_command)
                        .unwrap_or_default(),
                    key,
                    cwd: dir,
                    model: request.model.clone(),
                    effort: request.effort.clone(),
                    mode: request.mode.clone(),
                    text: text.clone(),
                    ..agent::Open::default()
                };
                return Ok(conn.agent_open(&open).await?.id);
            }
            let style = ArgStyle::detect(&command);
            let (model, effort) = match term_takes_model(style) {
                true => {
                    let in_model = style.and_then(|style| style.effort_in_model(&request.model));
                    (
                        request.model.as_str(),
                        match in_model {
                            Some(_) => "",
                            None => request.effort.as_str(),
                        },
                    )
                }
                false => ("", ""),
            };
            let launch = preset.as_ref().map(|preset| TermLaunch {
                launch: task::compose(&preset.command, style, model, effort, Confirm::default()),
                prompt: text.clone(),
                // 命令里的仓库变量由 kuaid 照仓库换掉（电脑上开终端也是）
                repo_vars: fr_core::preset::repo_vars_in(&preset.command),
            });
            let start = preset
                .as_ref()
                .zip(launch.as_ref())
                .map(|(preset, launch)| SessionStart {
                    command: launch.launch.command.clone(),
                    ..SessionStart::of(preset)
                });
            let (cols, rows) = crate::term::last_view();
            let open = TermOpen {
                key,
                cwd: dir,
                cols,
                rows,
                launch,
                start,
                ..TermOpen::default()
            };
            open_term(&conn, &open).await
        });
        let id = opened?;
        log::info!(
            "新建会话：开了 {id}（{}）",
            if chat { "对话" } else { "终端" }
        );
        self.remember(&host, &request, chat);
        // 等它出现在列表里：会话页的标题、图标照列表里的
        let until = Instant::now() + LISTED;
        while Instant::now() < until {
            let listed = self
                .inner
                .read_board(&host, |board| board.info(&id).is_some())
                .unwrap_or(true);
            if listed {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(id)
    }
}

impl Core {
    /// 这台的连接和选的预设（只开 shell 是 None）。
    fn target(
        &self,
        host: &str,
        preset: &str,
    ) -> Result<(std::sync::Arc<fr_channel::Connection>, Option<Preset>), CoreError> {
        let conn = self
            .inner
            .conn_of(host)
            .ok_or_else(|| failed(tr("主机未连接")))?;
        if preset.is_empty() {
            return Ok((conn, None));
        }
        let found = self
            .inner
            .read_board(host, |board| {
                preset::resolved(board.store())
                    .into_iter()
                    .find(|p| p.id == preset)
            })
            .flatten()
            .ok_or_else(|| failed(tr("未找到预设")))?;
        Ok((conn, Some(found)))
    }

    /// 记住这次选的：开成什么、预设、仓库，这个预设的模型、思考深度、模式。
    fn remember(&self, host: &str, request: &NewRequest, chat: bool) {
        let mut forms = load_forms(&self.inner.dir);
        let form = forms.entry(host.to_string()).or_insert_with(|| HostForm {
            chat: true,
            ..HostForm::default()
        });
        form.chat = request.chat;
        form.preset = request.preset.clone();
        form.dir = request.dir.clone();
        if !request.preset.is_empty() {
            let pick = Pick {
                model: request.model.clone(),
                effort: request.effort.clone(),
                mode: match chat {
                    true => request.mode.clone(),
                    false => String::new(),
                },
            };
            let picks = match chat {
                true => &mut form.chat_picks,
                false => &mut form.term_picks,
            };
            match pick == Pick::default() {
                true => drop(picks.remove(&request.preset)),
                false => drop(picks.insert(request.preset.clone(), pick)),
            }
        }
        save_forms(&self.inner.dir, &forms);
    }
}

fn failed(reason: &str) -> CoreError {
    CoreError::Failed {
        reason: reason.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 序号取没用过的最小的() {
        let keys = vec![
            "/w/a".to_string(),
            format!("/w/a{}3", task::TERM_KEY_SEPARATOR),
            "/w/b".to_string(),
        ];
        let same = |a: &str, b: &str| a == b;
        assert_eq!(free_number(&keys, "/w/a", same), 2);
        assert_eq!(free_number(&keys, "/w/c", same), 1);
    }

    #[test]
    fn 终端的思考深度() {
        assert_eq!(term_efforts(ArgStyle::Codex, "gpt-6.2-sol")[0], "");
        assert!(term_efforts(ArgStyle::Antigravity, "gemini-4-hydrogen-high").is_empty());
        assert!(term_takes_model(Some(ArgStyle::Claude)));
        assert!(!term_takes_model(Some(ArgStyle::OpenCode)));
        assert!(!term_takes_model(None));
    }

    #[test]
    fn 记着的东西读得回来() {
        let dir = std::env::temp_dir().join(format!("fr-mobile-forms-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut forms = HashMap::new();
        let mut form = HostForm {
            chat: false,
            preset: "codex".into(),
            ..HostForm::default()
        };
        form.term_picks.insert(
            "codex".into(),
            Pick {
                model: "gpt-6.2-sol".into(),
                effort: "high".into(),
                ..Pick::default()
            },
        );
        forms.insert("h".to_string(), form);
        save_forms(&dir, &forms);
        let back = load_forms(&dir);
        assert!(!back["h"].chat);
        assert_eq!(back["h"].term_picks["codex"].effort, "high");
        // 没记过的主机默认开对话
        let fresh: HostForm = serde_json::from_str("{}").unwrap();
        assert!(fresh.chat);
        // 2.15 以前记的没有模式
        let old: Pick = serde_json::from_str(r#"{"model":"m","effort":""}"#).unwrap();
        assert_eq!(old.mode, "");
        std::fs::remove_dir_all(&dir).ok();
    }
}
