//! 网页端的 Rust 核心，编成 WebAssembly 给浏览器里的界面用（见 `Cargo.toml` 的说明）。
//!
//! 给界面的是两个对象，进出都是 JSON 文字：
//!
//! - [`Host`]：一台主机的会话列表、归档、定时任务。把 `events.subscribe` 推来的每一条原样交进来
//!   （[`Host::event`]），要画的时候取分好组、算好状态的那一份。
//! - [`Chat`]：一个打开着的对话会话。把 `chat.watch` 推来的每一条交进来，取排好的行。
//! - [`talks::TalkSearch`]：「搜索对话」页；[`talks::Finder`]：一个对话的查找栏；[`mods::PastSearch`]：「恢复会话」。
//! - [`Repo`]：Git 页打开着的一个仓库。把订阅 `repo` 推来的每一条交进来，取头部、改动的文件、分支树；
//!   写操作由它拼请求。[`Diff`]：读来的一份改动，拆成行、按块按行暂存。
//!
//! 连接、请求、订阅在界面那边（TypeScript）；这里不碰网络，也不存东西（「看过」由界面存进浏览器）。

pub mod ai;
pub mod board;
pub use fr_front::chat;
pub mod clock;
pub mod conn;
pub mod daemon;
pub mod fetch;
pub mod files;
pub mod forge;
pub mod git;
pub mod git_diff;
pub mod git_log;
pub mod git_ops;
pub mod hosting;
pub mod hosts;
pub use fr_front::links;
use fr_front::{remote, servers, tokens};
pub mod manage;
pub mod mcp;
pub mod memory;
pub mod message;
pub mod mods;
pub mod pair;
pub mod pdf;
pub mod pick;
pub mod plugin_view;
pub mod presets;
pub mod quota;
pub mod recover;
pub mod session;
pub mod skills;
pub mod sources;
pub mod ssh;
pub mod ssh_port;
pub mod start;
pub mod tab_row;
pub mod talks;
pub mod task_form;
pub use fr_front::tasks;
pub mod web_access;

use anyhow::Result;
use fr_core::events::{Event, Items, StateFeed, Topic};
use fr_core::i18n::Lang;
use fr_core::moment::Moment;
use fr_core::protocol::{Archived, TermInfo};
use fr_core::tasks::TaskFile;
use serde::{Deserialize, Serialize};
use wasm_bindgen::prelude::*;
use web_time::Instant;

use board::Board;
use chat::{ChatState, Pending};

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

fn bad(err: impl std::fmt::Display) -> JsError {
    JsError::new(&format!("{err:#}"))
}

/// 界面的语言（`zh-CN`、`en`）：状态、提示这些由核心写的字照它写。
#[wasm_bindgen]
pub fn set_lang(code: &str) {
    if let Some(lang) = Lang::parse(code) {
        fr_core::i18n::set_lang(lang);
    }
}

/// 模块载入时：核心知道自己是网页这一端（插件带来的东西照它过滤）。
#[wasm_bindgen(start)]
pub fn start() {
    fr_core::offers::Client::Web.set();
}

/// 核心的版本：和 kuaid、电脑版同一个版本号。
#[wasm_bindgen]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}

/// 网页连上来以后能不能调用这个方法（和网关用同一张名单，界面据此决定显示哪些功能）。
#[wasm_bindgen]
pub fn method_allowed(method: &str) -> bool {
    fr_core::web::method_allowed(method)
}

/// 思考深度的编号写成字（空的是「默认」）。
#[wasm_bindgen]
pub fn effort_name(level: &str) -> String {
    fr_core::task_text::effort_label(level)
}

/// 权限模式的编号写成字：还没读到程序有哪些模式时，照记着的写。不认识的写编号。
#[wasm_bindgen]
pub fn mode_name(id: &str) -> String {
    fr_core::agent_view::mode_text(id)
        .map_or(id, |mode| fr_core::i18n::tr(mode.name))
        .to_string()
}

/// 主机上的 git、ssh 问的一句（密码、口令、用户名）怎么摆进对话框：标题、一句说明（认不出时没有）、
/// 要不要遮住输入、上次答错的提示（`retry`）。句子同电脑版的密码弹窗。
#[wasm_bindgen]
pub fn ask_view(prompt: &str, retry: bool) -> String {
    use fr_core::askpass::{PromptKind, classify, is_secret, prompt_kind};
    let secret = is_secret(prompt);
    let (title, explain) = classify(prompt, secret);
    let wrong = retry.then(|| match prompt_kind(prompt) {
        PromptKind::Passphrase => fr_core::i18n::tr("口令错误，请重试。"),
        _ => fr_core::i18n::tr("密码错误，请重试。"),
    });
    json(&serde_json::json!({
        "title": title,
        "explain": explain,
        "secret": secret,
        "wrong": wrong,
    }))
}

/// 握手时主机报的（`hello` 的 `machine`、`programs`，JSON）：插件带来的 AI 程序、哪些程序能开成对话。
/// `here`：就是经它登录的那台，不是经它连的（[`fr_core::program::hosted_here`]）。
#[wasm_bindgen]
pub fn host_programs(machine: &str, programs: &str, here: bool) {
    let hosted = serde_json::from_str(programs).unwrap_or_default();
    match here {
        true => fr_core::program::hosted_here(machine, &hosted),
        false => fr_core::program::hosted(machine, &hosted),
    }
}

/// 主机上的位置换成 git、kuaid 认得的写法：`~` 换成主目录，Windows 主机只写盘符的补成盘的根目录。
#[wasm_bindgen]
pub fn host_dir(parent: &str, home: &str, os: &str) -> String {
    let hello = fr_core::protocol::Hello {
        home: home.to_string(),
        os: os.to_string(),
        ..Default::default()
    };
    fr_core::clone::host_dir(parent.trim(), &hello)
}

/// 主机上的位置（已经是 [`host_dir`] 的写法）和名字（可以是 `a/b` 这样的相对路径）拼成完整路径，用主机
/// 自己的分隔符。
#[wasm_bindgen]
pub fn host_join(parent: &str, name: &str, os: &str) -> String {
    match os == "windows" {
        true => {
            // 主目录报的是 `C:/Users/me`：整个换成反斜杠，和 git 给的仓库根目录写法一致
            let trimmed = parent.trim_end_matches(['/', '\\']);
            format!("{trimmed}\\{name}").replace('/', "\\")
        }
        false => fr_core::clone::join(parent, name, false),
    }
}

/// 主机报的插件带来的东西变过几次（[`fr_core::program::turn`]）：变了，插件列表要再读一遍。
#[wasm_bindgen]
pub fn plugins_turn() -> f64 {
    fr_core::program::turn() as f64
}

/// AI 程序页：主机 `machine` 上 `programs.status` 问来的（JSON）算成表格（[`ai::ProgramsView`]）。`windows`：
/// 它是 Windows。
#[wasm_bindgen]
pub fn programs_view(status: &str, machine: &str, windows: bool) -> Result<String, JsError> {
    let status: fr_core::programs::Programs = serde_json::from_str(status).map_err(bad)?;
    Ok(json(&ai::programs_view(&status, machine, windows)))
}

/// 详情面板的「提供方」：会话的 `talk.by`（JSON）算成 `[[组, 提供方, 版本], …]`，内置的版本是空的。
#[wasm_bindgen]
pub fn provider_rows(by: &str) -> Result<String, JsError> {
    let by: Vec<fr_core::agent::By> = serde_json::from_str(by).map_err(bad)?;
    let rows: Vec<[String; 3]> = (by.iter())
        .map(|one| {
            let (group, who) = one.shown();
            let version = match one.builtin {
                true => String::new(),
                false => one.version.clone(),
            };
            [group, who, version]
        })
        .collect();
    Ok(json(&rows))
}

/// Windows 上的 shell `id` 叫什么。
#[wasm_bindgen]
pub fn shell_name(id: &str) -> String {
    fr_core::shell::windows_name(id).unwrap_or(id).to_string()
}

/// 搜索设置（[`fr_front::find_setting`]）：`scope` 是 JSON，见 `web/src/findSetting.ts`。
#[wasm_bindgen]
pub fn setting_find(query: &str, scope: &str) -> Result<String, JsError> {
    let scope = serde_json::from_str(scope).map_err(bad)?;
    Ok(json(&fr_front::find_setting::find(query, &scope)))
}

/// 有的全部各项设置。
#[wasm_bindgen]
pub fn setting_every(scope: &str) -> Result<String, JsError> {
    let scope = serde_json::from_str(scope).map_err(bad)?;
    Ok(json(&fr_front::find_setting::every(&scope)))
}

/// 插件页、AI 程序页的提供方：`plugin.list`（和各个改动）回的（JSON）算成 [`fr_core::plugins::View`]。
#[wasm_bindgen]
pub fn plugins_view(list: &str) -> Result<String, JsError> {
    let list: fr_core::plugins::Plugins = serde_json::from_str(list).map_err(bad)?;
    Ok(json(&list.view()))
}

/// 插件要人填的几样（[`fr_core::form`]）列成表单的各格：`fields` 是清单里的字段，`values`、`set` 是存着的值和
/// 已经填了的密码类。
#[wasm_bindgen]
pub fn form_cells(fields: &str, values: &str, set: &str) -> Result<String, JsError> {
    let fields: Vec<fr_core::form::Field> = serde_json::from_str(fields).map_err(bad)?;
    let values: fr_core::form::Values = serde_json::from_str(values).map_err(bad)?;
    let set: Vec<String> = serde_json::from_str(set).map_err(bad)?;
    Ok(json(&fr_core::form::cells(&fields, &values, &set)))
}

/// 各格里写着的（编号 → 文字）收成值：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn form_submit(fields: &str, typed: &str, set: &str) -> Result<String, JsError> {
    let fields: Vec<fr_core::form::Field> = serde_json::from_str(fields).map_err(bad)?;
    let typed = serde_json::from_str(typed).map_err(bad)?;
    let set: Vec<String> = serde_json::from_str(set).map_err(bad)?;
    Ok(answer(fr_core::form::submit(&fields, &typed, &set)))
}

/// 缺插件 `name`：写什么、能怎么办（[`remote::RemoteLack`]）；`list` 是 `plugin.list` 回的（JSON），`kind`、`key` 是
/// 用着它带来的哪一样（[`remote::lacking`]）。
#[wasm_bindgen]
pub fn plugin_lack(list: &str, kind: &str, name: &str, key: &str) -> Result<String, JsError> {
    let list: fr_core::plugins::Plugins = serde_json::from_str(list).map_err(bad)?;
    Ok(json(&remote::lacking(&list, kind, name, key)))
}

/// 主机来源（[`fr_core::plugins::HostSource`] 的 JSON）：设置的表单、什么时候更新的、上次没更新成的原因；
/// `now` 是现在（Unix 秒）。
#[wasm_bindgen]
pub fn remote_source(source: &str, now: f64) -> Result<String, JsError> {
    let source: fr_core::plugins::HostSource = serde_json::from_str(source).map_err(bad)?;
    let now = now as u64;
    Ok(json(&serde_json::json!({
        "form": remote::source_form(&source),
        "when": remote::source_when(&source, now),
        "trouble": remote::source_trouble(&source, now),
    })))
}

/// 来源的设置收成 `plugin.hosts.configure` 的参数：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn remote_source_set(
    source: &str,
    typed: &str,
    user: &str,
    key: &str,
) -> Result<String, JsError> {
    let source: fr_core::plugins::HostSource = serde_json::from_str(source).map_err(bad)?;
    let typed = serde_json::from_str(typed).map_err(bad)?;
    Ok(answer(remote::source_set(&source, &typed, user, key)))
}

/// 「通知」页的各行（[`fr_core::notice::Row`]）：`board` 是 `notify.list` 回的，下面几个也是。
#[wasm_bindgen]
pub fn notify_view(board: &str) -> Result<String, JsError> {
    let board: fr_core::notice::Board = serde_json::from_str(board).map_err(bad)?;
    Ok(json(&board.view()))
}

/// 添加（`id` 空着）、编辑通知渠道的对话框（[`fr_core::notice::Draft`]）。
#[wasm_bindgen]
pub fn notify_draft(board: &str, id: &str) -> Result<String, JsError> {
    let board: fr_core::notice::Board = serde_json::from_str(board).map_err(bad)?;
    Ok(json(&board.draft(id)))
}

/// 对话框里填好的（[`fr_core::notice::Filled`]）收成 `notify.set` 的参数：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn notify_build(board: &str, filled: &str) -> Result<String, JsError> {
    let board: fr_core::notice::Board = serde_json::from_str(board).map_err(bad)?;
    let filled = serde_json::from_str(filled).map_err(bad)?;
    Ok(answer(board.build(&filled)))
}

/// 停用、启用一个要交给 `notify.set` 的；没有这个的是 `null`。
#[wasm_bindgen]
pub fn notify_toggled(board: &str, id: &str) -> Result<String, JsError> {
    let board: fr_core::notice::Board = serde_json::from_str(board).map_err(bad)?;
    Ok(json(&board.toggled(id)))
}

/// 任务编辑框里的「触发器」一栏（[`fr_core::tasks::TriggerDraft`]）：`triggers` 是 `task.triggers` 回的，
/// `on` 是任务挂着的（没有是 `null`）。
#[wasm_bindgen]
pub fn trigger_draft(triggers: &str, on: &str) -> Result<String, JsError> {
    let triggers: fr_core::tasks::Triggers = serde_json::from_str(triggers).map_err(bad)?;
    let on: Option<fr_core::tasks::On> = serde_json::from_str(on).map_err(bad)?;
    Ok(json(&triggers.draft(on.as_ref())))
}

/// 选的、填的收成任务挂着的触发器（不使用是 `null`）：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn trigger_build(triggers: &str, key: &str, typed: &str, on: &str) -> Result<String, JsError> {
    let triggers: fr_core::tasks::Triggers = serde_json::from_str(triggers).map_err(bad)?;
    let typed = serde_json::from_str(typed).map_err(bad)?;
    let on: Option<fr_core::tasks::On> = serde_json::from_str(on).map_err(bad)?;
    Ok(answer(triggers.build(key, &typed, on.as_ref())))
}

/// 填表的结果：填对了是 `{ok}`，不对是 `{error}`（给人看的一句）。
fn answer<T: Serialize>(done: Result<T, String>) -> String {
    json(&match done {
        Ok(value) => serde_json::json!({ "ok": value }),
        Err(error) => serde_json::json!({ "error": error }),
    })
}

/// 一条插件命令：`{plugin, by, id, name, icon}`，`by` 是界面上写哪个插件的，名字照现在的语言，图标是 SVG
/// （没有是空的）。
fn plugin_command(one: &fr_core::offers::Offer) -> serde_json::Value {
    serde_json::json!({
        "plugin": one.plugin, "by": one.by(), "id": one.id, "name": one.shown(), "icon": one.icon
    })
}

/// 认出来的链接 `link`（`插件/编号`）在界面上写是哪个插件的；随 Kuai 提供的是空的，不写。
#[wasm_bindgen]
pub fn link_by(link: &str) -> String {
    fr_core::offers::by(link).to_string()
}

/// 提问框标题下面的一行：为哪台主机、哪个插件在问（[`fr_front::form::who`]）。
#[wasm_bindgen]
pub fn asked_by(host: Option<String>, plugin: &str) -> String {
    fr_front::form::who(host, plugin)
}

/// 主机 `machine` 上插件带来的命令里，放在 `place`（[`fr_core::offers::WHERES`] 里的）这一处的。
#[wasm_bindgen]
pub fn plugin_commands(machine: &str, place: &str) -> String {
    let commands: Vec<serde_json::Value> = (fr_core::offers::commands(machine, place).iter())
        .map(plugin_command)
        .collect();
    json(&commands)
}

/// 主机 `machine` 上有没有插件给 `@` 候选：没有就不用问 `plugin.mention`。
#[wasm_bindgen]
pub fn plugin_mentions(machine: &str) -> bool {
    !fr_core::offers::of(machine, "mention").is_empty()
}

/// 输入框里光标前面那个词（[`tokens::Token`]）；不弹候选的是 null。
#[wasm_bindgen]
pub fn token_at(before: &str) -> String {
    json(&tokens::token(before))
}

/// `/`、`$`（`skill`）的候选（[`tokens::TokenSection`]）：`own` 是程序自己的，`plugins` 带上插件的。
#[wasm_bindgen]
pub fn token_commands(
    machine: &str,
    skill: bool,
    query: &str,
    own: &str,
    plugins: bool,
) -> Result<String, JsError> {
    let own: Vec<fr_core::agent::Command> = serde_json::from_str(own).map_err(bad)?;
    let token = tokens::Token {
        kind: match skill {
            true => tokens::TokenKind::Skill,
            false => tokens::TokenKind::Command,
        },
        start: 0,
        query: query.to_string(),
    };
    Ok(json(&tokens::commands(machine, &token, &own, plugins)))
}

/// `@` 的候选：找到的文件 `paths`，下面接插件给的（`mentioned` 是 `plugin.mention` 回的）。
#[wasm_bindgen]
pub fn token_files(machine: &str, paths: &str, mentioned: &str) -> Result<String, JsError> {
    let paths: Vec<String> = serde_json::from_str(paths).map_err(bad)?;
    let found = serde_json::from_str(mentioned).map_err(bad)?;
    Ok(json(&tokens::files(
        &paths,
        &tokens::mentions(machine, found),
    )))
}

/// 要发的这句 `text` 是不是一条插件命令（[`fr_core::offers::slashed`]）：是的话多一个 `text`，后面的字；
/// 不是的是 null。
#[wasm_bindgen]
pub fn plugin_slashed(machine: &str, text: &str, own: &str) -> Result<String, JsError> {
    let own: Vec<fr_core::agent::Command> = serde_json::from_str(own).map_err(bad)?;
    let found = fr_core::offers::slashed(machine, text, &own).map(|(one, rest)| {
        let mut command = plugin_command(&one.offer);
        command["text"] = rest.into();
        command
    });
    Ok(json(&found))
}

/// 命令做完的提示（[`fr_core::plugins::Outcome::note`]）；空的不提示。
#[wasm_bindgen]
pub fn outcome_note(done: &str) -> String {
    let done: fr_core::plugins::Outcome = serde_json::from_str(done).unwrap_or_default();
    done.note()
}

/// 导出对话能选的格式（`chat.formats` 问来的，没问到时给空的：只有 Markdown），带选的时候写的字。
#[wasm_bindgen]
pub fn export_formats(listed: &str) -> String {
    use fr_core::export::Format;
    let mut formats: Vec<Format> = serde_json::from_str(listed).unwrap_or_default();
    if formats.is_empty() {
        formats.push(Format::markdown());
    }
    let formats: Vec<serde_json::Value> = (formats.iter())
        .map(|one| {
            serde_json::json!({ "id": one.id, "extension": one.extension, "label": one.label() })
        })
        .collect();
    json(&formats)
}

/// 导出的文件默认叫什么（[`fr_core::export::file_name`]）。
#[wasm_bindgen]
pub fn export_name(title: &str, extension: &str) -> String {
    fr_core::export::file_name(title, extension)
}

/// 换了格式，扩展名跟着换（[`fr_core::export::with_extension`]）。
#[wasm_bindgen]
pub fn with_extension(name: &str, old: &str, new: &str) -> String {
    fr_core::export::with_extension(name, old, new)
}

/// 网页访问页：`web.get` 问来的（JSON）算成 [`web_access::WebView`]。`offsets`：各浏览器到期那一刻浏览器
/// 所在时区比 UTC 快几分钟（JSON `[[到期的 Unix 秒, 分钟], …]`，夏令时前后不同）。
#[wasm_bindgen]
pub fn web_view(status: &str, offsets: &str) -> Result<String, JsError> {
    let status: fr_core::web::Status = serde_json::from_str(status).map_err(bad)?;
    let offsets: Vec<(u64, i32)> = serde_json::from_str(offsets).map_err(bad)?;
    let offsets: std::collections::HashMap<u64, i32> = offsets.into_iter().collect();
    let now = board::now_ms() / 1000;
    let offset = |secs: u64| offsets.get(&secs).copied().unwrap_or(0);
    Ok(json(&web_access::web_view(&status, now, offset)))
}

/// 端口框里填的能用的端口（`1024` 以上，和现在的一样也给）；不能用是 0。
#[wasm_bindgen]
pub fn web_port_typed(text: &str) -> u16 {
    web_access::port_valid(text).unwrap_or(0)
}

/// 按图片显示改动的文件（图片对比）：浏览器认的类型名；不是图片、SVG（看文本改动）是空的。
#[wasm_bindgen]
pub fn image_mime(path: &str) -> String {
    match fr_core::textfile::classify(path) {
        fr_core::textfile::Class::Image(fr_core::textfile::ImageKind::Svg) => String::new(),
        fr_core::textfile::Class::Image(kind) => kind.mime().to_string(),
        _ => String::new(),
    }
}

/// 图片对比最大读多少字节（超过的只写大小）。
#[wasm_bindgen]
pub fn image_limit() -> f64 {
    fr_core::textfile::IMAGE_LIMIT as f64
}

/// 从提交说明里取一个分支名（留住分离的 HEAD 上的提交时先填上）。
#[wasm_bindgen]
pub fn branch_name_from(subject: &str, id: &str) -> String {
    fr_core::refs::branch_name_from(subject, id)
}

/// 一次推送推的是什么（「main → origin」）：`push` 是 `repo.push` 的参数，`branch` 是当前分支（空的是分离 HEAD）。
#[wasm_bindgen]
pub fn push_summary(push: &str, branch: &str) -> String {
    let push: fr_core::write::Push = serde_json::from_str(push).unwrap_or_default();
    push.summary((!branch.is_empty()).then_some(branch))
}

/// 在改动的这几行里找（同电脑版「在改动中搜索」，见 [`fr_core::diff_find`]）：回 `[行, 起, 止, …]`，起止是
/// UTF-16 下标（网页的字符串），最多 [`fr_core::diff_find::MAX_HITS`] 处。
#[wasm_bindgen]
pub fn find_in_lines(lines: Vec<String>, needle: &str, case: bool) -> Vec<u32> {
    let mut out = Vec::new();
    let mut left = fr_core::diff_find::MAX_HITS;
    for (row, line) in lines.iter().enumerate() {
        if left == 0 {
            break;
        }
        let found = fr_core::diff_find::occurrences(line, needle, case, left);
        left -= found.len();
        for range in found {
            let utf16 = |at: usize| line[..at].encode_utf16().count() as u32;
            out.extend([row as u32, utf16(range.start), utf16(range.end)]);
        }
    }
    out
}

/// 搜索条上写的（见 [`fr_core::diff_find::count_text`]）；`pos` 小于 0 是还没停在哪一处。
#[wasm_bindgen]
pub fn find_count_text(hits: usize, pos: i32, typed: bool) -> String {
    fr_core::diff_find::count_text(hits, usize::try_from(pos).ok(), typed)
}

/// 文件清单排成要显示的行（见 [`fr_core::file_tree::rows`]），回 JSON：`[{kind:"dir",path,label,depth,files,open}
/// | {kind:"file",index,depth}]`。`dirs` 是收起（`open` 为假）或展开（`open` 为真）了的目录。
#[wasm_bindgen]
pub fn file_tree_rows(paths: Vec<String>, tree: bool, dirs: Vec<String>, open: bool) -> String {
    let files: Vec<(&str, usize)> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| (path.as_str(), index))
        .collect();
    let dirs: std::collections::HashSet<&str> = dirs.iter().map(String::as_str).collect();
    let rows = fr_core::file_tree::rows(&files, tree, &|path| dirs.contains(path) != open);
    serde_json::to_string(&rows).unwrap_or_default()
}

/// 确认框里一段提交：「N 个提交 · M 个已推送」（见 [`fr_core::impact::count_text`]）。
#[wasm_bindgen]
pub fn impact_count_text(total: usize, pushed: usize) -> String {
    fr_core::impact::count_text(total, pushed)
}

/// 合并前预判写成的一句话（见 [`fr_core::impact::predict_text`]）。
#[wasm_bindgen]
pub fn merge_predict_text(conflicts: Vec<String>) -> String {
    fr_core::impact::predict_text(&conflicts)
}

/// 批注（JSON 的 [`fr_core::notes::Note`] 数组）整理成填进会话的一条消息。
#[wasm_bindgen]
pub fn notes_message(notes: &str) -> String {
    let notes: Vec<fr_core::notes::Note> = serde_json::from_str(notes).unwrap_or_default();
    fr_core::notes::message(&notes)
}

/// 一条批注在消息、清单里写的位置（`src/a.ts:8–11`）和「第 8–11 行」：`[place, lines]`。
#[wasm_bindgen]
pub fn note_texts(note: &str) -> Vec<String> {
    match serde_json::from_str::<fr_core::notes::Note>(note) {
        Ok(note) => vec![note.place(), note.lines()],
        Err(_) => vec![String::new(), String::new()],
    }
}

/// 按这份改动的各行（`[[行号或 null, 是删除的行, 内容或 null], …]`）把批注挪回它那一行（见
/// [`fr_core::notes::relocate`]）；找不到那一行的 `end` 是 4294967295。返回挪好的批注。
#[wasm_bindgen]
pub fn notes_relocate(notes: &str, rows: &str) -> String {
    let mut notes: Vec<fr_core::notes::Note> = serde_json::from_str(notes).unwrap_or_default();
    let rows: Vec<(Option<u32>, bool, Option<String>)> =
        serde_json::from_str(rows).unwrap_or_default();
    let keys: Vec<Option<(u32, bool)>> = rows
        .iter()
        .map(|(line, removed, _)| line.map(|line| (line, *removed)))
        .collect();
    let texts: Vec<Option<String>> = rows
        .into_iter()
        .map(|(_, _, text)| text.map(|text| text.trim_end().to_string()))
        .collect();
    for note in &mut notes {
        fr_core::notes::relocate(note, &keys, &texts);
    }
    serde_json::to_string(&notes).unwrap_or_default()
}

/// 忽略空白时改动上面写的那句话（见 [`fr_core::diff_find::ws_note`]）。
#[wasm_bindgen]
pub fn ws_note(added: usize, removed: usize) -> String {
    fr_core::diff_find::ws_note(added, removed)
}

#[wasm_bindgen]
pub fn find_max_hits() -> usize {
    fr_core::diff_find::MAX_HITS
}

/// 含有某分支的远程分支里说哪一个（见 [`fr_core::refs::first_remote_branch`]）：`names` 一行一个，`current`
/// 是当前分支的上游；没有是空的。
#[wasm_bindgen]
pub fn first_remote_branch(names: &str, current: Option<String>) -> String {
    fr_core::refs::first_remote_branch(names, current.as_deref())
        .unwrap_or_default()
        .to_string()
}

/// 文件名前面的图标叫什么（同电脑版，见 [`fr_core::textfile::file_icon`]）。
#[wasm_bindgen]
pub fn file_icon(path: &str) -> String {
    fr_core::textfile::file_icon(path).to_string()
}

/// 标志 `logo` 的官方彩色版（SVG）；没有的是空的（[`fr_core::program::logo_art`]）。
#[wasm_bindgen]
pub fn logo_art(logo: &str) -> String {
    (fr_core::program::logo_art(logo).unwrap_or_default()).to_string()
}

/// 插件带来的程序的标志 `logo` 的 SVG；网页自己有的、不认得的是空的。
#[wasm_bindgen]
pub fn logo_svg(logo: &str) -> String {
    fr_core::program::logo_svg(logo)
        .unwrap_or_default()
        .to_string()
}

/// 图标用它自己的颜色画时的颜色（见 [`fr_front::board::icon_color`]）：`#rrggbb`，空的用文字的颜色，`mute` 是灰。
#[wasm_bindgen]
pub fn icon_color(icon: &str) -> String {
    fr_front::board::icon_color(icon, None)
}

/// 标签放得下哪些（见 [`fr_core::repo_tabs::fit_tabs`]）：`active` 小于 0 是没有当前的。
#[wasm_bindgen]
pub fn fit_tabs(widths: Vec<f32>, active: i32, room: f32, more: f32, gap: f32) -> Vec<u32> {
    let active = usize::try_from(active).ok();
    fr_core::repo_tabs::fit_tabs(&widths, active, room, more, gap)
        .into_iter()
        .map(|ix| ix as u32)
        .collect()
}

/// `text` 的二维码（[`web_access::Qr`]，JSON）；画不了是 `null`。
#[wasm_bindgen]
pub fn qr(text: &str) -> String {
    json(&web_access::qr(text))
}

/// 添加手机的临时密钥（浏览器生成的 ed25519，见 [`pair::temp_key`]）：`{k, public}`，`k` 是二维码里的
/// 私钥；长度不对是 `null`。
#[wasm_bindgen]
pub fn pair_temp_key(seed: &[u8], public: &[u8], check: u32) -> String {
    let key = pair::temp_key(seed, public, check);
    json(&key.map(|(k, public)| serde_json::json!({ "k": k, "public": public })))
}

/// 添加手机的二维码：`qr` 是 [`fr_core::pair::Qr`] 的 JSON；画不了是 `null`。
#[wasm_bindgen]
pub fn pair_qr(qr: &str) -> String {
    json(&pair::qr(qr))
}

/// 读填的地址（`地址[:端口]`，[`fr_core::pair::Address`]）：`{host, port, shown, with_port}`；读不懂是 `null`。
#[wasm_bindgen]
pub fn pair_address(text: &str) -> String {
    let address = fr_core::pair::Address::parse(text);
    json(&address.map(|address| {
        serde_json::json!({
            "host": address.host,
            "port": address.port,
            "shown": address.shown(),
            "with_port": address.with_port(),
        })
    }))
}

/// 「连接」表单页（[`conn::ConnView`]）：`store` 是名单所在那台主机的 `state.get`（JSON）；`id` 空的是添加。
#[wasm_bindgen]
pub fn conn_view(store: &str, id: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&conn::conn_view(&store, id)))
}

/// 「添加主机」能选的接入方式（[`servers::ReachWay`]）：`machine` 是名单所在那台的机器标识，下面几个也是。
#[wasm_bindgen]
pub fn server_reaches(machine: &str) -> String {
    json(&servers::reaches(machine))
}

/// 全部系统标志（[`fr_front::os::MARKS`]）。
#[wasm_bindgen]
pub fn os_marks() -> String {
    json(&fr_front::os::MARKS)
}

/// 主机菜单里的各段（[`servers::ServerGroup`]）。
#[wasm_bindgen]
pub fn server_menu(store: &str, machine: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&servers::menu(&store, machine)))
}

/// 名单里的一台怎么接入、是不是自动列出的（[`servers::ServerWay`]）；没有它是 `null`。
#[wasm_bindgen]
pub fn server_way(store: &str, machine: &str, id: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&servers::server_way(&store, machine, id)))
}

/// 不经 SSH 的一台写成几行（[`remote::RemoteRow`]）。
#[wasm_bindgen]
pub fn server_rows(store: &str, machine: &str, id: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&servers::server_rows(&store, machine, id)))
}

/// 插件接入方式的表单（[`servers::ReachFormView`]）：`id` 空的是添加；没有这种接入方式是 `null`。
#[wasm_bindgen]
pub fn server_form(store: &str, machine: &str, way: &str, id: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&servers::open_reach(&store, machine, way, id)))
}

/// 表单写成名单里的样子（JSON 的 `Server`，「测试连接」用）：`{ok}`，没填对的是 `{error}`。
#[wasm_bindgen]
pub fn server_collect(machine: &str, form: &str) -> Result<String, JsError> {
    let form: servers::ReachForm = serde_json::from_str(form).map_err(bad)?;
    let store = fr_core::store::Store::default();
    Ok(answer(servers::save_reach(
        &store, machine, &form, None, &form.id,
    )))
}

/// 保存插件接入的一台（[`conn::Saved`]）：`{ok}`，没填对的是 `{error}`。`base` 是打开表单时的样子，添加时是 `null`。
#[wasm_bindgen]
pub fn server_save(store: &str, machine: &str, form: &str, base: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let form: servers::ReachForm = serde_json::from_str(form).map_err(bad)?;
    let base: Option<servers::ReachForm> = serde_json::from_str(base).map_err(bad)?;
    Ok(answer(conn::save_reach(
        &store,
        machine,
        &form,
        base.as_ref(),
        board::now_ms(),
    )))
}

/// 自动列出的一台另存一份（[`conn::Saved`]）；不是列出来的是 `null`。
#[wasm_bindgen]
pub fn server_keep(store: &str, id: &str, name: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&conn::keep(&store, id, name, board::now_ms())))
}

/// 一台（JSON 的 `Server`，不一定存着）的地址；不经 SSH 的是接入方式和填的几样。
#[wasm_bindgen]
pub fn server_target(server: &str, machine: &str) -> Result<String, JsError> {
    let server: fr_core::store::Server = serde_json::from_str(server).map_err(bad)?;
    Ok(match &server.reach {
        Some(reach) => format!(
            "{} · {}",
            servers::reach_name(machine, reach),
            reach.shown()
        ),
        None => server.destination,
    })
}

/// 不经 SSH 的，接入方式的名字；用 SSH 的是空的。
fn way_name(server: &fr_core::store::Server, machine: &str) -> String {
    let reach = server.reach.as_ref();
    reach.map_or_else(String::new, |reach| servers::reach_name(machine, reach))
}

/// 粘进主机地址的整串拆开：`{host,user,port}`；拆不出是 `null`。
#[wasm_bindgen]
pub fn conn_split(text: &str) -> String {
    json(&conn::split_pasted(text).map(|target| {
        serde_json::json!({ "host": target.host, "user": target.user, "port": target.port })
    }))
}

/// 表单写成名单里的样子（JSON 的 `Server`，「测试连接」用）；没填对报错（提示）。
#[wasm_bindgen]
pub fn conn_collect(form: &str) -> Result<String, JsError> {
    let form: conn::ConnForm = serde_json::from_str(form).map_err(bad)?;
    conn::collect(&form)
        .map(|server| json(&server))
        .map_err(bad)
}

/// 保存改已有的主机：[`conn::Saved`]。`saved`：`host.secret.status` 问到的（`usable`…）。
#[wasm_bindgen]
pub fn conn_save(
    store: &str,
    base: &str,
    form: &str,
    secret: &str,
    forget: bool,
    saved: &str,
) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let base: conn::ConnForm = serde_json::from_str(base).map_err(bad)?;
    let form: conn::ConnForm = serde_json::from_str(form).map_err(bad)?;
    let saved: fr_core::protocol::SecretStatus =
        serde_json::from_value(serde_json::Value::String(saved.into())).map_err(bad)?;
    (conn::save(&store, &base, &form, secret, forget, saved))
        .map(|saved| json(&saved))
        .map_err(bad)
}

/// 添加：[`conn::Saved`]（`ops` 是 `add_server`）。
#[wasm_bindgen]
pub fn conn_add(store: &str, form: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let form: conn::ConnForm = serde_json::from_str(form).map_err(bad)?;
    (conn::add(&store, &form, board::now_ms()))
        .map(|saved| json(&saved))
        .map_err(bad)
}

/// 停用、启用要套用的（JSON 的 ops）；没有这台是 `null`。
#[wasm_bindgen]
pub fn conn_disable(store: &str, id: &str, disabled: bool) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    Ok(json(&conn::set_disabled(&store, id, disabled)))
}

/// 「测试连接」各步（[`conn::Check`] 的数组）。`server`：[`conn_collect`] 给的；`tested`：[`conn::Tested`]；
/// `kuaid`、`machine`：名单所在那台的 kuaid 版本、机器标识。
#[wasm_bindgen]
pub fn conn_checks(
    store: &str,
    server: &str,
    tested: &str,
    kuaid: &str,
    machine: &str,
) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let server: fr_core::store::Server = serde_json::from_str(server).map_err(bad)?;
    let tested: conn::Tested = serde_json::from_str(tested).map_err(bad)?;
    let way = way_name(&server, machine);
    Ok(json(&conn::checks(&store, &server, &tested, kuaid, &way)))
}

/// 状态卡上主机 git 的提醒：`[说明, 命令]`；没问题是 `null`。`raw`：握手报的 `git`。
#[wasm_bindgen]
pub fn git_warning(raw: &str, windows: bool) -> String {
    json(&conn::git_warning(raw, windows))
}

/// 握手报的 git 写成「git 2.45.1」，没有是「未找到 git」。
#[wasm_bindgen]
pub fn git_label(raw: &str) -> String {
    fr_core::git::label(raw)
}

fn rolled(
    store: &str,
    status: &str,
) -> Result<(fr_core::store::Store, fr_core::sync::Status), JsError> {
    let store = serde_json::from_str(store).map_err(bad)?;
    Ok((store, serde_json::from_str(status).map_err(bad)?))
}

/// 主机名单（[`fr_front::roll::RollView`]）。`store` 是名单所在那台的状态，`status` 是它的 `sync.status`，下面几个同。
#[wasm_bindgen]
pub fn roll_view(store: &str, status: &str) -> Result<String, JsError> {
    let (store, status) = rolled(store, status)?;
    Ok(json(&fr_front::roll::roll(&store, &status)))
}

/// 名单里 `id` 的「可连接其他主机」（[`fr_front::roll::RollRow`]）；没有这台是 `null`。
#[wasm_bindgen]
pub fn roll_row(store: &str, status: &str, id: &str) -> Result<String, JsError> {
    let (store, status) = rolled(store, status)?;
    Ok(json(&fr_front::roll::row(&store, &status, id)))
}

/// 确认框（[`fr_front::roll::RollAct`]），参数见 [`fr_front::roll::act`]。
#[wasm_bindgen]
pub fn roll_act(
    store: &str,
    status: &str,
    what: &str,
    id: &str,
    live: bool,
) -> Result<String, JsError> {
    let (store, status) = rolled(store, status)?;
    Ok(json(&fr_front::roll::act(&store, &status, what, id, live)))
}

/// 要核对设备码的那台：`[名称, 设备码]`，见 [`fr_front::roll::check_of`]。
#[wasm_bindgen]
pub fn roll_code(
    store: &str,
    status: &str,
    machine: &str,
    server: &str,
) -> Result<String, JsError> {
    let (store, status) = rolled(store, status)?;
    Ok(json(&fr_front::roll::check_of(
        &store, &status, machine, server,
    )))
}

/// 本机那一页存成什么（`Op` 的数组）；填得不对的报原因。
#[wasm_bindgen]
pub fn roll_save_own(
    store: &str,
    status: &str,
    name: &str,
    public: &str,
) -> Result<String, JsError> {
    let (store, status) = rolled(store, status)?;
    let ops = fr_front::roll::save_own(&store, &status, name, public);
    Ok(json(&ops.map_err(|problem| JsError::new(&problem))?))
}

/// 填的加入码是哪种：`full` 整串、`short` 短码，都不是是空的。
#[wasm_bindgen]
pub fn join_code_kind(text: &str) -> String {
    use fr_core::join::{Invite, clean};
    match (Invite::decode(text), clean(text)) {
        (Some(_), _) => "full",
        (_, Some(_)) => "short",
        _ => "",
    }
    .into()
}

/// 「连接」的状态卡（[`conn::Card`]）。`link`：[`conn::LinkState`] 的 JSON。
#[wasm_bindgen]
pub fn conn_card(store: &str, id: &str, link: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let link: conn::LinkState = serde_json::from_str(link).map_err(bad)?;
    Ok(json(&conn::card(&store, id, &link)))
}

/// 「高级选项」收着时写的改过的几项；都是默认值是 `null`。
#[wasm_bindgen]
pub fn conn_summary(store: &str, form: &str) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let form: conn::ConnForm = serde_json::from_str(form).map_err(bad)?;
    Ok(json(&conn::advanced_summary(&store, &form)))
}

/// 复制的诊断信息（[`conn::report`]）：`errors` 是 JSON 的字符串数组。
#[wasm_bindgen]
#[allow(clippy::too_many_arguments)]
pub fn conn_report(
    store: &str,
    server: &str,
    tested: &str,
    kuaid: &str,
    machine: &str,
    head: &str,
    errors: &str,
    hide: bool,
    home: &str,
) -> Result<String, JsError> {
    let store: fr_core::store::Store = serde_json::from_str(store).map_err(bad)?;
    let server: fr_core::store::Server = serde_json::from_str(server).map_err(bad)?;
    let tested: conn::Tested = serde_json::from_str(tested).map_err(bad)?;
    let errors: Vec<String> = serde_json::from_str(errors).map_err(bad)?;
    let way = way_name(&server, machine);
    Ok(conn::report(
        &store, &server, &tested, kuaid, &way, head, &errors, hide, home,
    ))
}

/// 交给 ssh 的目标写成给人看的「用户名@地址:端口」（导入的候选）。
#[wasm_bindgen]
pub fn ssh_address(destination: &str) -> String {
    fr_core::ssh::Target::parse(destination).authority()
}

/// 选的 Kuai 文件加了密（最外层写着 `cipher`）。
#[wasm_bindgen]
pub fn import_locked(text: &str) -> bool {
    fr_core::ssh_import::kuai_encrypted(text.as_bytes())
}

/// 导入的来源（[`ssh_port::SourceRow`]）：九种程序、三种文件。
#[wasm_bindgen]
pub fn import_sources() -> String {
    json(&ssh_port::sources())
}

/// 运行了多久（「3 小时 12 分钟」）：同电脑版。
#[wasm_bindgen]
pub fn uptime_text(seconds: f64) -> String {
    fr_core::task_text::uptime(seconds.max(0.0) as u64)
}

/// 主机信息的一份（`SystemInfo`）写成界面要的（[`fr_front::system::InfoView`]）。`name` 是这台在界面上的名字。
#[wasm_bindgen]
pub fn system_view(info: &str, name: &str) -> Result<String, JsError> {
    let info = serde_json::from_str(info).map_err(bad)?;
    Ok(json(&fr_front::system::view(&info, name)))
}

/// 左栏底部的一行和弹窗（[`fr_front::system::HostsView`]）：`all` 是 `system.watch` 带 `hosts` 的一份，
/// `current` 是窗口所在的那台。
#[wasm_bindgen]
pub fn system_hosts(all: &str, current: &str) -> Result<String, JsError> {
    let all = serde_json::from_str(all).map_err(bad)?;
    Ok(json(&fr_front::system::hosts(&all, current)))
}

/// 「概览」的走势（[`fr_front::uses::TrendView`]）：`trend` 是 `system.trend` 的结果，`total` 是内存一共多少（还不知道
/// 是 0）。
#[wasm_bindgen]
pub fn trend_view(trend: &str, span: &str, total: f64) -> Result<String, JsError> {
    let trend = serde_json::from_str(trend).map_err(bad)?;
    let span = serde_json::from_value(span.into()).map_err(bad)?;
    Ok(json(&fr_front::uses::trend(&trend, span, total as u64)))
}

/// 走势能选的范围：`[[编号, 名称, 隔多少毫秒再要一次], …]`。
#[wasm_bindgen]
pub fn trend_spans() -> String {
    use fr_front::uses::{again, span_name};
    let all = fr_core::system::Span::ALL.map(|span| (span, span_name(span), again(span)));
    json(&all)
}

/// 网速走势的点（`[横, 纵]` 的数组，JSON），见 [`fr_front::system::trend`]。
#[wasm_bindgen]
pub fn net_trend(rates: &[f64], kept: usize) -> String {
    let rates: Vec<u64> = rates.iter().map(|one| *one as u64).collect();
    json(&fr_front::system::trend(&rates, kept))
}

/// 代理地址填的：存的写法；写法不对报错（说明）。
#[wasm_bindgen]
pub fn proxy_typed(text: &str) -> Result<String, JsError> {
    daemon::proxy_typed(text).map_err(bad)
}

/// 命令前面写了程序的配置目录变量：`[去掉它的命令, 变量, 目录]`（JSON）；没写是 `undefined`。
#[wasm_bindgen]
pub fn preset_lift(command: &str) -> Option<String> {
    presets::preset_lift(command).map(|(command, var, home)| json(&(command, var, home)))
}

/// 配置目录的下拉：`homes` 是 `preset.homes` 问来的 `items`（JSON），`typed` 是现在填的。
#[wasm_bindgen]
pub fn preset_home_choices(homes: &str, typed: &str) -> Result<String, JsError> {
    let homes: Vec<fr_core::programs::Home> = serde_json::from_str(homes).map_err(bad)?;
    Ok(json(&presets::home_choices(&homes, typed)))
}

/// 配置目录的写法对不对（绝对路径、`~` 开头或空的）：不对的不问主机。
#[wasm_bindgen]
pub fn preset_home_ok(home: &str) -> bool {
    fr_core::preset::home_ok(home.trim())
}

/// 包装脚本读出来的提示：`program` 是读出的程序的 id；认不出是 `undefined`。
#[wasm_bindgen]
pub fn preset_suggest(file: &str, program: &str, home: &str) -> Option<String> {
    presets::preset_suggest(file, program, home)
}

/// 「kuai 技能」各行：`list` 是 `skill.list` 的回答（JSON），`home` 那台的主目录，`windows` 那台是 Windows。
#[wasm_bindgen]
pub fn skill_rows(list: &str, home: &str, windows: bool) -> Result<String, JsError> {
    let list: fr_core::skill::SkillList = serde_json::from_str(list).map_err(bad)?;
    Ok(json(&presets::skill_rows(&list, home, windows)))
}

/// 克隆：从地址里取的文件夹名；取不出是 `undefined`。
#[wasm_bindgen]
pub fn clone_name(url: &str) -> Option<String> {
    fr_core::clone::repo_name(url)
}

/// 克隆要填的哪里不对（地址、存放位置、文件夹名称）；都对是 `undefined`。
#[wasm_bindgen]
pub fn clone_problem(url: &str, parent: &str, name: &str) -> Option<String> {
    if url.trim().is_empty() {
        return Some(fr_core::i18n::tr("请填写仓库地址").to_string());
    }
    if parent.trim().is_empty() {
        return Some(fr_core::i18n::tr("请填写存放位置").to_string());
    }
    fr_core::clone::name_error(name.trim())
}

/// 克隆没成的说明：`item` 是最后一份结果（`OpItem` 的 JSON），没有就给 `err`（原话）。认得出的原因
/// 写在前面，后面附上 git 的原话。
#[wasm_bindgen]
pub fn clone_failure(item: Option<String>, err: &str, target: &str) -> String {
    let said = item
        .and_then(|text| serde_json::from_str::<fr_core::operation::OpItem>(&text).ok())
        .map(|item| fr_core::clone::failure_text(&item))
        .unwrap_or_else(|| err.to_string());
    fr_core::clone::explain(&said, target)
}

/// 新建项目：名称哪里不对（空的不算）；没问题是 `undefined`。
#[wasm_bindgen]
pub fn project_problem(name: &str) -> Option<String> {
    fr_core::clone::name_problem(name.trim()).map(str::to_string)
}

/// 位置 `parent` 下已有的 `existing` 和要建的 `name` 算不算重名（Windows 的位置不分大小写）。
#[wasm_bindgen]
pub fn same_name(parent: &str, existing: &str, name: &str) -> bool {
    fr_core::clone::same_name(parent, existing, name)
}

/// 克隆、新建项目会建在哪（位置已是 [`host_dir`] 的写法）：同电脑版对主机的拼法，用正斜杠。
#[wasm_bindgen]
pub fn clone_target(parent: &str, name: &str) -> String {
    fr_core::clone::join(parent, name, false)
}

/// 文件页：一个文件怎么打开（[`files::Opening`]）。
#[wasm_bindgen]
pub fn file_opening(path: &str) -> String {
    json(&files::opening(path))
}

/// 主机（握手报的 `machine`）上谁打开这个文件（[`fr_core::offers::OpenedBy`]）：当目录打开、有插件能预览，
/// 或照普通文件。
#[wasm_bindgen]
pub fn file_opener(machine: &str, path: &str) -> String {
    json(&fr_core::offers::opened_by(machine, path))
}

/// 两版预览比出来的（`fs.preview.diff` 的结果，JSON）里由核心写的字、位置（[`files::ComparedLayout`]）。
#[wasm_bindgen]
pub fn compared_layout(compared: &str) -> String {
    json(&files::compared_layout(compared))
}

/// 主机上哪些后缀的文件当目录打开（JSON 数组）：文件树照它画。
#[wasm_bindgen]
pub fn archive_ends(machine: &str) -> String {
    json(&fr_core::offers::folders(machine))
}

/// `fs.preview` 的结果怎么摆：状态条上写什么，各张表的列（[`files::PreviewLayout`]）。
#[wasm_bindgen]
pub fn preview_layout(preview: &str) -> String {
    json(&files::preview_layout(preview))
}

/// Markdown 的大纲（[`fr_core::outline::Heading`] 的数组）。排之前先去掉 [`markdown_front`] 那一段，`nth` 才
/// 对得上排出来的第几个标题。
#[wasm_bindgen]
pub fn markdown_outline(text: &str) -> String {
    json(&fr_core::outline::of(text))
}

/// 开头的 front matter 有几个字（JS 的数法，`text.slice` 用）；没有是 0。
#[wasm_bindgen]
pub fn markdown_front(text: &str) -> usize {
    (fr_core::outline::split_front(text).0)
        .encode_utf16()
        .count()
}

/// 选中的几格数字（JSON 的字符串数组）写成一句（[`fr_core::preview::tally`]）。
#[wasm_bindgen]
pub fn sheet_tally(values: &str) -> String {
    let values: Vec<String> = serde_json::from_str(values).unwrap_or_default();
    fr_core::preview::tally(values.iter().map(String::as_str))
}

/// 表格里没有底色的字在界面上看得清的颜色（[`fr_core::preview::readable`]）。
#[wasm_bindgen]
pub fn readable_color(color: &str, back: &str, front: &str) -> String {
    fr_core::preview::readable(color, back, front)
}

/// 图片转了方向能不能存回文件（`fs.rotate`）：能的是空的，不能的是给人看的原因。
#[wasm_bindgen]
pub fn image_unsavable(bytes: &[u8]) -> String {
    fr_core::rotate::savable(bytes).err().unwrap_or_default()
}

/// 内容是 PDF；给开头一段就行。
#[wasm_bindgen]
pub fn is_pdf(bytes: &[u8]) -> bool {
    fr_core::textfile::looks_pdf(bytes)
}

/// 文件内容解成能编辑的文字（[`files::Text`]）。
#[wasm_bindgen]
pub fn file_decode(bytes: &[u8]) -> String {
    json(&files::decode(bytes))
}

/// 编辑器里的文字照原来的编码、BOM、换行写成字节（`encoding` 是 [`file_decode`] 给的那个）。
#[wasm_bindgen]
pub fn file_encode(text: &str, encoding: &str, bom: bool, crlf: bool) -> Vec<u8> {
    files::encode(text, encoding, bom, crlf)
}

/// 文件、目录的名字合不合规矩；不合时是给人看的说明。`nested`：可以用 `/` 带上目录。
#[wasm_bindgen]
pub fn file_name_error(name: &str, nested: bool) -> Option<String> {
    fr_core::textfile::name_error(name, nested)
}

/// 补丁里的提交（提交补丁才有，[`fr_core::patchfile::MailCommit`] 的数组）。
#[wasm_bindgen]
pub fn patch_commits(bytes: &[u8]) -> String {
    json(&fr_core::patchfile::mail_commits(bytes))
}

/// 一段文字像不像补丁。
#[wasm_bindgen]
pub fn patch_looks(text: &str) -> bool {
    fr_core::patchfile::looks_like_patch(text)
}

/// 剪贴板里的补丁：被整体转换过换行的还原，补上末尾的换行（复制时可能少了，git 会说补丁损坏）。
#[wasm_bindgen]
pub fn patch_from_clipboard(text: &str) -> String {
    let mut text = fr_core::patchfile::normalize_clipboard(text);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// 文件名像不像补丁（拖进来的）。
#[wasm_bindgen]
pub fn patch_is_name(name: &str) -> bool {
    fr_core::patchfile::is_patch_name(name)
}

/// 导出补丁前：默认的文件名，和未跟踪的文件超过上限时给人看的话（没超是空的）。
#[wasm_bindgen]
pub fn patch_export_plan(source: &str) -> Result<String, JsError> {
    use fr_core::patchfile::{UNTRACKED_MAX, file_name, untracked_over};
    let source: fr_core::repo::PatchSource = serde_json::from_str(source).map_err(bad)?;
    let over = untracked_over(&source);
    let error = (over > 0).then(|| {
        fr_core::tf!(
            "未跟踪的文件超过 {max} 个，补丁会漏掉 {over} 个。请先暂存或忽略其中一部分。",
            max = UNTRACKED_MAX,
            over
        )
    });
    Ok(json(
        &serde_json::json!({ "name": file_name(&source), "error": error }),
    ))
}

/// 多选的提交能不能压缩成一个（见 [`fr_core::rebase::squash_base`]）：`picked` 是 `[[提交, [父提交…]]…]`，
/// 新的在前。回 `{base}`（整理的起点）或 `{error}`。
#[wasm_bindgen]
pub fn squash_base(picked: &str) -> Result<String, JsError> {
    let picked: Vec<(String, Vec<String>)> = serde_json::from_str(picked).map_err(bad)?;
    Ok(json(&match fr_core::rebase::squash_base(&picked) {
        Ok(base) => serde_json::json!({ "base": base }),
        Err(error) => serde_json::json!({ "error": error }),
    }))
}

/// 「并入之前的提交」的候选：`impact` 是 `repo.impact` 的结果（见 [`fr_core::rebase::fixup_rows`]）。
#[wasm_bindgen]
pub fn fixup_rows(impact: &str) -> Result<String, JsError> {
    let impact: fr_core::repo::Impact = serde_json::from_str(impact).map_err(bad)?;
    Ok(json(&fr_core::rebase::fixup_rows(impact)))
}

/// 新建工作树默认放在哪（见 [`fr_core::worktree::default_path`]）。
#[wasm_bindgen]
pub fn worktree_default_path(repo: &str, branch: &str) -> String {
    fr_core::worktree::default_path(repo, branch)
}

/// 两个路径是不是同一个目录（见 [`fr_core::worktree::same_path`]）。
#[wasm_bindgen]
pub fn worktree_same_path(a: &str, b: &str) -> bool {
    fr_core::worktree::same_path(a, b)
}

/// 完整路径 `full` 在目录 `root` 里的话，相对它的路径（见 [`fr_core::term_link::within`]）。
#[wasm_bindgen]
pub fn path_within(root: &str, full: &str) -> Option<String> {
    fr_core::term_link::within(root, full)
}

/// 主机上的路径所在的目录（见 [`fr_core::term_link::parent_dir`]）。
#[wasm_bindgen]
pub fn path_parent(path: &str) -> String {
    fr_core::term_link::parent_dir(path)
}

/// 主机的 git（握手里报的 `git version …`）不低于这个版本；认不出算不够。
#[wasm_bindgen]
pub fn git_at_least(raw: &str, major: u32, minor: u32, patch: u32) -> bool {
    fr_core::git::parse_version(raw).is_some_and(|version| version >= (major, minor, patch))
}

/// 整理提交：清单（旧的在前，`[{id, action}]`，同 [`fr_core::rebase::Item`]）能不能交给 git；能就回空
/// 字符串，不能回原因（同电脑版）。
#[wasm_bindgen]
pub fn curate_check(items: &str) -> Result<String, JsError> {
    let items: Vec<fr_core::rebase::Item> = serde_json::from_str(items).map_err(bad)?;
    Ok(match fr_core::rebase::check(&items) {
        Ok(()) => String::new(),
        Err(problem) => problem.text().to_string(),
    })
}

/// 应用补丁对话框：`check` 是 `repo.patch.check` 的结果；`options` 是勾的选项 `{index, as_commits,
/// three_way}`；`staged`：暂存区里现在有东西。回各文件的样子、几个应用不上、为什么不能点「应用」。
#[wasm_bindgen]
pub fn patch_apply_view(check: &str, options: &str, staged: bool) -> Result<String, JsError> {
    use fr_core::patchfile::{Options, Prechecks, fit_label};
    #[derive(serde::Deserialize)]
    struct Picked {
        #[serde(default)]
        index: bool,
        #[serde(default)]
        as_commits: bool,
        #[serde(default)]
        three_way: bool,
    }
    let check: fr_core::repo::PatchCheck = serde_json::from_str(check).map_err(bad)?;
    let picked: Picked = serde_json::from_str(options).map_err(bad)?;
    let options = Options {
        index: picked.index,
        as_commits: picked.as_commits,
        three_way: picked.three_way,
    };
    let checks = Prechecks::from(&check);
    let files = check.files.clone().unwrap_or_default();
    let rows: Vec<serde_json::Value> = (files.iter())
        .map(|file| {
            let (label, tone) = fit_label(file, checks.fit(options, &file.path));
            let letter = match (file.created, file.deleted, &file.orig) {
                (true, _, _) => "A",
                (_, true, _) => "D",
                (_, _, Some(_)) => "R",
                _ => "M",
            };
            serde_json::json!({
                "path": file.path,
                "orig": file.orig,
                "lines": file.lines,
                "letter": letter,
                "label": label,
                "tone": tone,
            })
        })
        .collect();
    let (stuck, hard) = checks.trouble(options, &files);
    let error = match &check.files {
        None => Some(fr_core::tf!(
            "无法识别补丁：{said}",
            said = check.error.clone().unwrap_or_default()
        )),
        Some(list) if list.is_empty() => Some(fr_core::i18n::tr("补丁无改动。").to_string()),
        Some(_) => None,
    };
    let blocked = error
        .clone()
        .or_else(|| checks.blocked(options, &files, staged));
    Ok(json(&serde_json::json!({
        "files": rows,
        "stuck": stuck,
        "hard": hard,
        "error": error,
        "blocked": blocked,
    })))
}

/// 合并编辑器：内容拆成几处冲突（[`fr_core::conflict::Block`] 的数组，行从 0 起）；标记不完整时 `null`。
#[wasm_bindgen]
pub fn conflict_blocks(text: &str) -> String {
    json(&fr_core::conflict::parse(text))
}

/// 一段文字里有没有冲突标记。
#[wasm_bindgen]
pub fn conflict_has_marker(text: &str) -> bool {
    fr_core::conflict::has_marker(text)
}

/// 结果里改了一段：各处的位置（`[{start, end}]`，UTF-16）跟着挪。回 `{regions, touched}`。
#[wasm_bindgen]
pub fn conflict_transform(
    regions: &str,
    start: usize,
    old_end: usize,
    new_end: usize,
) -> Result<String, JsError> {
    let mut regions: Vec<std::ops::Range<usize>> = serde_json::from_str(regions).map_err(bad)?;
    let touched = fr_core::conflict::transform(&mut regions, start, old_end, new_end);
    Ok(json(
        &serde_json::json!({ "regions": regions, "touched": touched }),
    ))
}

/// 按钮把第 `ix` 处整个换成了长 `len` 的内容：各处新的位置。
#[wasm_bindgen]
pub fn conflict_replace(regions: &str, ix: usize, len: usize) -> Result<String, JsError> {
    let mut regions: Vec<std::ops::Range<usize>> = serde_json::from_str(regions).map_err(bad)?;
    fr_core::conflict::replace_region(&mut regions, ix, len);
    Ok(json(&regions))
}

/// 「找回提交」的列表：按读的顺序分几步交数据进来（见 [`recover::Recover`]）。
#[wasm_bindgen]
pub struct Recover {
    inner: recover::Recover,
}

#[wasm_bindgen]
impl Recover {
    /// `reflog`：`repo.reflog` 的 `items`；`deleted`：网页记的删掉的分支 `[{name, id, at}]`。
    #[wasm_bindgen(constructor)]
    pub fn new(reflog: &str, deleted: &str) -> Result<Recover, JsError> {
        let raws = serde_json::from_str(reflog).map_err(bad)?;
        let deleted = serde_json::from_str(deleted).map_err(bad)?;
        Ok(Recover {
            inner: recover::Recover::new(raws, deleted),
        })
    }

    pub fn deleted_ids(&self) -> String {
        json(&self.inner.deleted_ids())
    }

    /// `missing`：删掉的分支指着的、已被清理的提交（JSON 数组）。
    pub fn ask_ids(&self, missing: &str) -> Result<String, JsError> {
        let missing = serde_json::from_str(missing).map_err(bad)?;
        Ok(json(&self.inner.ask_ids(&missing)))
    }

    /// `subjects`：`{提交: 说明}`；`missing`、`off`：提交的数组；`spans`：`[[开始, 结束]]`（Unix 秒）。
    pub fn finish(
        &mut self,
        subjects: &str,
        missing: &str,
        off: &str,
        since: f64,
        spans: &str,
    ) -> Result<(), JsError> {
        let spans: Vec<(i64, i64)> = serde_json::from_str(spans).map_err(bad)?;
        self.inner.finish(
            serde_json::from_str(subjects).map_err(bad)?,
            serde_json::from_str(missing).map_err(bad)?,
            serde_json::from_str(off).map_err(bad)?,
            since as i64,
            &spans,
        );
        Ok(())
    }

    /// `rows`：`repo.dangling` 的 `items`。
    pub fn set_loose(&mut self, rows: &str) -> Result<(), JsError> {
        self.inner
            .set_loose(serde_json::from_str(rows).map_err(bad)?);
        Ok(())
    }

    /// 列表的各行（[`recover::Row`]）。
    pub fn rows(&self) -> String {
        json(&self.inner.rows())
    }
}

/// 仓库里的全部文件，文件页的过滤框在里面找。
#[wasm_bindgen]
pub struct FileIndex {
    index: files::Index,
}

#[wasm_bindgen]
impl FileIndex {
    /// `items`：`repo.files` 回的 `items`（JSON 数组）。
    #[wasm_bindgen(constructor)]
    pub fn new(items: &str) -> Result<FileIndex, JsError> {
        let files: Vec<String> = serde_json::from_str(items).map_err(bad)?;
        Ok(FileIndex {
            index: files::Index::new(files),
        })
    }

    /// 对得上的文件（[`files::Match`]），最多 300 个。`shown`：树上列着的文件，`[[路径, 是否被忽略], …]`。
    pub fn filter(&self, typed: &str, shown: &str) -> String {
        let shown: Vec<(String, bool)> = serde_json::from_str(shown).unwrap_or_default();
        json(&self.index.filter(typed, &shown))
    }
}

/// Git 页「选择文件」（同电脑版 `file_picker.rs`）：跟踪着的文件加各级目录（以 `/` 结尾）。
#[wasm_bindgen]
pub struct PickIndex {
    files: Vec<String>,
}

#[wasm_bindgen]
impl PickIndex {
    /// `items`：`repo.files` 回的 `items`（JSON 数组）。
    #[wasm_bindgen(constructor)]
    pub fn new(items: &str) -> Result<PickIndex, JsError> {
        let files: Vec<String> = serde_json::from_str(items).map_err(bad)?;
        Ok(PickIndex {
            files: fr_core::file_pick::with_dirs(files),
        })
    }

    /// `{ rows: [路径…], total: 匹配的总数 }`，最多 200 行。
    pub fn filter(&self, typed: &str) -> String {
        let needle = typed.trim().to_lowercase();
        let (rows, total) = fr_core::file_pick::filter(&self.files, &needle);
        json(&serde_json::json!({ "rows": rows, "total": total }))
    }
}

/// 命令面板（同电脑版 `command_palette.rs`）的搜索：清单交进来一次，每敲一个字问一次该列哪些行。每组列
/// 什么、选中以后做什么由界面定。
#[wasm_bindgen]
pub struct Palette {
    commands: Vec<PaletteCommand>,
    refs: Vec<String>,
    repos: Vec<String>,
    files: Vec<String>,
}

#[derive(Deserialize)]
struct PaletteCommand {
    name: String,
    group: String,
    #[serde(default)]
    off: bool,
    /// 在「最近用过」里排第几
    #[serde(default)]
    recent: Option<usize>,
    /// 没输入字时不列，用过的除外
    #[serde(default)]
    quiet: bool,
}

/// [`Palette::lines`] 回的：输入框里的字拆出来的范围、要找的字，和要画的行（项是各组清单里的下标）。
#[derive(Serialize)]
struct PaletteLines {
    scope: Option<fr_core::palette::Group>,
    query: String,
    lines: Vec<fr_core::palette::Line<usize>>,
}

#[wasm_bindgen]
impl Palette {
    /// `commands`：`[{name, group, off, recent}]`；`refs`：分支、标签的名字；`repos`：拿来找仓库的字（名字和路径）。
    #[wasm_bindgen(constructor)]
    pub fn new(commands: &str, refs: &str, repos: &str) -> Result<Palette, JsError> {
        Ok(Palette {
            commands: serde_json::from_str(commands).map_err(bad)?,
            refs: serde_json::from_str(refs).map_err(bad)?,
            repos: serde_json::from_str(repos).map_err(bad)?,
            files: Vec::new(),
        })
    }

    /// 仓库里的文件（`repo.files` 回的 `items`，最多 [`fr_core::palette::FILES_MAX`] 个）。
    pub fn set_files(&mut self, files: &str) -> Result<(), JsError> {
        self.files = serde_json::from_str(files).map_err(bad)?;
        Ok(())
    }

    /// 该画的行：`raw` 是输入框里的字，`picked` 是点上面的范围选的组（空的是全部），`expanded` 是点过
    /// 「另有 N 项」的组（JSON 数组）。
    pub fn lines(&self, raw: &str, picked: &str, expanded: &str) -> Result<String, JsError> {
        use fr_core::palette::{self, Group};
        let picked: Option<Group> = match picked {
            "" => None,
            some => Some(serde_json::from_value(serde_json::json!(some)).map_err(bad)?),
        };
        let expanded: Vec<Group> = serde_json::from_str(expanded).map_err(bad)?;
        let (scope, query) = palette::parse(raw, picked);
        let tokens = palette::tokens(&query);
        let keys: Vec<palette::CommandKey> = (self.commands.iter())
            .map(|command| palette::CommandKey {
                name: &command.name,
                group: &command.group,
                off: command.off,
                recent: command.recent,
                quiet: command.quiet,
            })
            .collect();
        let lines = palette::layout(scope, !tokens.is_empty(), &expanded, |group| match group {
            Group::Repos => palette::filter(&self.repos, &tokens),
            Group::Commands => palette::rank_commands(&keys, &tokens),
            Group::Refs => palette::rank_refs(&self.refs, &tokens),
            Group::Files => palette::rank_files(&self.files, &tokens),
        });
        Ok(json(&PaletteLines {
            scope,
            query,
            lines,
        }))
    }
}

/// 一台主机。
#[wasm_bindgen]
pub struct Host {
    board: Board,
    state: StateFeed,
    sessions: Items,
    archives: Items,
    tasks: Items,
    /// 常驻进程以 root 运行（握手时报的）
    root: bool,
    /// 直接连着的那台，不是经它连的
    here: bool,
    online: bool,
    /// 收到过主机的仓库、预设、SSH 主机这些（`state`）
    stated: bool,
}

#[wasm_bindgen]
impl Host {
    /// 头几样都是握手（`hello`）的结果里的；`here` 同 [`host_programs`]。
    #[wasm_bindgen(constructor)]
    pub fn new(os: &str, machine: &str, home: &str, root: bool, here: bool) -> Host {
        let windows = os == "windows";
        let mut board = Board::new(windows);
        board.set_machine(machine.to_string());
        board.set_home(home.to_string());
        Host {
            board,
            state: StateFeed::new(windows),
            sessions: Items::default(),
            archives: Items::default(),
            tasks: Items::default(),
            root,
            here,
            online: true,
            stated: false,
        }
    }

    /// 收到过主机的仓库、预设、SSH 主机这些没有：没收到时表里空着不算没有。
    pub fn has_store(&self) -> bool {
        self.stated
    }

    /// 连着没有：断开时状态都写成不确定。
    pub fn set_online(&mut self, online: bool) {
        self.online = online;
    }

    /// `events.subscribe` 推来的一条。返回是哪个主题（`state`、`sessions`、`archives`、`tasks`）。
    pub fn event(&mut self, text: &str) -> Result<String, JsError> {
        let event: Event = serde_json::from_str(text).map_err(bad)?;
        let topic = event.topic;
        self.apply(event).map_err(bad)?;
        Ok(serde_json::to_value(topic)
            .ok()
            .and_then(|value| value.as_str().map(str::to_string))
            .unwrap_or_default())
    }

    /// 在这个浏览器里看了这个会话。
    pub fn see(&mut self, id: &str) {
        self.board.see(id);
    }

    /// 这边看过、主机还不知道的会话（`session.seen` 的 `ids`），见 [`fr_front::board::Board::tell_seen`]。
    pub fn tell_seen(&mut self) -> Vec<String> {
        self.board.tell_seen()
    }

    /// 按仓库分好组的会话。
    pub fn groups(&self) -> String {
        json(&self.board.groups(self.online))
    }

    /// 归档，按仓库分组。
    pub fn archive_groups(&self) -> String {
        json(&self.board.archive_groups())
    }

    /// 要人处理的、有新回复的各有几个：`[要处理, 新回复]`。
    pub fn counts(&self) -> Vec<u32> {
        let (needs, unread) = self.board.counts(self.online);
        vec![needs, unread]
    }

    /// 待查看的会话（通知、标签页标题上的数字）。`host`、`name`：这台主机的编号和名称，原样写进每一行。
    pub fn waiting(&self, host: &str, name: &str) -> String {
        json(&self.board.waiting_rows(host, name))
    }

    /// 定时任务，照主机上的先后（同电脑版；手机把要处理的排在前面）。
    pub fn tasks(&self) -> String {
        let mut views = self.board.tasks(self.online);
        let order = &self.board.task_file().tasks;
        views.sort_by_key(|view| order.iter().position(|task| task.id == view.id));
        json(&views)
    }

    /// Git、文件页的仓库标签行（[`tab_row::TabRow`]）：`pinned`、`order` 是这一组记下的先后（JSON）；
    /// `opened` 是这个浏览器开过的仓库（JSON，不在清单里的也给标签）。
    pub fn tab_row(
        &self,
        pick: &str,
        pinned: &str,
        order: &str,
        current: Option<String>,
        opened: Option<String>,
    ) -> Result<String, JsError> {
        let pinned: Vec<String> = serde_json::from_str(pinned).map_err(bad)?;
        let order: Vec<String> = serde_json::from_str(order).map_err(bad)?;
        let opened: Vec<String> = match opened {
            Some(text) => serde_json::from_str(&text).map_err(bad)?,
            None => Vec::new(),
        };
        Ok(json(&self.board.tab_row(
            pick,
            &pinned,
            &order,
            current.as_deref(),
            &opened,
        )))
    }

    /// 拖着标签排完的先后（[`tab_row::Order`]）；落回原处、挪不了的是 `undefined`。
    #[allow(clippy::too_many_arguments)]
    pub fn tab_move(
        &self,
        pick: &str,
        pinned: &str,
        order: &str,
        current: Option<String>,
        dragged: &str,
        target: &str,
        after: bool,
        opened: Option<String>,
    ) -> Result<Option<String>, JsError> {
        let pinned: Vec<String> = serde_json::from_str(pinned).map_err(bad)?;
        let order: Vec<String> = serde_json::from_str(order).map_err(bad)?;
        let opened: Vec<String> = match opened {
            Some(text) => serde_json::from_str(&text).map_err(bad)?,
            None => Vec::new(),
        };
        Ok(self
            .board
            .tab_move(
                pick,
                &pinned,
                &order,
                current.as_deref(),
                &opened,
                dragged,
                target,
                after,
            )
            .map(|order| json(&order)))
    }

    /// 仓库在哪个工作区里（id；都不在是 `-`）。
    pub fn tab_group_of(&self, repo: &str) -> String {
        self.board.tab_group_of(repo)
    }

    /// 新建会话能选的仓库、目录。
    pub fn repos(&self) -> String {
        json(&self.board.repo_views())
    }

    /// 主机上存的那一份（仓库、工作区、预设、名单），原样给界面。
    pub fn store(&self) -> String {
        json(self.board.store())
    }

    /// 那一份的版本（每改一次加一）。
    pub fn store_version(&self) -> f64 {
        self.board.store().version as f64
    }

    /// 「会话互联」一节（[`fr_front::interlink::InterlinkPage`]）。
    pub fn interlink(&self) -> String {
        json(&fr_front::interlink::page(self.board.store()))
    }

    /// 改编号时输入框下面写的（[`fr_front::interlink::CodeCheck`]）。
    pub fn code_check(&self, typed: &str) -> String {
        json(&fr_front::interlink::check(self.board.store(), typed))
    }

    /// 会话号指的会话（[`fr_front::interlink::NumberAt`]）；不认得那台主机的没有。
    pub fn locate_number(&self, number: &str) -> Option<String> {
        fr_front::interlink::locate(self.board.store(), number).map(|at| json(&at))
    }

    /// 管理此主机的仓库页（[`manage::ReposPage`]）：`filter` 是筛选的键。
    pub fn repos_page(&self, filter: &str) -> String {
        json(&self.board.repos_page(filter, self.online))
    }

    /// 新建工作区：`{id, ops}`，`repo` 给了一并加进去。
    pub fn workspace_new(&self, name: &str, repo: Option<String>) -> String {
        json(&self.board.workspace_new(name, repo.as_deref()))
    }

    /// 工作区改名要发的动作。
    pub fn workspace_rename(&self, id: &str, name: &str) -> String {
        json(&self.board.workspace_rename(id, name))
    }

    /// 删工作区要发的动作；最后一个不能删。
    pub fn workspace_remove(&self, id: &str) -> Result<String, JsError> {
        self.board
            .workspace_remove(id)
            .map(|ops| json(&ops))
            .map_err(bad)
    }

    /// 仓库加进（`on`）、移出工作区要发的动作。
    pub fn workspace_member(&self, id: &str, repo: &str, on: bool) -> String {
        json(&self.board.workspace_member(id, repo, on))
    }

    /// 仓库改名要发的动作（空的、和目录名一样的是去掉名字）。
    pub fn repo_rename(&self, path: &str, name: &str) -> String {
        json(&self.board.repo_rename(path, name))
    }

    /// 仓库从列表里移除要发的动作。
    pub fn repo_remove(&self, path: &str) -> String {
        json(&self.board.repo_remove(path))
    }

    /// 几个仓库（子仓库）显示的名字（JSON 的路径表进，名字表出）。
    pub fn repo_labels(&self, paths: &str) -> Result<String, JsError> {
        let paths: Vec<String> = serde_json::from_str(paths).map_err(bad)?;
        Ok(json(&self.board.repo_labels(&paths)))
    }

    /// 列表里的这个会话（`TermInfo`）；没有是 `undefined`。
    pub fn session(&self, id: &str) -> Option<String> {
        self.board.info(id).map(json)
    }

    /// 会话开在哪（登记的仓库，或它开在的目录）：对话回复里的相对路径从这里算。
    pub fn session_root(&self, id: &str) -> Option<String> {
        self.board.root_of(id)
    }

    /// 主机上的路径写给人看：主目录里的写 `~/…`（见 [`fr_core::dir::spell`]）。
    pub fn spell(&self, path: &str) -> String {
        fr_core::dir::spell(path, self.board.home(), self.board.windows())
    }

    /// 会话的「⋯」里有什么。`caps`：主机的能力（握手回的）。
    pub fn session_actions(&self, id: &str, caps: Vec<String>) -> Option<String> {
        start::session_actions(&self.board, id, |cap| caps.iter().any(|one| one == cap))
            .map(|actions| json(&actions))
    }

    /// 「概览」里谁在占着（[`fr_front::uses::UsesView`]）：`uses` 是 `system.uses` 的一份，`info` 是最近一份
    /// `system.watch`（没有是空的），`look` 是搜的、点开的（[`fr_front::uses::Look`]）。
    pub fn uses_view(&self, uses: &str, look: &str, caps: Vec<String>) -> Result<String, JsError> {
        let uses = serde_json::from_str(uses).map_err(bad)?;
        let look = serde_json::from_str(look).map_err(bad)?;
        let can = |cap: &str| caps.iter().any(|one| one == cap);
        let tag = |term: &str| self.board.tag(term, can);
        Ok(json(&fr_front::uses::view(&uses, &look, tag)))
    }

    /// 新建页的选项：预设、仓库、工作区。
    pub fn new_form(&self) -> String {
        json(&start::new_form(&self.board))
    }

    /// 新建页「运行环境」一项画什么（[`fr_front::runner::RunnerLook`]，见 [`start::new_runner`]）。`now`：填到
    /// 哪了（[`fr_front::task_edit::Filling`] 的 JSON，没动过的是 `null`）。
    pub fn new_runner(
        &self,
        preset: &str,
        now: &str,
        dir: &str,
        tree: bool,
    ) -> Result<String, JsError> {
        let now: Option<fr_front::task_edit::Filling> = serde_json::from_str(now).map_err(bad)?;
        let look = start::new_runner(&self.board, preset, now.as_ref(), dir, tree);
        look.map(|look| json(&look)).map_err(bad)
    }

    /// 预设能选的模型从哪来：`{kind: "ready", choices}`，或者 `{kind: "ask", call}` 要界面去问，问到的
    /// 交给 [`Host::models_from`]。
    pub fn models(
        &self,
        preset: &str,
        chat: bool,
        refresh: bool,
        wait: bool,
    ) -> Result<String, JsError> {
        let source = start::models(&self.board, preset, chat, refresh, wait);
        source.map(|source| json(&source)).map_err(bad)
    }

    pub fn models_from(&self, preset: &str, chat: bool, result: &str) -> Result<String, JsError> {
        let result = serde_json::from_str(result).map_err(bad)?;
        (start::models_from(&self.board, preset, chat, result).map(|choices| json(&choices)))
            .map_err(bad)
    }

    /// 新建、编辑定时任务的表单里先填好的（[`task_form::Draft`]）；`id` 空着是新建。
    pub fn task_draft(&self, id: &str) -> Result<String, JsError> {
        (task_form::draft(&self.board, id).map(|draft| json(&draft))).map_err(bad)
    }

    /// 任务详情里写的触发器（[`fr_core::tasks::TriggerLook`]）：`triggers` 是 `task.triggers` 回的；没挂的是
    /// `null`。
    pub fn task_trigger(&self, id: &str, triggers: &str) -> Result<String, JsError> {
        let triggers: fr_core::tasks::Triggers = serde_json::from_str(triggers).map_err(bad)?;
        Ok(json(
            &(self.board.task_def(id)).and_then(|task| triggers.look(task)),
        ))
    }

    /// 任务详情的「尚未信任」提示要问的（[`task_form::TrustLook`]）；不用问的是 `null`。
    pub fn task_trust(&self, id: &str) -> String {
        json(&task_form::trust_look(&self.board, id))
    }

    /// 「信任此目录」成功后任务要发的 `task.apply` 动作（JSON 数组，可能是空的）。
    pub fn task_trust_ops(&self, id: &str) -> String {
        json(&task_form::trust_ops(&self.board, id))
    }

    /// 运行 `run` 转为普通会话以后终端叫什么（[`task_form::detach_label`]）；运行没了的是空的。
    pub fn task_detach_label(&self, run: &str) -> String {
        task_form::detach_label(&self.board, run).unwrap_or_default()
    }

    /// 「设为定时任务…」先填好的：照会话 `session` 新建，带入仓库 `repo`。
    pub fn task_draft_from(&self, session: &str, repo: &str) -> Result<String, JsError> {
        (task_form::draft_from(&self.board, session, repo).map(|draft| json(&draft))).map_err(bad)
    }

    /// 表单跟着填的内容变的选项和说明（[`task_form::Look`]）。`host`：这台主机的名称。
    pub fn task_look(&self, draft: &str, host: &str) -> Result<String, JsError> {
        let draft: task_form::Draft = serde_json::from_str(draft).map_err(bad)?;
        Ok(json(&task_form::look(&self.board, &draft, host, self.root)))
    }

    /// 「保存」要调的和存的是哪个任务：`{ok}`（[`task_form::Save`]）；填得不对的是 [`task_form::Miss`]。
    /// `millis`：现在。
    pub fn task_save(&self, draft: &str, millis: f64) -> Result<String, JsError> {
        let draft: task_form::Draft = serde_json::from_str(draft).map_err(bad)?;
        let saved = task_form::save(&self.board, &draft, self.root, millis as u64);
        Ok(match saved {
            Ok(save) => json(&serde_json::json!({ "ok": save })),
            Err(miss) => json(&miss),
        })
    }

    /// 不选仓库时请主机建临时目录要调的。
    pub fn dir_ask(&self, preset: &str) -> Result<String, JsError> {
        (start::dir_ask(&self.board, preset).map(|call| json(&call))).map_err(bad)
    }

    /// 「开始」要调的（`chat.open` 或 `term.open`）。`request`：[`start::NewRequest`]；`dir`：仓库、目录
    /// （不选仓库的是主机刚建的）；`listed`：`session.list` 问来的各会话的 `key`（JSON 数组）。
    pub fn start(
        &self,
        request: &str,
        dir: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let request: start::NewRequest = serde_json::from_str(request).map_err(bad)?;
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (start::start(&self.board, &request, dir, listed, cols, rows).map(|call| json(&call)))
            .map_err(bad)
    }

    /// 工作树设置页的表单：[`manage::WorktreeForm`]。
    pub fn worktree_form(&self, path: &str) -> String {
        json(&self.board.worktree_form(path))
    }

    /// 新建页选「新工作树」时名称下面那一行：建在哪（[`Board::tree_path`]）。
    pub fn tree_path(&self, repo: &str, branch: &str) -> String {
        self.board.tree_path(repo, branch)
    }

    /// 保存工作树设置要做的（`ops`，没变是空的）。`typed`：表单（`WorktreeSetup` 的 JSON）；`after_only`：
    /// 只改「会话结束后」。
    pub fn worktree_save(
        &self,
        path: &str,
        typed: &str,
        after_only: bool,
    ) -> Result<String, JsError> {
        let typed = serde_json::from_str(typed).map_err(bad)?;
        Ok(json(&self.board.worktree_save(path, typed, after_only)))
    }

    /// `worktree.list` 的 `items` 算成表格的行：[`manage::WorktreeRow`]。
    pub fn worktree_rows(&self, repo: &str, items: &str) -> Result<String, JsError> {
        let items = serde_json::from_str(items).map_err(bad)?;
        Ok(json(&self.board.worktree_rows(repo, items)))
    }

    /// 在临时目录 `dir` 开终端运行 AI 程序的安装、更新、登录命令要调的。
    #[allow(clippy::too_many_arguments)]
    pub fn program_run(
        &self,
        dir: &str,
        program: &str,
        name: &str,
        command: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (self
            .board
            .program_run(dir, program, name, command, listed, (cols, rows)))
        .map(|call| json(&call))
        .map_err(bad)
    }

    /// 常驻进程页：[`daemon::DaemonView`]。`status`：`daemon.status` 问来的（JSON），还没问到是空字符串；
    /// `caps`：握手报的能力（JSON 数组）。
    pub fn daemon_view(
        &self,
        status: &str,
        host: &str,
        windows: bool,
        caps: &str,
    ) -> Result<String, JsError> {
        let status: Option<fr_core::protocol::DaemonStatus> = match status.is_empty() {
            true => None,
            false => Some(serde_json::from_str(status).map_err(bad)?),
        };
        let caps: Vec<String> = serde_json::from_str(caps).map_err(bad)?;
        Ok(json(&self.board.daemon_view(
            status.as_ref(),
            host,
            windows,
            &caps,
        )))
    }

    pub fn set_awake(&self, on: bool) -> String {
        json(&self.board.set_awake(on))
    }

    /// 在不在通知区显示图标。
    pub fn set_tray(&self, on: bool) -> String {
        json(&self.board.set_tray(on))
    }

    /// 休眠开关和时长（`after` 是 0 时只切开关）。
    pub fn set_sleep(&self, on: bool, after: u32) -> String {
        json(&self.board.set_sleep(on, after))
    }

    /// 查询额度的开关、间隔和能选的。
    pub fn quota_setting(&self) -> String {
        json(&self.board.quota_setting())
    }

    /// 额度的开关和间隔（`every` 是 0 时只切开关）。
    pub fn set_quota(&self, on: bool, every: u32) -> String {
        json(&self.board.set_quota(on, every))
    }

    /// 额度重置后自动继续。
    pub fn set_go_on(&self, on: bool) -> String {
        json(&self.board.set_go_on(on))
    }

    /// 自动更新官方插件。
    pub fn plugin_auto(&self) -> bool {
        !self.board.store().plugin_auto_off
    }

    pub fn set_plugin_auto(&self, on: bool) -> String {
        json(&self.board.set_plugin_auto(on))
    }

    pub fn set_opencode_standalone(&self, on: bool) -> String {
        json(&self.board.set_opencode_standalone(on))
    }

    /// 预设页：[`presets::PresetsPage`]。
    pub fn presets_page(&self) -> String {
        json(&self.board.presets_page())
    }

    /// 「默认运行」改成 `id`（空的是只开 shell）要做的。
    pub fn preset_set_default(&self, id: &str) -> String {
        json(&self.board.preset_set_default(id))
    }

    /// 「用在哪几台」里点了 `pick`（`all`、`none`、机器标识）。
    pub fn preset_pick_host(&self, id: &str, pick: &str) -> String {
        json(&self.board.preset_pick_host(id, pick))
    }

    /// 第 `from` 个拖到第 `index` 个前面。
    pub fn preset_move(&self, from: usize, index: usize) -> String {
        json(&self.board.preset_move(from, index))
    }

    /// 删以前记下来的（[`presets::HeldPreset`]），撤销时交给 [`Self::preset_put_back`]。
    pub fn preset_held(&self, id: &str) -> String {
        json(&self.board.preset_held(id))
    }

    pub fn preset_put_back(&self, held: &str) -> Result<String, JsError> {
        let held = serde_json::from_str(held).map_err(bad)?;
        Ok(json(&self.board.preset_put_back(held)))
    }

    pub fn preset_delete(&self, id: &str) -> String {
        json(&self.board.preset_delete(id))
    }

    pub fn preset_add_example(&self, index: usize) -> String {
        json(&self.board.preset_add_example(index))
    }

    /// 表单一开始填的（`Preset` 的 JSON）：`id` 空的是新加的；`copy` 是「复制为新预设」。
    pub fn preset_draft(&self, id: &str, copy: bool) -> String {
        json(&self.board.preset_draft(id, copy))
    }

    /// 表单现在填的算出来的：[`presets::FormView`]。`homes`：`preset.homes` 问来的 `items`（JSON），还没
    /// 问到是空字符串。
    pub fn preset_form(&self, draft: &str, homes: &str, asking: bool) -> Result<String, JsError> {
        let draft = serde_json::from_str(draft).map_err(bad)?;
        let homes = match homes.is_empty() {
            true => None,
            false => Some(serde_json::from_str(homes).map_err(bad)?),
        };
        Ok(json(&self.board.preset_form(draft, homes, asking)))
    }

    /// 保存表单要做的；填得不对报错（说明）。
    pub fn preset_save(&self, draft: &str) -> Result<String, JsError> {
        let draft = serde_json::from_str(draft).map_err(bad)?;
        (self.board.preset_save(draft).map(|ops| json(&ops))).map_err(bad)
    }

    /// 「运行命令…」勾了「同时存为预设」：存这条命令要做的（`state.apply` 的 `ops`）。
    pub fn preset_add_command(&self, command: &str) -> String {
        json(&self.board.preset_add_command(command))
    }

    /// 「新建终端」菜单列的：[`start::TermChoices`]。
    pub fn term_choices(&self) -> String {
        json(&start::term_choices(&self.board))
    }

    /// 出现在 `place`（commit、branch、file）右键菜单里的自定义命令。
    pub fn custom_commands(&self, place: &str) -> String {
        json(&start::custom_commands(&self.board, place))
    }

    /// 运行自定义命令 `id`：`{term: 调用}` 或 `{background: 命令}`（见 [`start::custom_run`]）。`vars` 是
    /// `{sha, branch, file, repo, remote}`，`os`、`shell` 是握手里的。
    #[allow(clippy::too_many_arguments)]
    pub fn custom_run(
        &self,
        id: &str,
        vars: &str,
        dir: &str,
        listed: &str,
        cols: u16,
        rows: u16,
        os: &str,
        shell: &str,
    ) -> Result<String, JsError> {
        let vars: start::CustomVars = serde_json::from_str(vars).map_err(bad)?;
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (start::custom_run(&self.board, id, vars, dir, listed, cols, rows, os, shell))
            .map(|run| json(&run))
            .map_err(bad)
    }

    /// 在 `dir` 开一个终端要调的 `term.open`（`what` 见 [`start::open_term`]）。
    pub fn open_term(
        &self,
        dir: &str,
        what: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (start::open_term(&self.board, dir, what, listed, cols, rows).map(|call| json(&call)))
            .map_err(bad)
    }

    /// 「继续」一条归档要调的。
    pub fn continue_archive(
        &self,
        archive: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        call_json(start::continue_archive(
            &self.board,
            archive,
            listed,
            (cols, rows),
        ))
    }

    /// 程序 `program` 的对话 `conversation` 现在在哪（[`fr_front::talks::TalkOpen`]）。
    pub fn talk_open(&self, program: &str, conversation: &str) -> String {
        json(&fr_front::talks::opened(&self.board, program, conversation))
    }

    /// 「继续」一个外部对话要调的：`talk` 是 [`talks::TalkSearch::outside`] 给的。
    pub fn continue_outside(
        &self,
        talk: &str,
        listed: &str,
        cols: u16,
        rows: u16,
    ) -> Result<String, JsError> {
        let talk = serde_json::from_str(talk).map_err(bad)?;
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        call_json(start::continue_outside(
            &self.board,
            &talk,
            listed,
            (cols, rows),
        ))
    }

    /// 问额度要带的参数（`quota.get`）；这台主机上没有能查额度的预设是 `undefined`。
    pub fn quota_ask(&self, refresh: bool) -> Option<String> {
        quota::ask(&self.board, refresh).map(|ask| json(&ask))
    }

    /// `quota.get` 问到的排成行。
    pub fn quota_rows(&self, result: &str) -> Result<String, JsError> {
        let got: fr_core::quota::Quota = serde_json::from_str(result).map_err(bad)?;
        Ok(json(&quota::rows(&self.board, &got)))
    }

    /// 会话 `id` 用的哪个登录（交给 [`Self::quota_current`]）；不用额度的是 `undefined`。
    pub fn quota_using(&self, id: &str) -> Option<String> {
        quota::using(&self.board, id).map(|using| json(&using))
    }

    /// 收起时写哪一行。`result` 是问到的，还没问到时不给；`using` 是 [`Self::quota_using`] 的，还没看过用额度的
    /// 会话时不给。
    pub fn quota_current(
        &self,
        result: Option<String>,
        using: Option<String>,
    ) -> Result<String, JsError> {
        let got: Option<fr_core::quota::Quota> =
            (result.map(|text| serde_json::from_str(&text)).transpose()).map_err(bad)?;
        let using: Option<fr_core::quota::Using> =
            (using.map(|text| serde_json::from_str(&text)).transpose()).map_err(bad)?;
        Ok(json(&quota::current(
            &self.board,
            got.as_ref(),
            using.as_ref(),
        )))
    }

    /// 头一次读额度时照预设排的行（名字和图标）。
    pub fn quota_pending(&self) -> String {
        json(&quota::pending(&self.board))
    }

    /// 定时任务的一次运行在哪：`[仓库, 工作目录]`；没有这次运行是空的。
    pub fn run_dirs(&self, run: &str) -> Vec<String> {
        (self.board.task_run(run))
            .map(|run| self.board.run_dirs(run).into())
            .map_or_else(Vec::new, |dirs: [String; 2]| dirs.to_vec())
    }

    /// 一次运行存下的画面多大（没记的是 120×36）：`[列, 行]`。
    pub fn run_size(&self, run: &str) -> Vec<u16> {
        match (self.board.task_run(run)).filter(|run| run.cols > 0 && run.rows > 0) {
            Some(run) => vec![run.cols, run.rows],
            None => vec![120, 36],
        }
    }

    /// 休眠的、归档的（`archive:` 加归档的编号）终端、任务结束了的运行（`run:` 加运行的编号）存下的画面换成
    /// 显示程序自己存的对话（`term.transcript`，见 [`fr_core::protocol::TermSlept::transcript`]）时：那个
    /// 程序（JSON）；不换是 `undefined`。`chat`：这个会话选的是看对话。
    pub fn transcript_agent(&self, term: &str, chat: bool) -> Option<String> {
        use fr_core::protocol::{ARCHIVE_TERM, RUN_TERM};
        let agent = if let Some(id) = term.strip_prefix(ARCHIVE_TERM) {
            self.board.archive(id)?.transcript(chat)?
        } else if let Some(id) = term.strip_prefix(RUN_TERM) {
            self.board.task_run(id)?.transcript(chat)?
        } else {
            self.board.info(term)?.slept.as_ref()?.transcript(chat)?
        };
        Some(json(&agent))
    }

    /// 一条归档存下的画面多大（没记的是 120×36）：`[列, 行]`。
    pub fn archive_size(&self, archive: &str) -> Vec<u16> {
        match (self.board.archive(archive)).filter(|info| info.cols > 0 && info.rows > 0) {
            Some(info) => vec![info.cols, info.rows],
            None => vec![120, 36],
        }
    }

    // ---------- 远程页（见 ssh.rs）。`millis`、`salt` 是新 id 用的现在的毫秒数和随机数 ----------

    /// 左栏的 SSH 终端，按主机分（[`ssh::TermHost`]）。`ended` 是这个浏览器记下的、列表里没了的
    /// （[`ssh::Ended`] 的数组），`open` 是它开着的文件、网页视图（[`ssh::OpenView`] 的数组）。
    pub fn ssh_terms(&self, ended: &str, open: &str) -> Result<String, JsError> {
        let ended: Vec<ssh::Ended> = serde_json::from_str(ended).map_err(bad)?;
        let open: Vec<ssh::OpenView> = serde_json::from_str(open).map_err(bad)?;
        Ok(json(&self.board.ssh_terms(self.online, &ended, &open)))
    }

    /// 打开着的主机 `id` 的顶栏（[`ssh::HostHead`]）。
    pub fn ssh_head(&self, id: &str) -> Option<String> {
        Some(json(&self.board.ssh_head(id)?))
    }

    /// 主机页（[`ssh::HostsView`]）：`scope` 是 `all`、`recent`、`loose` 或分组的 id；`me` 是这台主机的名称。
    pub fn ssh_hosts(&self, scope: &str, search: &str, way: &str, me: &str) -> String {
        json(&(self.board).ssh_hosts((scope, search, way), self.online, me))
    }

    /// 各台主机经哪台、上次什么时候连的（[`hosts::Note`]，按 id）；`me`、`now` 同 [`Host::ssh_detail`]。
    pub fn ssh_notes(&self, me: &str, now: f64) -> String {
        let (store, machine) = (self.board.store(), self.board.machine());
        json(&hosts::notes(store, machine, me, now as u64))
    }

    /// 移除主机 `id` 以后改为直接连接的主机的名称（JSON 数组）。
    pub fn ssh_rerouted(&self, id: &str) -> String {
        json(&ssh::rerouted(self.board.store(), id))
    }

    /// 粘进主机地址的一整串拆成 `[主机, 用户名, 端口]`；拆不出来是 `undefined`。
    pub fn ssh_split_pasted(&self, text: &str) -> Option<String> {
        let target = ssh::split_pasted(text)?;
        Some(json(&[target.host, target.user, target.port]))
    }

    /// 主机详情（[`ssh::HostDetail`]）。`me` 是这台主机的名称，`now` 是现在（Unix 秒），`stored` 是它存着的
    /// 密码类（[`remote::Stored`]）。
    pub fn ssh_detail(
        &self,
        id: &str,
        me: &str,
        now: f64,
        stored: &str,
    ) -> Result<Option<String>, JsError> {
        let stored = serde_json::from_str(stored).map_err(bad)?;
        let detail = (self.board).ssh_detail(id, me, now as u64, self.online, &stored);
        Ok(detail.map(|detail| json(&detail)))
    }

    /// 「添加主机」时能选的连接方式（[`remote::RemoteWay`] 的数组），SSH 在最前。
    pub fn remote_ways(&self) -> String {
        json(&remote::ways(self.board.machine()))
    }

    /// 插件的连接方式 `way` 的主机表单（[`remote::RemoteFormView`]）：`id` 是改的那台，空的是新建、放进分组
    /// `group`；`stored` 是它存着的密码类（[`remote::Stored`]）。没有这种连接方式的是 undefined。
    pub fn remote_form(
        &self,
        way: &str,
        id: &str,
        group: &str,
        stored: &str,
    ) -> Result<Option<String>, JsError> {
        let stored = serde_json::from_str(stored).map_err(bad)?;
        let store = self.board.store();
        let machine = self.board.machine();
        let view = remote::open_form(store, machine, way, store.host(id), group, &stored);
        Ok(view.map(|view| json(&view)))
    }

    /// 上面的表单（[`remote::RemoteForm`]）写成主机（[`ssh::Saved`]）；填得不对的报原因。`base` 是打开表单时
    /// 的样子，空串是没有。
    pub fn remote_save(
        &self,
        form: &str,
        base: &str,
        stored: &str,
        millis: f64,
        salt: u16,
    ) -> Result<String, JsError> {
        let form: remote::RemoteForm = serde_json::from_str(form).map_err(bad)?;
        let base: Option<remote::RemoteForm> = match base {
            "" => None,
            base => Some(serde_json::from_str(base).map_err(bad)?),
        };
        let stored = serde_json::from_str(stored).map_err(bad)?;
        let store = self.board.store();
        let id = match store.host(&form.id) {
            Some(old) => old.id.clone(),
            None => ssh::new_id(store, 'h', millis as u64, salt),
        };
        let machine = self.board.machine();
        let host = remote::save_form(store, machine, &form, base.as_ref(), &stored, &id);
        Ok(json(&ssh::Saved::of(host.map_err(bad)?)))
    }

    /// 照正填着的试一次的参数（`plugin.connect.test`）；填得不对的报原因。
    pub fn remote_test(&self, form: &str, stored: &str) -> Result<String, JsError> {
        let form = serde_json::from_str(form).map_err(bad)?;
        let stored = serde_json::from_str(stored).map_err(bad)?;
        let ask = remote::test_form(self.board.machine(), &form, &stored);
        Ok(json(&ask.map_err(bad)?))
    }

    /// 表单旁边的连接路径（[`remote::RemoteStop`] 的数组）：`origin` 是这台主机的名称。
    pub fn remote_stops(&self, form: &str, origin: &str) -> Result<String, JsError> {
        let form = serde_json::from_str(form).map_err(bad)?;
        let (store, machine) = (self.board.store(), self.board.machine());
        Ok(json(&remote::stops(store, machine, &form, origin)))
    }

    /// 自动列出的主机 `id` 另存一份（[`ssh::Saved`]）；不是列出来的是 undefined。
    pub fn remote_keep(
        &self,
        id: &str,
        name: &str,
        group: &str,
        millis: f64,
        salt: u16,
    ) -> Option<String> {
        let store = self.board.store();
        let new = ssh::new_id(store, 'h', millis as u64, salt);
        let host = remote::keep(store, id, &new, name, group)?;
        Some(json(&ssh::Saved::of(host)))
    }

    /// 导入读到的各个文件夹（JSON：路径的数组）在主机表里还没有：「新分组」（JSON：布尔的数组）。
    pub fn ssh_import_fresh(&self, folders: &str) -> Result<String, JsError> {
        let folders: Vec<Vec<String>> = serde_json::from_str(folders).map_err(bad)?;
        Ok(json(&ssh_port::fresh(self.board.store(), &folders)))
    }

    /// 导出对话框（[`ssh_port::ExportView`]）：`group` 是主机页选着的分组（没有是空的），`picked` 是选着的
    /// 主机（JSON），`scope` 是选的范围，`format` 是格式，`saved` 是存着密码的主机（JSON）。
    pub fn ssh_export_view(
        &self,
        group: &str,
        picked: &str,
        scope: &str,
        format: &str,
        saved: &str,
    ) -> Result<String, JsError> {
        let picked: Vec<String> = serde_json::from_str(picked).map_err(bad)?;
        let saved: Vec<String> = serde_json::from_str(saved).map_err(bad)?;
        let format: fr_core::protocol::ExportFormat =
            serde_json::from_value(serde_json::Value::String(format.into())).map_err(bad)?;
        let group = (!group.is_empty()).then_some(group);
        Ok(json(&ssh_port::export_view(
            self.board.store(),
            group,
            &picked,
            scope,
            format,
            &saved,
        )))
    }

    /// 「主机」页（[`fr_front::sync::HostsBoard`]）；`status` 是 `sync.status` 的结果，`now` 是现在（Unix 毫秒），
    /// `offset` 是浏览器所在时区比 UTC 快几分钟。
    pub fn hosts_board(&self, status: &str, now: f64, offset: i32) -> Result<String, JsError> {
        let status: fr_core::sync::Status = serde_json::from_str(status).map_err(bad)?;
        let now = now as u64;
        let clock = fr_front::sync::Clock { now, offset };
        let board = fr_front::sync::board(self.board.store(), &status, clock);
        Ok(json(&board))
    }

    /// 用在哪几台（[`fr_core::span::Span`]）写成标签（[`fr_front::sync::HostTags`]）；`key` 是这一条在账上的键，新加的是空的。
    pub fn host_tags(&self, key: &str, span: &str) -> Result<String, JsError> {
        let span = serde_json::from_str(span).map_err(bad)?;
        let (store, me) = (self.board.store(), self.board.machine());
        Ok(json(&fr_front::sync::host_tags(store, me, key, &span)))
    }

    /// 设置里选的 shell 哪几台没装；都有的是空的。
    pub fn shell_note(&self) -> String {
        fr_core::sync_view::shell_note(self.board.store(), self.board.machine())
    }

    /// 用在哪几台里有没有连着的这台。
    pub fn span_here(&self, span: &str) -> Result<bool, JsError> {
        let span: fr_core::span::Span = serde_json::from_str(span).map_err(bad)?;
        Ok(span.on(self.board.machine()))
    }

    /// 菜单里点了 `pick`（`all`、`none`、机器标识）以后用在哪几台。
    pub fn host_picked(&self, span: &str, pick: &str) -> Result<String, JsError> {
        let span = serde_json::from_str(span).map_err(bad)?;
        let (store, me) = (self.board.store(), self.board.machine());
        Ok(json(&fr_front::sync::picked(store, me, &span, pick)))
    }

    /// 同步的情况变过几次：变了就再问一次 `sync.status`。
    pub fn sync_turn(&self) -> f64 {
        self.board.store().sync as f64
    }

    /// 主机表单（[`ssh::FormView`]）：`id` 为空是新建，放进分组 `group`；`home` 是这台主机的名称。
    pub fn ssh_form(&self, id: &str, group: &str, home: &str) -> String {
        json(&self.board.ssh_form(id, group, home))
    }

    /// 选了分组 `group`、连接路径 `route` 时用户名、密钥、跳板机、连接路径留空用什么（[`ssh::Hints`]）；
    /// `id` 是改的那台。
    pub fn ssh_hints(&self, group: &str, id: &str, route: &str, home: &str) -> String {
        json(&self.board.ssh_hints(group, id, route, home))
    }

    /// 表单写成主机（[`ssh::Saved`]：`op` 交给 `state.apply`）；填得不对的报原因。`base` 是打开表单时的
    /// 样子（改已有的才有，空串是没有）：只套改过的字段。
    pub fn ssh_save(
        &self,
        form: &str,
        base: &str,
        millis: f64,
        salt: u16,
    ) -> Result<String, JsError> {
        let form: ssh::HostForm = serde_json::from_str(form).map_err(bad)?;
        let base: Option<ssh::HostForm> = match base {
            "" => None,
            base => Some(serde_json::from_str(base).map_err(bad)?),
        };
        let store = self.board.store();
        let saved =
            ssh::save_form(store, &form, base.as_ref(), millis as u64, salt).map_err(bad)?;
        Ok(json(&saved))
    }

    /// 复制一台主机（[`ssh::Saved`]）。
    pub fn ssh_duplicate(&self, id: &str, millis: f64, salt: u16) -> Option<String> {
        let saved = ssh::duplicate(self.board.store(), id, millis as u64, salt)?;
        Some(json(&saved))
    }

    /// 搜索框里的 `用户名@主机地址`：`{ id, op? }`（表里没有这个地址的要先加）；不是这种写法是 None。
    pub fn ssh_direct(&self, text: &str, millis: f64, salt: u16) -> Option<String> {
        let (id, op) = ssh::direct_host(self.board.store(), text, millis as u64, salt)?;
        Some(json(&serde_json::json!({ "id": id, "op": op })))
    }

    /// 主机 `id` 连着、正在连的终端和再开一个用的会话名（[`ssh::Slot`]）。
    pub fn ssh_slot(&self, id: &str) -> String {
        json(&self.board.ssh_slot(id))
    }

    /// 会话 `term` 是哪台主机的第几个终端：`[主机, 序号]`。
    pub fn ssh_term_of(&self, term: &str) -> Option<String> {
        let (host, n) = self.board.ssh_term_of(term)?;
        Some(json(&(host, n)))
    }

    /// 主机 `host` 的第 `n` 个终端（会话编号）。
    pub fn ssh_term_at(&self, host: &str, n: u32) -> Option<String> {
        self.board.ssh_term_at(host, n)
    }

    /// 终端页（[`ssh::TermPage`]）：会话名 `key`，`origin` 是这台主机的名称（发起连接的），`ended`
    /// 同 [`Host::ssh_terms`]。
    pub fn ssh_page(
        &self,
        key: &str,
        origin: &str,
        ended: &str,
    ) -> Result<Option<String>, JsError> {
        let ended: Vec<ssh::Ended> = serde_json::from_str(ended).map_err(bad)?;
        let page = self.board.ssh_page(key, origin, self.online, &ended);
        Ok(page.map(|page| json(&page)))
    }

    /// 表单右边的连接路径：`[[名称, 说明]]`。
    pub fn ssh_form_stops(&self, form: &str, origin: &str) -> Result<String, JsError> {
        let form: ssh::HostForm = serde_json::from_str(form).map_err(bad)?;
        Ok(json(&self.board.ssh_form_stops(&form, origin)))
    }

    /// 终端连着时经过的几台。
    pub fn ssh_path(&self, term: &str) -> String {
        self.board.ssh_path(term)
    }

    /// 密钥页（[`ssh::KeyRow`]）。
    pub fn ssh_keys(&self) -> String {
        json(&self.board.ssh_key_rows())
    }

    /// 端口转发页（[`ssh::ForwardRow`]）：`origin` 是这台主机的名称。
    pub fn ssh_forwards(&self, origin: &str) -> String {
        json(&self.board.ssh_forward_rows(origin))
    }

    /// 存一条端口转发（`Forward` 的 JSON，新建的 `id` 是空的）：要交给 `state.apply` 的改动；填得不对的报原因。
    pub fn ssh_forward_save(&self, form: &str, millis: f64, salt: u16) -> Result<String, JsError> {
        let form: fr_core::store::Forward = serde_json::from_str(form).map_err(bad)?;
        let op = ssh::save_forward(self.board.store(), &form, millis as u64, salt).map_err(bad)?;
        Ok(json(&op))
    }

    /// 添加、编辑端口转发时填的（同 [`Host::ssh_forward_save`]）：填全、填对了是经过的几台
    /// （`[[名称, 端口或目标]]`），不然 null。
    pub fn ssh_forward_check(&self, form: &str, origin: &str) -> Option<String> {
        let form: fr_core::store::Forward = serde_json::from_str(form).ok()?;
        let hops = ssh::check_forward(self.board.store(), &form, origin)?;
        Some(json(&hops))
    }

    /// 存一条快捷命令（新建的 `id` 是空的）：要交给 `state.apply` 的改动。
    pub fn ssh_snippet_save(
        &self,
        id: &str,
        name: &str,
        command: &str,
        millis: f64,
        salt: u16,
    ) -> String {
        let store = self.board.store();
        let id = match store.snippets.iter().any(|snippet| snippet.id == id) {
            true => id.to_string(),
            false => ssh::new_id(store, 'c', millis as u64, salt),
        };
        let snippet = fr_core::store::Snippet {
            id,
            name: name.trim().to_string(),
            command: command.trim().to_string(),
        };
        json(&fr_core::store::Op::PutSnippet { snippet })
    }

    /// 分组表单里「连接路径」的选项（[`ssh::RouteChoice`]）：上级是 `parent`，现在固定的是 `current`。
    pub fn ssh_group_routes(&self, parent: &str, current: &str, me: &str) -> String {
        json(&self.board.ssh_group_routes(parent, current, me))
    }

    /// 分组表单（[`ssh::GroupView`]）：`id` 为空是新建，放在 `parent` 下。
    pub fn ssh_group_form(&self, id: &str, parent: &str) -> String {
        json(&self.board.ssh_group_form(id, parent))
    }

    /// 分组表单换了上级 `parent`：默认值留空时的说法、沿用的颜色（[`ssh::GroupHints`]）。
    pub fn ssh_group_hints(&self, parent: &str) -> String {
        json(&self.board.ssh_group_hints(parent))
    }

    /// 分组表单写成分组：`[id, op]`；填得不对的报原因。
    pub fn ssh_group_save(&self, form: &str, millis: f64, salt: u16) -> Result<String, JsError> {
        let form: ssh::GroupForm = serde_json::from_str(form).map_err(bad)?;
        let saved = ssh::save_group(self.board.store(), &form, millis as u64, salt).map_err(bad)?;
        Ok(json(&saved))
    }

    /// 删分组前问的：`[标题, 说明]`。
    pub fn ssh_group_removal(&self, id: &str) -> Option<String> {
        let (title, body) = ssh::group_removal(self.board.store(), id)?;
        Some(json(&[title, body]))
    }
}

impl Host {
    fn apply(&mut self, event: Event) -> Result<()> {
        match event.topic {
            Topic::State => {
                let store = self.state.apply(event)?.clone();
                self.board.set_store(store);
                self.stated = true;
            }
            Topic::Sessions => {
                self.sessions.apply(event)?;
                (self.sessions).note_programs(self.board.machine(), self.here);
                // 没再推的那几个，相对的时间加上收到以后过了多久（同 `fr-channel`）
                let list = self.sessions.list_aged::<TermInfo>("session")?;
                let list = (list.into_iter())
                    .map(|(mut info, age)| {
                        let ms = age.as_millis() as u64;
                        info.age += age.as_secs();
                        info.idle_ms = info.idle_ms.map(|idle| idle + ms);
                        info.work_ms = info.work_ms.map(|work| work + ms);
                        info.seen_ms = info.seen_ms.map(|seen| seen + ms);
                        info
                    })
                    .collect();
                self.board.set_sessions(list);
            }
            Topic::Archives => {
                self.archives.apply(event)?;
                let list: Vec<Archived> = self.archives.list("archive")?;
                self.board.set_archives(list);
            }
            Topic::Tasks => {
                self.tasks.apply(event)?;
                // 主机的钟按收到的时刻往后数
                let clock = self.tasks.list_aged::<fr_core::tasks::Clock>("clock")?;
                let clock = clock.into_iter().next().map(|(mut clock, age)| {
                    clock.seen = Moment::now() - age;
                    clock
                });
                let file = TaskFile {
                    tasks: self.tasks.list("task")?,
                    runs: self.tasks.list("run")?,
                    clock,
                    root: self.root,
                    ..TaskFile::default()
                };
                self.board.set_tasks(&file);
            }
            _ => {}
        }
        Ok(())
    }
}

thread_local! {
    static RECENT: std::cell::RefCell<fr_front::recent::Recent<String>> = Default::default();
}

/// 一个打开着的对话会话。
#[wasm_bindgen]
pub struct Chat {
    state: ChatState,
}

#[wasm_bindgen]
impl Chat {
    /// `cwd`：会话列表里它的工作目录。
    #[wasm_bindgen(constructor)]
    pub fn new(cwd: &str) -> Chat {
        Chat {
            state: ChatState::new(cwd),
        }
    }

    /// 刚开的，主机的那份还没到：在启动程序 `agent`（程序表里的编号），写的第一句话是 `text`，附了 `shots` 张图。
    pub fn opening(&mut self, agent: &str, text: &str, shots: usize) {
        let agent =
            fr_core::program::Program::by_id(agent).unwrap_or(fr_core::program::Program::OTHER);
        let first = fr_core::agent::Snapshot::opening(agent, text, shots);
        let first = fr_core::agent::Event::Snapshot(Box::new(first));
        self.state.chat.apply(first);
    }

    /// 先画上次看到的（[`fr_front::recent`]），有就是 true。`key`：哪台主机的哪个对话。
    pub fn recall(&mut self, key: &str) -> bool {
        let last = RECENT.with_borrow(|recent| recent.get(&key.to_string()));
        let found = last.is_some();
        if let Some(last) = last {
            self.state.chat = last;
        }
        found
    }

    /// 不看了：记下来，下次先画它。
    pub fn keep(&mut self, key: &str) {
        let state = std::mem::take(&mut self.state.chat);
        RECENT.with_borrow_mut(|recent| recent.put(key.to_string(), state));
    }

    /// 看的是归档：不在干活，没有要回答的事。
    pub fn set_archived(&mut self, archived: bool) {
        self.state.archived = archived;
    }

    /// 看的是派出去的子会话：边做边更新，能不能发话、停下由程序说。
    pub fn set_side(&mut self, side: bool) {
        self.state.side = side;
    }

    /// 在哪种运行环境里（它的名字）；在主机上的是空的。
    pub fn set_inside(&mut self, inside: &str) {
        self.state.inside = inside.to_string();
    }

    /// 正在读更早的对话。
    pub fn set_older(&mut self, older: bool) {
        self.state.older = older;
    }

    /// 要发的是旁问（`/btw …`）：问的是什么。走 `chat.aside`，不当成一句话发。
    pub fn aside_of(&self, text: &str) -> Option<String> {
        fr_front::chat::aside_of(&self.state.chat, text)
    }

    /// 刚发出去的话：到会话里之前先淡显着。
    pub fn set_pending(&mut self, text: Option<String>) {
        self.state.pending = text.map(Pending::new);
    }

    /// 主机收下了刚发的那句：再过几秒还没出现就不淡显了。
    pub fn pending_sent(&mut self) {
        if let Some(pending) = &mut self.state.pending {
            pending.taken = Some(Instant::now());
        }
    }

    /// `chat.watch` 推来的一块（`{"events": [...]}`，每件是 [`fr_core::agent::Event`]）。
    pub fn feed(&mut self, chunk: &str) -> Result<(), JsError> {
        #[derive(serde::Deserialize)]
        struct Chunk {
            #[serde(default)]
            events: Vec<fr_core::agent::Event>,
        }
        let chunk: Chunk = serde_json::from_str(chunk).map_err(bad)?;
        for event in chunk.events {
            if let fr_core::agent::Event::Snapshot(snapshot) = &event
                && snapshot.now > 0
            {
                self.state.skew = snapshot.now as i64 - board::now_ms() as i64;
            }
            self.state.chat.apply(event);
        }
        Ok(())
    }

    /// 只看的一段对话（`term.transcript`、`chat.read` 读来的各条）：当成一份闲着的会话。`agent`：
    /// [`Host::transcript_agent`] 给的程序（JSON，没有是 `null`）；`first`：第一条是整个会话的第几条（前面还有的能往回翻）。
    pub fn fill(&mut self, agent: &str, items: &str, first: usize) -> Result<(), JsError> {
        let agent: Option<fr_core::program::Program> = serde_json::from_str(agent).map_err(bad)?;
        let items: Vec<fr_core::agent::Item> = serde_json::from_str(items).map_err(bad)?;
        let mut info = fr_core::agent::Info {
            status: fr_core::agent::Status::Idle,
            cwd: self.state.cwd.clone(),
            ..Default::default()
        };
        if let Some(agent) = agent {
            info.agent = agent;
        }
        let snapshot = fr_core::agent::Snapshot {
            info,
            items,
            first,
            ..Default::default()
        };
        (self.state.chat).apply(fr_core::agent::Event::Snapshot(Box::new(snapshot)));
        Ok(())
    }

    /// `chat.history` 读来的更早的几条，接在前面。`first`：这几条里第一条是整个会话的第几条。
    pub fn prepend(&mut self, items: &str, first: usize) -> Result<(), JsError> {
        let mut older: Vec<fr_core::agent::Item> = serde_json::from_str(items).map_err(bad)?;
        older.append(&mut self.state.chat.items);
        self.state.chat.items = older;
        self.state.chat.first = first;
        Ok(())
    }

    /// 现在留着的第一条是整个会话的第几条（0：前面没有了）。
    pub fn first(&self) -> usize {
        self.state.chat.first
    }

    /// 排好的行。
    pub fn rows(&mut self) -> String {
        self.state.settle_pending();
        json(&self.state.rows())
    }

    /// 顶上、输入框周围要的：状态、模型、要回答的事。
    pub fn info(&self) -> String {
        json(&self.state.info())
    }

    /// 会话里能换的：模型、思考深度、速度、模式。
    pub fn settings(&self) -> String {
        json(&self.state.settings())
    }

    /// 选模型的部件从哪读（[`fr_front::pick::AiSource`]）：会话自己报的。
    pub fn models(&self) -> String {
        json(&session::live_models(&self.state.chat.caps))
    }

    /// 回复里的路径从哪算：`root` 是会话开在的仓库、目录（[`Host::session_root`]；不知道的给空的，
    /// 用工作目录），`home` 是主机上的主目录。`machine`：在哪台主机上，认它的插件加的链接。
    pub fn set_links(&mut self, root: &str, home: &str, machine: &str) {
        self.state.links.root = root.to_string();
        self.state.links.home = home.to_string();
        self.state.links.host = machine.to_string();
    }

    /// 仓库的网页首页（`plugin.link.web` 问来的）：插件加的链接里用得到，见 [`link_web`]。
    pub fn set_web(&mut self, web: &str) {
        self.state.links.web = web.to_string();
    }

    /// 排行时记下的回复里的路径，交给界面去问：`[{path, moved, tries: [{repo, path, confine}]}]`，依次调
    /// `fs.stat`，问到的交给 [`Chat::link_found`]，断了线没问成的交给 [`Chat::link_missed`]。
    pub fn link_asks(&mut self) -> String {
        json(&self.state.link_asks())
    }

    /// 编号是 `item` 的那条消息、回复、计划的原文；别的是 `undefined`。
    pub fn said(&self, item: &str) -> Option<String> {
        self.state.said(item).map(str::to_string)
    }

    /// 点的时候没问过（问过不在）的路径：现在问，同 [`Chat::link_asks`] 的一项；不用问的（认不出、
    /// 网络路径）是 `undefined`。
    pub fn link_ask_now(&mut self, path: &str) -> Option<String> {
        self.state.link_ask_now(path).map(|ask| json(&ask))
    }

    /// 问到了：`at` 是 `tries` 里第一个在的（都不在给 -1），`dir` 它是不是目录。
    pub fn link_found(&mut self, path: &str, moved: u32, at: i32, dir: bool) {
        let at = usize::try_from(at).ok();
        self.state.links.found(path, moved, at, dir);
    }

    /// 断了线没问成：连上以后再问。
    pub fn link_missed(&mut self, path: &str, moved: u32) {
        self.state.links.missed(path, moved);
    }

    /// 点了回复里的链接 `url`（`href`）：要做什么（[`links::LinkOpen`]）；别的协议（`mailto:`）是
    /// `undefined`，照浏览器的。
    pub fn link_open(&self, url: &str) -> Option<String> {
        self.state.links.open(url).map(|open| json(&open))
    }

    /// 「显示更早的对话」一次读多少条。
    pub fn history_page() -> usize {
        chat::HISTORY_PAGE
    }
}

/// Git 页打开着的一个仓库。
#[wasm_bindgen]
pub struct Repo {
    state: git::RepoState,
}

fn call_json(call: Result<start::Call>) -> Result<String, JsError> {
    call.map(|call| json(&call)).map_err(bad)
}

#[wasm_bindgen]
impl Repo {
    /// `path`：工作树的根（主机上的路径）。
    #[wasm_bindgen(constructor)]
    pub fn new(path: &str) -> Repo {
        Repo {
            state: git::RepoState::new(path),
        }
    }

    /// 订阅它要调的（流）。
    pub fn subscribe(&self) -> String {
        json(&self.state.subscribe())
    }

    /// 订阅推来的一条。
    pub fn event(&mut self, text: &str) -> Result<(), JsError> {
        let event: Event = serde_json::from_str(text).map_err(bad)?;
        self.state.apply(event).map_err(bad)
    }

    /// 头部：分支、上游、领先落后、停在一半的操作、改动的计数。
    pub fn head(&self) -> String {
        json(&self.state.head())
    }

    /// 停在一半的操作（顶栏下面那一条）；没有是 `null`。
    pub fn banner(&self) -> String {
        json(&self.state.banner())
    }

    /// 文件页目录树上的改动标记（[`files::Marks`]）。
    pub fn marks(&self) -> String {
        json(&files::marks(&self.state.snapshot().status))
    }

    /// 改动的文件，分未暂存、已暂存两栏。
    pub fn changes(&self, filter: &str) -> String {
        json(&self.state.changes(filter))
    }

    /// 工作树总览的各行（[`git::WorktreeView`]）。
    pub fn worktrees(&self) -> String {
        json(&self.state.worktree_list())
    }

    /// 分支树、远程、标签、贮藏、子模块、工作树。
    pub fn refs(&self, filter: &str) -> String {
        json(&self.state.refs(filter))
    }

    /// 合并时交给 git 的名字：短名会被认成同名的标签、本地分支时用完整引用名（见 [`fr_core::refs::merge_rev`]）。
    pub fn merge_rev(&self, short: &str, full: &str) -> String {
        fr_core::refs::merge_rev(short, full, self.state.refs_snapshot())
    }

    /// 有网页的远程（[`fr_front::forge::ForgeSpot`]）。`machine`：仓库在哪台主机上。
    pub fn web_remotes(&self, machine: &str) -> String {
        json(&fr_front::forge::spots(
            &self.state.snapshot().remotes,
            machine,
        ))
    }

    /// 看提交、建合并请求用哪个远程；没有远程是空的。
    pub fn web_remote(&self) -> String {
        hosting::web_remote(self.state.snapshot()).unwrap_or_default()
    }

    /// 本地分支 `branch` 推到了哪：`[远程, 分支]`；没推过是 `null`。
    pub fn request_source(&self, branch: &str) -> String {
        json(&hosting::request_source(self.state.snapshot(), branch))
    }

    /// 远程分支名拆成 `[远程, 分支]`。
    pub fn split_remote_ref(&self, name: &str) -> String {
        json(&fr_front::forge::split(
            name,
            &self.state.snapshot().remotes,
        ))
    }

    /// 远程 `remote` 上的网页：`kind` 是 `commit`、`branch`、`new_request`，`forge` 是主机
    /// `machine` 上的哪种平台（编号）。回 `{url, fallback}`（`fallback`：拼不出，退回仓库首页）；不是托管平台的
    /// 地址是 `null`。
    pub fn web_page(
        &self,
        machine: &str,
        remote: &str,
        forge: &str,
        kind: &str,
        arg: &str,
    ) -> String {
        let forge = fr_core::hosting::find_on(machine, forge);
        let page = match kind {
            "commit" => hosting::Page::Commit(arg),
            "branch" => hosting::Page::Branch(arg),
            _ => hosting::Page::NewRequest(arg),
        };
        let url = hosting::page_url(self.state.snapshot(), remote, &forge, page);
        json(&url.map(|(url, fallback)| serde_json::json!({ "url": url, "fallback": fallback })))
    }

    /// 读一个文件的改动要调的（`repo.diff`）。`area`：`unstaged`、`staged`。
    pub fn diff_ask(
        &self,
        area: &str,
        path: &str,
        context: Option<u32>,
    ) -> Result<String, JsError> {
        let area: git::Area = serde_json::from_value(area.into()).map_err(bad)?;
        let ask = self.state.diff_ask(area, path, context).map_err(bad)?;
        Ok(json(&start::Call {
            method: "repo.diff",
            params: serde_json::to_value(ask).map_err(bad)?,
        }))
    }

    /// 两栏各文件增删的行数要调的：`[暂存区对 HEAD, 工作区对暂存区]`。
    pub fn counts_ask(&self) -> String {
        json(&self.state.counts_ask())
    }

    /// 暂存这几个文件（JSON 数组，空的什么都不做）：`{call?, skipped}`。
    pub fn stage(&self, paths: &str) -> Result<String, JsError> {
        let paths: Vec<String> = serde_json::from_str(paths).map_err(bad)?;
        (self.state.stage(&paths).map(|staging| json(&staging))).map_err(bad)
    }

    /// 全部暂存：冲突的跳过，`tracked_only`（藏着未跟踪的文件）时未跟踪的也不暂存。`{call?, skipped}`。
    pub fn stage_all(&self, tracked_only: bool) -> Result<String, JsError> {
        (self
            .state
            .stage_all(tracked_only)
            .map(|staging| json(&staging)))
        .map_err(bad)
    }

    /// 取消暂存这几个文件（空的是全部）。
    pub fn unstage(&self, paths: &str) -> Result<String, JsError> {
        let paths: Vec<String> = serde_json::from_str(paths).map_err(bad)?;
        call_json(self.state.unstage(&paths))
    }

    /// 要丢弃这几个文件的改动：先问的话和要先调的 `repo.fingerprint`；没有可丢弃的是 `undefined`。
    pub fn discard_plan(&self, paths: &str) -> Result<Option<String>, JsError> {
        let paths: Vec<String> = serde_json::from_str(paths).map_err(bad)?;
        Ok(self.state.discard_plan(&paths).map(|plan| json(&plan)))
    }

    /// 确认以后真的丢弃：`{tracked, untracked, token}`。
    pub fn discard(&self, ask: &str) -> Result<String, JsError> {
        let ask: git::DiscardAsk = serde_json::from_str(ask).map_err(bad)?;
        call_json(self.state.discard(&ask))
    }

    /// 撤销一次丢弃（结果的 `data.overwritten`）。
    pub fn undo_overwrite(&self, record: &str) -> Result<String, JsError> {
        let record = serde_json::from_str(record).map_err(bad)?;
        call_json(self.state.undo_overwrite(record))
    }

    /// 加进 `.gitignore`。
    pub fn ignore(&self, path: &str) -> Result<String, JsError> {
        call_json(self.state.ignore(path))
    }

    /// 提交暂存区；填得不对的是错误（说明）。
    pub fn commit(&self, message: &str, amend: bool, no_verify: bool) -> Result<String, JsError> {
        call_json(self.state.commit(message, amend, no_verify))
    }

    /// 别的写：`method` 是写的方法，`params` 是它自己的字段。`expect` 是写前核对：空的不核对，`head` 是
    /// 「HEAD 还是现在这样」，别的是核对的 JSON（`head: true` 换成现在的 HEAD）。
    /// 写前核对现在就定下来（打开确认框时）：同 [`Self::write`] 的 `expect`，回定下来的 JSON，确认后原样
    /// 交给 `write`。
    pub fn expect_now(&self, expect: &str) -> Result<String, JsError> {
        Ok(json(&self.state.expect_from(expect).map_err(bad)?))
    }

    pub fn write(&self, method: &str, params: &str, expect: &str) -> Result<String, JsError> {
        let params = serde_json::from_str(params).map_err(bad)?;
        let expect = self.state.expect_from(expect).map_err(bad)?;
        call_json(self.state.write_call(method, params, expect))
    }

    /// `repo.log` 回的一页排成行（引用拆成标签）。
    pub fn log_page(&self, page: &str) -> Result<String, JsError> {
        let page: fr_core::repo::LogPage = serde_json::from_str(page).map_err(bad)?;
        Ok(json(&self.state.log_page(page)))
    }
}

/// 主机 `host` 的第 `n` 个 SSH 终端的会话名。
#[wasm_bindgen]
pub fn ssh_key(host: &str, n: u32) -> String {
    ssh::key_of(host, n)
}

/// 一次写的结局（[`git_ops::OpEnd`]）。`label`：这次做的事（「推送」）；`op`：操作的最后一份（JSON，连接
/// 断了没拿到给 `null`）；`push`：是推送。
#[wasm_bindgen]
pub fn op_end(label: &str, op: &str, push: bool) -> Result<String, JsError> {
    let op = serde_json::from_str(op).map_err(bad)?;
    Ok(json(&git_ops::op_end(label, op, push)))
}

/// 读来的一份改动。
#[wasm_bindgen]
pub struct Diff {
    state: git_diff::DiffState,
}

#[wasm_bindgen]
impl Diff {
    /// `ask`：问 `repo.diff` 时带的参数；`result`、`payload`：它的结果和载荷。
    #[wasm_bindgen(constructor)]
    pub fn new(ask: &str, result: &str, payload: &[u8]) -> Result<Diff, JsError> {
        let ask = serde_json::from_str(ask).map_err(bad)?;
        let result = serde_json::from_str(result).map_err(bad)?;
        Ok(Diff {
            state: git_diff::DiffState::new(ask, result, payload),
        })
    }

    /// 各文件、各块、各行。
    pub fn view(&self) -> String {
        json(&self.state.view())
    }

    /// 暂存（`stage`）、取消暂存（`unstage`）、丢弃（`discard`）整块（`hunk`）或选中的行（`lines`：
    /// `[[块, 行]]`）：`{call, count, confirm?, done}`。
    pub fn apply(&self, action: &str, hunk: Option<u32>, lines: &str) -> Result<String, JsError> {
        let action = serde_json::from_value(action.into()).map_err(bad)?;
        let lines: Vec<(usize, usize)> = serde_json::from_str(lines).map_err(bad)?;
        (self.state.apply(action, hunk.map(|h| h as usize), &lines))
            .map(|plan| json(&plan))
            .map_err(bad)
    }
}

// ---------- 会话页主区（见 session.rs） ----------

#[wasm_bindgen]
impl Host {
    /// 转交菜单列的预设（[`session::HandoffChoice`]）。
    pub fn handoff_choices(&self) -> String {
        json(&session::handoff_choices(&self.board))
    }

    /// 把会话 `from` 转交给预设 `preset` 要调的 `chat.open`。`picks`：新建会话页给这个预设记下的
    /// （[`session::Picks`]，JSON）；`listed`：`session.list` 问来的各会话的键（JSON 数组）。
    pub fn handoff(
        &self,
        from: &str,
        preset: &str,
        picks: &str,
        listed: &str,
    ) -> Result<String, JsError> {
        let picks: session::Picks = serde_json::from_str(picks).map_err(bad)?;
        let listed: Vec<String> = serde_json::from_str(listed).map_err(bad)?;
        (session::handoff(&self.board, from, preset, picks, listed).map(|call| json(&call)))
            .map_err(bad)
    }

    /// 重启终端 `session`：原来的结束以后要调的 `term.open`。
    pub fn restart(&self, session: &str, cols: u16, rows: u16) -> Result<String, JsError> {
        (session::restart(&self.board, session, cols, rows).map(|call| json(&call))).map_err(bad)
    }
}

/// 结束、重启终端前确认框的字：`{title, text, ok}`。`programs`：`term.programs` 问到的（JSON 数组），
/// 不知道给 `undefined`。
#[wasm_bindgen]
pub fn end_texts(repo: &str, name: &str, restart: bool, programs: Option<String>) -> String {
    let programs: Option<Vec<String>> = programs.and_then(|text| serde_json::from_str(&text).ok());
    json(&session::end_texts(
        repo,
        name,
        restart,
        programs.as_deref(),
    ))
}

/// 大小写成人看的（同电脑版 `fr_core::files::human_size`）：「12.5 KB」「3 MB」。
#[wasm_bindgen]
pub fn human_size(bytes: f64) -> String {
    fr_core::files::human_size(bytes.max(0.) as u64)
}

/// 传目录时没传成的（同常驻进程，见 [`fr_core::transfer::Unsent`]）。
#[wasm_bindgen]
pub struct Unsent(fr_core::transfer::Unsent);

#[wasm_bindgen]
impl Unsent {
    #[wasm_bindgen(constructor)]
    pub fn new(to: &str) -> Unsent {
        Unsent(fr_core::transfer::Unsent::new(to))
    }

    pub fn name_ok(&mut self, path: &str, name: &str) -> bool {
        self.0.name_ok(path, name)
    }

    pub fn begin(&mut self, path: &str) -> bool {
        self.0.begin(path)
    }

    pub fn within_closed(&self, path: &str) -> bool {
        self.0.within_closed(path)
    }

    pub fn close(&mut self, path: &str, reason: &str) {
        self.0.close(path, reason);
    }

    pub fn add(&mut self, path: &str, reason: &str) {
        self.0.add(path, reason);
    }

    /// 传完了，传成了 `files` 个文件：有没传成的，写明是哪几项。
    pub fn outcome(&mut self, files: u32) -> Option<String> {
        let outcome = std::mem::take(&mut self.0).outcome(files, 0);
        outcome.err().map(|err| err.to_string())
    }
}

/// 终端的 16 个基本色（同电脑版，跟着界面深浅各一套），`#rrggbb`。
#[wasm_bindgen]
pub fn term_palette(dark: bool) -> Vec<String> {
    let base = match dark {
        true => &fr_core::term_colors::DARK,
        false => &fr_core::term_colors::LIGHT,
    };
    base.iter().map(|color| format!("#{color:06x}")).collect()
}

/// 话后面接上附件在主机上的路径（[`fr_core::agent::with_paths`]）。
#[wasm_bindgen]
pub fn with_paths(text: &str, paths: Vec<String>) -> String {
    fr_core::agent::with_paths(text, &paths)
}

/// 终端第 `row` 行上的网址、路径、插件加的（[`links::term_links`]），JSON。`rows`：它和上下几行
/// （[`links::TermRow`]，JSON），从第 `first` 行起；`cols`：终端几列宽；`place`：[`links::TermPlace`]。
#[wasm_bindgen]
pub fn term_links(
    rows: &str,
    first: i32,
    cols: usize,
    row: i32,
    place: &str,
) -> Result<String, JsError> {
    let rows = serde_json::from_str(rows).map_err(bad)?;
    let rows = links::TermRows::new(first, cols, rows);
    let place = serde_json::from_str(place).map_err(bad)?;
    Ok(json(&links::term_links(&rows, row, &place)))
}

/// 主机 `machine` 上插件加的链接里，有没有哪条的网址要用仓库的网页首页（`{web}`）：没有就不用问
/// `plugin.link.web`。
#[wasm_bindgen]
pub fn link_web(machine: &str) -> bool {
    fr_core::link_rule::wants_web(machine)
}

/// 提交说明这样的纯文字里能点的网址、插件加的（[`links::text_links`]），JSON。
#[wasm_bindgen]
pub fn text_links(text: &str, machine: &str, web: &str) -> String {
    json(&links::text_links(text, machine, web))
}

/// 终端里的一行字（xterm.js 读出来的）：`wraps` 是写满了接着写到下一行。
#[derive(Deserialize)]
struct RowIn {
    text: String,
    #[serde(default)]
    wraps: bool,
}

fn rows_in(rows: &str) -> Result<Vec<fr_core::term_text::Row>, JsError> {
    let rows: Vec<RowIn> = serde_json::from_str(rows).map_err(bad)?;
    Ok(rows
        .into_iter()
        .map(|row| fr_core::term_text::Row {
            text: row.text,
            wraps: row.wraps,
            faint: 0,
        })
        .collect())
}

/// 发出去的消息 `marks` 在终端往回翻的记录 `rows`（JSON）里从第几行开始（[`fr_core::term_text::locate_all`]），
/// 找不到的是 null；JSON 数组。
#[wasm_bindgen]
pub fn term_locate(rows: &str, marks: Vec<String>) -> Result<String, JsError> {
    let rows = rows_in(rows)?;
    let texts: Vec<&str> = marks.iter().map(String::as_str).collect();
    Ok(json(&fr_core::term_text::locate_all(&rows, &texts)))
}

/// 消息（`rows` 的第一行起）后面的回复开头，最多 `count` 行（[`fr_core::term_text::reply_after`]）。
#[wasm_bindgen]
pub fn term_reply(rows: &str, count: usize) -> Result<Vec<String>, JsError> {
    let rows = rows_in(rows)?;
    Ok(fr_core::term_text::reply_after(&rows, 0, rows.len(), count))
}

/// 屏幕上的输入区（往回翻时固定住的那几行，[`fr_core::term_text::input_area`]）：`[从, 到)`，没有是空的。
#[wasm_bindgen]
pub fn term_input_area(rows: &str, cursor: usize, shown: bool) -> Result<Vec<usize>, JsError> {
    let rows = rows_in(rows)?;
    Ok(fr_core::term_text::input_area(&rows, cursor, shown)
        .map(|area| vec![area.start, area.end])
        .unwrap_or_default())
}

/// 发进终端的文件在主机上的路径贴成什么（按程序开没开括号粘贴、主机是不是 Windows 加引号）。
#[wasm_bindgen]
pub fn paste_paths(paths: Vec<String>, bracketed: bool, windows: bool) -> Vec<u8> {
    fr_core::keys::paste_paths(&paths, bracketed, windows)
}
