//! 登录权落到各台上（见 [`crate::let_in`]）：放行、引荐、撤掉、移除，和 `authorized_keys` 里的公钥。

use super::*;
use crate::pair::Origin;
use fr_core::pass::{PassAsk, PassState};

/// `from` 登录进了 `to`（用密码、原来的密钥），再同步。
fn enter(from: &Shared, to: &Shared) -> Result<()> {
    let ask = let_in::this(from)?;
    let_in::enter(to, &ask, Origin::default(), &|| false)?;
    sync(from, to);
    sync(from, to);
    Ok(())
}

/// 一台的 `authorized_keys`。
fn keys(shared: &Shared) -> String {
    let path = shared.workspaces.path().with_file_name("authorized_keys");
    std::fs::read_to_string(path).unwrap_or_default()
}

fn id(shared: &Shared) -> String {
    shared.workspaces.machine().to_string()
}

/// `on` 放行了 `who`，公钥也写好了。
fn lets(on: &Shared, who: &Shared) -> bool {
    let line = crate::pair::host_line(&id(who), &let_in::login(who).unwrap());
    let written = keys(on).lines().any(|one| one == line);
    assert_eq!(let_in::lets(on).contains(&id(who)), written);
    written
}

fn named<const N: usize>(dir: &TempDir, names: [&str; N]) -> [Arc<Shared>; N] {
    names.map(|name| {
        let one = machine(dir, name);
        enroll(&one);
        one
    })
}

/// 台式机登录过服务器；笔记本登录过台式机。
fn three(dir: &TempDir) -> [Arc<Shared>; 3] {
    let all = named(dir, ["desk", "server", "laptop"]);
    let [desk, server, laptop] = &all;
    enter(desk, server).unwrap();
    enter(laptop, desk).unwrap();
    sync(desk, server);
    all
}

fn ask(shared: &Shared, state: PassState, code: &str) -> PassAsk {
    PassAsk {
        machine: id(shared),
        state,
        code: code.into(),
        ..PassAsk::default()
    }
}

fn pass(on: &Shared, ask: PassAsk) -> Result<()> {
    let_in::pass(on, &ask, Origin::default(), &|| false).map(drop)
}

#[test]
fn 登录过一台_它放行了的各台都放行_反过来不行() {
    let dir = TempDir::new();
    let path = dir.0.join("server");
    std::fs::create_dir_all(&path).unwrap();
    let mine = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMINE me@home\n";
    std::fs::write(path.join("authorized_keys"), mine).unwrap();
    let [desk, server, laptop] = three(&dir);
    // 笔记本还没听服务器说放行了它：被拒绝时说在等什么。放行过又拒绝的，多半是移除了它
    let refused = || {
        let failure = DialFailure {
            at: fr_core::protocol::FailedAt::Login,
            ssh: String::new(),
            reason: "密钥或密码错误".into(),
            denied: true,
            unfetched: false,
        };
        let err = ApiError::new(ErrorCode::Failed, "密钥或密码错误");
        anyhow::Error::from(err.with_details(serde_json::to_value(failure).unwrap()))
    };
    let why = |on: &Shared, to: &Shared| {
        let err = let_in::why(on, &listed(on, &id(to)), refused());
        let failure = DialFailure::of(&err).unwrap();
        assert!(failure.denied);
        failure.reason
    };
    assert!(why(&laptop, &server).contains("尚未添加此主机的公钥"));
    assert!(why(&laptop, &desk).contains("可能已从主机名单中移除"));
    pass(&desk, ask(&server, PassState::None, "")).unwrap();
    sync(&desk, &server);
    assert_eq!(why(&server, &desk), "此主机未获准连接其他主机");
    // 笔记本没登录过服务器，台式机引荐的
    assert!(lets(&server, &desk) && lets(&server, &laptop) && lets(&desk, &laptop));
    assert!(keys(&server).starts_with(mine), "别的行不碰");
    // 服务器登录不了台式机
    assert!(!lets(&desk, &server) && !lets(&laptop, &server));
    // 各台看得到谁放行了自己：以后凭钥匙登录
    sync(&laptop, &server);
    assert!(why(&laptop, &server).contains("可能已从主机名单中移除"));
    let store = laptop.workspaces.get();
    let listed = (store.servers.iter())
        .find(|one| one.machine.as_deref() == Some(server.workspaces.machine()))
        .unwrap();
    assert!(crate::sshx::login::Node::of(&store, listed).own_key);
    // 重启以后还在，钥匙没换
    let login = let_in::login(&server).unwrap();
    drop(server);
    let server = machine(&dir, "server");
    assert!(lets(&server, &laptop));
    assert_eq!(let_in::login(&server).unwrap(), login);
}

#[test]
fn 服务器引荐的不听_也冒充不了别人() {
    let dir = TempDir::new();
    let [desk, server, _] = three(&dir);
    let evil = machine(&dir, "evil");
    enter(&evil, &server).unwrap();
    assert!(lets(&server, &evil));
    sync(&desk, &server);
    assert!(!lets(&desk, &evil));
    assert_eq!(let_in::standing(&desk, &id(&evil)), None);
    // 说是笔记本，换成自己的钥匙：台式机不收
    let laptop = machine(&dir, "laptop");
    let own = let_in::login(&evil).unwrap();
    let change = |store: &mut Store| {
        let member = store.replica.members.get_mut(&id(&laptop)).unwrap();
        (member.login, member.at) = (own.clone(), member.at + 1000);
        Ok((true, ()))
    };
    server.workspaces.change(change).unwrap();
    sync(&desk, &server);
    let members = desk.workspaces.kept().replica.members;
    assert_eq!(members[&id(&laptop)].login, let_in::login(&laptop).unwrap());
    // 就算混进了名单，签之前也认得出
    desk.workspaces.change(change).unwrap();
    assert!(pass(&desk, ask(&laptop, PassState::Login, "")).is_err());
    assert!(!keys(&desk).contains(&own) && lets(&desk, &laptop));
}

#[test]
fn 开关_关了各台删它的公钥_打开要认得它的公钥() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    pass(&desk, ask(&laptop, PassState::None, "")).unwrap();
    sync(&desk, &server);
    assert!(!lets(&desk, &laptop) && !lets(&server, &laptop) && lets(&server, &desk));
    // 它连过来不接，再登录一次也不行；自己也不能引荐别人
    let refused = let_in::refusal(&server, &id(&laptop)).unwrap();
    assert_eq!(refused.details["pass"], "none");
    assert!(enter(&laptop, &server).is_err());
    sync(&laptop, &desk);
    // 名单还在
    assert_eq!(hosts_of(&server).len(), 3);
    // 笔记本没登录过台式机以外的，服务器只从名单里知道它：台式机上打开，要核对设备码
    let known = ask(&laptop, PassState::Login, "");
    let err = pass(&desk, known).unwrap_err();
    assert!(
        ApiError::code_of(&err) == Some(ErrorCode::Conflict),
        "{err:#}"
    );
    assert!(pass(&desk, ask(&laptop, PassState::Login, "0000-0000-0000-0000")).is_err());
    let code = laptop.replica.status(&laptop).code;
    pass(&desk, ask(&laptop, PassState::Login, &code)).unwrap();
    sync(&desk, &server);
    assert!(lets(&desk, &laptop) && lets(&server, &laptop));
}

#[test]
fn 添加的主机默认不能登录别的_打开了才行() {
    let dir = TempDir::new();
    let [desk, server, nas] = named(&dir, ["desk", "server", "nas"]);
    for (one, name) in [(&server, "s1"), (&nas, "s2")] {
        let server = Server {
            id: name.into(),
            destination: format!("dev@{name}.lan"),
            ..Default::default()
        };
        let add = Op::AddServer {
            server: server.clone(),
        };
        desk.workspaces.apply(&[add]).unwrap();
        seen(&desk, &server, &id(one), &[]).unwrap();
        enter(&desk, one).unwrap();
        let_in::fulfil(&desk, name, &id(one)).unwrap();
    }
    sync(&desk, &server);
    assert_eq!(let_in::standing(&desk, &id(&nas)), Some(PassState::None));
    assert!(enter(&nas, &server).is_err() && enter(&nas, &desk).is_err());
    // 台式机登录过它，认得它的公钥，直接打开
    pass(&desk, ask(&nas, PassState::Login, "")).unwrap();
    sync(&desk, &server);
    assert!(lets(&desk, &nas) && lets(&server, &nas));
}

/// 各台自己报的地址、主机公钥传到各台；别处改了它的主机公钥、换了签名公钥的不收。
#[test]
fn 各台报自己的地址和主机公钥_别处改不了() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    let facts = |keys: &str| crate::facts::Facts {
        user: "dev".into(),
        addrs: vec!["10.0.0.9".into()],
        ssh: fr_core::replica::SshState {
            on: true,
            port: 22,
            keys: vec![format!("ssh-ed25519 {keys}")],
        },
    };
    laptop.facts.set(facts("AAAAreal"));
    sync(&laptop, &desk);
    sync(&desk, &server);
    let told = |on: &Shared| on.workspaces.kept().replica.members[&id(&laptop)].clone();
    assert_eq!(told(&server).ssh, facts("AAAAreal").ssh);
    assert_eq!(told(&server).addrs, ["10.0.0.9"]);
    let listed = |on: &Shared| {
        let store = on.workspaces.get();
        let mut servers = store.servers.iter();
        let one = servers.find(|one| one.machine.as_deref() == Some(id(&laptop).as_str()));
        crate::dial::pick::Known::of(&store, one.unwrap())
    };
    let known = listed(&server);
    assert!(known.is_some());
    // 服务器把它的主机公钥换掉，或者连签名一起换成自己签的
    let evil = machine(&dir, "evil");
    touch_me(&evil).unwrap();
    let key = evil.replica.config.lock(&evil).signer(&evil).unwrap();
    for own in [false, true] {
        let mut fake = told(&server);
        fake.ssh = facts("AAAAfake").ssh;
        fake.at += 1000;
        if own {
            fake.key = key.public();
            fake.sig = key.sign(&fake.text(&id(&laptop)));
        }
        let change = |store: &mut Store| {
            (store.replica.members).insert(id(&laptop), fake.clone());
            Ok((true, ()))
        };
        server.workspaces.change(change).unwrap();
        sync(&desk, &server);
        assert_eq!(told(&desk).ssh, facts("AAAAreal").ssh);
        assert_eq!(listed(&desk), known);
    }
}

#[test]
fn 给各端看的_谁能登录_谁在请求() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    pass(&desk, ask(&laptop, PassState::None, "")).unwrap();
    let status = desk.replica.status(&desk);
    assert_eq!(status.passes[&id(&laptop)], PassState::None);
    assert!(!status.passes.contains_key(&id(&server)) && status.asks.is_empty());
    assert!(status.waiting.is_empty());
}

#[test]
fn 移除一台_各台都移除_它加不回来_重新添加才行() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    // 服务器没有登录权，删了也不算
    sync(&desk, &server);
    let row = listed(&server, &id(&laptop));
    let ops = [Op::RemoveServer { id: row.clone() }];
    server.workspaces.apply(&ops).unwrap();
    sync(&desk, &server);
    assert_eq!(hosts_of(&desk).len(), 3);
    // 台式机上移除
    let ops = [Op::RemoveServer {
        id: listed(&desk, &id(&laptop)),
    }];
    let leaving = let_in::leaving(&desk, &ops).unwrap();
    desk.workspaces.apply(&ops).unwrap();
    let_in::expel(&desk, &leaving).unwrap();
    sync(&desk, &server);
    for one in [&desk, &server] {
        assert_eq!(hosts_of(one).len(), 2);
        assert!(!lets(one, &laptop));
        let refused = let_in::refusal(one, &id(&laptop)).unwrap();
        assert_eq!(refused.details["pass"], "removed");
        assert!(enter(&laptop, one).is_err());
    }
    // 不能移除自己
    let own = desk.workspaces.get().own.unwrap().id;
    assert!(let_in::leaving(&desk, &[Op::RemoveServer { id: own }]).is_err());
    // 台式机重新添加：又在名单里，能不能登录别的照默认
    let again = Server {
        id: "s9".into(),
        destination: "dev@laptop.lan".into(),
        ..Default::default()
    };
    let add = Op::AddServer {
        server: again.clone(),
    };
    desk.workspaces.apply(&[add]).unwrap();
    seen(&desk, &again, &id(&laptop), &[]).unwrap();
    enter(&desk, &laptop).unwrap();
    sync(&desk, &server);
    assert_eq!(hosts_of(&server).len(), 3);
    assert_eq!(
        let_in::standing(&server, &id(&laptop)),
        Some(PassState::None)
    );
}

const CODE: &str = "K7QM4XPD9R2T";

/// 新机器只拿一个加入码：两边互相能登录，全部主机到位，别的主机也放行它。
#[test]
fn 凭加入码加入_各台都通() {
    use crate::join::tests::meet;
    let dir = TempDir::new();
    let [desk, server, _] = three(&dir);
    let [fresh] = named(&dir, ["fresh"]);
    let entry = meet(&desk, &fresh, (CODE, CODE), |_| {}).unwrap();
    assert_eq!(entry.machine.as_deref(), Some(id(&desk).as_str()));
    assert!(lets(&desk, &fresh) && lets(&fresh, &desk));
    // 头一次连就能凭钥匙
    let store = fresh.workspaces.get();
    let listed = store.server(&entry.id).unwrap();
    assert!(crate::sshx::login::Node::of(&store, listed).own_key);
    sync(&fresh, &desk);
    sync(&fresh, &desk);
    assert_eq!(hosts_of(&fresh).len(), 4);
    sync(&desk, &server);
    assert!(lets(&server, &fresh), "台式机引荐的");
    assert_eq!(hosts_of(&server).len(), 4);
    // 笔记本是台式机放行的：新机器也放行
    let laptop = machine(&dir, "laptop");
    assert!(lets(&fresh, &laptop));
    assert!(!lets(&fresh, &server));
}

#[test]
fn 加入码不对_对方是冒充的_什么都不改() {
    use crate::join::tests::meet;
    let dir = TempDir::new();
    let [desk, fresh, evil] = named(&dir, ["desk", "fresh", "evil"]);
    assert!(meet(&desk, &fresh, (CODE, "K7QM4XPD9R2U"), |_| {}).is_err());
    assert!(!lets(&desk, &fresh) && !lets(&fresh, &desk));
    // 半路换成自己：不知道短码，证明不了
    let own = own_member(&evil).unwrap();
    let swap = |welcome: &mut fr_core::join::Welcome| {
        (welcome.machine, welcome.member) = (id(&evil), own);
    };
    assert!(meet(&desk, &fresh, (CODE, CODE), swap).is_err());
    assert!(!lets(&fresh, &evil) && !lets(&fresh, &desk));
    assert_eq!(hosts_of(&fresh).len(), 1);
}

/// 添加的主机上请求：台式机连着它时看到，允许了就通。
#[test]
fn 请求登录_允许了才行() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    let_in::ask(&server, false).unwrap();
    assert_eq!(server.replica.status(&server).asks, [id(&server)]);
    sync(&desk, &server);
    assert_eq!(desk.replica.status(&desk).asks, [id(&server)]);
    assert!(!lets(&desk, &server));
    pass(&desk, ask(&server, PassState::Login, "")).unwrap();
    assert!(lets(&desk, &server) && desk.replica.status(&desk).asks.is_empty());
    // 笔记本没放行过台式机，不听它的；台式机登录过以后才听
    sync(&laptop, &desk);
    assert!(!lets(&laptop, &server));
    enter(&desk, &laptop).unwrap();
    assert!(lets(&laptop, &server));
}

/// 被移除的那台连不上了，拿到字据才清自己的名单；随便一台说移除了它不算。
#[test]
fn 被移除的_核对了才清掉名单() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    enter(&desk, &laptop).unwrap();
    sync(&laptop, &server);
    let refusal = |on: &Shared| anyhow::Error::from(let_in::refusal(on, &id(&laptop)).unwrap());
    // 服务器自己说的：笔记本没放行过它，不听
    let row = [Op::RemoveServer {
        id: listed(&server, &id(&laptop)),
    }];
    let leaving = let_in::leaving(&server, &row).unwrap();
    let_in::expel(&server, &leaving).unwrap();
    let_in::refused(&laptop, &refusal(&server));
    assert_eq!(hosts_of(&laptop).len(), 3);
    // 台式机移除它
    let_in::expel(&desk, &[id(&laptop)]).unwrap();
    let_in::refused(&laptop, &refusal(&desk));
    let left = hosts_of(&laptop);
    assert_eq!((left.len(), left[0].0.as_str()), (1, id(&laptop).as_str()));
    assert!(!lets(&laptop, &desk));
    assert!(laptop.replica.status(&laptop).out, "要告诉用户");
    // 再凭加入码加入
    crate::join::tests::meet(&desk, &laptop, (CODE, CODE), |_| {}).unwrap();
    assert!(!laptop.replica.status(&laptop).out);
    sync(&laptop, &desk);
    assert_eq!(hosts_of(&laptop).len(), 3);
    assert!(lets(&desk, &laptop));
}

/// 移除的那台当场去告诉一声：它的公钥已经删了，自己登录不上，不说它不会知道。
#[test]
fn 移除以后告诉它_它清掉名单() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    enter(&desk, &laptop).unwrap();
    sync(&laptop, &server);
    // 还在名单里的听了没有变化
    bid(&desk, |ask| answer(&laptop, ask.clone())).unwrap();
    assert_eq!(hosts_of(&laptop).len(), 3);
    let_in::expel(&desk, &[id(&laptop)]).unwrap();
    bid(&desk, |ask| answer(&laptop, ask.clone())).unwrap();
    assert_eq!(hosts_of(&laptop).len(), 1);
    assert!(!lets(&laptop, &desk));
    assert!(laptop.replica.status(&laptop).out, "要告诉用户");
    // 凭加入码又加入了的，再听到旧的不算
    crate::join::tests::meet(&desk, &laptop, (CODE, CODE), |_| {}).unwrap();
    sync(&laptop, &desk);
    assert_eq!(hosts_of(&laptop).len(), 3);
    assert!(!laptop.replica.status(&laptop).out);
}

/// 添加时就打开开关：还不知道是哪台机器，先记着，连上、拿到公钥了再办。
#[test]
fn 添加时就允许_连上以后才生效() {
    let dir = TempDir::new();
    let [desk, server] = named(&dir, ["desk", "server"]);
    let entry = Server {
        id: "s1".into(),
        destination: "dev@10.0.0.5".into(),
        ..Default::default()
    };
    let add = Op::AddServer {
        server: entry.clone(),
    };
    desk.workspaces.apply(&[add]).unwrap();
    let wish = |state: PassState| PassAsk {
        server: "s1".into(),
        state,
        ..PassAsk::default()
    };
    pass(&desk, wish(PassState::Login)).unwrap();
    assert_eq!(desk.replica.status(&desk).wishes, ["s1"]);
    // 改主意又关上的不算
    pass(&desk, wish(PassState::None)).unwrap();
    assert!(desk.replica.status(&desk).wishes.is_empty());
    pass(&desk, wish(PassState::Login)).unwrap();
    seen(&desk, &entry, &id(&server), &[]).unwrap();
    assert!(!lets(&desk, &server), "公钥还没拿到");
    enter(&desk, &server).unwrap();
    let_in::fulfil(&desk, "s1", &id(&server)).unwrap();
    assert!(lets(&desk, &server) && desk.replica.status(&desk).wishes.is_empty());
    // 办过的不再办：之后关了就是关了
    pass(&desk, wish(PassState::None)).unwrap();
    let_in::fulfil(&desk, "s1", &id(&server)).unwrap();
    assert!(!lets(&desk, &server));
    assert!(
        pass(
            &desk,
            PassAsk {
                server: "none".into(),
                ..wish(PassState::Login)
            }
        )
        .is_err()
    );
}

/// 说晚了一步：已经连上、认出是哪台机器，公钥还没拿到。照样记着，不能丢了。
#[test]
fn 添加时就允许_正在交换公钥时才说的也算() {
    let dir = TempDir::new();
    let [desk, server] = named(&dir, ["desk", "server"]);
    let entry = Server {
        id: "s1".into(),
        destination: "dev@10.0.0.5".into(),
        ..Default::default()
    };
    let add = Op::AddServer {
        server: entry.clone(),
    };
    desk.workspaces.apply(&[add]).unwrap();
    seen(&desk, &entry, &id(&server), &[]).unwrap();
    let wish = PassAsk {
        server: "s1".into(),
        state: PassState::Login,
        ..PassAsk::default()
    };
    pass(&desk, wish).unwrap();
    assert_eq!(desk.replica.status(&desk).wishes, ["s1"]);
    enter(&desk, &server).unwrap();
    let_in::fulfil(&desk, "s1", &id(&server)).unwrap();
    assert!(lets(&desk, &server) && desk.replica.status(&desk).wishes.is_empty());
}

/// 笔记本上用「添加主机」添加了台式机：台式机本来就能登录别的，不照默认关掉它；笔记本自己放不放行它另说。
#[test]
fn 添加本来就能登录别处的主机_不断它的权限() {
    let dir = TempDir::new();
    let [desk, server] = named(&dir, ["desk", "server"]);
    enter(&desk, &server).unwrap();
    let [laptop] = named(&dir, ["laptop"]);
    let entry = Server {
        id: "s1".into(),
        destination: "dev@10.0.0.5".into(),
        ..Default::default()
    };
    let add = |on: &Shared| {
        let add = Op::AddServer {
            server: entry.clone(),
        };
        on.workspaces.apply(&[add]).unwrap();
    };
    add(&laptop);
    seen(&laptop, &entry, &id(&desk), &[]).unwrap();
    enter(&laptop, &desk).unwrap();
    let_in::fulfil(&laptop, "s1", &id(&desk)).unwrap();
    sync(&laptop, &desk);
    sync(&desk, &server);
    assert!(let_in::refusal(&desk, &id(&desk)).is_none());
    assert!(lets(&server, &desk) && lets(&server, &laptop) && !lets(&laptop, &desk));
    // 用密码加入的：两边都放行
    joined(&laptop, "s1", true).unwrap();
    assert!(lets(&laptop, &desk));
}

/// 升级前就认出来的，没经过「添加主机」：一直只被别人连的照默认不能登录其他主机，自己有名单的不动。
#[test]
fn 升级前就在名单里的_没有自己名单的照默认_有的不动() {
    let dir = TempDir::new();
    let [desk, server, laptop] = named(&dir, ["desk", "server", "laptop"]);
    listed(&laptop, &id(&desk));
    for one in [&server, &laptop] {
        let entry = listed(&desk, &id(one));
        enter(&desk, one).unwrap();
        let_in::fulfil(&desk, &entry, &id(one)).unwrap();
        sync(&desk, one);
    }
    assert_eq!(let_in::standing(&desk, &id(&server)), Some(PassState::None));
    assert_eq!(let_in::standing(&desk, &id(&laptop)), None);
    // 服务器上看得到自己不能，好去请求
    assert!(let_in::refusal(&server, &id(&server)).is_some());
    assert!(enter(&server, &desk).is_err());
    // 笔记本照旧登录得上台式机，台式机引荐到服务器
    enter(&laptop, &desk).unwrap();
    sync(&desk, &server);
    assert!(lets(&desk, &laptop) && lets(&server, &laptop));
}

/// 用密码加入到一台服务器上：它引荐不了，替新机器请求；台式机连着服务器时看到，核对设备码后允许。
#[test]
fn 用密码加入不能引荐的_替它请求() {
    let dir = TempDir::new();
    let [desk, server, _] = three(&dir);
    let [fresh] = named(&dir, ["fresh"]);
    pass(&desk, ask(&server, PassState::None, "")).unwrap();
    sync(&desk, &server);
    let entered = let_in::enter(
        &server,
        &let_in::this(&fresh).unwrap(),
        Origin::default(),
        &|| false,
    )
    .unwrap();
    assert!(!entered.can);
    sync(&fresh, &server);
    joined(&fresh, "", entered.can).unwrap();
    sync(&fresh, &server);
    sync(&desk, &server);
    assert_eq!(desk.replica.status(&desk).asks, [id(&fresh)]);
    let err = pass(&desk, ask(&fresh, PassState::Login, "")).unwrap_err();
    assert_eq!(ApiError::from_anyhow(&err).details["check"], true);
    let key = desk.workspaces.kept().replica.members[&id(&fresh)]
        .key
        .clone();
    let code = fr_core::sync::code(&key);
    pass(&desk, ask(&fresh, PassState::Login, &code)).unwrap();
    assert!(lets(&desk, &fresh));
}

/// 笔记本自己关掉：各台删它的公钥。再打开是请求，别处以前的允许不作数。
#[test]
fn 自己关掉的_再打开要别处允许() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    enter(&desk, &laptop).unwrap();
    let_in::ask(&laptop, true).unwrap();
    assert!(let_in::refusal(&laptop, &id(&laptop)).is_some());
    let all = || {
        sync(&desk, &laptop);
        sync(&desk, &server);
    };
    all();
    assert!(!lets(&desk, &laptop) && !lets(&server, &laptop));
    let_in::ask(&laptop, false).unwrap();
    all();
    assert!(!lets(&desk, &laptop) && !lets(&server, &laptop));
    assert!(let_in::refusal(&laptop, &id(&laptop)).is_some());
    assert_eq!(desk.replica.status(&desk).asks, [id(&laptop)]);
    pass(&desk, ask(&laptop, PassState::Login, "")).unwrap();
    all();
    assert!(lets(&desk, &laptop) && lets(&server, &laptop));
    assert!(let_in::refusal(&laptop, &id(&laptop)).is_none());
}

/// 退出、被移除以后编号不能用回原来的：别处记着那个编号删掉了，并进过哪条。
#[test]
fn 退出或被移除以后_凭加入码回来_各台又看得到它() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    sync(&desk, &server);
    for turn in 0..2 {
        match turn {
            0 => let_in::leave(&laptop).unwrap(),
            _ => {
                pass(&desk, ask(&laptop, PassState::Removed, "")).unwrap();
                let_in::clear(&laptop).unwrap();
            }
        }
        // 退出时没连上谁：下一次它们自己听到
        if turn == 0 {
            let told = laptop.workspaces.kept();
            assert_eq!(told.servers.len(), 1);
            pass(&desk, ask(&laptop, PassState::Removed, "")).unwrap();
        }
        sync(&desk, &server);
        assert_eq!((hosts_of(&desk).len(), hosts_of(&server).len()), (2, 2));
        // 凭加入码：两边都放行
        let member = own_member(&laptop).unwrap();
        let_in::welcome(&desk, &id(&laptop), &member).unwrap();
        let member = own_member(&desk).unwrap();
        let_in::welcome(&laptop, &id(&desk), &member).unwrap();
        for _ in 0..2 {
            sync(&laptop, &desk);
            sync(&desk, &server);
        }
        for one in [&desk, &server, &laptop] {
            assert_eq!(hosts_of(one).len(), 3, "第 {turn} 次");
            let listed = hosts_of(one).iter().any(|row| row.0 == id(&laptop));
            assert!(listed, "第 {turn} 次");
        }
        assert!(lets(&server, &laptop));
    }
}

#[test]
fn 重装了系统_新的接替旧的_各台都跟着() {
    let dir = TempDir::new();
    let [desk, server, laptop] = three(&dir);
    let fresh = machine(&dir, "fresh");
    enroll(&fresh);
    // 服务器上的工作区里有笔记本上的仓库
    let old = listed(&server, &id(&laptop));
    let repo = fr_core::store::RepoRef {
        server: Some(old),
        path: "/srv/shop".into(),
        ..Default::default()
    };
    let add = |store: &mut Store| {
        store.workspaces.push(fr_core::store::Workspace {
            name: "默认".into(),
            repos: vec![repo.clone()],
            ..Default::default()
        });
        Ok((true, ()))
    };
    server.workspaces.change(add).unwrap();
    enter(&fresh, &desk).unwrap();
    let row = |one: &Shared, who: &Shared| listed(one, &id(who));
    // 没有登录权的改不了
    pass(&desk, ask(&server, PassState::None, "")).unwrap();
    sync(&desk, &server);
    assert!(let_in::succeed(&server, &row(&server, &laptop), &row(&server, &fresh)).is_err());
    let_in::succeed(&desk, &row(&desk, &laptop), &row(&desk, &fresh)).unwrap();
    sync(&desk, &server);
    for one in [&desk, &server] {
        assert_eq!(hosts_of(one).len(), 3);
        assert!(lets(one, &fresh) && !lets(one, &laptop));
    }
    let store = server.workspaces.kept();
    let moved = store.workspaces[0].repos[0].server.clone();
    assert_eq!(moved, Some(row(&server, &fresh)));
    // 旧的那台要是还在，回来也进不了
    assert!(enter(&laptop, &server).is_err());
    // 自己接替不了自己，也不能把本机换掉
    let own = desk.workspaces.get().own.unwrap().id;
    let other = row(&desk, &server);
    assert!(let_in::succeed(&desk, &other, &other).is_err());
    assert!(let_in::succeed(&desk, &own, &other).is_err());
}

#[test]
fn 两台的标识一样_不和它们同步_两边都知道() {
    let dir = TempDir::new();
    let [desk, server, _] = three(&dir);
    let say = |run: &str| Exchange {
        run: run.into(),
        ..exchange_of(&server)
    };
    answer(&desk, say("a")).unwrap();
    answer(&desk, say("b")).unwrap();
    assert!(desk.replica.status(&desk).twins.is_empty(), "只是重启了");
    let err = answer(&desk, say("a")).unwrap_err();
    assert_eq!(crate::twin::of(&err), Some(id(&server)));
    assert_eq!(desk.replica.status(&desk).twins, [id(&server)]);
    // 那边据此知道说的是自己
    told_twin(&server, &err);
    assert_eq!(server.replica.status(&server).twins, [id(&server)]);
    told_twin(&desk, &err);
    assert_eq!(desk.replica.status(&desk).twins, [id(&server)]);
    // 冒出来一台说自己就是本机的
    let mut own = exchange_of(&server);
    (own.from, own.run) = (id(&desk), "c".into());
    assert!(answer(&desk, own).is_err());
    assert_eq!(desk.replica.status(&desk).twins.len(), 2);
    // 换标识要说对是哪台现在的号
    assert!(crate::twin::renew(&desk, "c").is_err());
}

/// `from` 说的头一句。
fn exchange_of(from: &Shared) -> Exchange {
    say(from, &BTreeSet::new(), &BTreeSet::new()).unwrap()
}
