//! 「设置 → MCP」：主机给的 [`Board`] 写成界面上的字，三端共用。数据和粘贴怎么认在 [`fr_core::mcp`]。
//!
//! 各个改动（`mcp.*`）都回整份新的 [`Board`]，页面拿到就整个重画，这里不记状态：正在检查哪几个、对话框里选了什么
//! 由界面交进来。

use std::collections::BTreeMap;

use fr_core::i18n::{sentences, tr};
use fr_core::mcp::{
    self, Adopt, Adopted, Allow, Board, End, Entry, Kind, Own, Pasted, Pick, Renew, Row, Save,
    Seat, SeatState, Server, Signed, Var, same_name, slug,
};
use fr_core::mcp_common::{self, Auth, Common};
use fr_core::mcp_market::Listed;
use fr_core::oauth::{self, PORT};
use fr_core::program::Program;
use fr_core::tf;
use serde::{Deserialize, Serialize};

use crate::marks::{Mark, mark};
use crate::sync::Clock;

/// 密钥不显示，写这个
const DOTS: &str = "••••••••";
/// 项目超过这么多个，给筛选框
const MANY: usize = 8;

// ---------- 清单 ----------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum McpTone {
    #[default]
    Plain,
    /// 正在检查：前面转圈
    Busy,
    Warn,
    Bad,
}

/// 状态旁边的按钮。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum McpAct {
    #[default]
    None,
    /// 「确认…」：[`allow`]
    Allow,
    /// 「填写…」：编辑的对话框
    Fill,
    /// 「重试」：再检查一次
    Retry,
    /// 「登录…」：[`login`]
    Login,
    /// 「更新…」：目录里有新版，看过新命令再换（[`renew`]）
    Update,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpState {
    pub tone: McpTone,
    /// 列表里那一格：「12 个工具」「未找到命令 uvx」
    pub text: String,
    /// 单个服务那一页上的横幅：后面接着写怎么办。平常的（通了、没检查过）是空的
    pub strip: String,
    /// 横幅里怎么办的那一句
    pub how: String,
    pub act: McpAct,
}

/// 一家程序的图标、开关是哪种样子。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum McpLook {
    #[default]
    On,
    Off,
    /// 它自己也配了同名的，用它自己的；点了是 [`takeover`]
    Own,
    /// 只认自己的配置文件，还没同意往里写；点了是 [`agree`]
    Agree,
    /// 这台主机上没装，点不动
    Absent,
    /// 做它的插件不会带，点不动
    Unsupported,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpSeat {
    /// 程序表里的编号
    pub id: String,
    pub name: String,
    /// 标志的名字（程序表的 `logo`，没有的是 `bot`）
    pub logo: String,
    pub look: McpLook,
    /// 开关画成开着；没装的存着的那个不在这里看
    pub on: bool,
    /// 名称下面的小字
    pub note: String,
    /// 图标的悬停提示
    pub tip: String,
    /// 能「移到 Kuai…」：配在用户自己的文件里（仓库里的不动）
    pub movable: bool,
}

/// 清单的一行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpRow {
    pub id: String,
    pub name: String,
    /// 名称的头一个字，画成方块
    pub mark: Mark,
    /// 命令或网址；插件带来的写由谁提供
    pub at: String,
    /// 由这个插件提供：只有开关和「管理插件」
    pub plugin: String,
    /// 各台主机都有的，几台时列「主机」一段。插件提供的、留在原处的、还没允许的各台本来就不一样
    pub everywhere: bool,
    /// 等着人确认：不画程序图标，不检查
    pub asked: bool,
    /// 只在几个项目里用的：「仅 mochi-web」。所有项目的是空的
    pub range: String,
    pub state: McpState,
    /// 算在左栏的点里
    pub need: bool,
    pub seats: Vec<McpSeat>,
    /// 留在原处的：「留在 ~/.codex/config.toml」。不能编辑
    pub stay: String,
    /// 另一台主机上留在原处的：「仅用于 study」（[`there`]）
    pub only: String,
    /// 移走以后又出现了：「已再次写入 …，可能由其他软件维护」，给「再次移除」「改为留在原处」（`mcp.mend`）
    pub back: String,
}

/// 各程序自己配的一行；内容一样的几家合在一起。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpOwn {
    pub name: String,
    pub mark: Mark,
    pub at: String,
    /// 「由 Claude Code、Codex 配置」
    pub by: String,
    /// 在哪几个文件里，一行一个
    pub paths: String,
    /// 「仓库配置」「已停用」「与上方同名」
    pub tag: String,
    /// 交回来说是哪一行（[`adopting`]、[`dropping`]）
    pub key: String,
    /// 「由 Kuai 管理…」；仓库里的空着
    pub adopt: String,
    /// 和 Kuai 里的哪个同名：接管就是并过去（[`takeover`]）；没有的空着
    pub twin: String,
    /// 同上：是哪家程序的
    pub program: String,
    /// 「从配置中移除…」；仓库里的空着
    pub drop: String,
}

/// 同意了往里写的一家程序。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpWrite {
    pub program: String,
    pub name: String,
    pub path: String,
}

/// 清单页。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpPage {
    /// 待确认的在前
    pub rows: Vec<McpRow>,
    pub own: Vec<McpOwn>,
    /// 有几个能接管：各程序自己配着、Kuai 里没有同名的。两个以上才给「全部由 Kuai 管理…」
    pub adoptable: u32,
    /// 末尾一行：「账号、插件和程序自带的服务不在配置文件中，请在会话详情中查看」
    pub tail: String,
    pub writes: Vec<McpWrite>,
}

/// 左栏的一项。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpSide {
    pub count: u32,
    /// 「2 个需要处理」；空着的不画点
    pub need: String,
}

/// 两个名称给程序看时是不是同一个。
fn alike(a: &str, b: &str) -> bool {
    same_name(&slug(a, a), &slug(b, b))
}

fn program_name(board: &Board, id: &str) -> String {
    let seat = board.programs.iter().find(|seat| seat.id == id);
    seat.map(|seat| seat.name.clone())
        .or_else(|| Program::by_id(id).map(|program| program.name.to_string()))
        .unwrap_or_else(|| id.to_string())
}

fn logo(program: &str) -> String {
    let logo = Program::by_id(program).and_then(|program| program.logo);
    logo.unwrap_or("bot").into()
}

fn find<'a>(board: &'a Board, id: &str) -> Option<&'a Row> {
    board.servers.iter().find(|row| row.server.id == id)
}

/// 程序 `program` 自己配着的、和 `name` 同名的；仓库里的不算。
fn owned<'a>(board: &'a Board, program: &str, name: &str) -> Vec<&'a Own> {
    (board.own.iter())
        .filter(|own| own.program == program && !own.shared && alike(&own.name, name))
        .collect()
}

/// 装上哪一样才有这个命令；认不出的是 None。
fn installs(command: &str) -> Option<&'static str> {
    let bare = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let bare = bare.split('.').next().unwrap_or(bare);
    Some(match bare {
        "npx" | "npm" | "node" => "Node.js",
        "uvx" | "uv" => "uv",
        "bunx" | "bun" => "Bun",
        "pnpm" | "pnpx" => "pnpm",
        "deno" => "Deno",
        "docker" => "Docker",
        "podman" => "Podman",
        "python" | "python3" => "Python",
        "pipx" => "pipx",
        _ => return None,
    })
}

fn state(board: &Board, row: &Row, checking: &[String]) -> McpState {
    if let Some(asked) = &row.asked {
        let text = tf!("{by} · 待确认", by = asked_by(board, &asked.program));
        return McpState {
            tone: McpTone::Warn,
            strip: text.clone(),
            text,
            act: McpAct::Allow,
            ..McpState::default()
        };
    }
    if row.stay.as_ref().is_some_and(|at| at.gone) {
        let text = tr("原配置中已没有此服务").to_string();
        return McpState {
            tone: McpTone::Warn,
            strip: text.clone(),
            text,
            ..McpState::default()
        };
    }
    if checking.contains(&row.server.id) {
        return McpState {
            tone: McpTone::Busy,
            text: tr("正在检查…").into(),
            ..McpState::default()
        };
    }
    let made = |tone, text: String, how: &str, act| McpState {
        tone,
        strip: match how.is_empty() {
            true => text.clone(),
            false => sentences([tf!("{reason}。", reason = text).as_str(), how]),
        },
        how: how.into(),
        text,
        act,
    };
    let sse = || {
        let how = tr("请改用 Streamable HTTP 地址。");
        made(McpTone::Bad, tr("不支持 SSE").into(), how, McpAct::None)
    };
    if sse_secret(&row.server) {
        return sse();
    }
    if !row.missing.is_empty() {
        let text = tf!("缺少密钥 {name}", name = row.missing.join(tr("、")));
        return match row.plugin.is_empty() {
            true => made(McpTone::Warn, text, "", McpAct::Fill),
            false => made(
                McpTone::Warn,
                text,
                tr("请在插件设置中填写。"),
                McpAct::None,
            ),
        };
    }
    let plain = |text: String| McpState {
        text,
        ..McpState::default()
    };
    let login = |text: &str| made(McpTone::Warn, text.into(), "", McpAct::Login);
    if row.signed == Some(Signed::Expired) {
        return login(tr("登录已过期"));
    }
    match row.checked.as_ref().map(|checked| &checked.end) {
        None => McpState {
            act: match row.fresh {
                Some(_) => McpAct::Update,
                None => McpAct::None,
            },
            ..plain(tr("未检查").into())
        },
        Some(End::Ok { tools }) => McpState {
            act: match row.fresh {
                Some(_) => McpAct::Update,
                None => McpAct::None,
            },
            ..plain(tf!("{n} 个工具", n = tools.len()))
        },
        Some(End::Login) => login(tr("需要登录")),
        Some(End::NoCommand { command }) => {
            let how = match installs(command) {
                Some(what) => tf!("请在此主机上安装 {what}。", what),
                None => tr("请在此主机上安装，或填写完整路径。").into(),
            };
            let text = tf!("未找到命令 {command}", command);
            made(McpTone::Bad, text, &how, McpAct::Retry)
        }
        Some(End::Sse) => sse(),
        Some(End::Failed { why }) => {
            let text = tf!("无法连接：{why}", why);
            made(McpTone::Bad, text, "", McpAct::Retry)
        }
    }
}

fn asked_by(board: &Board, program: &str) -> String {
    match program.is_empty() {
        true => tr("由会话添加").into(),
        false => tf!("由 {program} 添加", program = program_name(board, program)),
    }
}

/// 要人处理的：待确认、需要登录、缺少密钥、未找到命令。连不上的不算，可能只是一时的。
fn needs(row: &Row) -> bool {
    let end = row.checked.as_ref().map(|checked| &checked.end);
    let missing = !row.missing.is_empty() && !sse_secret(&row.server);
    let expired = row.signed == Some(Signed::Expired);
    let stuck = matches!(end, Some(End::Login | End::NoCommand { .. }));
    let gone = row.stay.as_ref().is_some_and(|at| at.gone);
    let odd = gone || !row.back.is_empty();
    row.asked.is_some() || missing || expired || stuck || odd
}

fn seats(board: &Board, row: &Row) -> Vec<McpSeat> {
    let seat = |seat: &mcp::Seat| {
        let on = !row.server.off.contains(&seat.id);
        let writes = !seat.writes.is_empty();
        // 留在原处的，就是这家自己的
        let at_home = (row.stay.as_ref()).is_some_and(|at| at.program == seat.id);
        let look = match seat.state {
            SeatState::Absent => McpLook::Absent,
            SeatState::Unsupported => McpLook::Unsupported,
            SeatState::Ready if row.shadowed.contains(&seat.id) => McpLook::Own,
            SeatState::Ready if writes && !seat.agreed => McpLook::Agree,
            SeatState::Ready if on => McpLook::On,
            SeatState::Ready => McpLook::Off,
        };
        let short = match look {
            McpLook::On => tr("已启用"),
            McpLook::Off => tr("已停用"),
            McpLook::Own => tr("使用自身配置"),
            McpLook::Agree => tr("需要写入其配置文件"),
            McpLook::Absent => tr("未安装"),
            McpLook::Unsupported => tr("不支持"),
        };
        McpSeat {
            note: match look {
                McpLook::Own if at_home => tr("由此程序的配置提供").into(),
                McpLook::Own => tr("使用自身配置中的同名服务").into(),
                McpLook::On | McpLook::Off | McpLook::Agree if writes => {
                    tf!("写入 {path}", path = seat.writes)
                }
                McpLook::Absent | McpLook::Unsupported => short.into(),
                _ => String::new(),
            },
            tip: tf!("{name}：{text}", name = seat.name, text = short),
            movable: look == McpLook::Own && !owned(board, &seat.id, &row.server.name).is_empty(),
            id: seat.id.clone(),
            name: seat.name.clone(),
            logo: logo(&seat.id),
            // 用不了的开关是灰的，画成开着会当是在用
            on: on && !matches!(look, McpLook::Absent | McpLook::Unsupported),
            look,
        }
    };
    board.programs.iter().map(seat).collect()
}

fn row(board: &Board, row: &Row, checking: &[String]) -> McpRow {
    let server = &row.server;
    McpRow {
        id: server.id.clone(),
        name: server.name.clone(),
        mark: mark(&server.name),
        at: match row.plugin.as_str() {
            "" => server.at(),
            name => tf!("由插件「{name}」提供", name),
        },
        plugin: row.plugin.clone(),
        everywhere: row.plugin.is_empty() && row.stay.is_none() && row.asked.is_none(),
        asked: row.asked.is_some(),
        range: match &server.only {
            None => String::new(),
            Some(only) => range_text(board, Some(only)),
        },
        state: state(board, row, checking),
        need: needs(row),
        seats: match row.asked {
            Some(_) => Vec::new(),
            None => seats(board, row),
        },
        stay: match &row.stay {
            Some(at) => tf!("留在 {path}", path = at.path.as_str()),
            None => String::new(),
        },
        only: String::new(),
        back: match row.back.as_str() {
            "" => String::new(),
            path => tf!("已再次写入 {path}，可能由其他软件维护", path),
        },
    }
}

/// 清单页；`checking` 是正在检查的几个的编号。
pub fn page(board: &Board, checking: &[String]) -> McpPage {
    let mut rows: Vec<McpRow> = (board.servers.iter())
        .map(|one| row(board, one, checking))
        .collect();
    rows.sort_by_key(|row| !row.asked);
    McpPage {
        rows,
        own: owns(board),
        adoptable: groups(board, None).len() as u32,
        tail: tr("账号、插件和程序自带的服务不在配置文件中，请在会话详情中查看。").into(),
        writes: (board.programs.iter())
            .filter(|seat| seat.agreed && !seat.writes.is_empty())
            .map(|seat| McpWrite {
                program: seat.id.clone(),
                name: seat.name.clone(),
                path: seat.writes.clone(),
            })
            .collect(),
    }
}

/// 另一台主机 `host` 上的，接在窗口这台的后面：留在原处、只有那台能用的，和它的程序自行配置的。共用的这边已经列了。
pub fn there(board: &Board, host: &str, checking: &[String]) -> McpPage {
    let mut page = page(board, checking);
    page.rows.retain(|row| !row.stay.is_empty());
    for row in &mut page.rows {
        row.only = tf!("仅用于 {host}", host);
    }
    page
}

pub fn side(board: &Board) -> McpSide {
    let n = board.servers.iter().filter(|row| needs(row)).count();
    McpSide {
        count: board.servers.len() as u32,
        need: match n {
            0 => String::new(),
            n => tf!("{n} 个需要处理", n),
        },
    }
}

/// 要检查的：待确认的不检查。
pub fn checkable(board: &Board) -> Vec<String> {
    (board.servers.iter())
        .filter(|row| row.asked.is_none())
        .map(|row| row.server.id.clone())
        .collect()
}

/// `after` 里新来的：加好、导入好以后检查这几个。
pub fn added(before: &Board, after: &Board) -> Vec<String> {
    let mut ids = checkable(after);
    ids.retain(|id| find(before, id).is_none());
    ids
}

/// 内容是不是一样：运行什么、连哪里、变量。密钥的值看不到，不比。
fn same_content(a: &Own, b: &Own) -> bool {
    a.kind == b.kind && a.vars == b.vars
}

fn at_of(kind: &Kind) -> String {
    let server = Server {
        kind: kind.clone(),
        ..Server::default()
    };
    server.at()
}

fn names_of(board: &Board, owns: &[&Own]) -> String {
    let mut names: Vec<String> = Vec::new();
    for own in owns {
        let name = program_name(board, &own.program);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(tr("、"))
}

/// 去掉重复的，一行一个。
fn paths_of(owns: &[&Own]) -> String {
    let mut paths: Vec<&str> = Vec::new();
    for own in owns {
        if !own.path.is_empty() && !paths.contains(&own.path.as_str()) {
            paths.push(&own.path);
        }
    }
    paths.join("\n")
}

/// 一行说的是哪一条：头一家的。
fn row_key(own: &Own) -> String {
    format!("{}\n{}\n{}", own.program, own.path, own.name)
}

fn owns(board: &Board) -> Vec<McpOwn> {
    let mut groups: Vec<Vec<&Own>> = Vec::new();
    for own in board.own.iter().filter(|own| !own.kept) {
        let same = |group: &&mut Vec<&Own>| {
            let first = group[0];
            alike(&first.name, &own.name)
                && same_content(first, own)
                && (first.off, first.shared) == (own.off, own.shared)
        };
        match groups.iter_mut().find(same) {
            Some(group) => group.push(own),
            None => groups.push(vec![own]),
        }
    }
    let twin = |own: &Own| {
        let same = |row: &&Row| alike(&row.server.name, &own.name);
        let found = board.servers.iter().find(same);
        found.map_or(String::new(), |row| row.server.id.clone())
    };
    (groups.iter())
        .map(|group| McpOwn {
            key: row_key(group[0]),
            adopt: match group[0].shared {
                true => String::new(),
                false => tr("由 Kuai 管理…").into(),
            },
            drop: match group[0].shared {
                true => String::new(),
                false => tr("从配置中移除…").into(),
            },
            twin: twin(group[0]),
            program: group[0].program.clone(),
            name: group[0].name.clone(),
            mark: mark(&group[0].name),
            at: at_of(&group[0].kind),
            by: tf!("由 {program} 配置", program = names_of(board, group)),
            paths: paths_of(group),
            tag: match (group[0].off, group[0].shared) {
                (true, _) => tr("已停用").into(),
                (false, true) => tr("仓库配置").into(),
                (false, false) if !twin(group[0]).is_empty() => tr("与上方同名").into(),
                (false, false) => String::new(),
            },
        })
        .collect()
}

// ---------- 单个服务 ----------

/// 一个环境变量、请求头。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpVar {
    pub name: String,
    /// 写着的值；密钥是圆点，没有值的写「未填写」
    pub shown: String,
    pub secret: bool,
    pub missing: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpOne {
    pub row: McpRow,
    /// 标题下面：「正常 · 12 个工具 · 昨天 21:10 检查」
    pub note: String,
    /// 命令型的
    pub cmd: bool,
    /// 「命令」「HTTP」「SSE」
    pub transport: String,
    pub vars: Vec<McpVar>,
    /// 存着的使用范围（交给 [`range`]）；所有项目的是 None
    pub only: Option<Vec<String>>,
    pub tools: Vec<String>,
    /// 由 Kuai 登录着：「已登录」「登录已过期」，旁边给「退出登录」；没登录过的是空的
    pub signed: String,
    /// 过期了：旁边给「登录…」
    pub expired: bool,
    /// 从目录添加的写着哪一版：「0.1.3」「0.1.3，有新版 0.2.0」；自己写的是空的
    pub version: String,
    /// 有新版：旁边给「更新…」（[`renew`]）
    pub fresh: bool,
}

fn var(var: &Var, missing: bool) -> McpVar {
    McpVar {
        name: var.name.clone(),
        shown: match (missing, var.secret) {
            (true, _) => tr("未填写").into(),
            (false, true) => format!("{}{DOTS}", var.prefix),
            (false, false) => var.value.clone(),
        },
        secret: var.secret,
        missing,
    }
}

fn transport(kind: &Kind) -> String {
    match kind {
        Kind::Cmd { .. } => tr("命令").into(),
        Kind::Url { sse: false, .. } => "HTTP".into(),
        Kind::Url { sse: true, .. } => "SSE".into(),
    }
}

/// 单个服务那一页；没有这个的（刚在别处删了）是 None。
pub fn one(board: &Board, id: &str, checking: &[String], clock: Clock) -> Option<McpOne> {
    let found = find(board, id)?;
    let row = row(board, found, checking);
    let checked = (found.checked.as_ref()).filter(|_| row.state.tone == McpTone::Plain);
    let mut tools = Vec::new();
    let mut note = String::new();
    if let Some(checked) = checked
        && let End::Ok { tools: names } = &checked.end
    {
        let when = clock.when(checked.at * 1000);
        note = [
            tr("正常").to_string(),
            row.state.text.clone(),
            // 「刚刚检查」「06:28 检查」
            match when.ends_with(|c: char| c.is_ascii_digit()) {
                true => tf!("{when} 检查", when),
                false => tf!("{when}检查", when),
            },
        ]
        .join(" · ");
        tools = names.clone();
    }
    if note.is_empty() && matches!(row.state.tone, McpTone::Plain | McpTone::Busy) {
        note = row.state.text.clone();
    }
    let missing = |one: &Var| one.secret && found.missing.contains(&one.name);
    Some(McpOne {
        note,
        cmd: found.server.is_cmd(),
        transport: transport(&found.server.kind),
        vars: (found.server.vars.iter())
            .map(|one| var(one, missing(one)))
            .collect(),
        only: found.server.only.clone(),
        tools,
        signed: match found.signed {
            None => String::new(),
            Some(Signed::In) => tr("已登录").into(),
            Some(Signed::Expired) => tr("登录已过期").into(),
        },
        expired: found.signed == Some(Signed::Expired),
        version: match (&found.server.from, &found.fresh) {
            (Some(from), Some(fresh)) => tf!(
                "{old}，有新版 {new}",
                old = from.version.as_str(),
                new = fresh.version.as_str()
            ),
            (Some(from), None) => from.version.clone(),
            _ => String::new(),
        },
        fresh: found.fresh.is_some(),
        row,
    })
}

// ---------- 使用范围 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpRange {
    /// 「所有项目」「仅 mochi-web」「仅 2 个项目」；一个也没选的写要选
    pub text: String,
    /// 仅所选项目
    pub some: bool,
    /// 一个也没选：还不能存
    pub empty: bool,
    pub projects: Vec<McpProject>,
    /// 项目多，给筛选框
    pub many: bool,
    /// 下面的一行
    pub tail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpProject {
    pub key: String,
    pub name: String,
    /// 在这台主机上的目录：几个同名的分得清，按工作区分组也照它；别的主机上的是空的
    pub dir: String,
    pub on: bool,
    /// 只剩这一个选着，去不掉：至少要有一个
    pub last: bool,
}

fn project_name(board: &Board, key: &str) -> String {
    let named = board.projects.iter().find(|one| one.is(key));
    (named.map(|one| one.name.clone()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| tr("未知项目").into())
}

fn range_text(board: &Board, only: Option<&[String]>) -> String {
    match only {
        None => tr("所有项目").into(),
        Some([]) => tr("请至少选择一个项目").into(),
        Some([one]) => tf!("仅 {name}", name = project_name(board, one)),
        Some(many) => tf!("仅 {n} 个项目", n = many.len()),
    }
}

/// 使用范围选成 `only` 的样子（还没存的也交进来）。存着、这台主机上没有的项目也列出来。
pub fn range(board: &Board, only: Option<&[String]>) -> McpRange {
    let picked = only.unwrap_or_default();
    let row = |one: &fr_core::mcp::Project| {
        // 存着的可能是共用的另一个编号：照存着的交回去
        let kept = picked.iter().find(|key| one.is(key));
        McpProject {
            key: kept.unwrap_or(&one.key).clone(),
            name: project_name(board, &one.key),
            dir: one.dir.clone(),
            on: kept.is_some(),
            last: kept.is_some() && picked.len() == 1,
        }
    };
    let away = (picked.iter())
        .filter(|key| board.projects.iter().all(|one| !one.is(key)))
        .map(|key| McpProject {
            key: key.clone(),
            name: project_name(board, key),
            dir: String::new(),
            on: true,
            last: picked.len() == 1,
        });
    let here = (board.projects.iter())
        .filter(|one| !one.dir.is_empty() || picked.iter().any(|key| one.is(key)));
    let projects: Vec<McpProject> = here.map(row).chain(away).collect();
    McpRange {
        text: range_text(board, only),
        some: only.is_some(),
        empty: only.is_some_and(<[String]>::is_empty),
        many: projects.len() > MANY,
        tail: match only {
            Some(_) => tr("工作树沿用主仓库的设置").into(),
            None => String::new(),
        },
        projects,
    }
}

// ---------- 添加 ----------

/// 粘贴里认出来的一条。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpEntry {
    pub name: String,
    pub mark: Mark,
    pub transport: String,
    pub at: String,
    pub vars: Vec<McpVar>,
    /// 「未使用的字段：timeout」
    pub ignored: String,
    /// 要留意的：「已有同名服务」
    pub warn: String,
    /// 已经有了，不能再加
    pub has: bool,
    /// 有要填的
    pub blank: bool,
    /// 只有这一条时，点「添加」先开对话框：要填变量，或者要看清运行什么
    pub ask: bool,
}

/// 常用的一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpCommon {
    pub name: String,
    pub mark: Mark,
    pub about: String,
    /// 「需要登录」「需要密钥」
    pub need: String,
    pub has: bool,
    pub ask: bool,
}

/// 添加页，照输入框里的字。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpAdd {
    /// 看得出是配置、读不了的原因
    pub bad: String,
    /// 粘贴的：序号交给 [`pasted`]
    pub entries: Vec<McpEntry>,
    pub common: Vec<McpCommon>,
    /// 「未找到「x」」；给了 `query` 的先不写，看官方目录里有没有
    pub none: String,
    /// 拿去官方目录里搜的词（[`market`]）：粘贴的、太短的是空的
    pub query: String,
}

/// 至少几个字才去官方目录里搜
const SEARCH: usize = 2;

fn asks(entry: &Entry) -> bool {
    entry.server.is_cmd() || !entry.server.vars.is_empty()
}

/// 旧的 SSE 传输不能由 Kuai 代发，带着密钥的用不了。
fn sse_secret(server: &Server) -> bool {
    matches!(server.kind, Kind::Url { sse: true, .. }) && server.guarded()
}

fn entry(board: &Board, one: &Entry) -> McpEntry {
    let server = &one.server;
    let blanks = one.blanks();
    let named = |row: &&Row| alike(&row.server.name, &server.name);
    let has = (board.servers.iter().filter(named)).any(|row| row.server.kind == server.kind);
    McpEntry {
        name: server.name.clone(),
        mark: mark(&server.name),
        transport: transport(&server.kind),
        at: server.at(),
        vars: (server.vars.iter())
            .map(|one| var(one, blanks.contains(&one.name.as_str())))
            .collect(),
        ignored: match one.ignored.is_empty() {
            true => String::new(),
            false => tf!("未使用的字段：{names}", names = one.ignored.join(tr("、"))),
        },
        warn: match (
            sse_secret(server),
            !has && board.servers.iter().any(|row| named(&row)),
        ) {
            (true, _) => tr("SSE 服务不支持使用密钥").into(),
            (false, true) => tr("已有同名服务").into(),
            (false, false) => String::new(),
        },
        has,
        blank: !blanks.is_empty(),
        ask: asks(one),
    }
}

/// 输入框里写着 `text` 时的添加页。
pub fn add(board: &Board, text: &str) -> McpAdd {
    let query = match mcp::read(text) {
        Pasted::Query(query) => query,
        Pasted::Servers(list) => {
            return McpAdd {
                entries: list.iter().map(|one| entry(board, one)).collect(),
                ..McpAdd::default()
            };
        }
        Pasted::Bad(bad) => {
            return McpAdd {
                bad,
                ..McpAdd::default()
            };
        }
    };
    let common: Vec<McpCommon> = (mcp_common::find(&query))
        .map(|one| {
            let entry = one.entry();
            McpCommon {
                name: one.name.into(),
                mark: mark(one.name),
                about: one.about().into(),
                need: match one.auth {
                    Auth::None => "",
                    Auth::Login => tr("需要登录"),
                    Auth::Bearer(_) => tr("需要密钥"),
                }
                .into(),
                has: (board.servers.iter()).any(|row| row.server.kind == entry.server.kind),
                ask: asks(&entry),
            }
        })
        .collect();
    McpAdd {
        none: match common.is_empty() {
            true => tf!("未找到「{query}」", query),
            false => String::new(),
        },
        common,
        query: match query.trim() {
            short if short.chars().count() < SEARCH => String::new(),
            query => query.into(),
        },
        ..McpAdd::default()
    }
}

/// 粘贴的第 `index` 条。
pub fn pasted(text: &str, index: u32) -> Option<Entry> {
    match mcp::read(text) {
        Pasted::Servers(mut list) if (index as usize) < list.len() => {
            Some(list.swap_remove(index as usize))
        }
        _ => None,
    }
}

fn common_of(name: &str) -> Option<&'static Common> {
    mcp_common::LIST.iter().find(|one| one.name == name)
}

/// 叫 `name` 的常用的。
pub fn common(name: &str) -> Option<Entry> {
    common_of(name).map(Common::entry)
}

/// 不用填的直接加：交给 `mcp.save`。
pub fn save_entry(entry: &Entry) -> Save {
    Save {
        server: entry.server.clone(),
        secrets: entry.secrets.clone(),
    }
}

// ---------- 添加、编辑的对话框 ----------

/// 对话框里填着的：界面改了交回来（[`check`]、[`save`]）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpDraft {
    /// 改的是哪个；新加的是空的
    pub id: String,
    /// 对话框的标题
    pub title: String,
    pub name: String,
    pub cmd: bool,
    /// 命令或网址
    pub at: String,
    /// 打开时写着的，和 `sse` 一起认传输方式
    pub was: String,
    pub sse: bool,
    pub vars: Vec<McpField>,
    /// 在哪申请密钥（网址）；没有是空的
    pub link: String,
    /// 用户自己登记的登录客户端；没有是空的
    pub client: String,
    /// 它的密钥：空着就是没有，或者照存着的
    pub client_secret: String,
    /// 从哪个目录添加的（[`mcp::Origin`]，JSON）；自己写的是空的
    #[serde(default)]
    pub from: String,
}

/// 一个环境变量、请求头。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpField {
    pub name: String,
    pub value: String,
    /// 值前面固定的一段（`Bearer `），画在框的前面
    pub prefix: String,
    pub secret: bool,
    /// 发布者写的说明，写在框的下面；没有是空的
    #[serde(default)]
    pub hint: String,
}

/// 对话框里跟着填的变的几样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpCheck {
    /// 变量下面的几句
    pub notes: Vec<McpNote>,
    /// 各个变量的主机上存没存着值：存着的空着就是不改
    pub kept: Vec<bool>,
    /// 客户端密钥存没存着
    pub client_kept: bool,
    /// 「登录客户端」下面的一句：什么时候要填、登记哪个回调地址
    pub client_note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpNote {
    pub text: String,
    pub warn: bool,
}

fn draft(server: &Server, secrets: &BTreeMap<String, String>) -> McpDraft {
    McpDraft {
        name: server.name.clone(),
        cmd: server.is_cmd(),
        at: server.at(),
        was: server.at(),
        sse: matches!(server.kind, Kind::Url { sse: true, .. }),
        vars: (server.vars.iter())
            .map(|one| McpField {
                name: one.name.clone(),
                value: match one.secret {
                    true => secrets.get(&one.name).cloned().unwrap_or_default(),
                    false => one.value.clone(),
                },
                prefix: one.prefix.clone(),
                secret: one.secret,
                hint: String::new(),
            })
            .collect(),
        client: (server.client.as_ref()).map_or_else(String::new, |client| client.id.clone()),
        from: (server.from.as_ref())
            .and_then(|from| serde_json::to_string(from).ok())
            .unwrap_or_default(),
        ..McpDraft::default()
    }
}

/// 加一个（[`pasted`]、[`common`] 给的）。
pub fn draft_new(entry: &Entry) -> McpDraft {
    let known = (mcp_common::LIST.iter()).find(|one| one.entry().server.kind == entry.server.kind);
    McpDraft {
        title: tr("添加 MCP 服务").into(),
        link: match known.map(|one| one.auth) {
            Some(Auth::Bearer(link)) => link.into(),
            _ => String::new(),
        },
        ..draft(&entry.server, &entry.secrets)
    }
}

/// 改清单里的 `id`；没有、由插件提供的是 None。
pub fn draft_edit(board: &Board, id: &str) -> Option<McpDraft> {
    let row = find(board, id).filter(|row| row.plugin.is_empty())?;
    let new = draft_new(&Entry {
        server: row.server.clone(),
        ..Entry::default()
    });
    Some(McpDraft {
        id: id.into(),
        title: tf!("编辑 {name}", name = row.server.name),
        ..new
    })
}

/// 命令、网址写成 [`Kind`]。没动过的照原来的，不再拆一遍。
fn kind_of(draft: &McpDraft, old: Option<&Row>) -> Result<Kind, String> {
    let at = draft.at.trim();
    if let Some(row) = old.filter(|_| at == draft.was) {
        return Ok(row.server.kind.clone());
    }
    if draft.cmd {
        let words = mcp::words(at).ok_or_else(|| tr("命令中的引号不完整").to_string())?;
        let (command, args) = words.split_first().ok_or_else(|| tr("请填写命令"))?;
        return Ok(Kind::Cmd {
            command: command.clone(),
            args: args.to_vec(),
        });
    }
    let path = at.split(['?', '#']).next().unwrap_or(at);
    Ok(Kind::Url {
        sse: match at == draft.was {
            true => draft.sse,
            false => path.ends_with("/sse"),
        },
        url: at.into(),
    })
}

/// `Authorization` 里连着写的 `Bearer …` 分成固定的一段和密钥。
fn split_scheme(field: &McpField) -> (String, String) {
    let value = field.value.trim();
    let schemes = [field.prefix.as_str(), "Bearer ", "Basic ", "token "];
    let found = (schemes.iter()).find(|scheme| {
        let head = value.get(..scheme.len()).unwrap_or_default();
        !scheme.is_empty() && head.eq_ignore_ascii_case(scheme)
    });
    match found {
        Some(scheme) => (scheme.to_string(), value[scheme.len()..].trim().into()),
        None => (field.prefix.clone(), value.into()),
    }
}

/// 名称和值都空着的一行（刚点了「添加」）不算。
fn idle(field: &McpField) -> bool {
    field.name.trim().is_empty() && field.value.is_empty()
}

fn built(board: &Board, draft: &McpDraft) -> Result<Save, String> {
    let old = find(board, &draft.id).filter(|_| !draft.id.is_empty());
    let mut save = Save {
        server: old.map_or_else(Server::default, |row| row.server.clone()),
        ..Save::default()
    };
    save.server.name = draft.name.trim().into();
    save.server.kind = kind_of(draft, old)?;
    if old.is_none() {
        save.server.from = serde_json::from_str(&draft.from).ok();
    }
    save.server.vars.clear();
    for field in draft.vars.iter().filter(|field| !idle(field)) {
        let name = field.name.trim().to_string();
        let mut made = Var {
            name: name.clone(),
            secret: field.secret,
            ..Var::default()
        };
        match (field.secret, draft.cmd) {
            (true, false) => {
                let (prefix, value) = split_scheme(field);
                made.prefix = prefix;
                save.secrets.insert(name, value);
            }
            (true, true) => {
                save.secrets.insert(name, field.value.clone());
            }
            (false, _) => made.value = field.value.clone(),
        }
        save.server.vars.push(made);
    }
    let id = draft.client.trim();
    // 换了地方的，存着的不再算数
    let had = (old.filter(|row| row.server.target() == save.server.target()))
        .and_then(|row| row.server.client.as_ref())
        .is_some_and(|client| client.secret && client.id == id);
    save.server.client = (!draft.cmd && !id.is_empty()).then(|| mcp::Client {
        id: id.into(),
        secret: had || !draft.client_secret.is_empty(),
    });
    if save.server.client.is_some() {
        let secret = draft.client_secret.trim().to_string();
        save.secrets.insert(mcp::CLIENT_SECRET.into(), secret);
    }
    save.secrets.retain(|_, value| !value.is_empty());
    Ok(save)
}

/// 主机上存着、这次还用得上的密钥：地址、命令改了的不算。
fn kept(board: &Board, draft: &McpDraft, server: Option<&Server>, name: &str) -> bool {
    let Some(row) = find(board, &draft.id).filter(|_| !draft.id.is_empty()) else {
        return false;
    };
    stored(row, name) && server.is_some_and(|server| server.target() == row.server.target())
}

fn stored(row: &Row, name: &str) -> bool {
    row.server.secrets().any(|one| one == name) && !row.missing.iter().any(|one| one == name)
}

pub fn check(board: &Board, draft: &McpDraft) -> McpCheck {
    let save = built(board, draft).ok();
    let server = save.as_ref().map(|save| &save.server);
    let kept: Vec<bool> = (draft.vars.iter())
        .map(|field| field.secret && kept(board, draft, server, field.name.trim()))
        .collect();
    let old = find(board, &draft.id).filter(|_| !draft.id.is_empty());
    let lost = (draft.vars.iter().zip(&kept)).any(|(field, kept)| {
        let had = old.is_some_and(|row| stored(row, field.name.trim()));
        field.secret && field.value.is_empty() && had && !kept
    });
    // 事先登记的客户端的密钥也一样
    let client = |row: &Row| {
        let client = row.server.client.as_ref();
        client.is_some_and(|one| one.secret && one.id == draft.client.trim())
    };
    let moved = |row: &Row| server.is_some_and(|new| new.target() != row.server.target());
    let lost =
        lost || draft.client_secret.is_empty() && old.is_some_and(|row| client(row) && moved(row));
    let named = (board.servers.iter())
        .any(|row| row.server.id != draft.id && alike(&row.server.name, &draft.name));
    let mut notes = Vec::new();
    let mut say = |text: &str, warn| {
        notes.push(McpNote {
            text: text.into(),
            warn,
        });
    };
    if lost {
        say(
            match draft.cmd {
                true => tr("更改命令后需重新填写密钥"),
                false => tr("更改地址后需重新填写密钥"),
            },
            true,
        );
    }
    if server.is_some_and(sse_secret) {
        say(tr("SSE 服务不支持使用密钥"), true);
    }
    if named && !draft.name.trim().is_empty() {
        say(tr("已有同名服务"), true);
    }
    if draft.vars.iter().any(|field| field.secret) {
        say(
            match draft.cmd {
                true => tr("密钥由 Kuai 保管，不写入各程序的配置；在运行环境中使用时传入其中"),
                false => tr("密钥由 Kuai 保管，不写入各程序的配置"),
            },
            false,
        );
    }
    let same = |row: &Row| server.is_some_and(|server| server.target() == row.server.target());
    McpCheck {
        client_kept: old.is_some_and(|row| same(row) && client(row)),
        client_note: tf!(
            "仅在服务要求事先登记客户端时填写，回调地址为 {url}",
            url = oauth::redirect(PORT)
        ),
        notes,
        kept,
    }
}

/// 填好的收成 `mcp.save` 的参数；没填对的写哪里。新加的要填的都要填，改的能空着（写「缺少密钥」）。
pub fn save(board: &Board, draft: &McpDraft) -> Result<Save, String> {
    let save = built(board, draft)?;
    if let Some(wrong) = save.server.wrong() {
        return Err(wrong);
    }
    let blank = |var: &&Var| var.value.is_empty() && !save.secrets.contains_key(&var.name);
    if draft.id.is_empty()
        && let Some(var) = save.server.vars.iter().find(blank)
    {
        return Err(tf!("请填写 {name}", name = var.name));
    }
    if let Some((name, _)) =
        (save.secrets.iter()).find(|(_, value)| value.contains(['\0', '\n', '\r']))
    {
        return Err(tf!("{name} 的值中不能有换行", name));
    }
    Ok(save)
}

// ---------- 接管 ----------

/// 接管里选着的：没交来的照默认（停用着的不勾，内容不同的选头一种，放哪照建议）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpChosen {
    /// [`McpGroup::key`]
    pub key: String,
    pub on: bool,
    /// 用哪一种内容（[`McpGroup::choices`] 的序号）
    pub pick: u32,
    /// 留在原处
    pub stay: bool,
}

/// 「由 Kuai 管理…」的对话框：一个，或者全部。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpAdopt {
    pub title: String,
    pub groups: Vec<McpGroup>,
    /// 移到 Kuai 的：从哪个文件移除哪一条
    pub drops: Vec<String>,
    /// 同名、内容不同，不动的
    pub keeps: Vec<String>,
    /// 勾着几个
    pub count: u32,
    pub action: String,
}

/// 同名的几条合成一个。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpGroup {
    pub key: String,
    pub name: String,
    pub mark: Mark,
    pub on: bool,
    pub pick: u32,
    /// 「Claude Code、Codex」；内容不同的写要选
    pub note: String,
    /// 内容不同的几种；一样的只有一种
    pub choices: Vec<McpChoice>,
    /// 放哪：头一个是建议的
    pub ways: Vec<McpWay>,
    pub stay: bool,
    /// 建议留在原处的原因；没有的空着
    pub why: String,
}

/// 留在原处，或者移到 Kuai。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpWay {
    pub stay: bool,
    pub title: String,
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpChoice {
    /// 头一家：编号、标志，画图标用
    pub program: String,
    pub logo: String,
    pub by: String,
    pub transport: String,
    pub at: String,
    /// 变量的名称
    pub vars: String,
    pub paths: String,
}

type Group<'a> = Vec<Vec<&'a Own>>;

/// 能接管的：用户自己的配置里的，Kuai 里没有同名的。按名称合并，里面按内容分。`only` 是只要这一行（[`McpOwn::key`]）
/// 所在的那一组。
fn groups<'a>(board: &'a Board, only: Option<&str>) -> Vec<Group<'a>> {
    let mut groups: Vec<Group> = Vec::new();
    let known = |own: &Own| (board.servers.iter()).any(|row| alike(&row.server.name, &own.name));
    for own in board.own.iter().filter(|own| !own.shared && !known(own)) {
        match groups
            .iter_mut()
            .find(|group| alike(&group[0][0].name, &own.name))
        {
            None => groups.push(vec![vec![own]]),
            Some(group) => match group.iter_mut().find(|same| same_content(same[0], own)) {
                Some(same) => same.push(own),
                None => group.push(vec![own]),
            },
        }
    }
    if let Some(key) = only {
        groups.retain(|group| group.iter().flatten().any(|own| row_key(own) == key));
    }
    groups
}

/// 这一组选着哪一种。
struct Chosen<'a, 'b> {
    on: bool,
    pick: usize,
    same: &'a [&'b Own],
    stay: bool,
}

fn chosen_of<'a, 'b>(group: &'a Group<'b>, chosen: &[McpChosen], one: bool) -> Chosen<'a, 'b> {
    let given = chosen.iter().find(|one| one.key == key_of(group));
    let on = given.map_or(!group.iter().flatten().all(|own| own.off), |one| one.on);
    let pick = given
        .map_or(0, |one| one.pick as usize)
        .min(group.len() - 1);
    let same = group[pick].as_slice();
    let stay = given.map_or(mcp::advise(&same[0].kind).is_some(), |one| one.stay);
    Chosen {
        on: on || one,
        pick,
        same,
        stay,
    }
}

fn key_of(group: &Group) -> String {
    let name = &group[0][0].name;
    slug(name, name).replace('-', "_")
}

fn place(board: &Board, own: &Own) -> String {
    match own.path.is_empty() {
        true => program_name(board, &own.program),
        false => own.path.clone(),
    }
}

/// `only` 是只接管这一行（[`McpOwn::key`]），空着是全部。
pub fn adopting(board: &Board, only: &str, chosen: &[McpChosen]) -> McpAdopt {
    let mut made = McpAdopt::default();
    let one = !only.is_empty();
    for group in groups(board, Some(only).filter(|_| one)) {
        let picked = chosen_of(&group, chosen, one);
        let first = picked.same[0];
        made.count += u32::from(picked.on);
        if picked.on {
            if !picked.stay {
                let drops = picked.same.iter().map(|own| drop_line(board, own));
                made.drops.extend(drops);
            }
            let others = (group.iter().enumerate()).filter(|(at, _)| *at != picked.pick);
            made.keeps.extend(others.map(|(_, same)| {
                let program = names_of(board, same);
                let text = tf!("{program} 中的同名服务内容不同，保留", program);
                tf!("{name}：{text}", name = first.name, text)
            }));
        }
        let all: Vec<&Own> = group.iter().flatten().copied().collect();
        let why = mcp::advise(&first.kind);
        let stay = McpWay {
            stay: true,
            title: tr("留在原处").into(),
            note: tf!(
                "配置仍由 {program} 或其他软件维护，其他程序也可使用，改动自动生效",
                program = names_of(board, picked.same)
            ),
        };
        let moved = McpWay {
            stay: false,
            title: tr("移到 Kuai").into(),
            note: tr("可编辑、按程序停用并同步。从原配置中移除并备份，不经 Kuai 启动时无法使用")
                .into(),
        };
        made.groups.push(McpGroup {
            key: key_of(&group),
            name: first.name.clone(),
            mark: mark(&first.name),
            on: picked.on,
            pick: picked.pick as u32,
            note: match group.len() {
                1 => names_of(board, &all),
                _ => tr("内容不同，请选择一项").into(),
            },
            ways: match why {
                Some(_) => vec![stay, moved],
                None => vec![moved, stay],
            },
            stay: picked.stay,
            why: why.unwrap_or_default().into(),
            choices: (group.iter())
                .map(|same| McpChoice {
                    program: same[0].program.clone(),
                    logo: logo(&same[0].program),
                    by: names_of(board, same),
                    transport: transport(&same[0].kind),
                    at: at_of(&same[0].kind),
                    vars: (same[0].vars.iter())
                        .map(|var| var.name.as_str())
                        .collect::<Vec<_>>()
                        .join(tr("、")),
                    paths: paths_of(same),
                })
                .collect(),
        });
    }
    made.title = match made.groups.as_slice() {
        [one] => tf!("由 Kuai 管理 {name}？", name = one.name.as_str()),
        all => tf!("由 Kuai 管理 {n} 个服务？", n = all.len()),
    };
    made.action = tr("由 Kuai 管理").into();
    made
}

fn drop_line(board: &Board, own: &Own) -> String {
    tf!(
        "从 {path} 中移除 {name}",
        path = place(board, own),
        name = own.name
    )
}

fn pick(own: &Own, stay: Option<bool>) -> Pick {
    Pick {
        program: own.program.clone(),
        name: own.name.clone(),
        path: own.path.clone(),
        digest: own.digest.clone(),
        stay,
    }
}

/// 交给 `mcp.adopt`。留在原处的一组一条；移动的，内容一样的几家都移走，不同的不动。
pub fn adopt_items(board: &Board, only: &str, chosen: &[McpChosen]) -> Adopt {
    let one = !only.is_empty();
    let groups = groups(board, Some(only).filter(|_| one));
    let picked = (groups.iter())
        .map(|group| chosen_of(group, chosen, one))
        .filter(|one| one.on);
    let items = picked.flat_map(|one| {
        let list = match one.stay {
            true => &one.same[..1],
            false => one.same,
        };
        list.iter().map(move |own| pick(own, Some(one.stay)))
    });
    Adopt {
        items: items.collect(),
    }
}

/// 接管的一条做得怎么样。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpTook {
    pub name: String,
    pub program: String,
    pub text: String,
    pub bad: bool,
    /// 「备份：~/.kuai/backups/…」
    pub backup: String,
    /// 单独重试时交给 [`retry`]
    pub pick: McpPick,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpPick {
    pub program: String,
    pub name: String,
    pub path: String,
    pub digest: String,
    pub stay: bool,
}

/// 有没做成的才要看：全成了的直接回清单。
pub fn took(adopted: &Adopted) -> Vec<McpTook> {
    let board = &adopted.board;
    (adopted.done.iter())
        .map(|one| {
            let pick = &one.pick;
            let stay = pick.stay == Some(true);
            // 已经在 Kuai 里了，没做成的是移除原来的
            let there =
                one.added || (board.servers.iter()).any(|row| alike(&row.server.name, &pick.name));
            McpTook {
                name: pick.name.clone(),
                program: program_name(board, &pick.program),
                text: match (one.why.as_str(), there) {
                    ("", _) => tr("已由 Kuai 管理").into(),
                    (why, true) if !stay => tf!("已由 Kuai 管理，原配置移除失败：{why}", why),
                    (why, _) => tf!("未能接管：{why}", why),
                },
                bad: !one.why.is_empty(),
                backup: match one.backup.is_empty() {
                    true => String::new(),
                    false => tf!("备份：{path}", path = one.backup),
                },
                pick: McpPick {
                    program: pick.program.clone(),
                    name: pick.name.clone(),
                    path: pick.path.clone(),
                    digest: pick.digest.clone(),
                    stay,
                },
            }
        })
        .collect()
}

pub fn retry(pick: &McpPick) -> Adopt {
    let pick = Pick {
        program: pick.program.clone(),
        name: pick.name.clone(),
        path: pick.path.clone(),
        digest: pick.digest.clone(),
        stay: Some(pick.stay),
    };
    Adopt { items: vec![pick] }
}

/// 从各程序自己的配置里去掉一行。
pub fn dropping(board: &Board, key: &str) -> Option<McpAsk> {
    let owns = dropped(board, key);
    let first = owns.first()?;
    Some(McpAsk {
        title: tf!("从配置中移除 {name}？", name = first.name.as_str()),
        body: tr("将从以下文件中移除，原文件会先备份：").into(),
        lines: paths_of(&owns).lines().map(str::to_string).collect(),
        action: tr("移除").into(),
    })
}

/// 交给 `mcp.drop`。
pub fn drop_items(board: &Board, key: &str) -> Adopt {
    let owns = dropped(board, key);
    Adopt {
        items: owns.into_iter().map(|own| pick(own, None)).collect(),
    }
}

/// 一行里的几条：内容一样的几家。留在原处、由 Kuai 管着的不在里面。
fn dropped<'a>(board: &'a Board, key: &str) -> Vec<&'a Own> {
    let own = || board.own.iter().filter(|own| !own.kept);
    let first = own().find(|own| row_key(own) == key);
    let same = |own: &&Own| {
        first.is_some_and(|first| {
            alike(&first.name, &own.name)
                && same_content(first, own)
                && (first.off, first.shared) == (own.off, own.shared)
        })
    };
    own().filter(same).collect()
}

// ---------- 各种确认 ----------

/// 一个确认框。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpAsk {
    pub title: String,
    pub body: String,
    /// 逐条列出来的
    pub lines: Vec<String>,
    pub action: String,
}

/// 程序 `program` 用着自己的同名服务 → 移到 Kuai。仓库里的不动，是 None。
pub fn takeover(board: &Board, id: &str, program: &str) -> Option<McpAsk> {
    let row = find(board, id)?;
    let owns = owned(board, program, &row.server.name);
    let first = owns.first()?;
    let name = &row.server.name;
    let differs = first.kind != row.server.kind;
    let program = program_name(board, program);
    Some(McpAsk {
        title: tf!("将 {name} 移到 Kuai？", name),
        body: sentences([
            match differs {
                true => tr("两者内容不同，将使用 Kuai 中的。"),
                false => "",
            },
            &tf!(
                "移动后由 Kuai 统一控制，原配置将备份。不经 Kuai 启动的 {program} 将无法使用此服务。",
                program
            ),
        ]),
        lines: owns.iter().map(|own| drop_line(board, own)).collect(),
        action: tr("移动").into(),
    })
}

/// 交给 `mcp.adopt`：Kuai 里已经有了，去掉它自己的就是并过来。
pub fn takeover_items(board: &Board, id: &str, program: &str) -> Adopt {
    let owns = find(board, id).map(|row| owned(board, program, &row.server.name));
    let owns = owns.into_iter().flatten();
    Adopt {
        items: owns.map(|own| pick(own, Some(false))).collect(),
    }
}

/// 开始（`on`）、停止往程序 `program` 的配置文件里写。
pub fn agree(board: &Board, program: &str, on: bool) -> Option<McpAsk> {
    let seat = (board.programs.iter()).find(|seat| seat.id == program)?;
    Some(agreeing(seat, on))
}

/// 同 [`agree`]：记忆页也问这一句。
pub(crate) fn agreeing(seat: &Seat, on: bool) -> McpAsk {
    let (name, path) = (&seat.name, &seat.writes);
    match on {
        true => McpAsk {
            title: tf!("写入 {name} 的配置？", name),
            body: tf!(
                "{name} 仅从自身的配置文件读取 MCP 服务。将在 {path} 中添加所启用的服务，其他条目不受影响。停用后将移除。",
                name,
                path
            ),
            action: tr("写入").into(),
            ..McpAsk::default()
        },
        false => McpAsk {
            title: tf!("停止写入 {name} 的配置？", name),
            body: tf!(
                "将从 {path} 中移除由 Kuai 添加的服务，其他条目不受影响。{name} 将无法使用这些服务。",
                name,
                path
            ),
            action: tr("停止写入").into(),
            ..McpAsk::default()
        },
    }
}

/// 删除。`also` 是别的主机跟着删的那一句（[`crate::sync::also_gone`]），只在这台的是空的。
pub fn removal(board: &Board, id: &str, also: &str) -> Option<McpAsk> {
    let row = find(board, id)?;
    let name = &row.server.name;
    let secrets = row.server.secrets().any(|name| stored(row, name));
    let body = match secrets {
        true => tr("将从此主机删除，包括保存的密钥。"),
        false => tr("将从此主机删除。"),
    };
    Some(McpAsk {
        title: tf!("删除 {name}？", name),
        body: sentences([body, also, tr("此操作无法撤销。")]),
        action: tr("删除").into(),
        ..McpAsk::default()
    })
}

/// 确认 AI 加的、改的一个：按钮「移除」「允许」。换成新版的也用它，按钮只有「更新」。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpAllow {
    pub id: String,
    pub title: String,
    /// 「由 Codex 添加 · 会话「修复登录」」
    pub from: String,
    /// 「将运行以下命令」「将连接以下网址」
    pub lead: String,
    pub at: String,
    pub vars: Vec<McpVar>,
    pub range: String,
    /// 停用着的程序；没有是空的
    pub off: String,
    /// 看到的是这一版，允许时带回去：之后又变了的不算
    pub digest: String,
    /// 换成哪一版；不是换新版的空着，给「移除」
    pub renew: String,
    /// 按钮上写的：「允许」「更新」
    pub action: String,
}

/// 换成目录里的新版：写出新的整条命令。变量只列新版多出来的，换好以后接着填（[`McpAllow::vars`] 不空就打开编辑）。
pub fn renew(board: &Board, id: &str) -> Option<McpAllow> {
    let row = find(board, id)?;
    let fresh = row.fresh.as_ref()?;
    let old = row.server.from.as_ref()?.version.as_str();
    Some(McpAllow {
        id: id.into(),
        title: tf!("更新 {title}？", title = row.server.name),
        from: format!("{old} → {}", fresh.version),
        lead: match fresh.more.is_empty() {
            true => tr("更新后将运行以下命令"),
            false => tr("更新后将运行以下命令，并需填写新增的变量"),
        }
        .into(),
        at: fresh.at.clone(),
        vars: fresh.more.iter().map(|one| var(one, one.secret)).collect(),
        renew: fresh.version.clone(),
        action: tr("更新").into(),
        ..McpAllow::default()
    })
}

pub fn allow(board: &Board, id: &str) -> Option<McpAllow> {
    let row = find(board, id)?;
    let asked = row.asked.as_ref()?;
    let server = &row.server;
    let by = asked_by(board, &asked.program);
    let session = match asked.session.as_str() {
        "" => String::new(),
        name => tf!("会话「{name}」", name),
    };
    let parts: Vec<String> = [by, session]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
    let off: Vec<String> = (server.off.iter())
        .map(|program| program_name(board, program))
        .collect();
    let missing = |one: &Var| one.secret && row.missing.contains(&one.name);
    Some(McpAllow {
        id: id.into(),
        title: tf!("允许 {title}？", title = server.name),
        from: parts.join(" · "),
        lead: match server.is_cmd() {
            true => tr("将运行以下命令"),
            false => tr("将连接以下网址"),
        }
        .into(),
        at: server.at(),
        vars: (server.vars.iter())
            .map(|one| var(one, missing(one)))
            .collect(),
        range: range_text(board, server.only.as_deref()),
        off: off.join(tr("、")),
        digest: row.digest.clone(),
        renew: String::new(),
        action: tr("允许").into(),
    })
}

/// 点了「允许」「更新」：哪个方法、什么参数。
pub fn allowed(ask: &McpAllow) -> (&'static str, serde_json::Value) {
    let id = ask.id.clone();
    match ask.renew.as_str() {
        "" => {
            let digest = ask.digest.clone();
            (mcp::method::ALLOW, serde_json::json!(Allow { id, digest }))
        }
        version => {
            let version = version.to_string();
            (mcp::method::RENEW, serde_json::json!(Renew { id, version }))
        }
    }
}

// ---------- 登录 ----------

/// 登录的窗口。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct McpLogin {
    pub title: String,
    /// 打开浏览器以前写出要去哪：「将在浏览器中打开 linear.app」
    pub text: String,
    /// 在浏览器中打开的；主机给的不是正经网址时是空的，不能点
    pub url: String,
    /// 粘贴的那一格上面写的
    pub paste: String,
    /// 收不到回调，只能粘贴
    pub only_paste: bool,
    /// 要先登记客户端：写着回调地址，填好客户端 ID 再来（[`login_client`]）
    pub client: bool,
    /// 要登记的回调地址
    pub redirect: String,
}

/// 主机给的网址能不能直接打开：`javascript:`、`file:` 和不加密的都不行，回空的。
fn openable(url: &str) -> String {
    match oauth::is_safe(url) {
        true => url.trim().into(),
        false => String::new(),
    }
}

/// 开始登录后主机回的 [`mcp::Logging`] 写成窗口上的字；`name` 是服务的名称，`heard` 是这一端收着回调。
pub fn login(name: &str, started: &mcp::Logging, heard: bool) -> McpLogin {
    let host = started.host.as_str();
    McpLogin {
        title: tf!("登录 {name}", name),
        text: match started.needs_client {
            true => tf!(
                "{host} 要求先登记客户端。请在其网站上创建 OAuth 应用，填入下面的回调地址，再将客户端 ID 填到这里。",
                host
            ),
            false => tf!("登录在浏览器中进行，网站为 {host}。", host),
        },
        url: openable(&started.url),
        paste: match (started.paste, heard) {
            (true, _) => tf!(
                "端口 {port} 被占用，无法自动完成。登录后请将浏览器地址栏中的网址粘贴到此处",
                port = PORT
            ),
            (false, false) => tr("登录后浏览器将无法打开页面，请将地址栏中的网址粘贴到此处").into(),
            (false, true) => tr("未自动完成时，将浏览器地址栏中的网址粘贴到此处").into(),
        },
        only_paste: started.paste || !heard,
        client: started.needs_client,
        redirect: oauth::redirect(PORT),
    }
}

/// 登记好的客户端存进服务里（`mcp.save`）；没有这个服务的是 None。
pub fn login_client(board: &Board, id: &str, client: &str, secret: &str) -> Option<Save> {
    let row = find(board, id).filter(|row| row.plugin.is_empty())?;
    let mut draft = draft(&row.server, &BTreeMap::new());
    draft.id = id.into();
    draft.client = client.into();
    draft.client_secret = secret.into();
    built(board, &draft).ok()
}

// ---------- 目录里的 ----------

/// 添加来源里的一个（[`crate::sources::service_at`]）：先开对话框，看清运行什么、填好要填的。
pub fn market_draft(one: &Listed) -> Option<McpDraft> {
    let mut made = draft_new(one.entry.as_ref()?);
    for field in &mut made.vars {
        field.hint = one.hints.get(&field.name).cloned().unwrap_or_default();
    }
    Some(made)
}

mod places;
pub use places::*;

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
