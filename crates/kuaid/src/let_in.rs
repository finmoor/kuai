//! 放行：名单里的哪几台能用自己的钥匙登录这台（规则见 [`fr_core::pass`]）。
//!
//! - 每台有一把登录用的 Ed25519 钥匙，私钥在 `login_key`（OpenSSH 的格式，连接时直接给 ssh 用），不传出去；公钥写在名单里
//!   （[`Member::login`]）。
//! - 放行了的记在 `login.json`，公钥写进 sshd 读的 `authorized_keys`，注释是 `kuai-host:<机器标识>`；别的行不碰。只删这台
//!   自己写的：开发版、测试实例和在用的共用这一个文件，不能照自己的记录把别的整个对一遍。
//! - 给一台签「可登录」时，它的公钥只认这台亲自连过的、已经放行的（[`pinned`]）：名单里各台的公钥谁都能转，照它签，服务器
//!   就能把别人的换成自己的。都没有的要核对设备码。
//! - Windows 上管理员账户的公钥要提权才写得了：别的主机经 ssh 登录进来时由提权的转接程序代办，本机点的弹 UAC；都没有的
//!   先记着（[`File::waiting`]），等下一次。删的不挑来路：有转接程序连着就交给它（[`drop_waiting`]）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::tr;
use fr_core::pass::{Admitted, Enter, Entered, Pass, PassAsk, PassState, Passes, Settled};
use fr_core::preset;
use fr_core::protocol::{ApiError, DialFailure, Elevate, ErrorCode, FailedAt, method as m};
use fr_core::replica::{self, Member, Stamp};
use fr_core::store::{Op, Server, Store, now_ms};
use fr_core::tf;
use serde::{Deserialize, Serialize};
use ssh_key::private::{Ed25519Keypair, KeypairData};
use ssh_key::{LineEnding, PrivateKey};

use crate::conn::Shared;
use crate::pair::{HostKey, KeysDone, KeysEdit, Origin};
use crate::private::Stored;
use crate::replica::keys::{Key, verify};
use crate::sync::LockExt as _;

const FILE: &str = "login.json";
const KEY: &str = "login_key";

/// `login.json`。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct File {
    let_in: Admitted,
    /// 还没写进 `authorized_keys` 的（机器标识 → 公钥）
    waiting: BTreeMap<String, String>,
    /// 还没从那里删掉的（同上）
    leaving: BTreeMap<String, String>,
    /// 要允许登录其他主机，等连上的几台（名单里的编号）
    wishes: BTreeSet<String>,
    /// 这台上刚添加的几台（名单里的编号），还没定它能不能登录其他主机（[`fulfil`]）
    fresh: BTreeSet<String>,
    /// 在别处被移除了（[`refused`]）：告诉用户，直到又加入了，或者用户说知道了
    out: bool,
}

#[derive(Default)]
pub struct LetIn(Mutex<Kept>);

#[derive(Default)]
pub struct Kept {
    opened: bool,
    file: Stored<File>,
    /// 登录用的公钥
    login: Option<String>,
    /// 这次运行里告诉过的几台（[`introduce`]）
    told: BTreeSet<String>,
}

impl LetIn {
    fn lock(&self, shared: &Shared) -> MutexGuard<'_, Kept> {
        let mut kept = self.0.locked();
        if !kept.opened {
            kept.file = Stored::open(shared.workspaces.path().with_file_name(FILE));
            kept.opened = true;
        }
        kept
    }
}

static OWN_KEY: OnceLock<PathBuf> = OnceLock::new();

/// 常驻进程启动时定下登录用的私钥在哪（`store` 是状态文件）。
pub fn init(store: &std::path::Path) {
    let _ = OWN_KEY.set(key_path(store));
}

/// 登录别的主机用的私钥文件；还没有的是 None。
pub fn own_key() -> Option<&'static std::path::Path> {
    OWN_KEY
        .get()
        .map(PathBuf::as_path)
        .filter(|path| path.is_file())
}

/// 登录用的私钥文件（`store` 是状态文件）。
pub fn key_path(store: &std::path::Path) -> PathBuf {
    store.with_file_name(KEY)
}

/// 登录用的公钥（类型和内容）；没有钥匙的生成一把。文件一时读不了的报错：另生成一把，放行过这台的都不认了。
pub fn login(shared: &Shared) -> Result<String> {
    let mut kept = shared.let_in.lock(shared);
    if let Some(login) = &kept.login {
        return Ok(login.clone());
    }
    let path = key_path(shared.workspaces.path());
    let failed = || tf!("无法读取 {path}", path = path.display());
    let key = match std::fs::read_to_string(&path) {
        Ok(text) => PrivateKey::from_openssh(&text).with_context(failed)?,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut seed = [0; 32];
            getrandom::fill(&mut seed).map_err(|err| anyhow!("{err}"))?;
            let pair = KeypairData::Ed25519(Ed25519Keypair::from_seed(&seed));
            let key = PrivateKey::new(pair, "kuai")?;
            let text = key.to_openssh(LineEnding::LF)?;
            // 先写好再改名：写了一半的不能当成钥匙
            let temp = path.with_extension("tmp");
            let _ = std::fs::remove_file(&temp);
            crate::sshx::keys::write_new(&temp, text.as_bytes(), true)?;
            std::fs::rename(&temp, &path)
                .with_context(|| tf!("无法写入 {path}", path = path.display()))?;
            key
        }
        Err(err) => return Err(err).with_context(failed),
    };
    let public = key.public_key().to_openssh()?;
    let login = crate::pair::key_of(&public).unwrap_or_default();
    kept.login = Some(login.clone());
    Ok(login)
}

/// 本机放行了哪几台、公钥也写好了的（机器标识）：对方照它知道能凭钥匙登录。
pub fn lets(shared: &Shared) -> Vec<String> {
    let mut kept = shared.let_in.lock(shared);
    let file = kept.file.get();
    (file.let_in.hosts.keys())
        .filter(|machine| !file.waiting.contains_key(*machine))
        .cloned()
        .collect()
}

/// 本机放行了哪几台。
pub fn admitted(shared: &Shared) -> Admitted {
    shared.let_in.lock(shared).file.get().let_in.clone()
}

/// `machine` 现在能不能登录其他主机，照本机听的算；没人说过是 None。
pub fn standing(shared: &Shared, machine: &str) -> Option<PassState> {
    let admitted = admitted(shared);
    let passes = shared.workspaces.kept().replica.passes;
    passes.state(machine, shared.workspaces.machine(), &admitted)
}

/// 从名单里移除了的几台（机器标识），和各由哪台接替（[`Passes::removed`]），照本机听的算。
pub fn removed(shared: &Shared) -> BTreeMap<String, String> {
    let admitted = admitted(shared);
    let passes = shared.workspaces.kept().replica.passes;
    passes.removed(shared.workspaces.machine(), &admitted)
}

/// 这台自己退出了，或者被移除了。
pub fn left(shared: &Shared) -> bool {
    standing(shared, shared.workspaces.machine()) == Some(PassState::Removed)
}

/// `machine` 不许连这台：不能登录其他主机、已经移除的。
pub fn refusal(shared: &Shared, machine: &str) -> Option<ApiError> {
    let state = standing(shared, machine).filter(|state| *state != PassState::Login)?;
    let message = match state {
        PassState::Removed => tr("此主机已从主机名单中移除"),
        _ => tr("此主机未获准连接其他主机"),
    };
    // 带上字据：它自己核对了才算数（见 [`refused`]）
    let mut told = shared.workspaces.kept().replica.passes;
    told.0.retain(|one, _| one == machine);
    let details = serde_json::json!({ "pass": state, "passes": told });
    Some(ApiError::new(ErrorCode::Denied, message).with_details(details))
}

/// 名单 `store` 里的 `server` 还没说放行了这台，而这台可连接其他主机：刚加入、公钥还没转到它那里，或者它上面等着人同意。
pub fn awaited(shared: &Shared, store: &Store, server: &Server) -> bool {
    let me = shared.workspaces.machine();
    let member = (server.machine.as_ref())
        .filter(|machine| *machine != me)
        .and_then(|machine| store.replica.members.get(machine));
    member.is_some_and(|one| !one.login.is_empty() && !one.lets.iter().any(|one| one == me))
        && refusal(shared, me).is_none()
}

/// 名单里的 `server`（编号）拒绝了这台登录（`err`）：ssh 只说密钥不对，换成真正的原因。
pub fn why(shared: &Shared, server: &str, err: anyhow::Error) -> anyhow::Error {
    let denied = |one: &DialFailure| one.denied && one.at == FailedAt::Login;
    let Some(mut failure) = DialFailure::of(&err).filter(denied) else {
        return err;
    };
    let store = shared.workspaces.kept();
    let Some(server) = store.server(server) else {
        return err;
    };
    let me = shared.workspaces.machine();
    let member = (server.machine.as_ref()).and_then(|one| store.replica.members.get(one));
    let hint = |hint: &str| {
        let name = &server.name;
        let message = tf!("无法连接 {destination}：{hint}", destination = name, hint);
        (hint.to_string(), message)
    };
    let (reason, message) = match refusal(shared, me) {
        Some(refusal) => (refusal.message.clone(), refusal.message),
        None if awaited(shared, &store, server) => {
            hint(tr("该主机尚未添加此主机的公钥，请稍后重试"))
        }
        // 说过放行了这台，现在却不认：移除的消息没能送到
        None if member.is_some_and(|one| one.lets.iter().any(|one| one == me)) => {
            hint(tr("登录被拒绝，此主机可能已从主机名单中移除"))
        }
        None => return err,
    };
    failure.reason = reason;
    let code = ApiError::from_anyhow(&err).code;
    let details = serde_json::to_value(&failure).unwrap_or_default();
    ApiError::new(code, message).with_details(details).into()
}

/// 连别的主机被拒绝了（`err`）：说是移除了、字据也对得上的，这台的名单清掉。随便一台说的不算。
pub fn refused(shared: &Shared, err: &anyhow::Error) {
    let details = ApiError::from_anyhow(err).details;
    let Ok(passes) = serde_json::from_value::<Passes>(details["passes"].clone()) else {
        return;
    };
    let me = shared.workspaces.machine();
    let done = hear(shared, &passes).and_then(|()| match standing(shared, me) {
        Some(PassState::Removed) => {
            clear(shared)?;
            told_out(shared, true)
        }
        _ => Ok(()),
    });
    if let Err(err) = done {
        crate::daemon::log(&format!("Could not follow removal: {err:#}"));
    }
}

/// 记下被移除了没有；变了叫各端重读。
fn told_out(shared: &Shared, out: bool) -> Result<()> {
    let mut kept = shared.let_in.lock(shared);
    if kept.file.get().out != out {
        kept.file.change(|file| file.out = out)?;
        drop(kept);
        shared.replica.push();
    }
    Ok(())
}

/// 收下别处给的登录权 `theirs`，照它放行、撤掉。
pub fn hear(shared: &Shared, theirs: &Passes) -> Result<()> {
    let limit = now_ms().saturating_add(replica::AHEAD);
    judge(shared, |passes, (me, admitted), _| {
        passes.merge(theirs, (me, admitted), limit, &verify);
        Ok(())
    })?;
    // 写不了的不挡着同步，下次再写
    if let Err(err) = write_keys(shared, Origin::default(), &|| false) {
        crate::daemon::log(&format!("Could not write host keys: {err:#}"));
    }
    Ok(())
}

/// 同 [`hear`]。从里面得知这台被移除了的：名单清掉，返回 Err，后面的不用再听。
pub fn told(shared: &Shared, theirs: &Passes) -> Result<()> {
    let was = left(shared);
    hear(shared, theirs)?;
    if was || !left(shared) {
        return Ok(());
    }
    clear(shared)?;
    told_out(shared, true)?;
    let message = tr("此主机已从主机名单中移除");
    Err(ApiError::new(ErrorCode::Denied, message).into())
}

/// 移除了 `gone`（原来名单 `before` 里的编号）以后告诉它们：各台都不再连它，它的公钥也删了，不说它不会知道。连不上的不再
/// 试：它登录不了别的主机，用户可以在它上面退出名单。
pub fn farewell(shared: &Arc<Shared>, before: Store, gone: Vec<String>) {
    if gone.is_empty() {
        return;
    }
    let shared = shared.clone();
    std::thread::spawn(move || {
        for machine in gone {
            let mut servers = before.servers.iter();
            let Some(server) = servers.find(|one| one.machine.as_ref() == Some(&machine)) else {
                continue;
            };
            let done = crate::exe().map_err(Into::into).and_then(|exe| {
                let local = crate::dial::Local {
                    store: before.clone(),
                    build: shared.build.clone(),
                    exe,
                };
                let (link, _hold) = shared.hosts.quiet_link(&server.id, &local)?;
                anyhow::ensure!(link.machine == machine, tr("该地址现在是另一台主机"));
                let told = crate::replica::bid(&shared, |ask| crate::replica::call(&link, ask));
                // 它听到以后就断开这台，多半来不及回话
                told.or_else(|err| if link.is_down() { Ok(()) } else { Err(err) })
            });
            // 名单里没有它了：这条链路不留着
            shared.hosts.follow(&shared.workspaces.get());
            if let Err(err) = done {
                let name = &server.name;
                crate::daemon::log(&format!("Could not tell {name} it was removed: {err:#}"));
            }
        }
    });
}

/// 这台登录别的主机时说的。
pub fn this(shared: &Shared) -> Result<Enter> {
    Ok(Enter {
        machine: shared.workspaces.machine().to_string(),
        key: shared.replica.config.lock(shared).public(shared),
        login: login(shared)?,
    })
}

/// 登录上 `link` 那台了：告诉它这台是谁、以后凭哪把钥匙登录。已经说过、它也放行了的不再说；旧版的 kuaid 不认，不说。
pub fn introduce(shared: &Shared, link: &crate::dial::link::Link) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let members = shared.workspaces.kept().replica.members;
    let lets = members
        .get(&link.machine)
        .is_some_and(|one| one.lets.contains(&me));
    if lets && shared.let_in.lock(shared).told.contains(&link.machine) {
        return Ok(());
    }
    match knock(shared, link) {
        Err(err) if ApiError::code_of(&err) == Some(ErrorCode::UnknownMethod) => Ok(()),
        done => done.map(drop),
    }
}

/// 同上，不管说过没有。
pub fn knock(shared: &Shared, link: &crate::dial::link::Link) -> Result<Entered> {
    let said = link.call(m::HOST_ENTER, serde_json::to_value(this(shared)?)?)?;
    (shared.let_in.lock(shared).told).insert(link.machine.clone());
    Ok(serde_json::from_value(said)?)
}

/// `host.enter`：`ask` 说的那台登录进来了。它本来就登录得了，记下它的钥匙，以后凭钥匙。
pub fn enter(
    shared: &Shared,
    ask: &Enter,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Entered> {
    let known = replica::id_ok(&ask.machine) && ask.machine != shared.workspaces.machine();
    let sound = known && !ask.key.is_empty() && crate::pair::host_key_ok(&ask.login);
    if !sound {
        let message = tr("主机的机器标识或公钥无效");
        return Err(ApiError::new(ErrorCode::BadRequest, message).into());
    }
    if let Some(refusal) = refusal(shared, &ask.machine) {
        return Err(refusal.into());
    }
    let same = (admitted(shared).hosts.get(&ask.machine))
        .is_some_and(|one| one.key == ask.key && one.login == ask.login);
    if !same {
        judge(shared, |passes, _, sign| {
            sign(passes, &ask.machine, Pass::login(&ask.key, &ask.login));
            Ok(())
        })?;
        shared.replica.push();
    }
    write_keys(shared, origin, stopped)?;
    let ready = !(shared.let_in.lock(shared).file.get().waiting).contains_key(&ask.machine);
    let can = refusal(shared, shared.workspaces.machine()).is_none();
    Ok(Entered { ready, can })
}

/// 凭加入码认下的 `machine`（`member` 是它自己报的）：两边都放行。公钥另写（[`write_keys`]）。
pub fn welcome(shared: &Shared, machine: &str, member: &Member) -> Result<()> {
    if machine == shared.workspaces.machine() || !crate::join::sound(machine, member) {
        let message = tr("主机的机器标识或公钥无效");
        return Err(ApiError::new(ErrorCode::BadRequest, message).into());
    }
    judge(shared, |passes, _, sign| {
        sign(passes, machine, Pass::login(&member.key, &member.login));
        Ok(())
    })?;
    let me = shared.workspaces.machine().to_string();
    let roll = replica::Roll {
        members: [(machine.to_string(), member.clone())].into(),
        ..Default::default()
    };
    // 它自己说的
    let (store, ()) = shared
        .workspaces
        .change(|store| Ok((store.replica.merge_roll(&roll, &me, machine, now_ms()), ())))?;
    crate::dial::pick::write(&store)?;
    shared.replica.push();
    Ok(())
}

/// `host.ask`：这台请求登录其他主机，等别处允许；`cancel` 是撤回、不再登录其他主机。
pub fn ask(shared: &Shared, cancel: bool) -> Result<()> {
    let own = this(shared)?;
    judge(shared, |passes, _, sign| {
        let pass = match cancel {
            true => Pass::of(PassState::None),
            false => Pass::login(&own.key, &own.login),
        };
        sign(passes, &own.machine, pass);
        Ok(())
    })?;
    shared.replica.push();
    Ok(())
}

/// `host.leave`：退出名单。先告诉连得上的各台，再把这台的清掉。已经被移除了的：用户知道了，不用再说。
pub fn leave(shared: &Arc<Shared>) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    if shared.let_in.lock(shared).file.get().out {
        return told_out(shared, false);
    }
    judge(shared, |passes, _, sign| {
        sign(passes, &me, Pass::of(PassState::Removed));
        Ok(())
    })?;
    let store = shared.workspaces.kept();
    let others = (store.servers.iter()).filter(|one| !one.disabled && one.reach.is_none());
    for server in others.filter(|one| one.machine.as_deref() != Some(&me)) {
        if let Err(err) = crate::replica::exchange(shared, server) {
            crate::daemon::log(&format!("Could not tell {}: {err:#}", server.id));
        }
    }
    clear(shared)
}

/// 名单只留自己，谁都不再放行：退出了，或者在别处被移除了。
pub fn clear(shared: &Shared) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let before = shared.workspaces.kept();
    let (store, ()) = shared.workspaces.change(|store| {
        replica::alone(store, &me, now_ms());
        Ok((true, ()))
    })?;
    shared.follow_merged(&before, &store, &[]);
    let gone: Vec<String> = {
        let mut kept = shared.let_in.lock(shared);
        let gone = kept.file.get().let_in.hosts.keys().cloned().collect();
        kept.file.change(|file| {
            for (machine, one) in std::mem::take(&mut file.let_in).hosts {
                file.leaving.insert(machine, one.login);
            }
            file.waiting.clear();
        })?;
        kept.told.clear();
        gone
    };
    for machine in &gone {
        shared.cut(machine);
    }
    crate::replica::enroll(shared);
    shared.replica.push();
    write_keys(shared, Origin::default(), &|| false).map(drop)
}

/// 等着写进、删掉的公钥。
pub fn pending(shared: &Shared) -> KeysEdit {
    let mut kept = shared.let_in.lock(shared);
    let file = kept.file.get();
    let list = |all: &BTreeMap<String, String>| -> Vec<HostKey> {
        (all.iter())
            .map(|(machine, key)| HostKey {
                machine: machine.clone(),
                key: key.clone(),
            })
            .collect()
    };
    KeysEdit {
        add_hosts: list(&file.waiting),
        drop_hosts: list(&file.leaving),
        ..Default::default()
    }
}

/// `host.pass`：这台上的用户允许、不允许 `ask` 那台登录其他主机，或者移除它。返回的要客户端照着运行（弹 UAC）。
pub fn pass(
    shared: &Shared,
    ask: &PassAsk,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<Elevate>> {
    let me = shared.workspaces.machine().to_string();
    let bad = |message: &str| ApiError::new(ErrorCode::BadRequest, message);
    // 自己都不行的，签了别处也不听
    if let Some(refusal) = refusal(shared, &me) {
        return Err(refusal.into());
    }
    let listed = match ask.server.is_empty() {
        true => None,
        false => {
            let store = shared.workspaces.kept();
            let server = store.server(&ask.server).cloned();
            Some(server.ok_or_else(|| ApiError::new(ErrorCode::NotFound, tr("该主机不在名单中")))?)
        }
    };
    let machine = match &listed {
        Some(server) => server.machine.clone().unwrap_or_default(),
        None => ask.machine.clone(),
    };
    let ask = &PassAsk {
        machine,
        ..ask.clone()
    };
    let wish = |on: bool| -> Result<()> {
        let Some(server) = &listed else {
            return Ok(());
        };
        let mut kept = shared.let_in.lock(shared);
        if kept.file.get().wishes.contains(&server.id) != on {
            kept.file.change(|file| match on {
                true => drop(file.wishes.insert(server.id.clone())),
                false => drop(file.wishes.remove(&server.id)),
            })?;
            drop(kept);
            shared.replica.push();
        }
        Ok(())
    };
    // 刚添加、还没连上的，和连上了还没交换完公钥的：先记着，交换完再办（[`fulfil`]）
    let met = (shared.workspaces.kept().replica.members).contains_key(&ask.machine);
    let early = ask.machine.is_empty() || (ask.state == PassState::Login && !met);
    if listed.is_some() && early {
        wish(ask.state == PassState::Login)?;
        return Ok(None);
    }
    if !replica::id_ok(&ask.machine) || ask.machine == me {
        return Err(bad(tr("主机的机器标识无效")).into());
    }
    let pass = match ask.state {
        PassState::Login => {
            let (key, login) = pinned(shared, &ask.machine, &ask.code)?;
            Pass::login(&key, &login)
        }
        state => Pass::of(state),
    };
    wish(false)?;
    judge(shared, |passes, _, sign| {
        sign(passes, &ask.machine, pass);
        Ok(())
    })?;
    shared.replica.push();
    write_keys(shared, origin, stopped)
}

/// `machine` 的签名公钥、登录公钥：这台亲自连过的、已经放行的、核对过设备码 `code` 的才给。
fn pinned(shared: &Shared, machine: &str, code: &str) -> Result<(String, String)> {
    let known = admitted(shared).hosts.remove(machine);
    let store = shared.workspaces.kept();
    let Some(member) = store.replica.members.get(machine) else {
        let message = tr("尚未收到该主机的公钥。请先连接该主机。");
        return Err(ApiError::new(ErrorCode::Conflict, message).into());
    };
    let direct = (shared.replica.config.lock(shared)).direct_key_of(machine);
    let sure = [known.as_ref().map(|one| one.key.clone()), direct];
    let code_of = fr_core::sync::code(&member.key);
    let checked = !code.is_empty() && plain(code) == plain(&code_of);
    if !checked && !sure.iter().flatten().any(|key| *key == member.key) {
        let message = match code.is_empty() {
            true => tr("请核对该主机的设备码"),
            false => tr("设备码不一致"),
        };
        let details = serde_json::json!({ "check": !member.key.is_empty() });
        return Err((ApiError::new(ErrorCode::Conflict, message).with_details(details)).into());
    }
    let sound = verify(&member.key, &member.text(machine), &member.sig);
    if !crate::pair::host_key_ok(&member.login) || !sound {
        let message = tr("尚未收到该主机的公钥。请先连接该主机。");
        return Err(ApiError::new(ErrorCode::Conflict, message).into());
    }
    Ok((member.key.clone(), member.login.clone()))
}

fn plain(code: &str) -> String {
    let code = code.chars().filter(char::is_ascii_alphanumeric);
    code.map(|c| c.to_ascii_uppercase()).collect()
}

/// 给一台（机器标识）签一份：时刻、签名由它填。
type Sign<'a> = &'a mut dyn FnMut(&mut Passes, &str, Pass);

/// 改登录权（`change`，签的用给它的那个），再照现在的放行、撤掉：记下来，移除了的从名单里删掉，撤掉的断开。公钥由
/// [`write_keys`] 写。
fn judge(
    shared: &Shared,
    change: impl FnOnce(&mut Passes, (&str, &Admitted), Sign) -> Result<()>,
) -> Result<()> {
    let me = shared.workspaces.machine().to_string();
    let own = (shared.replica.config.lock(shared)).signer(shared)?;
    let mut kept = shared.let_in.lock(shared);
    kept.file.ready()?;
    let before = kept.file.get().let_in.clone();
    let mut admitted = before.clone();
    let wall = now_ms();
    let mut removed = BTreeMap::new();
    let (_, settled) = shared.workspaces.change(|store| {
        let was = store.clone();
        let mut clock = store.replica.clock;
        let mut sign = |passes: &mut Passes, machine: &str, pass: Pass| {
            clock = wall.max(clock + 1);
            passes.put(machine, signed(&own, &me, machine, pass, clock));
        };
        change(&mut store.replica.passes, (&me, &admitted), &mut sign)?;
        store.replica.clock = clock;
        let settled = (store.replica.passes).settle(&me, &mut admitted, &verify);
        speak_for(&mut store.replica.passes, &own, &me, &admitted);
        removed = store.replica.passes.removed(&me, &admitted);
        preset::hand_on(store, &removed, &me);
        if replica::expel(store, &removed, &me) {
            replica::stamp(&was, store, &me, wall);
        }
        for machine in removed.keys() {
            if !replica::waits(store, &removed, machine) {
                store.replica.forget(machine, &me, wall);
            }
        }
        Ok((*store != was, settled))
    })?;
    if admitted != before {
        record(&mut kept.file, &before, admitted, &settled)?;
    }
    drop(kept);
    shared.native.plugins().hand_on(&removed);
    for machine in &settled.drop {
        shared.cut(machine);
    }
    Ok(())
}

/// 本机给 `machine` 签一份。
fn signed(own: &Arc<Key>, me: &str, machine: &str, mut pass: Pass, at: u64) -> Pass {
    pass.at = Stamp { at, by: me.into() };
    pass.sig = own.sign(&pass.text(machine));
    pass
}

/// 放行了的，本机也签一份：只认本机的（刚经本机加入的），听不到原来签的那台。时刻照原来的，之后撤掉的照样比它新。
fn speak_for(passes: &mut Passes, own: &Arc<Key>, me: &str, admitted: &Admitted) {
    for (machine, one) in &admitted.hosts {
        let mine = passes.0.get(machine).and_then(|signed| signed.get(me));
        if mine.is_none_or(|mine| mine.at.at < one.at) {
            let pass = Pass::login(&one.key, &one.login);
            passes.put(machine, signed(own, me, machine, pass, one.at));
        }
    }
}

/// 记下放行了谁，和 `authorized_keys` 里要加、要删的。
fn record(
    file: &mut Stored<File>,
    before: &Admitted,
    admitted: Admitted,
    settled: &Settled,
) -> Result<()> {
    file.change(|file| {
        for machine in settled.admit.iter().chain(&settled.drop) {
            let now = admitted.hosts.get(machine).map(|one| &one.login);
            if let Some(old) = before
                .hosts
                .get(machine)
                .filter(|old| Some(&old.login) != now)
            {
                file.leaving.insert(machine.clone(), old.login.clone());
            }
            if now.is_some() && file.leaving.get(machine) == now {
                file.leaving.remove(machine);
            }
            match now {
                Some(login) => file.waiting.insert(machine.clone(), login.clone()),
                None => file.waiting.remove(machine),
            };
        }
        // 又有主机放行了：加入了别的名单
        file.out &= admitted.hosts.is_empty();
        file.let_in = admitted;
    })
}

/// 把要加、要删的公钥写进 `authorized_keys`。要提权、没人代办的留着等下次；返回的要客户端照着运行（弹 UAC），办完了见
/// [`written`]。
pub fn write_keys(
    shared: &Shared,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<Elevate>> {
    let edit = pending(shared);
    if edit.add_hosts.is_empty() && edit.drop_hosts.is_empty() {
        return Ok(None);
    }
    #[cfg(test)]
    let done = crate::pair::apply_to(
        &shared.workspaces.path().with_file_name("authorized_keys"),
        &edit,
    )
    .map(|done| Some(Ok(done)));
    #[cfg(not(test))]
    let done = crate::pair::edit_hosts(edit, origin, stopped);
    let _ = (&origin, stopped);
    match done? {
        Some(Ok(done)) => {
            written(shared, &done)?;
            Ok(None)
        }
        Some(Err(elevate)) => Ok(Some(elevate)),
        None => Ok(None),
    }
}

/// 提权的转接程序刚连上：先前没人代办、留着没删的公钥，等它开始等活就交给它。
#[cfg(windows)]
pub fn drop_waiting(shared: &Arc<Shared>) {
    if pending(shared).drop_hosts.is_empty() {
        return;
    }
    let shared = shared.clone();
    crate::conn::spawn(move || {
        if crate::logon::keys_broker()
            && let Err(err) = write_keys(&shared, Origin::default(), &|| false)
        {
            crate::daemon::log(&format!("Could not remove host keys: {err:#}"));
        }
    });
}

/// `host.keys`：同 [`write_keys`]，写不了、又没人代办的是错误。
pub fn write_waiting(
    shared: &Shared,
    origin: Origin,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<Elevate>> {
    let elevate = write_keys(shared, origin, stopped)?;
    let left = pending(shared);
    if elevate.is_none() && !(left.add_hosts.is_empty() && left.drop_hosts.is_empty()) {
        bail!(
            "{}",
            tr("此主机须以管理员身份写入公钥，请在该主机上的 Kuai 中操作。")
        );
    }
    Ok(elevate)
}

/// 公钥写过了（`done` 是现在 Kuai 的那些行）：写上了的、删掉了的不再等。
pub fn written(shared: &Shared, done: &KeysDone) -> Result<()> {
    let has = |machine: &str, key: &str| {
        let line = crate::pair::host_line(machine, key);
        done.lines.contains(&line)
    };
    let mut kept = shared.let_in.lock(shared);
    let changed = {
        let file = kept.file.get();
        let mut next = file.clone();
        next.waiting.retain(|machine, key| !has(machine, key));
        next.leaving.retain(|machine, key| has(machine, key));
        (next != *file).then_some(next)
    };
    if let Some(next) = changed {
        kept.file.change(|file| *file = next)?;
        drop(kept);
        // 名单里自己那项（[`lets`]）跟着变
        shared.replica.push();
    }
    Ok(())
}

/// 要删的主机（`ops`）里知道是哪台机器的：删了等于移除，各台都删，自己没有登录权的删不了。
pub fn leaving(shared: &Shared, ops: &[Op]) -> Result<Vec<String>> {
    let store = shared.workspaces.kept();
    let machines: Vec<String> = (ops.iter())
        .filter_map(|op| match op {
            Op::RemoveServer { id } => store.servers.iter().find(|server| server.id == *id),
            _ => None,
        })
        .filter_map(|server| server.machine.clone())
        .collect();
    let me = shared.workspaces.machine();
    if machines.iter().any(|machine| machine == me) {
        return Err(ApiError::new(ErrorCode::BadRequest, tr("不能移除本机")).into());
    }
    match machines.is_empty() {
        true => Ok(machines),
        false => refusal(shared, me).map_or(Ok(machines), |refusal| Err(refusal.into())),
    }
}

/// 移除 `machines`（[`leaving`]），名单里的登记已经删了。
pub fn expel(shared: &Shared, machines: &[String]) -> Result<()> {
    if machines.is_empty() {
        return Ok(());
    }
    judge(shared, |passes, _, sign| {
        for machine in machines {
            sign(passes, machine, Pass::of(PassState::Removed));
        }
        Ok(())
    })?;
    shared.replica.push();
    write_keys(shared, Origin::default(), &|| false).map(drop)
}

/// `host.succeed`：主机 `old` 重装了系统，换成了 `new`（名单里的编号；`new` 可以是本机）。新的用旧的名称和设置，旧的移除，
/// 各台指着它的改指新的。
pub fn succeed(shared: &Shared, old: &str, new: &str) -> Result<()> {
    if let Some(refusal) = refusal(shared, shared.workspaces.machine()) {
        return Err(refusal.into());
    }
    let me = shared.workspaces.machine().to_string();
    let before = shared.workspaces.kept();
    let machine = |id: &str| -> Result<String> {
        let machine = before.server(id).and_then(|one| one.machine.clone());
        let missing = || ApiError::new(ErrorCode::NotFound, tr("该主机不在名单中"));
        Ok(machine.ok_or_else(missing)?)
    };
    let (from, to) = (machine(old)?, machine(new)?);
    if from == to || from == me {
        return Err(ApiError::new(ErrorCode::BadRequest, tr("主机的机器标识无效")).into());
    }
    shared.workspaces.change(|store| {
        let was = store.clone();
        replica::succeed(store, old, new);
        replica::stamp(&was, store, &me, now_ms());
        Ok((true, ()))
    })?;
    judge(shared, |passes, _, sign| {
        let pass = Pass {
            heir: to,
            ..Pass::of(PassState::Removed)
        };
        sign(passes, &from, pass);
        Ok(())
    })?;
    shared.follow_servers(&before, &shared.workspaces.kept());
    shared.replica.push();
    write_keys(shared, Origin::default(), &|| false).map(drop)
}

/// 刚认出名单里的 `server`（编号）是 `machine`，是这台上的用户添加的：移除过又加回来的，默认不能登录其他主机。没人说过它的，
/// 交换过才知道是不是新的，见 [`fulfil`]。
pub fn added(shared: &Shared, server: &str, machine: &str) -> Result<()> {
    if machine == shared.workspaces.machine() {
        return Ok(());
    }
    match standing(shared, machine) {
        Some(PassState::Login | PassState::None) => Ok(()),
        Some(PassState::Removed) => withhold(shared, machine),
        None => {
            let mut kept = shared.let_in.lock(shared);
            kept.file
                .change(|file| _ = file.fresh.insert(server.to_string()))
        }
    }
}

/// 名单里的 `server`（`machine`）自己没有名单。3.4.0 以前就认出来的不经过 [`added`]，没人说过它的照刚添加的算：不然它以为自己
/// 能登录其他主机，去了又全被拒绝。
pub fn unlisted(shared: &Shared, server: &str, machine: &str) -> Result<()> {
    match standing(shared, machine) {
        None => added(shared, server, machine),
        Some(_) => Ok(()),
    }
}

fn withhold(shared: &Shared, machine: &str) -> Result<()> {
    judge(shared, |passes, _, sign| {
        sign(passes, machine, Pass::of(PassState::None));
        Ok(())
    })
}

/// 和名单里的 `server`（`machine`）交换过了，它的公钥这台亲自拿到了：添加时说好要允许的现在办。没说的照默认不能；已经在登录
/// 别的主机的不动它：它也是用户坐在前面用的，不能因为这台添加了它就断了它的。
pub fn fulfil(shared: &Shared, server: &str, machine: &str) -> Result<()> {
    let (wished, fresh) = {
        let mut kept = shared.let_in.lock(shared);
        let file = kept.file.get();
        (file.wishes.contains(server), file.fresh.contains(server))
    };
    if fresh {
        let vouched =
            (shared.workspaces.kept().replica.passes).vouched(machine, shared.workspaces.machine());
        if !wished && !vouched && standing(shared, machine).is_none() {
            withhold(shared, machine)?;
        }
        (shared.let_in.lock(shared).file).change(|file| _ = file.fresh.remove(server))?;
    }
    if !wished {
        return Ok(());
    }
    let ask = PassAsk {
        server: server.to_string(),
        state: PassState::Login,
        ..PassAsk::default()
    };
    pass(shared, &ask, Origin::default(), &|| false).map(drop)
}

/// 填进 `status` 里归登录权的，照本机听的：给各端看。
pub fn fill(shared: &Shared, store: &Store, status: &mut fr_core::sync::Status) {
    let mut kept = shared.let_in.lock(shared);
    let file = kept.file.get();
    let me = shared.workspaces.machine();
    let passes = &store.replica.passes;
    for machine in passes.0.keys() {
        if let Some(state) = passes.state(machine, me, &file.let_in) {
            status.passes.insert(machine.clone(), state);
        }
        if passes.asks(machine, me, &file.let_in) {
            status.asks.push(machine.clone());
        }
    }
    status.out = file.out;
    let listed = |id: &&String| store.server(id).is_some();
    status.wishes = file.wishes.iter().filter(listed).cloned().collect();
    // 自己写得了的一会儿就写好。没开 SSH 服务的，写了也没人登录得上：不去要管理员权限，开了再说
    if shared.facts.get().ssh.on && crate::pair::hosts_need_help() {
        status.waiting = (file.waiting.keys().chain(file.leaving.keys()))
            .cloned()
            .collect();
    }
}
