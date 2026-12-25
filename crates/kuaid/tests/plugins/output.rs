//! 命令行的输出。

use std::process::Stdio;
use std::time::Instant;

use super::*;

/// 读的那头走了（`kuai … | head`）：安静退出，持续输出的也不留在那里。
#[test]
fn 读输出的走了就安静退出() {
    let Some(home) = Home::new() else { return };
    home.kuai(&["daemon", "start"]);
    std::fs::write(home.dir.join("big.txt"), "一行\n".repeat(200_000)).unwrap();
    for args in [
        &["paths"][..],
        &["session", "list"],
        &["session", "list", "--json"],
        &["session", "list", "--watch", "--json"],
        &["fs", "read", "big.txt"],
    ] {
        let mut child = (home.command().args(args))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        drop(child.stdout.take());
        let from = Instant::now();
        while child.try_wait().unwrap().is_none() {
            if from.elapsed() > TIMEOUT {
                let _ = child.kill();
                panic!("{args:?} 没有退出");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let done = child.wait_with_output().unwrap();
        let said = String::from_utf8_lossy(&done.stderr);
        assert_eq!((done.status.code(), &*said), (Some(0), ""), "{args:?}");
    }
}
