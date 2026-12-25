//! 随 Kuai 提供的 WSL 发行版（`plugins/builtin/wsl`）。`wsl.exe` 是替身。

use super::*;

#[test]
fn 随_kuai_提供的_wsl_reach_列出来_进得去() {
    let Some(mut home) = Home::shipped() else {
        return;
    };
    home.env.push(("FR_TEST_NO_BUILTIN".into(), String::new()));
    let out = stand_in_with_inside(&mut home, "wsl");
    // 旧版写的是 UTF-16
    let wide = |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
    std::fs::write(&out, wide("Ubuntu\r\nDebian\r\ndocker-desktop\r\n")).unwrap();
    std::fs::write(out.with_extension("--running.out"), wide("Debian\r\n")).unwrap();
    let ids = home.kuai(&["plugin", "hosts", "-q"]);
    assert_eq!(ids, "wsl-reach.distros.Ubuntu\nwsl-reach.distros.Debian");
    home.kuai(&["host", "add", "wsl", "--reach", "wsl-reach/wsl"]);
    let term = home.kuai(&["--host", "wsl", "session", "new", "-q"]);
    let args = std::fs::read_to_string(out.with_extension("exec")).unwrap();
    assert!(
        args.starts_with("--distribution\nUbuntu\n--exec\nsh\n-c\n"),
        "{args}"
    );
    home.kuai(&["--host", "wsl", "session", "close", &term, "--yes"]);
    home.kuai(&["host", "set", "wsl", "--with", "distro=Arch"]);
    let err = home.fails(&["host", "test", "wsl"]);
    assert!(err.contains("未找到发行版 Arch"), "{err}");

    // 一个发行版都没装：列成空的，不报错
    std::fs::write(&out, "").unwrap();
    let (ok, ids, err) = home.run(&["plugin", "hosts", "-q"]);
    assert!(ok && ids.is_empty(), "{ids}\n{err}");
}
