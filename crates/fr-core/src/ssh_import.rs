//! SSH 页的「导入」：各程序保存的会话、几种文件读成候选（读法在 kuaid 的 `sshx::import`，electerm 的
//! 书签在这里），勾选的一批变成主机表的改动。桌面端、命令行都经 kuaid 的 `ssh.import.*`。
//!
//! - 已有的按地址、端口、用户名认（[`same_target`]）：默认不勾，勾上即更新那一台。
//! - 分组按候选里的路径逐级对，同一上级下同名的并进已有的，没有的新建。
//! - 跳板机只认一级，按地址对到主机表里的、这一批里的；对不上的记着跳板没了，默认不勾。
//! - 密码另存在应用的那台；私钥由 kuaid 存成密钥（同一把按指纹认），主机改用它。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::ssh::Target;
use crate::store::{
    Connect, Forward, ForwardKind, Group, GroupTree, Host, Op, Snippet, Store, forward_target,
};

/// 读的文件最大这么大
pub const FILE_MAX: u64 = 16 << 20;
/// 选的文件夹最多读这么多个文件、这么深、一共这么大（编成 base64 后一行消息放得下，见
/// [`crate::protocol`] 的一行上限）
pub const FILES_MAX: usize = 4096;
pub const DEPTH_MAX: usize = 8;
pub const TOTAL_MAX: u64 = 44 << 20;

/// 从哪读：九种程序保存的会话，三种文件。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// `~/.ssh/config`
    Openssh,
    Xshell,
    Putty,
    Mobaxterm,
    Securecrt,
    Finalshell,
    Windterm,
    Tabby,
    Winscp,
    /// electerm 导出的书签
    Electerm,
    /// 名称,主机地址,端口,用户名,分组
    Csv,
    /// Kuai 导出的文件
    Kuai,
}

impl Source {
    /// 九种程序，界面里的先后
    pub const PROGRAMS: [Source; 9] = [
        Source::Openssh,
        Source::Xshell,
        Source::Putty,
        Source::Mobaxterm,
        Source::Securecrt,
        Source::Finalshell,
        Source::Windterm,
        Source::Tabby,
        Source::Winscp,
    ];
    /// 三种文件
    pub const FILES: [Source; 3] = [Source::Electerm, Source::Csv, Source::Kuai];

    pub fn is_file(self) -> bool {
        Self::FILES.contains(&self)
    }

    /// 选文件时选文件夹（会话一个文件一个的程序）。
    pub fn folder(self) -> bool {
        matches!(
            self,
            Source::Xshell | Source::Securecrt | Source::Finalshell
        )
    }

    /// 来源列表里的小方块：缩写和颜色（RGB）。
    pub fn badge(self) -> (&'static str, u32) {
        match self {
            Source::Openssh => ("SSH", 0x94a3b8),
            Source::Xshell => ("Xs", 0xfb923c),
            Source::Putty => ("Pu", 0x60a5fa),
            Source::Mobaxterm => ("Mx", 0x4ade80),
            Source::Securecrt => ("Cr", 0xa78bfa),
            Source::Finalshell => ("Fs", 0x38bdf8),
            Source::Windterm => ("Wt", 0xf472b6),
            Source::Tabby => ("Tb", 0xfacc15),
            Source::Winscp => ("Ws", 0x2dd4bf),
            Source::Electerm => ("el", 0x86efac),
            Source::Csv => ("CSV", 0x94a3b8),
            Source::Kuai => ("K", 0x8aaaff),
        }
    }

    /// 给人看的名称：程序名不译。
    pub fn label(self) -> &'static str {
        match self {
            Source::Openssh => tr("OpenSSH 配置"),
            Source::Xshell => "Xshell",
            Source::Putty => "PuTTY",
            Source::Mobaxterm => "MobaXterm",
            Source::Securecrt => "SecureCRT",
            Source::Finalshell => "FinalShell",
            Source::Windterm => "WindTerm",
            Source::Tabby => "Tabby",
            Source::Winscp => "WinSCP",
            Source::Electerm => "electerm",
            Source::Csv => "CSV",
            Source::Kuai => tr("Kuai 文件"),
        }
    }
}

/// 读出来的一台。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub name: String,
    /// 交给 ssh 的目标（地址、端口、用户名写全，不用别名）
    pub destination: String,
    /// 不用 SSH、由插件连的（Kuai 文件里的）；目标是空的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect: Option<Connect>,
    /// 分组：从顶层起各级的名称，空的是未分组
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<String>,
    #[serde(default)]
    pub password_auth: bool,
    /// 存着的密码（私钥登录的是私钥口令）：读的时候要了才有，见 [`Self::has_password`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// 来源里存着密码、解得出来
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_password: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<ImportKey>,
    /// 跳板机的目标
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forwards: Vec<ImportForward>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_dir: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forward_agent: bool,
    /// 连接路径（Kuai 文件里的）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// 连接后运行的快捷命令（Kuai 文件里的）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Snippet>,
    /// 主机表里地址、端口、用户名相同的那台：勾上即更新它
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
    /// 默认勾上：托管平台的（`User git`）、已经有的、跳板没了的不勾
    #[serde(default)]
    pub on: bool,
    /// 密码、私钥留在读的那台（[`Batch::hold`]）时，这一台在留下的那批里是第几个
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<usize>,
    /// 原来经跳板机连接，导入后跳板没了、会改走直连（多级跳板、`ProxyCommand` 不保留；跳板机不在
    /// 主机表、这一批里）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub jump_lost: bool,
}

/// 候选带的私钥。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportKey {
    /// 存成密钥时的名称：私钥的文件名，写在会话里的用会话的名称
    pub name: String,
    /// 私钥文件（读的那台上的路径）；写在会话里的是空的
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub public: String,
    /// 私钥内容：读的时候要了才有
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<String>,
    /// Kuai 里已有这一把（按指纹）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub known: bool,
}

/// 候选带的端口转发。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportForward {
    #[serde(default)]
    pub kind: ForwardKind,
    pub port: u16,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
}

/// Kuai 文件里分组的设置：按路径对，新建这个分组时用。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupProps {
    pub path: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<ImportKey>,
    /// 跳板机的目标
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jump: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
}

/// 读出来的一批（`ssh.import.read` 的结果），也是 `ssh.import.apply` 的参数（只放勾选的）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    pub items: Vec<Candidate>,
    /// 跳过了几条（不是 SSH 的会话、没写地址的）
    #[serde(default, skip_serializing_if = "is_zero")]
    pub skipped: usize,
    /// Kuai 文件里分组的设置
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<GroupProps>,
    /// Kuai 文件里的快捷命令
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    /// 密码、私钥留在读的那台 kuaid（网页读的），应用时按这个取回（[`Batch::restore`]）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Batch {
    /// 密码、私钥留在这台（记在 `id` 下）：给出去的这批不带，各台记着在留下的那批里的位置。
    pub fn held(&self, id: &str) -> Self {
        let mut out = self.clone().without_secrets();
        for (at, item) in out.items.iter_mut().enumerate() {
            item.held = Some(at);
        }
        out.hold = Some(id.to_string());
        out
    }

    /// 从留下的那批（`held`）取回密码、私钥：密码只给还要（`has_password`、没带密码）的，私钥按指纹对，
    /// 只给还带着这把密钥、没带私钥的。
    pub fn restore(&mut self, held: &Batch) {
        let privates: BTreeMap<&str, &str> =
            (held.items.iter().filter_map(|item| item.key.as_ref()))
                .chain(held.groups.iter().filter_map(|group| group.key.as_ref()))
                .filter_map(|key| Some((key.fingerprint.as_str(), key.private.as_deref()?)))
                .filter(|(fingerprint, _)| !fingerprint.is_empty())
                .collect();
        let fill = |key: &mut Option<ImportKey>| {
            if let Some(key) = key.as_mut().filter(|key| key.private.is_none())
                && let Some(private) = privates.get(key.fingerprint.as_str())
            {
                key.private = Some(private.to_string());
            }
        };
        for item in &mut self.items {
            let kept = (item.held).and_then(|at| held.items.get(at));
            if item.has_password
                && item.password.is_none()
                && let Some(kept) = kept
            {
                item.password = kept.password.clone();
            }
            fill(&mut item.key);
            item.held = None;
        }
        for group in &mut self.groups {
            fill(&mut group.key);
        }
        self.hold = None;
    }

    /// 去掉密码、私钥（命令行列出来、只看数量时）。
    pub fn without_secrets(mut self) -> Self {
        for item in &mut self.items {
            item.password = None;
            if let Some(key) = &mut item.key {
                key.private = None;
            }
        }
        for group in &mut self.groups {
            if let Some(key) = &mut group.key {
                key.private = None;
            }
        }
        self
    }
}

/// Kuai 文件加没加密：最外层写着 `cipher`。
pub fn kuai_encrypted(data: &[u8]) -> bool {
    serde_json::from_slice::<Value>(data)
        .is_ok_and(|value| value.get("cipher").is_some_and(|cipher| !cipher.is_null()))
}

/// 地址、端口、用户名都一样：主机名不分大小写，没写端口的是 22。
pub fn same_target(a: &str, b: &str) -> bool {
    let (a, b) = (Target::parse(a), Target::parse(b));
    let port = |target: &Target| target.port.parse::<u16>().unwrap_or(22);
    a.host.eq_ignore_ascii_case(&b.host) && a.user == b.user && port(&a) == port(&b)
}

/// 地址、用户名、端口拼成目标；地址写得不对是 None。
pub fn target_of(host: &str, user: &str, port: Option<u16>) -> Option<String> {
    let host = host.trim();
    let target = Target {
        host: host.trim_matches(['[', ']']).to_string(),
        user: user.trim().to_string(),
        port: (port.filter(|port| ![0, 22].contains(port)))
            .map(|port| port.to_string())
            .unwrap_or_default(),
    };
    let destination = target.compose();
    (!target.host.is_empty() && Target::well_formed(&destination)).then_some(destination)
}

/// electerm 导出的书签（`bookmarks-*.json`）：`{bookmarkGroups, bookmarks}`，也认只有书签的数组。
/// 存地址、端口、用户名、登录方式、分类（多级的照样建成各级分组）、备注、初始目录、密码、写在书签
/// 里的私钥和口令；只有一级跳转。返回 SSH 的那些，和跳过了几条别的（串口、远程桌面之类，没写地址
/// 的）。不是这种文件是 None。
pub fn parse_electerm(text: &str) -> Option<Batch> {
    let list = |value: Option<Value>| match value {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    };
    let (bookmarks, groups) = match serde_json::from_str(text).ok()? {
        Value::Array(list) => (list, Vec::new()),
        Value::Object(mut map) if map.contains_key("bookmarks") => (
            list(map.remove("bookmarks")),
            list(map.remove("bookmarkGroups")),
        ),
        _ => return None,
    };
    // 每一条都得像书签（写着地址或类型），不然是别的 JSON 文件
    let bookmarkish = |value: &Value| value["host"].is_string() || value["type"].is_string();
    if !bookmarks.iter().all(bookmarkish) {
        return None;
    }
    let text_of = |value: &Value, key: &str| -> String {
        value[key].as_str().unwrap_or_default().trim().to_string()
    };
    let filled = |text: String| (!text.is_empty()).then_some(text);
    let target = |value: &Value| -> Option<String> {
        let port = match &value["port"] {
            Value::Number(port) => port.as_u64().and_then(|port| u16::try_from(port).ok()),
            Value::String(port) => port.trim().parse().ok(),
            _ => None,
        };
        target_of(&text_of(value, "host"), &text_of(value, "username"), port)
    };
    // 书签所在的分类和它的各级上级（子分类记在上级的 bookmarkGroupIds 里），从顶层起的名称；默认的
    // 那个分类在顶层、不算分组；绕成圈的到重复处为止
    let lists = |group: &Value, key: &str, id: &str| {
        !id.is_empty()
            && (group[key].as_array())
                .is_some_and(|ids| ids.iter().any(|item| item.as_str() == Some(id)))
    };
    let groups_of = |id: &str| -> Vec<String> {
        let (mut names, mut seen) = (Vec::new(), Vec::new());
        let mut next = groups.iter().find(|group| lists(group, "bookmarkIds", id));
        while let Some(group) = next {
            let at = group["id"].as_str().unwrap_or_default();
            if at == "default" || seen.contains(&at) {
                break;
            }
            seen.push(at);
            names.extend(filled(text_of(group, "title")));
            next = groups.iter().find(|up| lists(up, "bookmarkGroupIds", at));
        }
        names.reverse();
        names
    };
    let mut batch = Batch::default();
    for bookmark in &bookmarks {
        let ssh = matches!(bookmark["type"].as_str(), None | Some("" | "ssh"));
        let Some(destination) = target(bookmark).filter(|_| ssh) else {
            batch.skipped += 1;
            continue;
        };
        let name = filled(text_of(bookmark, "title")).unwrap_or_else(|| text_of(bookmark, "host"));
        // 密码不去空格
        let password = bookmark["password"].as_str().unwrap_or_default();
        let private = text_of(bookmark, "privateKey");
        let password_auth = match bookmark["authType"].as_str() {
            Some("password") => true,
            Some(_) => false,
            None => !password.is_empty() && private.is_empty(),
        };
        let key = (!password_auth && !private.is_empty()).then(|| ImportKey {
            name: name.clone(),
            private: Some(format!("{private}\n")),
            ..ImportKey::default()
        });
        // 私钥登录的存口令
        let password = match password_auth {
            true => filled(password.to_string()),
            false => (key.is_some())
                .then(|| {
                    bookmark["passphrase"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .and_then(filled),
        };
        // 一级跳板记下跳的那台；多级的不保留，记着跳板没了
        let hops = bookmark["connectionHoppings"].as_array();
        let (jump, jump_lost) = match hops.map(Vec::as_slice) {
            None | Some([]) => (None, false),
            Some([only]) => match target(only) {
                Some(destination) => (Some(destination), false),
                None => (None, true),
            },
            Some(_) => (None, true),
        };
        batch.items.push(Candidate {
            name,
            destination,
            groups: groups_of(bookmark["id"].as_str().unwrap_or_default()),
            password_auth,
            has_password: password.is_some(),
            password,
            key,
            jump,
            note: filled(text_of(bookmark, "description")),
            start_dir: filled(text_of(bookmark, "startDirectory")),
            jump_lost,
            on: true,
            ..Candidate::default()
        });
    }
    Some(batch)
}

impl Candidate {
    /// 就是主机表里的 `host`：目标一样；插件连的是连接方式、填的都一样。
    fn is(&self, host: &Host) -> bool {
        match (&self.connect, &host.connect) {
            (None, None) => same_target(&host.destination, &self.destination),
            (Some(mine), Some(have)) => mine.kind() == have.kind() && mine.values == have.values,
            _ => false,
        }
    }

    /// 「地址」一栏写的。
    pub fn shown_target(&self) -> &str {
        match &self.connect {
            Some(connect) => &connect.address,
            None => &self.destination,
        }
    }
}

/// 对照主机表：已有的（[`Candidate::is`]）记下是哪台、不勾；Kuai 里已有的私钥标出来；跳板机不在主机表、
/// 这一批里的记着跳板没了、不勾。
pub fn settle(items: &mut [Candidate], store: &Store) {
    let batch: Vec<String> = items.iter().map(|item| item.destination.clone()).collect();
    let known = |jump: &str| {
        (store.hosts.iter()).any(|host| same_target(&host.destination, jump))
            || batch
                .iter()
                .any(|destination| same_target(destination, jump))
    };
    for item in items.iter_mut() {
        item.existing = (store.hosts.iter())
            .find(|host| item.is(host))
            .map(|host| host.id.clone());
        if let Some(key) = &mut item.key {
            key.known = (store.keys.iter()).any(|known| known.fingerprint == key.fingerprint);
        }
        if item.jump.as_deref().is_some_and(|jump| !known(jump)) {
            item.jump_lost = true;
        }
        item.on &= item.existing.is_none() && !item.jump_lost;
    }
}

/// 路径（从顶层起各级的名称）对到的分组：逐级在上一级的子分组里按名称找。空路径是 None。
pub fn group_at<'a>(groups: &'a [Group], path: &[String]) -> Option<&'a Group> {
    let tree = GroupTree(groups);
    let mut found: Option<&'a Group> = None;
    for name in path {
        let under = found.map(|group| group.id.as_str());
        found = Some(
            tree.children(under)
                .into_iter()
                .find(|group| &group.name == name)?,
        );
    }
    found
}

/// 各条路径上还没有的分组逐级新建（上级在前，id 依次取 `ids`），加进 `groups`。返回新建的。
pub fn add_groups(
    groups: &mut Vec<Group>,
    paths: &[Vec<String>],
    mut ids: impl Iterator<Item = String>,
) -> Vec<Group> {
    let mut added = Vec::new();
    for path in paths {
        for depth in 1..=path.len() {
            if group_at(groups, &path[..depth]).is_some() {
                continue;
            }
            let Some(id) = ids.next() else {
                return added;
            };
            let group = Group {
                id,
                name: path[depth - 1].clone(),
                parent: group_at(groups, &path[..depth - 1]).map(|group| group.id.clone()),
                ..Group::default()
            };
            groups.push(group.clone());
            added.push(group);
        }
    }
    added
}

/// 一批新的 id：`<前缀><毫秒><4 位随机十六进制>`，毫秒往后数，主机表里、`taken` 里已有的跳过。带随机数：
/// 各台主机同步同一份列表，两台同时新建不能撞号。
pub fn new_ids(
    store: &Store,
    prefix: char,
    count: usize,
    taken: impl Fn(&str) -> bool,
) -> Vec<String> {
    let used = |id: &str| {
        taken(id)
            || store.host(id).is_some()
            || store.group(id).is_some()
            || store.snippets.iter().any(|snippet| snippet.id == id)
            || store.forwards.iter().any(|forward| forward.id == id)
            || store.key(id).is_some()
    };
    let mut at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    let mut ids = Vec::with_capacity(count);
    let salt = {
        use std::hash::{BuildHasher as _, RandomState};
        RandomState::new().hash_one((std::process::id(), at, prefix)) as u16
    };
    while ids.len() < count {
        let id = format!("{prefix}{at}{salt:04x}");
        if !used(&id) {
            ids.push(id);
        }
        at += 1;
    }
    ids
}

/// 导入的改动，和要另存的密码（主机、密码）。
#[derive(Debug, Default)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub secrets: Vec<(Host, String)>,
    /// 新加、更新了几台主机，新建了几个分组、几条端口转发、几条快捷命令
    pub added: usize,
    pub updated: usize,
    pub groups: usize,
    pub forwards: usize,
    pub snippets: usize,
}

/// 把 `batch`（勾选的）存进主机表的改动：分组按路径逐级对（没有的新建，Kuai 文件里的设置一并
/// 带上），已有的那台更新（来源里写了的项），跳板机按地址对到主机表里的、这一批里的，快捷命令按名称
/// 和内容对。`keys`：私钥的指纹对到的密钥 id（kuaid 已经存好）。`taken`：主机表以外不能用的 id。
pub fn plan(
    store: &Store,
    batch: &Batch,
    keys: &BTreeMap<String, String>,
    taken: impl Fn(&str) -> bool,
) -> Plan {
    let picked = &batch.items;
    let mut plan = Plan::default();
    let key_of = |key: &Option<ImportKey>| {
        (key.as_ref()).and_then(|key| keys.get(&key.fingerprint).cloned())
    };
    // 主机：已有的用原来的 id
    let fresh = picked.iter().filter(|item| item.existing.is_none()).count();
    let mut fresh = new_ids(store, 'h', fresh, &taken).into_iter();
    let ids: Vec<String> = (picked.iter())
        .map(|item| {
            item.existing
                .clone()
                .or_else(|| fresh.next())
                .unwrap_or_default()
        })
        .collect();
    let host_of = |target: &str| {
        let known = store
            .hosts
            .iter()
            .find(|host| same_target(&host.destination, target));
        let batch = picked
            .iter()
            .position(|item| same_target(&item.destination, target));
        (known.map(|host| host.id.clone())).or_else(|| batch.map(|at| ids[at].clone()))
    };
    // 快捷命令：名称、内容都一样的用已有的
    let mut snippets: Vec<Snippet> = store.snippets.clone();
    let wanted = (batch.snippets.iter()).chain(picked.iter().filter_map(|item| item.run.as_ref()));
    let mut snippet_ids =
        new_ids(store, 'c', batch.snippets.len() + picked.len(), &taken).into_iter();
    for snippet in wanted {
        let same = |have: &Snippet| have.name == snippet.name && have.command == snippet.command;
        if snippets.iter().any(same) || snippet.command.trim().is_empty() {
            continue;
        }
        let Some(id) = snippet_ids.next() else {
            break;
        };
        let snippet = Snippet {
            id,
            ..snippet.clone()
        };
        snippets.push(snippet.clone());
        plan.ops.push(Op::PutSnippet { snippet });
        plan.snippets += 1;
    }
    let snippet_of = |run: &Option<Snippet>| {
        let run = run.as_ref()?;
        let same = |have: &&Snippet| have.name == run.name && have.command == run.command;
        snippets.iter().find(same).map(|snippet| snippet.id.clone())
    };
    // 分组：没有的逐级新建，Kuai 文件里写了设置的带上
    let mut groups = store.groups.clone();
    let paths: Vec<Vec<String>> = picked.iter().map(|item| item.groups.clone()).collect();
    let group_ids = new_ids(store, 'g', paths.iter().map(Vec::len).sum(), &taken);
    for mut group in add_groups(&mut groups, &paths, group_ids.into_iter()) {
        let path = path_of(&groups, &group.id);
        if let Some(props) = batch.groups.iter().find(|props| props.path == path) {
            group.color = props.color.clone();
            group.user = props.user.clone();
            group.key = key_of(&props.key);
            group.jump = props.jump.as_deref().and_then(host_of);
            group.route = props.route.clone();
        }
        plan.ops.push(Op::PutGroup { group });
        plan.groups += 1;
    }
    let mut forward_ids = new_ids(
        store,
        'f',
        picked.iter().map(|item| item.forwards.len()).sum(),
        &taken,
    )
    .into_iter();
    for (item, id) in picked.iter().zip(&ids) {
        let group = group_at(&groups, &item.groups).map(|group| group.id.clone());
        let jump = (item.jump.as_deref().and_then(host_of)).filter(|jump| jump != id);
        let (key, run) = (key_of(&item.key), snippet_of(&item.run));
        let host = match item.existing.as_deref().and_then(|id| store.host(id)) {
            // 已有的：来源里写了的项换掉，没写的留着
            Some(have) => {
                plan.updated += 1;
                Host {
                    name: item.name.clone(),
                    password_auth: item.password_auth,
                    key: key.or_else(|| have.key.clone()),
                    jump: jump.or_else(|| have.jump.clone()),
                    group: group.or_else(|| have.group.clone()),
                    note: item.note.clone().or_else(|| have.note.clone()),
                    start_dir: item.start_dir.clone().or_else(|| have.start_dir.clone()),
                    forward_agent: item.forward_agent || have.forward_agent,
                    route: item.route.clone().or_else(|| have.route.clone()),
                    run: run.or_else(|| have.run.clone()),
                    ..have.clone()
                }
            }
            None => {
                plan.added += 1;
                Host {
                    id: id.clone(),
                    name: item.name.clone(),
                    destination: item.destination.clone(),
                    connect: item.connect.clone(),
                    password_auth: item.password_auth,
                    key,
                    jump,
                    group,
                    note: item.note.clone(),
                    start_dir: item.start_dir.clone(),
                    forward_agent: item.forward_agent,
                    route: item.route.clone(),
                    run,
                    ..Host::default()
                }
            }
        };
        if let Some(password) = &item.password {
            plan.secrets.push((host.clone(), password.clone()));
        }
        // 端口转发：这台上已有同样的不再加；目标写得不对的不要
        for forward in &item.forwards {
            let target = match forward.kind {
                ForwardKind::Dynamic => Some(String::new()),
                _ => forward_target(&forward.target),
            };
            let Some(target) = target.filter(|_| forward.port != 0) else {
                continue;
            };
            let same = |have: &Forward| {
                have.host == *id
                    && have.kind == forward.kind
                    && have.port == forward.port
                    && have.target == target
            };
            if store.forwards.iter().any(same) {
                continue;
            }
            let Some(forward_id) = forward_ids.next() else {
                break;
            };
            plan.ops.push(Op::PutForward {
                forward: Forward {
                    id: forward_id,
                    name: format!("{} {}", host.name, forward.port),
                    host: id.clone(),
                    kind: forward.kind,
                    port: forward.port,
                    target,
                    ..Forward::default()
                },
            });
            plan.forwards += 1;
        }
        plan.ops.push(Op::PutHost { host });
    }
    // 主机在前：转发经的主机得先有
    plan.ops.sort_by_key(|op| match op {
        Op::PutSnippet { .. } | Op::PutGroup { .. } => 0,
        Op::PutHost { .. } => 1,
        _ => 2,
    });
    plan
}

/// 分组从顶层起各级的名称。
pub fn path_of(groups: &[Group], id: &str) -> Vec<String> {
    let tree = GroupTree(groups);
    let mut names: Vec<String> = (tree.chain(id).into_iter())
        .map(|group| group.name.clone())
        .collect();
    names.reverse();
    names
}

#[cfg(test)]
#[path = "ssh_import_tests.rs"]
mod tests;
