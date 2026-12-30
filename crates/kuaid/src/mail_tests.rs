//! 收发的各条规矩。真的程序答话、送回来的在 `tests/plugins/mail.rs`。

use super::*;
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;
use fr_core::store::Op;

fn machine(dir: &TempDir) -> Arc<Shared> {
    let home = dir.0.join("a");
    std::fs::create_dir_all(&home).unwrap();
    Shared::with_dirs(
        fake_registry().0,
        None,
        "1.0.0-abc".into(),
        home.clone(),
        Workspaces::new(home.join("workspaces.json")),
    )
}

fn at(machine: &str, number: &str) -> Party {
    Party {
        machine: machine.into(),
        term: session_no::split(number).unwrap().1,
        number: number.into(),
        ..Party::default()
    }
}

/// 这台的 `t1` 问 `to` 的一条。
fn ask(shared: &Shared, id: &str, to: Party) -> Letter {
    Letter {
        id: id.into(),
        kind: Kind::Ask,
        from: at(shared.workspaces.machine(), "mine-t001"),
        to,
        text: "在吗".into(),
        at: now_ms(),
        ..Letter::default()
    }
}

/// `machine`（编号 `code`）刚来取过。
fn pulled(shared: &Shared, machine: &str, code: &str) {
    let seen = (Instant::now(), vec![code.to_string()]);
    (shared.mail.state.locked().pulls).insert(machine.into(), seen);
}

fn take(shared: &Shared, machine: &str, got: &[&str]) -> Vec<String> {
    let ask = Pull {
        machine: machine.into(),
        got: got.iter().map(|id| id.to_string()).collect(),
        ..Pull::default()
    };
    let letters = pull(shared, ask).letters;
    letters.into_iter().map(|letter| letter.id).collect()
}

fn out(shared: &Shared) -> Vec<String> {
    let state = shared.mail.state.locked();
    let out = state.kept.out.iter();
    out.map(|out| out.letter.id.clone()).collect()
}

fn aged(shared: &Shared) {
    for out in &mut shared.mail.state.locked().kept.out {
        out.since = out.since.saturating_sub(DETOUR.as_millis() as u64);
    }
}

#[test]
fn 名单里没有的主机自己来取_取走了才去掉() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    dispatch(&shared, ask(&shared, "one", at("mb", "bbbb-t001")));
    assert_eq!(take(&shared, "mb", &[]), ["one"]);
    // 没说收好了（链路断在半路）：再来还给
    assert_eq!(take(&shared, "mb", &[]), ["one"]);
    dispatch(&shared, ask(&shared, "two", at("mb", "bbbb-t002")));
    assert_eq!(take(&shared, "mb", &["one"]), ["two"]);
    assert_eq!(out(&shared), ["two"]);
}

#[test]
fn 连不到的请来取的主机转_不转回经过的那台() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    dispatch(&shared, ask(&shared, "far", at("mc", "cccc-t001")));
    let mut passed = ask(&shared, "passed", at("mc", "cccc-t001"));
    passed.path = vec!["mb".into()];
    dispatch(&shared, passed);
    dispatch(&shared, ask(&shared, "own", at("mb", "bbbb-t001")));
    // 先等等看它自己来不来取
    assert_eq!(take(&shared, "mb", &[]), ["own"]);
    aged(&shared);
    assert_eq!(take(&shared, "mb", &["own"]), ["far"]);
    // 它自己来取的就不请别人转了
    pulled(&shared, "mc", "cccc");
    dispatch(&shared, ask(&shared, "again", at("mb", "bbbb-t001")));
    assert_eq!(take(&shared, "mb", &[]), ["again"]);
}

#[test]
fn 替别的主机转_重复送来的只转一次_连不到的拒收() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    let mut letter = ask(&shared, "x", at("mc", "cccc-t001"));
    letter.from.machine = "mb".into();
    let refused = deliver(&shared, letter.clone()).unwrap_err();
    assert!(refused.to_string().contains("主机未连接"), "{refused:#}");
    pulled(&shared, "mc", "cccc");
    deliver(&shared, letter.clone()).unwrap();
    deliver(&shared, letter).unwrap();
    assert_eq!(out(&shared), ["x"]);
    // 经过了这台，记上
    let got = pull(
        &shared,
        Pull {
            machine: "mc".into(),
            ..Pull::default()
        },
    );
    assert_eq!(got.letters[0].path, [shared.workspaces.machine()]);
}

#[test]
fn 收的会话不在了当场说_一直送不到的告诉写的会话() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    let me = shared.workspaces.machine().to_string();
    let gone = deliver(&shared, ask(&shared, "gone", at(&me, "mine-t009")));
    assert!(gone.unwrap_err().to_string().contains("会话已结束"));

    dispatch(&shared, ask(&shared, "late", at("mb", "bbbb-t001")));
    expire(&shared);
    assert_eq!(out(&shared), ["late"]);
    shared.mail.state.locked().kept.out[0].since = 0;
    expire(&shared);
    assert!(out(&shared).is_empty());
    let state = shared.mail.state.locked();
    let told = &state.kept.inbox[0];
    assert_eq!((told.kind, told.about.as_str()), (Kind::Failed, "late"));
    assert_eq!(told.to.term, "t1");
}

#[test]
fn 主机写名单里给它起的名字() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    let server = Server {
        id: "s1".into(),
        name: "办公室".into(),
        destination: "u@office".into(),
        ..Server::default()
    };
    let seen = Op::SeenServer {
        id: "s1".into(),
        machine: "mb".into(),
        codes: vec!["bbbb".into()],
    };
    (shared.workspaces.apply(&[Op::AddServer { server }, seen])).unwrap();
    let mut listed = Party {
        name: "表格".into(),
        host: "PC-0001".into(),
        project: "账本".into(),
        ..at("mb", "bbbb-t001")
    };
    let others = vec![listed.clone()];
    (shared.mail.state.locked().others).insert("mb".into(), (Instant::now(), others));
    let found = mentions(&shared, "BBBB-T1", "", "");
    assert_eq!(found[0].text, "@bbbb-t001");
    assert_eq!(found[0].detail, "账本 · 表格 · 办公室");
    assert_eq!(mentions(&shared, "账本", "", "").len(), 1);
    assert!(mentions(&shared, "没有的", "", "").is_empty());
    // 名单里没有的照它自己说的
    listed.machine = "mx".into();
    call(&shared.workspaces.get(), &mut listed);
    assert_eq!(listed.host, "PC-0001");
}

#[test]
fn 候选先列同一个项目的_再按最近动过_休眠的在后() {
    let info = |key: &str, at: u64, slept: bool| TermInfo {
        key: key.into(),
        work_at: Some(at),
        slept: slept.then(Default::default),
        ..TermInfo::default()
    };
    let second = fr_core::task::term_key("/r/app", 2);
    let mut all = [
        info("/r/web", 9, true),
        info("/r/web", 5, false),
        info("/r/app", 1, true),
        info("/r/api", 7, false),
        info(&second, 2, false),
    ];
    all.sort_by_key(|info| rank(info, "/r/app/"));
    let order: Vec<_> = all.iter().map(|info| info.work_at.unwrap()).collect();
    assert_eq!(order, [2, 1, 7, 5, 9]);
}

#[test]
fn 项目名和会话列表写得一样() {
    let store = Store {
        repos: vec!["C:\\src\\Ledger".into(), "C:/src/web".into()],
        names: [("C:/src/web".to_string(), "官网".to_string())].into(),
        ..Store::default()
    };
    let name = |key: &str, cwd: &str| {
        let info = TermInfo {
            key: key.into(),
            cwd: cwd.into(),
            ..TermInfo::default()
        };
        project(&store, &info, true)
    };
    assert_eq!(name("c:/src/ledger", "C:\\src\\Ledger\\docs"), "Ledger");
    assert_eq!(name("c:/src/web", "C:/src/web-fix"), "官网");
    assert_eq!(name("c:/tmp/Notes", "C:\\tmp\\Notes"), "Notes");
    assert_eq!(name("c:/tmp/notes", "C:\\tmp\\Notes"), "Notes");
    assert_eq!(name("c:/u/.kuai/sessions/20261230-0900", "C:/u"), "");
}

#[test]
fn 重启以后接着送_在等的回复还在() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    let file = dir.0.join("mail.json");
    *shared.mail.file.locked() = Some(file.clone());
    let letter = ask(&shared, "kept", at("mb", "bbbb-t001"));
    await_reply(&shared, letter.clone());
    dispatch(&shared, letter);
    let kept: Kept = crate::private::load(&file);
    assert_eq!((kept.out.len(), kept.awaits.len()), (1, 1));
    let waits = shared.mail.awaits("t1");
    assert!(waits[0].queued);
    assert!(shared.mail.busy("t1") && !shared.mail.busy("t2"));
    // 取走了：不算排着，还在等回复
    assert!(take_all(&shared, "kept"));
    assert!(!shared.mail.awaits("t1")[0].queued);
}

fn take_all(shared: &Shared, id: &str) -> bool {
    delivered(shared, id, "对方");
    shared.mail.awaits("t1")[0].name == "对方"
}

#[test]
fn 归档以后继续的_写给旧会话号的交给新的() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    shared.mail.moved("t1", "t5");
    shared.mail.moved("t2", "t6");
    shared.mail.moved("t5", "t9");
    let state = shared.mail.state.locked();
    assert_eq!(state.now("t1"), "t9");
    assert_eq!(
        (state.now("t2"), state.now("t3")),
        ("t6".into(), "t3".into())
    );
}

#[test]
fn 照编号找主机_自己的和来取过的() {
    let dir = TempDir::new();
    let shared = machine(&dir);
    let own = shared.workspaces.codes()[0].clone();
    let find = |code: &str| {
        find(
            &shared,
            &Find {
                code: code.into(),
                path: Vec::new(),
            },
        )
    };
    assert_eq!(find(&own).machine, shared.workspaces.machine());
    assert!(find("bbbb").machine.is_empty());
    pulled(&shared, "mb", "bbbb");
    assert_eq!(find("bbbb").machine, "mb");
}
