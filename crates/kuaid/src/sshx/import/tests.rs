use std::collections::BTreeMap;

use fr_core::protocol::{ExportFormat, SshExportAsk};
use fr_core::ssh_import::{Batch, Candidate};
use fr_core::store::{Forward, ForwardKind, Group, Host, Key, Snippet, Store};

use super::*;
use crate::files::tests::TempDir;

fn files(list: &[(&str, &[u8])]) -> Files {
    Files(
        list.iter()
            .map(|(path, data)| (path.to_string(), data.to_vec()))
            .collect(),
    )
}

fn utf16(text: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

/// 名称、目标、分组（`/` 连起来）。
fn brief(batch: &Batch) -> Vec<(String, String, String)> {
    (batch.items.iter())
        .map(|item| {
            (
                item.name.clone(),
                item.destination.clone(),
                item.groups.join("/"),
            )
        })
        .collect()
}

fn row(name: &str, destination: &str, groups: &str) -> (String, String, String) {
    (name.into(), destination.into(), groups.into())
}

#[test]
fn 文字_认_bom_utf16_和_gbk() {
    assert_eq!(text(b"\xEF\xBB\xBFabc"), "abc");
    assert_eq!(text(&utf16("会话")), "会话");
    let bare: Vec<u8> = "Host=web"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert_eq!(text(&bare), "Host=web");
    let (gbk, _, _) = encoding_rs::GBK.encode("生产,web");
    assert_eq!(text(&gbk), "生产,web");
    assert_eq!(text("普通 UTF-8".as_bytes()), "普通 UTF-8");
}

#[test]
fn 路径展开() {
    assert_eq!(expand("~/.ssh/id"), home().join(".ssh/id"));
    assert_eq!(percent_decode("a%20b%2Fc%zz"), "a b/c%zz");
    assert_eq!(
        expand("file:///C:/k/id%20rsa"),
        PathBuf::from("C:/k/id rsa")
    );
    assert_eq!(stem("dir/sub/web.xsh"), "web");
    assert_eq!(folders("客户/甲/web.xsh"), ["客户", "甲"]);
}

#[test]
fn openssh_别名换成目标_跳板_转发() {
    let text = "\
Host bastion
  HostName 198.51.100.1
  User ops
Host web
  HostName 203.0.113.7
  Port 2222
  User deploy
  ProxyJump bastion
  LocalForward 5432 db.internal:5432
  DynamicForward 127.0.0.1:1080
Host two
  ProxyJump a,b
Host cmd
  ProxyCommand ssh -W %h:%p gw
Host github.com
  User git
Host direct
  ProxyJump root@192.0.2.5:2200
";
    let batch = openssh::parse(text);
    assert_eq!(
        brief(&batch),
        [
            row("bastion", "ops@198.51.100.1", ""),
            row("web", "ssh://deploy@203.0.113.7:2222", ""),
            row("two", "two", ""),
            row("cmd", "cmd", ""),
            row("github.com", "git@github.com", ""),
            row("direct", "direct", ""),
        ]
    );
    let web = &batch.items[1];
    assert_eq!(web.jump.as_deref(), Some("ops@198.51.100.1"));
    let forwards: Vec<(ForwardKind, u16, &str)> = (web.forwards.iter())
        .map(|forward| (forward.kind, forward.port, forward.target.as_str()))
        .collect();
    assert_eq!(
        forwards,
        [
            (ForwardKind::Local, 5432, "db.internal:5432"),
            (ForwardKind::Dynamic, 1080, "")
        ]
    );
    // 多级跳板、ProxyCommand：跳板没了；托管平台的默认不勾
    assert!(batch.items[2].jump_lost && batch.items[3].jump_lost);
    assert!(!batch.items[4].on && batch.items[1].on);
    assert_eq!(
        batch.items[5].jump.as_deref(),
        Some("ssh://root@192.0.2.5:2200")
    );
}

#[test]
fn xshell_的会话_文件夹即分组_密码解得出() {
    let (user, sid) = ("alice", "S-1-5-21-1000-2000-3000-1001");
    let session = |host: &str, protocol: &str, password: &str| {
        utf16(&format!(
            "[SessionInfo]\r\nVersion=7.1\r\n[CONNECTION]\r\nHost={host}\r\nPort=2222\r\n\
             Protocol={protocol}\r\n[CONNECTION:AUTHENTICATION]\r\nUserName=ops\r\n\
             Password={password}\r\nMethod=0\r\n"
        ))
    };
    let secret = xshell::encrypt("p@ss 中文", user, sid);
    let list = [
        (
            "客户/甲公司/a-prod-01.xsh",
            session("10.20.1.11", "SSH", &secret),
        ),
        ("vps.xsh", session("203.0.113.21", "SSH", "")),
        ("old.xsh", session("10.0.0.9", "TELNET", "")),
        ("readme.txt", b"x".to_vec()),
    ];
    let list: Vec<(&str, &[u8])> = list
        .iter()
        .map(|(path, data)| (*path, data.as_slice()))
        .collect();
    let batch = xshell::parse(&files(&list), user, sid);
    assert_eq!(
        brief(&batch),
        [
            row("a-prod-01", "ssh://ops@10.20.1.11:2222", "客户/甲公司"),
            row("vps", "ssh://ops@203.0.113.21:2222", ""),
        ]
    );
    assert_eq!(batch.skipped, 1);
    assert_eq!(batch.items[0].password.as_deref(), Some("p@ss 中文"));
    assert!(batch.items[0].has_password && batch.items[0].password_auth);
    // 别的用户、别的电脑上解不出
    assert_eq!(xshell::decrypt(&secret, "bob", sid), None);
    // 用户名 + SID（5.2～6）、5.1 以前的固定密钥
    let key = super::crypto::sha256(format!("{user}{sid}").as_bytes());
    let mut old = super::crypto::rc4(&key, b"v6");
    old.extend_from_slice(&super::crypto::sha256(b"v6"));
    assert_eq!(
        xshell::decrypt(&fr_core::b64::encode(&old), user, sid).as_deref(),
        Some("v6")
    );
    let legacy = super::crypto::rc4(&super::crypto::md5(b"!X@s#h$e%l^l&"), b"v4");
    assert_eq!(
        xshell::decrypt(&fr_core::b64::encode(&legacy), user, sid).as_deref(),
        Some("v4")
    );
}

#[test]
fn putty_导出的注册表文件() {
    let text = r#"Windows Registry Editor Version 5.00

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\Default%20Settings]
"HostName"=""

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\pi%20lab]
"HostName"="pi@192.168.1.42"
"PortNumber"=dword:00000016
"Protocol"="ssh"
"PublicKeyFile"="C:\\keys\\pi.ppk"
"PortForwardings"="L8080=localhost:80,4R9000=127.0.0.1:9000,D1080"
"AgentFwd"=dword:00000001

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\inner]
"HostName"="10.0.0.5"
"PortNumber"=dword:00000801
"UserName"="admin"
"Protocol"="ssh"
"ProxyMethod"=dword:00000006
"ProxyHost"="pi.example.com"
"ProxyPort"=dword:00000016
"ProxyUsername"="pi"

[HKEY_CURRENT_USER\Software\SimonTatham\PuTTY\Sessions\switch]
"HostName"="192.168.1.2"
"Protocol"="telnet"
"#;
    let sessions = reg_sessions(text, r"Software\SimonTatham\PuTTY\Sessions");
    let batch = putty::parse(sessions);
    assert_eq!(
        brief(&batch),
        [
            row("pi lab", "pi@192.168.1.42", ""),
            row("inner", "ssh://admin@10.0.0.5:2049", "")
        ]
    );
    assert_eq!(batch.skipped, 1);
    let pi = &batch.items[0];
    assert_eq!(
        pi.key.as_ref().map(|key| key.file.as_str()),
        Some(r"C:\keys\pi.ppk")
    );
    assert!(pi.forward_agent);
    let forwards: Vec<(ForwardKind, u16, &str)> = (pi.forwards.iter())
        .map(|forward| (forward.kind, forward.port, forward.target.as_str()))
        .collect();
    assert_eq!(
        forwards,
        [
            (ForwardKind::Local, 8080, "localhost:80"),
            (ForwardKind::Remote, 9000, "127.0.0.1:9000"),
            (ForwardKind::Dynamic, 1080, "")
        ]
    );
    assert_eq!(batch.items[1].jump.as_deref(), Some("pi@pi.example.com"));
}

#[test]
fn winscp_的_ini_文件夹_密码_主密码() {
    let password = winscp::encrypt("s3cret", "deploy", "10.10.1.11");
    let ini = format!(
        "[Configuration\\Security]\nUseMasterPassword=0\n\
         [Sessions\\Default%20Settings]\nHostName=\n\
         [Sessions\\%E7%94%9F%E4%BA%A7/web%2001]\nHostName=10.10.1.11\nUserName=deploy\nPassword={password}\nFSProtocol=2\n\
         [Sessions\\ftp]\nHostName=10.10.6.9\nFSProtocol=5\n\
         [Sessions\\nas]\nHostName=192.168.1.20\nPortNumber=2222\nUserName=admin\nTunnel=1\nTunnelHostName=gw.example.com\nTunnelUserName=ops\n"
    );
    let batch = winscp::read(Some(&files(&[("WinSCP.ini", ini.as_bytes())]))).unwrap();
    assert_eq!(
        brief(&batch),
        [
            row("web 01", "deploy@10.10.1.11", "生产"),
            row("nas", "ssh://admin@192.168.1.20:2222", ""),
        ]
    );
    assert_eq!(batch.items[0].password.as_deref(), Some("s3cret"));
    assert_eq!(batch.items[1].jump.as_deref(), Some("ops@gw.example.com"));
    assert_eq!(batch.skipped, 1);
    // 设了主密码的不解
    let master = ini.replace("UseMasterPassword=0", "UseMasterPassword=1");
    let batch = winscp::read(Some(&files(&[("WinSCP.ini", master.as_bytes())]))).unwrap();
    assert_eq!(batch.items[0].password, None);
}

#[test]
fn mobaxterm_的书签() {
    let text = "\
[Bookmarks]
SubRep=
ImgNum=42
router=#109#0%192.168.1.1%22%root%%-1%-1%%%22%%0%0%0%%%-1%0%0%0%%1080%%0%0%1#MobaFont%10%0#0# #-1
rdp=#91#4%10.0.0.3%3389%%-1%0%0#MobaFont#0# #-1
[Bookmarks_1]
SubRep=客户\\甲公司
ImgNum=41
a-prod (ops)=#109#0%10.20.1.11%2222%ops%%-1%-1%%%22%%0%0%0%_ProfileDir_\\.ssh\\id_rsa%%-1%0%0%0%%1080%%0%0%1#MobaFont#0# #-1
";
    let batch = moba::parse(&ini(text));
    assert_eq!(
        brief(&batch),
        [
            row("router", "root@192.168.1.1", ""),
            row("a-prod (ops)", "ssh://ops@10.20.1.11:2222", "客户/甲公司"),
        ]
    );
    assert_eq!(batch.skipped, 1);
    let key = batch.items[1].key.as_ref().unwrap();
    if cfg!(windows) {
        assert_eq!(PathBuf::from(&key.file), home().join(".ssh").join("id_rsa"));
    }
}

#[test]
fn securecrt_的会话_三种密码() {
    let session = |host: &str, protocol: &str, password: &str| {
        format!(
            "S:\"Protocol Name\"=SSH2\nS:\"Hostname\"={host}\nD:\"[SSH2] Port\"=000008ae\n\
             S:\"Username\"=root\n{password}\nS:\"Identity Filename V2\"=C:\\keys\\id_ed25519.pub::rawkey\n"
        )
        .replace("SSH2\n", &format!("{protocol}\n"))
    };
    let v2 = format!("S:\"Password V2\"={}", securecrt::encrypt_v2("v2 密码"));
    let list = [
        ("Default.ini", session("x", "SSH2", "")),
        ("__FolderData__.ini", String::new()),
        ("生产/web.ini", session("10.10.1.11", "SSH2", &v2)),
        ("生产/__FolderData__.ini", String::new()),
        ("serial.ini", session("COM1", "Serial", "")),
    ];
    let list: Vec<(&str, &[u8])> = list
        .iter()
        .map(|(path, text)| (*path, text.as_bytes()))
        .collect();
    let batch = securecrt::parse(&files(&list));
    assert_eq!(
        brief(&batch),
        [row("web", "ssh://root@10.10.1.11:2222", "生产")]
    );
    assert_eq!(batch.items[0].password.as_deref(), Some("v2 密码"));
    assert_eq!(
        batch.items[0].key.as_ref().map(|key| key.file.as_str()),
        Some(r"C:\keys\id_ed25519")
    );
    // 设了配置口令的、写坏的解不出
    assert_eq!(securecrt::decrypt_v2("02:00", ""), None);
    assert_eq!(
        securecrt::decrypt_v2(&securecrt::encrypt_v2("x"), "口令"),
        None
    );
}

#[test]
fn securecrt_旧写法的密码() {
    use aes::cipher::{BlockCipherEncrypt, KeyInit};
    // 照解法倒着造：明文 UTF-16LE 补到 8 的倍数，内层 Blowfish，前后各加 4 个字节，外层 Blowfish
    let encrypt = |key: &[u8], data: &[u8]| {
        let cipher = <blowfish::Blowfish>::new_from_slice(key).unwrap();
        let mut prev = [0u8; 8];
        let mut out = Vec::new();
        for chunk in data.chunks(8) {
            let mut block = blowfish::cipher::Block::<blowfish::Blowfish>::default();
            for at in 0..8 {
                block[at] = chunk[at] ^ prev[at];
            }
            cipher.encrypt_block(&mut block);
            prev.copy_from_slice(&block);
            out.extend_from_slice(&block);
        }
        out
    };
    let mut plain: Vec<u8> = "pw1".encode_utf16().flat_map(u16::to_le_bytes).collect();
    plain.resize(16, 0);
    let key1 = [
        0x24, 0xA6, 0x3D, 0xDE, 0x5B, 0xD3, 0xB3, 0x82, 0x9C, 0x7E, 0x06, 0xF4, 0x08, 0x16, 0xAA,
        0x07,
    ];
    let key2 = [
        0x5F, 0xB0, 0x45, 0xA2, 0x94, 0x17, 0xD9, 0x16, 0xC6, 0xC6, 0xA2, 0xFF, 0x06, 0x41, 0x82,
        0xB7,
    ];
    let mut inner = vec![1, 2, 3, 4];
    inner.extend(encrypt(&key2, &plain));
    inner.extend([5, 6, 7, 8]);
    let outer = encrypt(&key1, &inner);
    let text: String = outer.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        securecrt::decrypt_v1(&format!("u{text}")).as_deref(),
        Some("pw1")
    );
}

#[test]
fn 公开的样例对得上() {
    // SecureCRT：没设配置口令的 03:，7.3.3 以前的 u…
    let v2 = "03:7f59810d05b03f8e49b96e091dad49cb474c2e8435a5dbe53fc5d1e7aa228a8df8938cb01a7dd0c72cc361595ef5c2b675d8b2a64663776b95b065fec9b0fc36f168ffe3ae6fdedc3e1897389609536f";
    assert_eq!(securecrt::decrypt_v2(v2, "").as_deref(), Some("Hypersine"));
    let v1 = "uc71bd1c86f3b804e42432f53247c50d9287f410c7e59166969acab69daa6eaadbe15c0c54c0e076e945a6d82f9e13df2";
    assert_eq!(
        securecrt::decrypt_v1(v1).as_deref(),
        Some("DoubleLabyrinth")
    );
    // Xshell：5.0、5.1（SID）、5.3（用户名 + SID）
    let sid = "S-1-5-21-917267712-1342860078-1792151419-512";
    let plain = Some("This is a test");
    assert_eq!(
        xshell::decrypt("/6KaTrKwm0cmhr0yAWQ=", "", "").as_deref(),
        plain
    );
    let v51 = "hIMxIyQ3HbJsVIdbbunHvh7ZAvuN1NSJl8ZFL11+UJ+82+KAixa89O3OTAfRTg==";
    assert_eq!(xshell::decrypt(v51, "Administrator", sid).as_deref(), plain);
    let v53 = "zv21O1x43qRs3c5NckDHvh7ZAvuN1NSJl8ZFL11+UJ+82+KAixa89O3OTAfRTg==";
    assert_eq!(xshell::decrypt(v53, "Administrator", sid).as_deref(), plain);
}

#[test]
fn finalshell_的连接_文件夹_密码() {
    let password = finalshell::encrypt("fs-密码", [3, 1, 2, 3, 4, 9, 6, 7]);
    let conn = |name: &str, host: &str, parent: &str, kind: u32, password: &str| {
        serde_json::json!({
            "id": name, "name": name, "host": host, "port": 22, "user_name": "ops",
            "password": password, "parent_id": parent, "conection_type": kind
        })
        .to_string()
    };
    let list = [
        (
            "a_connect_config.json",
            conn("c-gw", "10.40.0.1", "f2", 100, &password),
        ),
        (
            "b_connect_config.json",
            conn("vps", "198.51.100.99", "", 100, ""),
        ),
        (
            "c_connect_config.json",
            conn("desk", "10.0.0.8", "", 110, ""),
        ),
        ("f1.json", r#"{"id": "f1", "name": "客户"}"#.to_string()),
        (
            "f2.json",
            r#"{"id": "f2", "name": "丙公司", "parent_id": "f1"}"#.to_string(),
        ),
    ];
    let list: Vec<(&str, &[u8])> = list
        .iter()
        .map(|(path, text)| (*path, text.as_bytes()))
        .collect();
    let batch = finalshell::parse(&files(&list));
    assert_eq!(
        brief(&batch),
        [
            row("c-gw", "ops@10.40.0.1", "客户/丙公司"),
            row("vps", "ops@198.51.100.99", "")
        ]
    );
    assert_eq!(batch.items[0].password.as_deref(), Some("fs-密码"));
    assert_eq!(batch.skipped, 1);
    assert_eq!(finalshell::decrypt("not base64!"), None);
}

#[test]
fn windterm_和_tabby() {
    let sessions = r#"[
      {"session.label": "web", "session.target": "deploy@10.10.1.11", "session.port": 2222,
       "session.protocol": "SSH", "session.group": "客户>甲", "ssh.identityFilePath": "~/.ssh/id_ed25519"},
      {"session.label": "local", "session.target": "cmd.exe", "session.protocol": "Shell"}
    ]"#;
    let batch = windterm::parse(sessions);
    assert_eq!(
        brief(&batch),
        [row("web", "ssh://deploy@10.10.1.11:2222", "客户/甲")]
    );
    assert!(batch.items[0].key.is_some());
    let config = "\
profiles:
  - type: ssh
    name: bastion
    id: ssh:custom:bastion:1
    options:
      host: 198.51.100.1
      user: ops
  - type: ssh
    name: db
    group: g1
    options:
      host: 10.0.0.5
      port: 2222
      user: dba
      auth: password
      jumpHost: ssh:custom:bastion:1
      agentForward: true
      forwardedPorts:
        - type: Local
          host: 127.0.0.1
          port: 5432
          targetAddress: 127.0.0.1
          targetPort: 5432
  - type: local
    name: shell
groups:
  - id: g1
    name: 生产
";
    let batch = tabby::parse(config);
    assert_eq!(
        brief(&batch),
        [
            row("bastion", "ops@198.51.100.1", ""),
            row("db", "ssh://dba@10.0.0.5:2222", "生产")
        ]
    );
    let db = &batch.items[1];
    assert!(db.password_auth && db.forward_agent);
    assert_eq!(db.jump.as_deref(), Some("ops@198.51.100.1"));
    assert_eq!(db.forwards[0].target, "127.0.0.1:5432");
}

#[test]
fn csv_按表头认列() {
    let text = "名称,主机地址,端口,用户名,分组\r\nweb,10.10.1.11,22,deploy,生产/web\r\n\"a, b\",10.0.0.2,2222,,\r\n坏的,,22,x,\r\n";
    let batch = csv::parse(text).unwrap();
    assert_eq!(
        brief(&batch),
        [
            row("web", "deploy@10.10.1.11", "生产/web"),
            row("a, b", "ssh://10.0.0.2:2222", "")
        ]
    );
    assert_eq!(batch.skipped, 1);
    // 英文表头、顺序不同
    let batch = csv::parse("User,Address,Name\nroot,192.0.2.1,box\n").unwrap();
    assert_eq!(brief(&batch), [row("box", "root@192.0.2.1", "")]);
    // 没有表头的按顺序
    let batch = csv::parse("box,192.0.2.1,2200,root,实验室\n").unwrap();
    assert_eq!(
        brief(&batch),
        [row("box", "ssh://root@192.0.2.1:2200", "实验室")]
    );
    assert!(csv::parse("").is_err());
    assert_eq!(csv::cell("a,\"b\""), "\"a,\"\"b\"\"\"");
}

fn sample_store() -> Store {
    let mut store = Store {
        groups: vec![
            Group {
                id: "g1".into(),
                name: "客户".into(),
                color: Some("#ff0000".into()),
                ..Group::default()
            },
            Group {
                id: "g2".into(),
                name: "甲".into(),
                parent: Some("g1".into()),
                user: Some("ops".into()),
                key: Some("k1".into()),
                ..Group::default()
            },
        ],
        ..Default::default()
    };
    store.hosts = vec![
        Host {
            id: "h1".into(),
            name: "bastion".into(),
            destination: "root@198.51.100.1".into(),
            ..Host::default()
        },
        Host {
            id: "h2".into(),
            name: "web 01".into(),
            destination: "ssh://10.0.0.2:2222".into(),
            group: Some("g2".into()),
            jump: Some("h1".into()),
            run: Some("c1".into()),
            password_auth: true,
            ..Host::default()
        },
        Host {
            id: "h3".into(),
            name: "other".into(),
            destination: "192.0.2.9".into(),
            ..Host::default()
        },
    ];
    store.keys = vec![Key {
        id: "k1".into(),
        name: "work".into(),
        fingerprint: "SHA256:k1".into(),
        ..Key::default()
    }];
    store.snippets = vec![Snippet {
        id: "c1".into(),
        name: "状态".into(),
        command: "uptime".into(),
    }];
    store.forwards = vec![Forward {
        id: "f1".into(),
        name: "db".into(),
        host: "h2".into(),
        kind: ForwardKind::Local,
        port: 5432,
        target: "127.0.0.1:5432".into(),
        on: true,
        ..Forward::default()
    }];
    store
}

#[test]
fn kuai_文件_加密_读回() {
    let store = sample_store();
    let ask = SshExportAsk {
        format: ExportFormat::Kuai,
        hosts: vec!["h2".into()],
        groups: true,
        snippets: true,
        forwards: true,
        passwords: true,
        keys: true,
        passphrase: "口令 pass".into(),
    };
    // 密文是 base64，短的字母数字会碰巧撞上：带一个 base64 里没有的字
    let passwords = BTreeMap::from([
        ("h2".to_string(), "pw-2".to_string()),
        ("h3".to_string(), "x".to_string()),
    ]);
    let content = export::content_for_test(&ask, &store, &passwords, |id| {
        (id == "k1").then(|| "PRIVATE".to_string())
    });
    // 跳板机一并导出；没选的主机的密码不带
    let ids: Vec<&str> = content.hosts.iter().map(|host| host.id.as_str()).collect();
    assert_eq!(ids, ["h1", "h2"]);
    assert_eq!(
        content
            .passwords
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["h2"]
    );
    assert_eq!(content.groups.len(), 2);
    assert_eq!(content.keys[0].private, "PRIVATE");
    assert!(!content.forwards[0].on);
    let sealed = kuai::seal_fast(&content, Some("口令 pass")).unwrap();
    assert!(!sealed.contains("pw-2") && !sealed.contains("PRIVATE"));
    assert!(kuai::unseal(&sealed, "").is_err());
    let wrong = kuai::unseal(&sealed, "错的").unwrap_err();
    assert_eq!(format!("{wrong:#}"), "口令不正确");
    let batch = kuai::open(&sealed, "口令 pass").unwrap();
    assert_eq!(
        brief(&batch),
        [
            row("bastion", "root@198.51.100.1", ""),
            row("web 01", "ssh://10.0.0.2:2222", "客户/甲")
        ]
    );
    let web = &batch.items[1];
    assert_eq!(web.password.as_deref(), Some("pw-2"));
    assert_eq!(web.jump.as_deref(), Some("root@198.51.100.1"));
    assert_eq!(
        web.run.as_ref().map(|run| run.command.as_str()),
        Some("uptime")
    );
    assert_eq!(web.forwards[0].port, 5432);
    let jia = batch
        .groups
        .iter()
        .find(|group| group.path == ["客户", "甲"])
        .unwrap();
    assert_eq!(jia.user.as_deref(), Some("ops"));
    assert_eq!(
        jia.key.as_ref().and_then(|key| key.private.as_deref()),
        Some("PRIVATE")
    );
    // 不带密码、私钥的不加密
    let plain = kuai::seal_fast(&content, None).unwrap();
    assert!(kuai::open(&plain, "").is_ok());
    assert!(kuai::open("{}", "").is_err());
}

#[test]
fn 导出_openssh_配置和_csv() {
    let store = sample_store();
    let ask = |format| SshExportAsk {
        format,
        hosts: vec!["h2".into(), "h3".into()],
        groups: true,
        forwards: true,
        ..SshExportAsk::default()
    };
    let done = export::export(
        &ask(ExportFormat::Openssh),
        &store,
        &BTreeMap::new(),
        |_| None,
    )
    .unwrap();
    let text = String::from_utf8(fr_core::b64::decode(&done.data).unwrap()).unwrap();
    assert!(done.name.starts_with("kuai-ssh-") && done.name.ends_with(".config"));
    assert_eq!(
        text,
        "Host bastion\n  HostName 198.51.100.1\n  User root\n\n\
         Host web-01\n  HostName 10.0.0.2\n  User ops\n  Port 2222\n  ProxyJump bastion\n  LocalForward 5432 127.0.0.1:5432\n\n\
         Host other\n  HostName 192.0.2.9\n\n"
    );
    let done = export::export(&ask(ExportFormat::Csv), &store, &BTreeMap::new(), |_| None).unwrap();
    let text = String::from_utf8(fr_core::b64::decode(&done.data).unwrap()).unwrap();
    assert_eq!(
        text,
        "\u{feff}名称,主机地址,端口,用户名,分组\r\nbastion,198.51.100.1,22,root,\r\nweb 01,10.0.0.2,2222,ops,客户/甲\r\nother,192.0.2.9,22,,\r\n"
    );
    // 读回来一样
    let batch = csv::parse(&text).unwrap();
    assert_eq!(batch.items[1].groups, ["客户", "甲"]);
    // 带密码的 Kuai 文件得有口令；什么都没选的不导
    let mut kuai = ask(ExportFormat::Kuai);
    kuai.passwords = true;
    assert!(export::export(&kuai, &store, &BTreeMap::new(), |_| None).is_err());
    let none = SshExportAsk::default();
    assert!(export::export(&none, &store, &BTreeMap::new(), |_| None).is_err());
}

/// SSH 线上格式：4 字节长度加内容。
struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn string(&mut self) -> Vec<u8> {
        let len = u32::from_be_bytes(self.0[..4].try_into().unwrap()) as usize;
        let out = self.0[4..4 + len].to_vec();
        self.0 = &self.0[4 + len..];
        out
    }
}

/// 测试用：OpenSSH 格式的私钥倒成 `.ppk`（没设口令的）。
fn to_ppk(private: &str) -> String {
    let body: String = private
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .collect();
    let data = fr_core::b64::decode(&body).unwrap();
    let mut outer = Cursor(&data[b"openssh-key-v1\0".len()..]);
    let (_, _, _) = (outer.string(), outer.string(), outer.string());
    outer.0 = &outer.0[4..];
    let public = outer.string();
    let section = outer.string();
    let mut inner = Cursor(&section[8..]);
    let kind = String::from_utf8(inner.string()).unwrap();
    let mut blob = Vec::new();
    let mut put = |part: &[u8]| {
        blob.extend_from_slice(&(part.len() as u32).to_be_bytes());
        blob.extend_from_slice(part);
    };
    match kind.as_str() {
        "ssh-ed25519" => {
            let _point = inner.string();
            let pair = inner.string();
            put(&pair[..32]);
        }
        _ => {
            let (_n, _e) = (inner.string(), inner.string());
            let (d, iqmp, p, q) = (
                inner.string(),
                inner.string(),
                inner.string(),
                inner.string(),
            );
            for part in [d, p, q, iqmp] {
                put(&part);
            }
        }
    }
    let lines = |data: &[u8]| {
        let text = fr_core::b64::encode(data);
        let chunks: Vec<String> = (text.as_bytes().chunks(64))
            .map(|chunk| String::from_utf8(chunk.to_vec()).unwrap())
            .collect();
        (chunks.len(), chunks.join("\n"))
    };
    let (pub_n, pub_text) = lines(&public);
    let (priv_n, priv_text) = lines(&blob);
    format!(
        "PuTTY-User-Key-File-3: {kind}\nEncryption: none\nComment: test\nPublic-Lines: {pub_n}\n{pub_text}\nPrivate-Lines: {priv_n}\n{priv_text}\nPrivate-MAC: 00\n"
    )
}

#[test]
fn ppk_转成_openssh_的格式_ssh_keygen_认得() {
    let dir = TempDir::new();
    std::fs::create_dir_all(&dir.0).unwrap();
    for kind in ["ed25519", "rsa"] {
        let name = format!("id_{kind}");
        crate::sshx::keys::generate(&dir.0, &name, kind, "").unwrap();
        let private = std::fs::read_to_string(dir.0.join(&name)).unwrap();
        let public = std::fs::read_to_string(dir.0.join(format!("{name}.pub"))).unwrap();
        let ppk = to_ppk(&private);
        assert!(ppk::is_ppk(&ppk));
        let converted = ppk::to_openssh(&ppk).unwrap();
        // 转出来的私钥认出的公钥和原来的一样
        let key = crate::sshx::vault::describe(&dir.0, converted.as_bytes(), "").unwrap();
        let original = public
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            key.public
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" "),
            original
        );
    }
    // 设了口令的转不了
    assert_eq!(
        ppk::to_openssh("PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: aes256-cbc\n"),
        None
    );
}

#[test]
fn 读私钥文件_认出指纹_同一把只读一次() {
    let dir = TempDir::new();
    std::fs::create_dir_all(&dir.0).unwrap();
    crate::sshx::vault::set_test_dir(Some(dir.0.join("vault")));
    crate::sshx::keys::generate(&dir.0, "id_ed25519", "ed25519", "").unwrap();
    let file = dir.0.join("id_ed25519").to_string_lossy().into_owned();
    let item = |name: &str, key: Option<&str>| Candidate {
        name: name.into(),
        destination: format!("root@{name}"),
        key: key.and_then(key_file),
        ..Candidate::default()
    };
    let mut batch = Batch {
        items: vec![
            item("a", Some(&file)),
            item("b", Some(&file)),
            item("c", Some("/no/such/key")),
        ],
        ..Batch::default()
    };
    resolve_keys(&mut batch);
    crate::sshx::vault::set_test_dir(None);
    let a = batch.items[0].key.as_ref().unwrap();
    assert!(a.fingerprint.starts_with("SHA256:") && a.private.is_some());
    assert_eq!(
        (a.name.as_str(), a.kind.as_str()),
        ("id_ed25519", "ED25519")
    );
    assert_eq!(batch.items[1].key, batch.items[0].key);
    assert_eq!(batch.items[2].key, None);
}
