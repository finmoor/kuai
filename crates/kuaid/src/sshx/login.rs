//! 起 ssh 登录一台主机（可能经几台跳板机）的命令。远程页的主机（[`super::command`]）、名单里的主机
//! （[`crate::dial`]）、替别的电脑转接（[`crate::relay`]）共用。

use std::path::Path;
use std::process::Command;

use fr_core::hop::{self, Hop};
use fr_core::ssh;
use fr_core::store::{Host, Server, Store};

use super::answers;

/// 要登录的一台机器。
#[derive(Debug, Clone)]
pub struct Node {
    pub id: String,
    pub destination: String,
    pub identity_file: Option<String>,
    pub password_auth: bool,
    pub forward_agent: bool,
    /// 不经 ssh 的：怎么进去（见 [`crate::dial::reach`]）
    pub reach: Option<fr_core::store::Reach>,
    /// 它在 Kuai 的 `known_hosts` 里的名字：主机密钥照那里严格核对（[`crate::dial::pick`]）；没有的照 ssh 平常的
    pub known: Option<String>,
    /// 直连不通，经名单里的哪台（编号）去：它替这台开 TCP（[`super::route::through_command`]）
    pub through: Option<String>,
    /// 它放行了这台：先用这台自己的钥匙（[`crate::let_in::own_key`]），不行再照上面几项
    pub own_key: bool,
}

/// 是不是同一种走法：只看名单里填的那几项。放行没放行、连的是哪个地址、经的谁，变了不用为它断开重连。
impl PartialEq for Node {
    fn eq(&self, other: &Node) -> bool {
        let of = |node: &Node| {
            (
                node.id.clone(),
                node.destination.clone(),
                node.identity_file.clone(),
                node.password_auth,
                node.forward_agent,
                node.reach.clone(),
            )
        };
        of(self) == of(other)
    }
}

impl Eq for Node {}

impl Node {
    /// 名单 `store` 里的 `server`。
    pub fn of(store: &Store, server: &Server) -> Node {
        let me = store.own.as_ref().and_then(|own| own.machine.as_ref());
        let member = (server.machine.as_ref()).and_then(|one| store.replica.members.get(one));
        Node {
            own_key: (me.zip(member)).is_some_and(|(me, member)| member.lets.contains(me)),
            ..Node::from(server)
        }
    }
}

/// 登录选项 `args` 里加上先试这台自己的钥匙 `key`；`others` 是 ssh 平常自己会试的私钥文件（写了 `-i` 它就不试了）。
fn with_own_key(node: &Node, key: &str, others: &[String], args: Vec<String>) -> Vec<String> {
    let mut all: Vec<String> = vec!["-i".into(), key.into()];
    if node.password_auth {
        // 同一个选项 ssh 用最先写的
        let ways = "PreferredAuthentications=publickey,keyboard-interactive,password";
        all.extend(["-o", ways, "-o", "IdentitiesOnly=yes"].map(String::from));
    } else if node.identity_file.is_none() {
        all.extend(
            others
                .iter()
                .flat_map(|one| ["-i".to_string(), one.clone()]),
        );
    }
    all.extend(args);
    all
}

/// `~/.ssh` 里 ssh 平常自己会试的私钥文件，有的才算。
fn usual_keys() -> Vec<String> {
    let dir = Path::new(&fr_core::dir::home()).join(".ssh");
    [
        "id_ed25519",
        "id_ecdsa",
        "id_rsa",
        "id_ed25519_sk",
        "id_ecdsa_sk",
    ]
    .iter()
    .map(|name| dir.join(name))
    .filter(|path| path.is_file())
    .map(|path| path.to_string_lossy().into_owned())
    .collect()
}

impl From<&Host> for Node {
    fn from(host: &Host) -> Node {
        Node {
            id: host.id.clone(),
            destination: host.destination.clone(),
            identity_file: super::vault::key_file(host),
            password_auth: host.password_auth,
            forward_agent: host.forward_agent,
            reach: None,
            known: None,
            through: None,
            own_key: false,
        }
    }
}

impl From<&Server> for Node {
    fn from(server: &Server) -> Node {
        Node {
            id: server.id.clone(),
            destination: server.destination.clone(),
            // 用密码登录的不带：名单里留着的私钥文件是换回密钥登录时用的
            identity_file: (server.identity_file.clone()).filter(|_| !server.password_auth),
            password_auth: server.password_auth,
            forward_agent: server.forward_agent,
            reach: server.reach.clone(),
            known: None,
            through: None,
            own_key: false,
        }
    }
}

/// 替谁连：ssh 要密码、口令、确认主机密钥时问它。
pub struct Asker<'a> {
    /// 发起的客户端的连接号
    pub conn: u64,
    /// 引起这次连接的请求的编号（提问里带上，客户端知道是哪一次在问）；不知道是 0
    pub request: u64,
    /// 它的环境变量：askpass 的标记、它那条连接转发过来的 ssh-agent
    pub env: &'a [(String, String)],
    /// 转接跳板机用的程序，就是 kuaid 自己（见 [`fr_core::hop`]）
    pub helper: &'a Path,
    /// 不许问人（客户端在后台自己重连）：没存的直接失败，存着的照答
    pub quiet: bool,
}

/// 起不带终端的 ssh：经 `route`（依次的跳板机）登录 `target`，在上面执行 `remote`。
///
/// `secret_of` 给出一台机器存着的（或者这次已经知道的）密码、口令：ssh 问的正是那一种时自动回答
/// 一次，那一次只用公钥认证（见 [`ssh::login_args`]）；没有的问发起的客户端，它答的先记在标记上。
/// `askpass_env` 是密码转发要的环境变量，没开成是空的：只用密钥，要密码直接失败。
/// 返回的标记用完撤掉（[`answers::forget`]）。
pub fn command(
    nodes: (&Node, &[Node]),
    secret_of: &dyn Fn(&str) -> Option<String>,
    asker: &Asker,
    askpass_env: &[(String, String)],
    remote: &str,
) -> (Command, Vec<String>) {
    let first = nodes.1.first().unwrap_or(nodes.0);
    let proxy = (first.through.as_deref())
        .and_then(|server| super::route::through_command(asker.helper, server));
    command_via(
        nodes,
        secret_of,
        asker,
        askpass_env,
        (remote, proxy.as_deref()),
    )
}

/// 同 [`command`]；`proxy` 是第一台（第一台跳板机，没有是目标）的 `ProxyCommand`（远程页的主机由
/// kuaid 找路，见 [`super::route`]），没有是直接连。
pub fn command_via(
    (target, route): (&Node, &[Node]),
    secret_of: &dyn Fn(&str) -> Option<String>,
    asker: &Asker,
    askpass_env: &[(String, String)],
    (remote, proxy): (&str, Option<&str>),
) -> (Command, Vec<String>) {
    let available = !askpass_env.is_empty();
    let client_tag = (asker.env.iter())
        .find(|(name, _)| name == fr_core::askpass::TAG_ENV)
        .map(|(_, tag)| tag.clone());
    let mut tags: Vec<String> = Vec::new();
    // 一台机器的登录选项和 askpass 的标记。能问的都另起标记：存着密码、口令的自动回答一次，没存的
    // 问发起的客户端。不能问的用客户端的标记
    let mut login = |node: &Node, forward_agent: bool, first: bool| {
        let secret = secret_of(&node.id);
        let saved = secret.is_some();
        let asking = available && (saved || !asker.quiet);
        let args = ssh::login_args(
            node.identity_file.as_deref(),
            node.password_auth,
            saved && !node.password_auth,
            forward_agent,
            asking,
        );
        let args = match crate::let_in::own_key().filter(|_| node.own_key) {
            Some(key) => with_own_key(node, &key.to_string_lossy(), &usual_keys(), args),
            None => args,
        };
        // ssh 用最先写的
        let known = node
            .known
            .iter()
            .flat_map(|alias| crate::dial::pick::args(alias));
        // 经的那台不问人，等得出时限
        let wait = (node.through.iter()).flat_map(|_| ["-o".into(), "ConnectTimeout=20".into()]);
        let args: Vec<String> = known.chain(wait).chain(args).collect();
        let tag = match asking {
            true => {
                let tag = answers::register_for(
                    (asker.conn, asker.request),
                    &node.id,
                    secret,
                    node.password_auth,
                    !asker.quiet,
                );
                if first && proxy.is_none() {
                    answers::direct(&tag, &node.destination, node.identity_file.as_deref());
                }
                tags.push(tag.clone());
                Some(tag)
            }
            false => client_tag.clone(),
        };
        (args, tag)
    };
    let via = proxy.map(|proxy| format!("ProxyCommand={proxy}"));
    let hops: Vec<Hop> = route
        .iter()
        .enumerate()
        .map(|(index, jump)| {
            let (mut args, tag) = login(jump, false, index == 0);
            if let (0, Some(via)) = (index, &via) {
                args.extend(["-o".to_string(), via.clone()]);
            }
            args.extend(ssh::STAGE_OPTIONS.iter().map(|item| item.to_string()));
            Hop {
                destination: jump.destination.clone(),
                args,
                tag,
            }
        })
        .collect();
    let (args, tag) = login(target, target.forward_agent, hops.is_empty());
    let mut cmd = Command::new(ssh::program());
    cmd.args(args);
    cmd.envs(fr_core::askpass::ssh_env(askpass_env));
    cmd.envs(asker.env.iter().map(|(key, value)| (key, value)));
    if let Some(tag) = tag {
        cmd.env(fr_core::askpass::TAG_ENV, tag);
    }
    match (hops.is_empty(), &via) {
        (true, Some(via)) => {
            cmd.args(["-o", via]);
        }
        (true, None) => {
            cmd.args(["-o", "ConnectTimeout=10"]);
        }
        (false, _) => {}
    }
    if !hops.is_empty() {
        cmd.env(hop::HOPS_ENV, hop::encode(&hops));
        let proxy = hop::proxy_command(asker.helper, hops.len() - 1);
        cmd.args(["-o", &format!("ProxyCommand={proxy}")]);
        // 每登录上一台打一行，拿来报进度、看超时
        cmd.args(ssh::STAGE_OPTIONS);
    }
    cmd.arg("-T");
    cmd.args(ssh::KEEP_OPTIONS);
    cmd.args(["--", target.destination.as_str(), remote]);
    (cmd, tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 放行了这台的：先试自己的钥匙，不行再照原来的登录方式。
    #[test]
    fn 先用自己的钥匙_原来的登录方式还在() {
        let node = |password_auth: bool, file: Option<&str>| {
            let server = Server {
                destination: "dev@10.0.0.5".into(),
                password_auth,
                identity_file: file.map(str::to_string),
                ..Default::default()
            };
            Node::from(&server)
        };
        let args = |node: &Node| {
            let file = node.identity_file.as_deref();
            let args = ssh::login_args(file, node.password_auth, false, false, true);
            with_own_key(node, "own", &["usual".to_string()], args).join(" ")
        };
        let password = args(&node(true, None));
        // ssh 用最先写的那个
        let ways = "-i own -o PreferredAuthentications=publickey,keyboard-interactive,password";
        assert!(password.starts_with(ways), "{password}");
        assert!(password.contains("IdentitiesOnly=yes") && !password.contains("usual"));
        let file = args(&node(false, Some("mine")));
        assert!(
            file.starts_with("-i own -i mine -o IdentitiesOnly=yes"),
            "{file}"
        );
        let usual = args(&node(false, None));
        assert!(usual.starts_with("-i own -i usual"), "{usual}");
        assert!(!usual.contains("IdentitiesOnly"), "ssh-agent 里的也试");
        // 放行没放行不算换了走法
        let same = Node {
            own_key: true,
            ..node(true, None)
        };
        assert_eq!(same, node(true, None));
    }
}
