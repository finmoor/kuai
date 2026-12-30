use super::*;

/// 签名的替身：谁的公钥签的就写着谁的。
fn verify(key: &str, text: &str, sig: &str) -> bool {
    sig == format!("{key}|{text}")
}

/// `by` 用自己的钥匙给 `machine` 签一份。
fn signed(by: &str, machine: &str, state: PassState, at: u64) -> Pass {
    forged(by, &key(by), machine, state, at)
}

/// 写着是 `by` 签的，实际用的是钥匙 `with`。
fn forged(by: &str, with: &str, machine: &str, state: PassState, at: u64) -> Pass {
    let mut pass = Pass {
        state,
        key: key(machine),
        login: format!("ssh-ed25519 {machine}"),
        heir: String::new(),
        at: Stamp { at, by: by.into() },
        sig: String::new(),
    };
    pass.sig = format!("{with}|{}", pass.text(machine));
    pass
}

fn key(machine: &str) -> String {
    format!("key-{machine}")
}

/// 一台主机：标识、字据、放行了谁。
struct Host {
    me: &'static str,
    passes: Passes,
    admitted: Admitted,
}

impl Host {
    /// 已经放行了 `trusted`（它们登录进来过）。
    fn new(me: &'static str, trusted: &[&str]) -> Host {
        let admit = |machine: &&str| {
            let one = Admit {
                key: key(machine),
                login: format!("ssh-ed25519 {machine}"),
                at: 1,
                since: 0,
            };
            (machine.to_string(), one)
        };
        Host {
            me,
            passes: Passes::default(),
            admitted: Admitted {
                hosts: trusted.iter().map(admit).collect(),
                out: BTreeMap::new(),
            },
        }
    }

    /// 收到几份字据。
    fn hear(&mut self, passes: &[(&str, Pass)]) -> Settled {
        let mut theirs = Passes::default();
        for (machine, pass) in passes {
            theirs.put(machine, pass.clone());
        }
        self.take(&theirs)
    }

    fn take(&mut self, theirs: &Passes) -> Settled {
        let own = (self.me, &self.admitted);
        self.passes.merge(theirs, own, 1_000_000, &verify);
        self.passes.settle(self.me, &mut self.admitted, &verify)
    }

    fn lets(&self) -> Vec<&str> {
        self.admitted.hosts.keys().map(String::as_str).collect()
    }

    fn state(&self, machine: &str) -> Option<PassState> {
        let pass = self.passes.standing(machine, self.me, &self.admitted);
        pass.map(|pass| pass.state)
    }
}

use PassState::{Login, None as Off, Removed};

#[test]
fn 放行了的主机引荐才算_没放行的签什么都不作数() {
    // 台式机登录过 b；b 是台式机添加的服务器
    let mut desk = Host::new("desk", &[]);
    let mut b = Host::new("b", &["desk"]);
    // 服务器说攻击者可以登录
    let bad = ("evil", signed("b", "evil", Login, 10));
    assert!(desk.hear(std::slice::from_ref(&bad)).is_empty());
    assert!(desk.lets().is_empty() && desk.state("evil").is_none());
    // 台式机说笔记本可以登录：b 放行，经谁转来的都一样
    let good = ("laptop", signed("desk", "laptop", Login, 10));
    let done = b.hear(&[good]);
    assert_eq!((done.admit, done.drop), (vec!["laptop".into()], vec![]));
    // 笔记本再引荐一台
    b.hear(&[("tower", signed("laptop", "tower", Login, 11))]);
    assert_eq!(b.lets(), ["desk", "laptop", "tower"]);
    // 撤掉笔记本，不影响它先前引荐的
    let done = b.hear(&[("laptop", signed("desk", "laptop", Off, 20))]);
    assert_eq!(done.drop, ["laptop"]);
    assert_eq!(b.lets(), ["desk", "tower"]);
    // 撤掉以后它补签一份日子写成以前的：不作数
    b.hear(&[("evil", signed("laptop", "evil", Login, 12))]);
    assert_eq!(b.lets(), ["desk", "tower"]);
}

#[test]
fn 冒充别人签的不收_也占不了真的那份的位置() {
    let mut b = Host::new("b", &["desk"]);
    // 写着是台式机签的，钥匙不是它的，时间写得很晚
    let fake = forged("desk", "key-evil", "evil", Login, 900);
    b.hear(&[("evil", fake)]);
    assert!(b.passes.is_empty() && b.lets() == ["desk"]);
    // 改了内容的
    let mut pass = signed("desk", "laptop", Login, 10);
    pass.login = "ssh-ed25519 evil".into();
    assert!(b.hear(&[("laptop", pass)]).is_empty());
    // 签的那台还没放行：先存着；放行了才验，假的这时丢掉，真的再传来就收
    let fake = forged("laptop", "key-evil", "tower", Login, 900);
    b.hear(&[("tower", fake)]);
    assert_eq!(b.lets(), ["desk"]);
    b.hear(&[("laptop", signed("desk", "laptop", Login, 10))]);
    assert_eq!(b.lets(), ["desk", "laptop"]);
    b.hear(&[("tower", signed("laptop", "tower", Login, 11))]);
    assert_eq!(b.lets(), ["desk", "laptop", "tower"]);
    // 写着是本机签的、时间在很久以后的，都不收
    b.hear(&[("evil", signed("b", "evil", Login, 30))]);
    b.hear(&[("evil", signed("desk", "evil", Login, 2_000_000))]);
    assert_eq!(b.lets(), ["desk", "laptop", "tower"]);
}

#[test]
fn 先到的引荐等签的那台放行了再算_先后不影响结果() {
    let all = [
        ("laptop", signed("desk", "laptop", Login, 10)),
        ("tower", signed("laptop", "tower", Login, 11)),
        ("tower", signed("desk", "tower", Off, 12)),
        ("nas", signed("laptop", "nas", Login, 13)),
        ("nas", signed("laptop", "nas", Removed, 14)),
    ];
    let mut whole = Host::new("b", &["desk"]);
    whole.hear(&all);
    let mut back = Host::new("b", &["desk"]);
    for one in all.iter().rev() {
        back.hear(std::slice::from_ref(one));
    }
    assert_eq!(whole.lets(), ["desk", "laptop"]);
    assert_eq!((back.lets(), &back.passes), (whole.lets(), &whole.passes));
    assert_eq!(whole.state("tower"), Some(Off));
    assert_eq!(whole.state("nas"), Some(Removed));
}

#[test]
fn 自己说自己退出算数_说自己可登录只是请求() {
    let mut desk = Host::new("desk", &["laptop"]);
    let ask = ("b", signed("b", "b", Login, 10));
    assert!(desk.hear(std::slice::from_ref(&ask)).is_empty());
    let asks = |host: &Host| host.passes.asks("b", host.me, &host.admitted);
    assert!(asks(&desk) && desk.state("b").is_none());
    // 台式机上的用户拒绝：不再问；再请求又问；允许了
    desk.passes.put("b", signed("desk", "b", Off, 11));
    assert!(!asks(&desk));
    desk.hear(&[("b", signed("b", "b", Login, 12))]);
    assert!(asks(&desk));
    desk.passes.put("b", signed("desk", "b", Login, 13));
    let done = desk.passes.settle("desk", &mut desk.admitted, &verify);
    assert_eq!(done.admit, ["b"]);
    assert!(!asks(&desk));
    // 笔记本自己退出
    let done = desk.hear(&[("laptop", signed("laptop", "laptop", Removed, 14))]);
    assert_eq!(done.drop, ["laptop"]);
    assert_eq!(desk.state("laptop"), Some(Removed));
}

#[test]
fn 两台互相撤_先撤的算数_旧的字据不会把撤掉的放回来() {
    let mut b = Host::new("b", &["desk", "laptop"]);
    let done = b.hear(&[
        ("desk", signed("laptop", "desk", Removed, 21)),
        ("laptop", signed("desk", "laptop", Removed, 20)),
    ]);
    assert_eq!(done.drop, ["laptop"]);
    // 撤掉以前别处签的，迟到了
    b.hear(&[("laptop", signed("desk", "laptop", Login, 15))]);
    assert_eq!(b.lets(), ["desk"]);
    // 重新放行：要更晚的
    b.hear(&[("laptop", signed("desk", "laptop", Login, 30))]);
    assert_eq!(b.lets(), ["desk", "laptop"]);
    assert_eq!(b.state("desk"), None);
    // 放回来以后签的照听
    b.hear(&[("tower", signed("laptop", "tower", Login, 31))]);
    assert_eq!(b.lets(), ["desk", "laptop", "tower"]);
    // 换了登录钥匙的，照新的写
    let mut fresh = signed("desk", "laptop", Login, 31);
    fresh.login = "ssh-ed25519 fresh".into();
    fresh.sig = format!("{}|{}", key("desk"), fresh.text("laptop"));
    assert_eq!(b.hear(&[("laptop", fresh)]).admit, ["laptop"]);
    // 再听一遍，没有要改的
    let same = b.passes.clone();
    assert!(b.take(&same).is_empty());
}
