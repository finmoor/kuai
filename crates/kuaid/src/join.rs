//! 加入码的两头（约定见 [`fr_core::join`]）：已有的主机生成、收下（[`start`]、[`serve`]），新机器拿着它加入（[`join`]）。
//!
//! 临时公钥、进度文件和添加手机用同一套（[`crate::pair`]）。sshd 拉起来的 `kuai --pair <编号>` 只转话：常驻进程核对、放行
//! （[`take`]），公钥要提权才写得了的由它写（管理员的 ssh 会话本来就提权），写好了再回答新机器（[`finish`]）。

use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::join::{self, Hello, Invite, JoinAsk, Joined, StartAsk, Started, State, Welcome};
use fr_core::pair::Address;
use fr_core::protocol::{ApiError, ErrorCode, method as m};
use fr_core::replica::{self, Member};
use fr_core::ssh::{self, Target};
use fr_core::store::{Op, Server, now_ms};
use fr_core::{b64, tf};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use ssh_key::private::{Ed25519Keypair, KeypairData};
use ssh_key::{LineEnding, PrivateKey};

use crate::conn::Shared;
use crate::dial::pick::{self, Known, Spot};
use crate::let_in;
use crate::pair::{KeysDone, KeysEdit, Origin};

/// 登录、等对方回答一共多久
const ANSWER: Duration = Duration::from_secs(45);
/// 临时登录时 `known_hosts` 里的名字
const ALIAS: &str = "kuai-join";

/// 存在进度文件里的：核对短码用的那段，和当时的主机公钥。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    check: String,
    /// base64
    host_key: String,
    /// 加入了的那台
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub name: String,
}

/// 短码算出来的两段。
struct Derived {
    key: PrivateKey,
    check: [u8; 32],
}

/// `host_key` 是 SSH 主机公钥的内容（base64）。慢是故意的：猜一个短码要这么久。
fn derive(code: &str, host_key: &str) -> Result<Derived> {
    let failed = |err: argon2::Error| anyhow!("{err}");
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(64)).map_err(failed)?;
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
    let mut out = [0u8; 64];
    let salt = Sha256::digest(host_key.as_bytes());
    (argon.hash_password_into(code.as_bytes(), &salt, &mut out)).map_err(failed)?;
    let (mut seed, mut check) = ([0u8; 32], [0u8; 32]);
    seed.copy_from_slice(&out[..32]);
    check.copy_from_slice(&out[32..]);
    let pair = KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed));
    Ok(Derived {
        key: PrivateKey::new(pair, "")?,
        check,
    })
}

/// HMAC-SHA256。
fn hmac(key: &[u8; 32], text: &str) -> [u8; 32] {
    let pad = |with: u8| -> Vec<u8> {
        let key = key.iter().copied().chain([0; 32]);
        key.map(|byte| byte ^ with).collect()
    };
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(text)
        .finalize();
    let outer = Sha256::new().chain_update(pad(0x5c)).chain_update(inner);
    outer.finalize().into()
}

fn proof(check: &[u8; 32], claim: &str) -> String {
    b64::encode(&hmac(check, claim))
}

/// 比的时候花的时间和哪里不一样无关。
fn proves(check: &[u8; 32], claim: &str, said: &str) -> bool {
    let said = b64::decode(said).unwrap_or_default();
    let right = hmac(check, claim);
    let differ = right.iter().zip(&said).fold(0, |all, (a, b)| all | (a ^ b));
    said.len() == right.len() && differ == 0
}

fn new_code() -> Result<String> {
    let mut code = String::new();
    while code.len() < join::CODE_LEN {
        let mut byte = [0u8; 1];
        getrandom::fill(&mut byte).map_err(|err| anyhow!("{err}"))?;
        // 只要能整除的那一段，各个字一样多
        let letters = join::LETTERS.len();
        if usize::from(byte[0]) < 256 / letters * letters {
            code.push(join::LETTERS[usize::from(byte[0]) % letters] as char);
        }
    }
    Ok(code)
}

fn bad(message: impl Into<String>) -> anyhow::Error {
    ApiError::new(ErrorCode::BadRequest, message).into()
}

// ---------- 已有的主机 ----------

/// `host.join.start`：生成加入码。
pub fn start(
    shared: &Shared,
    ask: &StartAsk,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Started> {
    // 这台自己都不能登录别的，没法引荐
    if let Some(refusal) = let_in::refusal(shared, shared.workspaces.machine()) {
        return Err(refusal.into());
    }
    crate::facts::ensure(shared);
    let ssh = shared.facts.get().ssh;
    let (on, keys) = (ssh.on, ssh.keys);
    let host_key = keys.first().and_then(|key| key.split(' ').nth(1));
    let host_key = host_key.with_context(|| match on {
        true => tr("无法读取此主机的 SSH 主机密钥"),
        false => tr("此主机未运行 SSH 服务"),
    })?;
    let filled = ask.address.trim();
    if !filled.is_empty() && !Target::well_formed(filled) {
        return Err(bad(tr("主机地址格式不正确")));
    }
    let filled = (!filled.is_empty()).then(|| {
        let target = Target::parse(filled);
        let port = target.port.parse().unwrap_or(22);
        let host = target.host;
        Address { host, port }
    });
    let own = fr_core::pair::local_addresses()
        .into_iter()
        .map(|(address, _)| address);
    let addresses: Vec<String> = (filled.into_iter().chain(own))
        .map(|address| address.with_port())
        .collect();
    if addresses.is_empty() {
        bail!("{}", tr("此主机没有可用的网络地址"));
    }
    let code = new_code()?;
    let derived = derive(&code, host_key)?;
    let secret = Secret {
        check: b64::encode(&derived.check),
        host_key: host_key.to_string(),
        ..Secret::default()
    };
    let public = derived.key.public_key().to_openssh()?;
    let (id, expires, elevate) = crate::pair::register_join(&public, secret, origin, stopped)?;
    let user = crate::pair::user_name();
    let invite = Invite {
        v: 0,
        c: code.clone(),
        u: user.clone(),
        a: addresses.clone(),
        p: keys,
    };
    Ok(Started {
        id,
        code: join::shown(&code),
        text: invite.encode(),
        user,
        addresses,
        expires,
        elevate,
    })
}

/// `host.join.state`：加入码用了没有。
pub fn state(id: &str) -> State {
    let Some((waiting, secret)) = crate::pair::join_state(id) else {
        return State::default();
    };
    State {
        waiting,
        name: secret.name,
        machine: secret.machine,
    }
}

/// `host.join.take` 的参数：`kuai --pair` 转来的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Take {
    pub id: String,
    pub hello: Hello,
}

/// `host.join.take`：核对新机器交上来的，放行它。返回要 `kuai --pair` 写的公钥；常驻进程自己写好了的是空的。核对不上的，这个
/// 加入码作废：不给猜第二次的机会。
pub fn take(shared: &Shared, ask: &Take) -> Result<KeysEdit> {
    let Take { id, hello } = ask;
    let (_, mut secret) = (crate::pair::join_state(id).filter(|(waiting, _)| *waiting))
        .ok_or_else(|| anyhow!(tr("加入码无效或已过期")))?;
    if let Err(err) = admit(shared, &secret, hello) {
        crate::pair::close_join(id, None)?;
        return Err(err);
    }
    secret.machine = hello.machine.clone();
    secret.name = hello.member.name.clone();
    crate::pair::close_join(id, Some(secret))?;
    let_in::write_keys(shared, Origin::default(), &|| false)?;
    Ok(let_in::pending(shared))
}

/// 核对新机器交上来的 `hello`，放行它。
fn admit(shared: &Shared, secret: &Secret, hello: &Hello) -> Result<()> {
    let claim = join::claim(&secret.host_key, (&hello.machine, &hello.member), None);
    if !proves(&check_of(secret)?, &claim, &hello.proof) {
        bail!("{}", tr("加入码无效或已过期"));
    }
    if hello.machine == shared.workspaces.machine() {
        let message = tr("两台主机的标识相同，请先在新主机的「同步」页中更换标识");
        return Err(ApiError::new(ErrorCode::Conflict, message)
            .with_details(serde_json::json!({ "twin": hello.machine }))
            .into());
    }
    let_in::welcome(shared, &hello.machine, &hello.member)
}

/// `host.join.finish` 的参数。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Finish {
    pub id: String,
    pub hello: Hello,
    pub done: KeysDone,
}

/// `host.join.finish`：公钥写好了，回答新机器的。
pub fn finish(shared: &Shared, ask: &Finish) -> Result<Welcome> {
    let_in::written(shared, &ask.done)?;
    let (_, secret) = (crate::pair::join_state(&ask.id))
        .filter(|(_, secret)| !secret.machine.is_empty() && secret.machine == ask.hello.machine)
        .ok_or_else(|| anyhow!(tr("加入码无效或已过期")))?;
    answer(shared, &secret, &ask.hello)
}

/// 回答新机器：这台是谁，证明这台知道短码。
fn answer(shared: &Shared, secret: &Secret, hello: &Hello) -> Result<Welcome> {
    let machine = shared.workspaces.machine().to_string();
    let member = crate::replica::own_member(shared)?;
    let hello = (hello.machine.as_str(), &hello.member);
    let claim = join::claim(&secret.host_key, hello, Some((&machine, &member)));
    Ok(Welcome {
        proof: proof(&check_of(secret)?, &claim),
        machine,
        member,
        error: String::new(),
        twin: false,
    })
}

fn check_of(secret: &Secret) -> Result<[u8; 32]> {
    let check = b64::decode(&secret.check).and_then(|check| check.try_into().ok());
    check.with_context(|| tr("加入码无效或已过期"))
}

/// `kuai --pair <编号>`，编号是加入码的：读新机器交上来的，回答它。
pub fn serve(id: &str) -> Result<()> {
    let run = || -> Result<Welcome> {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        let hello: Hello =
            serde_json::from_str(line.trim()).context(tr("对方发来的内容格式错误"))?;
        let mut client = crate::cli::client::Client::connect(false)?;
        let take = Take {
            id: id.into(),
            hello: hello.clone(),
        };
        let edit: KeysEdit = client.call_as(m::HOST_JOIN_TAKE, serde_json::to_value(take)?)?;
        let done = match edit.add_hosts.is_empty() && edit.drop_hosts.is_empty() {
            true => KeysDone::default(),
            false => crate::pair::apply(&edit)?,
        };
        let finish = Finish {
            id: id.into(),
            hello,
            done,
        };
        client.call_as(m::HOST_JOIN_FINISH, serde_json::to_value(finish)?)
    };
    let welcome = run().unwrap_or_else(|err| Welcome {
        error: format!("{err:#}"),
        twin: crate::twin::of(&err).is_some(),
        ..Welcome::default()
    });
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(&welcome)?)?;
    out.flush()?;
    Ok(())
}

// ---------- 新机器 ----------

/// 连哪个地址、它的主机公钥（base64）。
fn found(ask: &JoinAsk) -> Result<(String, Spot, String)> {
    if let Some(invite) = Invite::decode(&ask.code) {
        let code = join::clean(&invite.c).unwrap_or_default();
        let known = Known::by(ALIAS, &invite.p);
        let spots: Vec<Spot> = (invite.a.iter())
            .map(|address| {
                let target = Target::parse(address);
                let target = Target {
                    user: invite.u.clone(),
                    ..target
                };
                Spot::of(&target)
            })
            .filter(|spot| Target::well_formed(&spot.destination))
            .collect();
        let (spot, key) = pick::direct(&spots, &known).map_err(|miss| match miss {
            pick::Miss::Other => anyhow!(tr("该地址现在是另一台主机")),
            pick::Miss::Silent => {
                anyhow!(tf!("无法连接 {address}", address = invite.a.join(tr("、"))))
            }
        })?;
        return Ok((code, spot, key));
    }
    let code = join::clean(&ask.code).ok_or_else(|| bad(tr("加入码无效")))?;
    let destination = ask.destination.trim();
    if destination.is_empty() || !Target::well_formed(destination) {
        return Err(bad(tr("主机地址格式不正确")));
    }
    let address = fr_core::pair::resolve(destination)
        .with_context(|| tf!("无法解析 {address}", address = destination))?;
    let key = fr_core::pair::host_key(&address.with_port())
        .with_context(|| tf!("无法连接 {address}", address = address.shown()))?;
    let destination = destination.to_string();
    let spot = Spot {
        destination,
        address,
    };
    Ok((code, spot, key))
}

/// 临时登录用的文件，用完删掉。
struct Files(PathBuf);

impl Files {
    fn new(shared: &Shared, key: &PrivateKey, host_key: &str) -> Result<Files> {
        let kind = key_kind(host_key).with_context(|| tr("主机公钥格式无效"))?;
        let mut id = [0; 8];
        getrandom::fill(&mut id).map_err(|err| anyhow!("{err}"))?;
        let name = format!("join-{:x}", u64::from_ne_bytes(id));
        let dir = shared.workspaces.path().with_file_name(name);
        std::fs::create_dir_all(&dir)?;
        let files = Files(dir);
        let text = key.to_openssh(LineEnding::LF)?;
        crate::sshx::keys::write_new(&files.key(), text.as_bytes(), true)?;
        std::fs::write(files.hosts(), format!("{ALIAS} {kind} {host_key}\n"))?;
        Ok(files)
    }

    fn key(&self) -> PathBuf {
        self.0.join("key")
    }

    fn hosts(&self) -> PathBuf {
        self.0.join("known_hosts")
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 主机公钥的类型：写在内容的开头。
fn key_kind(key: &str) -> Option<String> {
    let bytes = b64::decode(key)?;
    let len = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    let kind = std::str::from_utf8(bytes.get(4..4 + len)?).ok()?;
    let sound = |c: char| c.is_ascii_alphanumeric() || "-@.".contains(c);
    (!kind.is_empty() && kind.chars().all(sound)).then(|| kind.to_string())
}

/// 用临时密钥登录的 ssh。
fn command(files: &Files, destination: &str) -> Command {
    let path = |path: &Path| path.to_string_lossy().replace('\\', "/");
    let mut cmd = Command::new(ssh::program());
    cmd.args(["-T", "-i", &path(&files.key())]);
    let hosts = format!("UserKnownHostsFile=\"{}\"", path(&files.hosts()));
    let alias = format!("HostKeyAlias={ALIAS}");
    for option in [
        "IdentitiesOnly=yes",
        "IdentityAgent=none",
        "BatchMode=yes",
        "PreferredAuthentications=publickey",
        "StrictHostKeyChecking=yes",
        "UpdateHostKeys=no",
        "CheckHostIP=no",
        "ConnectTimeout=10",
        &alias,
        &hosts,
    ] {
        cmd.args(["-o", option]);
    }
    cmd.args(["--", destination]);
    cmd
}

/// 登录上去，交 `hello`，等回答。
fn greet(cmd: Command, hello: &Hello) -> Result<Welcome> {
    let pipes = crate::dial::pipes::spawn(cmd)?;
    let (mut stdin, stdout, mut stderr) = (pipes.stdin, pipes.stdout, pipes.stderr);
    let line = format!("{}\n", serde_json::to_string(hello)?);
    let _ = stdin
        .write_all(line.as_bytes())
        .and_then(|()| stdin.flush());
    let (tell, told) = mpsc::channel();
    std::thread::spawn(move || {
        // 主机的登录脚本可能先打印别的
        let lines = BufReader::new(stdout)
            .lines()
            .map_while(std::io::Result::ok);
        let welcome = lines
            .take(200)
            .find_map(|line| serde_json::from_str(line.trim()).ok());
        let _ = tell.send(welcome);
    });
    let (hear, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stderr, &mut said);
        let _ = hear.send(String::from_utf8_lossy(&said).into_owned());
    });
    let welcome: Option<Welcome> = told.recv_timeout(ANSWER).unwrap_or(None);
    pipes.ctl.kill();
    drop(stdin);
    if let Some(welcome) = welcome {
        return Ok(welcome);
    }
    let said = heard
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    // 短码不对、过期、用过了的，那把临时公钥不在那台上
    if said.contains("Permission denied") {
        bail!("{}", tr("加入码无效或已过期"));
    }
    bail!(
        "{}",
        ssh::failure(&said).unwrap_or_else(|| tr("对方未响应").to_string())
    )
}

/// `host.join`：拿着加入码加入。
pub fn join(
    shared: &Arc<Shared>,
    ask: &JoinAsk,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Joined> {
    if !ask.server.is_empty() {
        let store = shared.workspaces.get();
        let server = (store.server(&ask.server).cloned())
            .ok_or_else(|| ApiError::new(ErrorCode::NotFound, tr("该主机不在名单中")))?;
        let can = crate::replica::join_listed(shared, &server)?;
        let elevate = let_in::write_keys(shared, origin, stopped)?;
        return Ok(Joined {
            limited: !can,
            elevate,
            hosts: shared.workspaces.get().servers.len(),
            server: server.id,
            name: server.name,
        });
    }
    let (code, spot, host_key) = found(ask)?;
    let derived = derive(&code, &host_key)?;
    crate::facts::ensure(shared);
    let hello = hello(shared, &derived.check, &host_key)?;
    let files = Files::new(shared, &derived.key, &host_key)?;
    let welcome = greet(command(&files, &spot.destination), &hello)?;
    drop(files);
    let server = accept(shared, &derived.check, (&host_key, &hello), welcome, &spot)?;
    let elevate = let_in::write_keys(shared, origin, stopped)?;
    let listed = |store: &fr_core::store::Store| -> Option<Server> {
        let mut servers = store.servers.iter();
        servers.find(|one| one.machine == server.machine).cloned()
    };
    let mut synced = crate::replica::exchange(shared, &server);
    // 合并名单时这条换了编号、改了写法，正用着的链路跟着断：照现在的再来一次
    if synced.is_err()
        && let Some(now) = listed(&shared.workspaces.get())
    {
        synced = crate::replica::exchange(shared, &now);
    }
    if let Err(err) = synced {
        crate::daemon::log(&format!("Joined, but the first sync failed: {err:#}"));
        shared.replica.poke();
    }
    let store = shared.workspaces.get();
    let listed = listed(&store).unwrap_or_default();
    Ok(Joined {
        server: listed.id,
        name: listed.name,
        hosts: store.servers.len(),
        limited: false,
        elevate,
    })
}

/// 交给对方的：这台是谁，证明这台知道短码。
fn hello(shared: &Shared, check: &[u8; 32], host_key: &str) -> Result<Hello> {
    let machine = shared.workspaces.machine().to_string();
    let member = crate::replica::own_member(shared)?;
    let claim = join::claim(host_key, (&machine, &member), None);
    Ok(Hello {
        proof: proof(check, &claim),
        machine,
        member,
    })
}

/// 核对对方的回答，放行它，把它加进名单。
fn accept(
    shared: &Shared,
    check: &[u8; 32],
    (host_key, hello): (&str, &Hello),
    welcome: Welcome,
    spot: &Spot,
) -> Result<Server> {
    if !welcome.error.is_empty() {
        if welcome.twin {
            crate::replica::twinned(shared);
        }
        bail!("{}", welcome.error);
    }
    let own = (hello.machine.as_str(), &hello.member);
    let claim = join::claim(host_key, own, Some((&welcome.machine, &welcome.member)));
    if !proves(check, &claim, &welcome.proof) {
        bail!("{}", tr("对方不是生成加入码的主机"));
    }
    let_in::welcome(shared, &welcome.machine, &welcome.member)?;
    let store = shared.workspaces.kept();
    let machine = Some(welcome.machine.clone());
    if let Some(listed) = store.servers.iter().find(|one| one.machine == machine) {
        return Ok(listed.clone());
    }
    let mut at = now_ms();
    while store.server(&format!("s{at}")).is_some() {
        at += 1;
    }
    let server = Server {
        id: format!("s{at}"),
        destination: spot.destination.clone(),
        ..Server::default()
    };
    let ops = [
        Op::AddServer {
            server: server.clone(),
        },
        Op::SeenServer {
            id: server.id.clone(),
            machine: welcome.machine,
            codes: Vec::new(),
        },
    ];
    shared.workspaces.apply(&ops)?;
    Ok(Server { machine, ..server })
}

/// 对方自己报的那份（`member`）说得通：签名对得上，登录公钥写得进 `authorized_keys`。
pub fn sound(machine: &str, member: &Member) -> bool {
    replica::id_ok(machine)
        && crate::pair::host_key_ok(&member.login)
        && crate::replica::keys::verify(&member.key, &member.text(machine), &member.sig)
}

#[cfg(test)]
#[path = "join_tests.rs"]
pub mod tests;
