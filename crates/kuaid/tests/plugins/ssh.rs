//! 用替身的 ssh：转发断了自己重连，自己挑的端口被占走就换一个；连上再接入。

use super::*;

/// 装上替身的 ssh，加一台「跳板」。回它的那几个文件的路径（换扩展名）。
fn jump(home: &mut Home) -> PathBuf {
    let ssh = stand_in(home, "ssh");
    let exe = ssh.with_extension(std::env::consts::EXE_EXTENSION);
    let exe = exe.to_string_lossy().into_owned();
    home.env.push(("FR_TEST_SSH".into(), exe));
    home.kuai(&["ssh", "host", "add", "跳板", "ops@jump", "-q"]);
    ssh
}

/// 加一条转发，回它的编号。
fn forward(home: &Home, kind: &str, port: u16) -> String {
    let port = port.to_string();
    let add = ["ssh", "forward", "add", kind, "--via", "跳板", "--kind"];
    let rest = [kind, "--port", &port, "--target", "127.0.0.1:3000", "-q"];
    home.kuai(&[&add[..], &rest].concat())
}

fn spare_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[test]
fn 转发断线后接着重连_主机一时到不了的_那边的端口还占着的() {
    let Some(mut home) = Home::new() else { return };
    let ssh = jump(&mut home);
    let state = |id: &str| {
        let list = home.json(&["ssh", "forward", "list"]);
        let items = list["items"].as_array().unwrap().clone();
        let mine = items.into_iter().find(|item| item["id"] == id).unwrap();
        mine["state"].clone()
    };
    // 没开着的不写 `on`
    let is = |id: &str, on: bool| ((state(id)["on"] == true) == on).then_some(());
    let (drop, fails) = (ssh.with_extension("drop"), ssh.with_extension("fails"));
    for (kind, said) in [
        // 经别的跳板机到它的：那台还在，到不了它
        (
            "local",
            "channel 0: open failed: connect failed: No route to host\nstdio forwarding failed",
        ),
        // 断网后，那边还没发现上一条断了
        (
            "remote",
            "Error: remote port forwarding failed for listen port 3000",
        ),
    ] {
        let id = forward(&home, kind, spare_port());
        home.kuai(&["ssh", "forward", "start", &id]);
        home.wait("开着", || is(&id, true));
        std::fs::write(&fails, said).unwrap();
        std::fs::write(&drop, "").unwrap();
        home.wait("断开", || is(&id, false));
        home.wait("重连一次没成", || (!fails.exists()).then_some(()));
        home.wait_or("又连上", || is(&id, true), || state(&id).to_string());
        home.kuai(&["ssh", "forward", "stop", &id]);
    }

    // 点开时一次都没开成的：不重试，写着原因
    let id = forward(&home, "remote", spare_port());
    let held = "Error: remote port forwarding failed for listen port 3000";
    std::fs::write(&fails, format!("{held}\n\n{held}")).unwrap();
    home.kuai(&["ssh", "forward", "start", &id]);
    let reason = home.wait("原因", || {
        state(&id)["reason"].as_str().map(str::to_string)
    });
    assert_eq!(reason, held);
}

#[test]
fn 自己挑的端口被占走_换一个再试() {
    let Some(mut home) = Home::new() else { return };
    let ssh = jump(&mut home);
    let fails = ssh.with_extension("fails");
    let taken = "bind [127.0.0.1]:1: Address already in use\nCould not request local forwarding.";

    // 监听在客户端的转发，主机上的那一段
    let id = forward(&home, "local", spare_port());
    std::fs::write(&fails, [taken; 2].join("\n\n")).unwrap();
    let ask = json!({ "id": id }).to_string();
    let opened = Opened::new(&home, &["api", "ssh.forward.open", &ask]);
    let mut near = opened.next()["port"].as_u64().unwrap() as u16;
    let connects = |port: u16| TcpStream::connect(("127.0.0.1", port)).is_ok();
    assert!(!fails.exists() && connects(near));
    // 断了自己重连：还是那个端口，断开的时候被占走了就换一个
    for said in ["", taken] {
        if !said.is_empty() {
            std::fs::write(&fails, said).unwrap();
        }
        std::fs::write(ssh.with_extension("drop"), "").unwrap();
        let lost = opened.next();
        assert!(lost["lost"].is_string(), "{lost}");
        let now = opened.next()["port"].as_u64().unwrap() as u16;
        assert_eq!(now == near, said.is_empty());
        assert!(!fails.exists() && connects(now));
        near = now;
    }
    let listening = || connects(near);
    // 问的人走了就停
    std::mem::drop(opened);
    home.wait("停了", || (!listening()).then_some(()));

    // 没存过的临时开一条，到那台自己的端口（远程桌面用）；没有这台的说出来
    let host = &home.json(&["ssh", "host", "show", "跳板"])["id"];
    let ask = json!({ "id": "", "host": host, "port": 3389 }).to_string();
    let opened = Opened::new(&home, &["api", "ssh.forward.open", &ask]);
    let near = opened.next()["port"].as_u64().unwrap() as u16;
    assert!(connects(near));
    std::mem::drop(opened);
    home.wait("临时的也停了", || (!connects(near)).then_some(()));
    let ask = json!({ "id": "", "host": "没有这台", "port": 3389 }).to_string();
    home.fails(&["api", "ssh.forward.open", &ask]);

    // 插件的连接方式经跳板机
    let (port, _passwords) = telnet_device();
    let near = format!("switch.inner:2323=127.0.0.1:{port}\n");
    std::fs::write(ssh.with_extension("hosts"), near).unwrap();
    home.add("telnet");
    let mut add = vec!["ssh", "host", "add", "交换机", "--connect", "telnet/telnet"];
    add.extend(["--with", "host=switch.inner", "--with", "port=2323"]);
    add.extend(["--jump", "跳板", "-q"]);
    home.kuai(&add);
    std::fs::write(&fails, [taken; 2].join("\n\n")).unwrap();
    let tested = home.json(&["ssh", "host", "test", "交换机"]);
    assert_eq!(tested["message"], "车间交换机");
    assert!(!fails.exists());
    // 三次都不行的说出来
    std::fs::write(&fails, [taken; 3].join("\n\n")).unwrap();
    let err = home.fails(&["ssh", "host", "test", "交换机"]);
    assert!(err.contains("已被占用"), "{err}");

    // 它不经 SSH：主机、分组都不能拿它当跳板机
    let id = &home.json(&["ssh", "host", "show", "交换机"])["id"];
    for op in [
        json!({ "op": "put_host", "host": { "id": "h9", "name": "里面", "destination": "ops@in", "jump": id } }),
        json!({ "op": "put_group", "group": { "id": "g9", "name": "车间", "jump": id } }),
    ] {
        let ask = json!({ "ops": [&op] }).to_string();
        let err = home.fails(&["api", "state.apply", &ask]);
        assert!(err.contains("不能用作跳板机"), "{op}：{err}");
    }
}

#[test]
fn 连上再接入_先在原来的画面上问密码() {
    let Some(mut home) = Home::new() else { return };
    let ssh = jump(&mut home);
    std::fs::write(ssh.with_extension("password"), "jump-pw").unwrap();
    let exe = home.exe.to_string_lossy().into_owned();
    let connect = [&exe[..], "ssh", "connect", "跳板", "--attach"];
    let connect = || home.kuai(&[&["session", "new", "-q", "--"][..], &connect].concat());
    let screen = |term: &str| home.kuai(&["session", "capture", term, "--area", "screen"]);
    let term = connect();
    let shows = |term: &str, text: &str| {
        let seen = || screen(term).contains(text).then_some(());
        home.wait_or(text, seen, || screen(term));
    };
    let send = |text: &str| {
        home.kuai(&["session", "send", &term, text, "--enter", "--no-paste"]);
    };
    shows(&term, "password:");
    send("jump-pw");
    shows(&term, "inside$");
    send("hi");
    shows(&term, "ran hi");
    assert!(!screen(&term).contains("jump-pw"));
    home.kuai(&["session", "keys", &term, "Ctrl+]"]);
    shows(&term, "已断开与");

    // 登录不上的说原因，不停在空的画面上
    std::fs::write(ssh.with_extension("deny"), "").unwrap();
    let why = "连接失败：ops@jump: Permission denied (publickey).";
    shows(&connect(), why);
}

#[test]
fn 连上后认出系统_标志能手动改_换了地址重新认() {
    let Some(mut home) = Home::new() else { return };
    let ssh = jump(&mut home);
    let os = ssh.with_extension("os");
    let release = |name: &str| std::fs::write(&os, format!("PRETTY_NAME=\"{name}\"\n")).unwrap();
    let host = || home.json(&["ssh", "host", "show", "跳板"]);
    let is = |system: &str| (host()["system"] == system).then_some(());
    let connect = || drop(home.kuai(&["ssh", "connect", "跳板", "-q"]));
    release("Debian GNU/Linux 12 (bookworm)");
    assert!(host()["system"].is_null(), "没连过的不去问");
    connect();
    home.wait_or(
        "认出来",
        || is("Debian GNU/Linux 12 (bookworm)"),
        || host().to_string(),
    );

    // 手动选的另外记着，改名字、改备注都不动它
    let id = host()["id"].as_str().unwrap().to_string();
    let apply = |op: Value| home.kuai(&["api", "state.apply", &json!({ "ops": [op] }).to_string()]);
    apply(json!({ "op": "mark_host", "id": id, "mark": "windows" }));
    home.kuai(&["ssh", "host", "set", "跳板", "--note", "机柜"]);
    let now = host();
    assert_eq!(
        (&now["mark"], &now["note"]),
        (&json!("windows"), &json!("机柜"))
    );
    assert!(is("Debian GNU/Linux 12 (bookworm)").is_some());

    // 换了地址：不作数，下次连上再认
    home.kuai(&["ssh", "host", "set", "跳板", "--destination", "ops@other"]);
    assert!(host()["system"].is_null());
    release("Ubuntu 24.04.1 LTS");
    connect();
    home.wait_or("重新认", || is("Ubuntu 24.04.1 LTS"), || host().to_string());
}
