use super::*;

/// SSH 主机公钥的内容（ed25519）。
pub const HOST_KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// 不经 ssh，`new` 拿着 `old` 的加入码（`typed`，生成的是 `code`）加入。`tamper` 改对方的回答。
pub fn meet(
    old: &Shared,
    new: &Shared,
    (code, typed): (&str, &str),
    tamper: impl FnOnce(&mut Welcome),
) -> Result<Server> {
    let secret = Secret {
        check: b64::encode(&derive(code, HOST_KEY)?.check),
        host_key: HOST_KEY.into(),
        ..Secret::default()
    };
    let check = derive(typed, HOST_KEY)?.check;
    let hello = hello(new, &check, HOST_KEY)?;
    let mut welcome = match admit(old, &secret, &hello).and_then(|()| {
        let_in::write_keys(old, Origin::default(), &|| false)?;
        answer(old, &secret, &hello)
    }) {
        Ok(welcome) => welcome,
        Err(err) => Welcome {
            error: format!("{err:#}"),
            ..Welcome::default()
        },
    };
    tamper(&mut welcome);
    let spot = Spot::of(&Target {
        host: "10.0.0.5".into(),
        user: "dev".into(),
        port: "22".into(),
    });
    let server = accept(new, &check, (HOST_KEY, &hello), welcome, &spot)?;
    let_in::write_keys(new, Origin::default(), &|| false)?;
    Ok(server)
}

#[test]
fn hmac_和标准的一样() {
    // RFC 4231 第一例：密钥不够长的补零
    let mut key = [0u8; 32];
    key[..20].fill(0x0b);
    let hex: String = (hmac(&key, "Hi There").iter())
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let right = "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7";
    assert_eq!(hex, right);
    let said = proof(&key, "Hi There");
    assert!(proves(&key, "Hi There", &said));
    for bad in ["", "AAAA", &said[..20], &proof(&key, "Hi there")] {
        assert!(!proves(&key, "Hi There", bad));
    }
}

#[test]
fn 短码算出的密钥_换了码_换了主机都不一样() {
    let public = |code: &str, host: &str| {
        let derived = derive(code, host).unwrap();
        (
            derived.key.public_key().to_openssh().unwrap(),
            derived.check,
        )
    };
    let one = public("K7QM4XPD9R2T", HOST_KEY);
    assert_eq!(one, public("K7QM4XPD9R2T", HOST_KEY));
    for other in [
        public("K7QM4XPD9R2U", HOST_KEY),
        public("K7QM4XPD9R2T", "AAAA"),
    ] {
        assert!(other.0 != one.0 && other.1 != one.1);
    }
    let codes: std::collections::BTreeSet<String> = (0..50).map(|_| new_code().unwrap()).collect();
    assert_eq!(codes.len(), 50);
    assert!(
        codes
            .iter()
            .all(|code| join::clean(code).as_ref() == Some(code))
    );
}

#[test]
fn 主机公钥的类型写在内容里() {
    assert_eq!(key_kind(HOST_KEY).as_deref(), Some("ssh-ed25519"));
    // 写进 known_hosts 的，带空格、换行的不要
    let bad = [&[0, 0, 0, 3][..], b"a\nb"].concat();
    for bad in ["", "AAAA", "////", &b64::encode(&bad)] {
        assert_eq!(key_kind(bad), None, "{bad}");
    }
}
