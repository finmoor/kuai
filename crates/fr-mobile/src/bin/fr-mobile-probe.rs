//! 技术验证用的命令行程序：代替手机，经 russh 直连或经跳板机连主机上的 kuaid，量耗时、试终端接回。
//!
//! ```text
//! fr-mobile-probe --key <私钥文件> --target <用户@地址:端口> --target-key <主机公钥文件>
//!                 [--jump <用户@地址:端口> --jump-key <跳板机公钥文件>] [--delay-ms <毫秒>]
//!                 hello | loop <次数> | term-demo
//! ```
//!
//! - 经跳板机时 `--target` 写跳板机看到的地址，比如 `<用户>@10.0.8.21:22`。
//! - `--delay-ms`：在本机起一个转发，往返多加这么多毫秒（模拟 4G），第一跳（跳板机，或直连的主机）走它。
//! - `hello`：连一次，打印各段耗时和 kuaid 的版本。
//! - `loop`：连这么多次（每次断开再连），打印每次的耗时和中位数。
//! - `term-demo`：开终端跑一个每秒加一的计数，断开，等 3 秒，重连接回，核对数字接着往上数。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use fr_channel::{Connection, TermItem};
use fr_core::protocol::TermOpen;
use fr_mobile::{Hop, Route, Timings, Via, connect, load_key, parse_public_key};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn main() {
    if let Err(err) = run() {
        eprintln!("失败：{err:#}");
        std::process::exit(1);
    }
}

struct Args {
    key: PathBuf,
    target: String,
    target_key: PathBuf,
    jump: Option<String>,
    jump_key: Option<PathBuf>,
    delay_ms: u64,
    command: Vec<String>,
}

fn parse_args() -> Result<Args> {
    let mut args = std::env::args().skip(1);
    let (mut key, mut target, mut target_key, mut jump, mut jump_key) =
        (None, None, None, None, None);
    let mut delay_ms = 0;
    let mut command = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || args.next().with_context(|| format!("{arg} 后面少了值"));
        match arg.as_str() {
            "--key" => key = Some(PathBuf::from(value()?)),
            "--target" => target = Some(value()?),
            "--target-key" => target_key = Some(PathBuf::from(value()?)),
            "--jump" => jump = Some(value()?),
            "--jump-key" => jump_key = Some(PathBuf::from(value()?)),
            "--delay-ms" => delay_ms = value()?.parse().context("--delay-ms 要一个数")?,
            _ => command.push(arg),
        }
    }
    Ok(Args {
        key: key.context("要 --key")?,
        target: target.context("要 --target")?,
        target_key: target_key.context("要 --target-key")?,
        jump,
        jump_key,
        delay_ms,
        command,
    })
}

/// `用户@地址:端口`（端口可省，默认 22）
fn hop(spec: &str, key_file: &PathBuf) -> Result<Hop> {
    let (user, rest) = spec
        .split_once('@')
        .with_context(|| format!("{spec}：要写成 用户@地址:端口"))?;
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().context("端口不对")?),
        None => (rest, 22),
    };
    let text = std::fs::read_to_string(key_file)
        .with_context(|| format!("读不了 {}", key_file.display()))?;
    Ok(Hop {
        host: host.to_string(),
        port,
        user: user.to_string(),
        host_key: parse_public_key(&text)?,
    })
}

fn run() -> Result<()> {
    let args = parse_args()?;
    let key =
        fr_mobile::keys::Keys::new(vec![fr_mobile::keys::Identity::File(load_key(&args.key)?)]);
    let mut route = Route {
        jump: match (&args.jump, &args.jump_key) {
            (Some(jump), Some(file)) => Some(hop(jump, file)?),
            (None, None) => None,
            _ => bail!("--jump 和 --jump-key 要一起给"),
        },
        target: hop(&args.target, &args.target_key)?,
    };
    // 第一跳走本机的延时转发
    let _proxy = match args.delay_ms {
        0 => None,
        ms => {
            let first = route.jump.as_mut().unwrap_or(&mut route.target);
            let port = start_delay_proxy(&first.host, first.port, Duration::from_millis(ms / 2))?;
            println!(
                "往返加 {ms} ms：{}:{} 改走 127.0.0.1:{port}",
                first.host, first.port
            );
            first.host = "127.0.0.1".into();
            first.port = port;
            Some(())
        }
    };
    match args.command.first().map(String::as_str) {
        Some("hello") | None => {
            let (connection, timings) = connect(&route, &key, via(&route))?;
            print_hello(&connection);
            print_timings(&timings);
        }
        Some("loop") => {
            let times: usize = args
                .command
                .get(1)
                .map(|n| n.parse())
                .transpose()?
                .unwrap_or(5);
            let mut totals = Vec::new();
            for i in 1..=times {
                let (connection, timings) = connect(&route, &key, via(&route))?;
                print!("第 {i} 次：");
                print_timings(&timings);
                totals.push(timings.total);
                drop(connection);
            }
            totals.sort();
            println!("中位数 {:?}", totals[totals.len() / 2]);
        }
        Some("term-demo") => term_demo(&route, &key)?,
        Some(other) => bail!("不认得的命令 {other}"),
    }
    Ok(())
}

fn print_hello(connection: &Connection) {
    let hello = &connection.hello;
    println!(
        "kuaid {}（{}，接口 v{}，{} {}，{}，常驻 {}）主目录 {}",
        hello.version,
        hello.build,
        hello.api,
        hello.os,
        hello.arch,
        hello.git,
        hello.daemon,
        hello.home
    );
}

fn print_timings(t: &Timings) {
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let mut parts = Vec::new();
    if let Some(jump) = t.jump_login {
        parts.push(format!("登录跳板机 {:.0} ms", ms(jump)));
    }
    if let Some(tunnel) = t.forward_open {
        parts.push(format!("开转发通道 {:.0} ms", ms(tunnel)));
    }
    parts.push(format!("登录主机 {:.0} ms", ms(t.target_login)));
    parts.push(format!("执行启动脚本 {:.0} ms", ms(t.exec)));
    parts.push(format!("kuaid 握手 {:.0} ms", ms(t.handshake)));
    println!("{}；合计 {:.0} ms", parts.join("，"), ms(t.total));
}

/// 终端流转进普通的通道，主线程按时限取。
fn pump(stream: fr_channel::TermStream) -> std::sync::mpsc::Receiver<Result<TermItem>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for item in futures::executor::block_on_stream(stream) {
            if tx.send(item).is_err() {
                break;
            }
        }
    });
    rx
}

/// 输出里出现过的最大的 `tick-<n>`
fn max_tick(text: &str) -> Option<u64> {
    text.match_indices("tick-")
        .filter_map(|(at, _)| {
            let digits: String = text[at + 5..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .max()
}

const DEMO_KEY: &str = "fr-mobile-spike";

fn demo_term(home: &str) -> TermOpen {
    TermOpen {
        key: DEMO_KEY.into(),
        cwd: home.into(),
        cols: 100,
        rows: 30,
        ..TermOpen::default()
    }
}

fn term_demo(route: &Route, key: &fr_mobile::keys::Keys) -> Result<()> {
    let (connection, timings) = connect(route, key, via(route))?;
    print_hello(&connection);
    print!("第一次连接：");
    print_timings(&timings);
    let home = connection.hello.home.clone();
    let rx = pump(connection.term_open(&demo_term(&home)));
    let term = match rx.recv_timeout(Duration::from_secs(10))?? {
        TermItem::Opened { term, created, .. } => {
            println!("终端 {term}（新开的：{created}）");
            term
        }
        other => bail!("终端的第一项不是编号：{}", describe(&other)),
    };
    connection.term_input(
        &term,
        b"i=0; while true; do i=$((i+1)); echo tick-$i; sleep 1; done\r".to_vec(),
    );
    let mut text = String::new();
    let until = Instant::now() + Duration::from_secs(4);
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        if let Ok(Ok(TermItem::Output(bytes))) = rx.recv_timeout(left) {
            text.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    let before = max_tick(&text).context("4 秒里没看到计数")?;
    println!("断开前数到 {before}");
    drop(rx);
    drop(connection);
    println!("已断开，等 3 秒");
    std::thread::sleep(Duration::from_secs(3));

    let again = Instant::now();
    let (connection, timings) = connect(route, key, via(route))?;
    print!("重连：");
    print_timings(&timings);
    let rx = pump(connection.term_open(&demo_term(&home)));
    match rx.recv_timeout(Duration::from_secs(10))?? {
        TermItem::Opened {
            term: id,
            created,
            restore,
        } => {
            println!(
                "接回终端 {id}（新开的：{created}，还原分 {} 段）",
                restore.len()
            );
            if created {
                bail!("没有接回原来的终端，开了个新的");
            }
        }
        other => bail!("终端的第一项不是编号：{}", describe(&other)),
    }
    let mut text = String::new();
    let mut first_output = None;
    let until = Instant::now() + Duration::from_secs(10);
    let mut after = None;
    while let Some(left) = until.checked_duration_since(Instant::now()) {
        if let Ok(Ok(TermItem::Output(bytes))) = rx.recv_timeout(left) {
            first_output.get_or_insert_with(|| again.elapsed());
            text.push_str(&String::from_utf8_lossy(&bytes));
            after = max_tick(&text);
            if after.is_some_and(|n| n >= before + 6) {
                break;
            }
        }
    }
    let after = after.context("接回以后没看到计数")?;
    println!(
        "从开始重连到画面还原 {:.0} ms；接回后看到数到 {after}（断开前 {before}，断开期间接着数了）",
        first_output.unwrap_or_default().as_secs_f64() * 1000.0
    );
    if after < before + 6 {
        bail!("计数没有接着往上走");
    }
    // 收拾：停掉计数、结束终端
    connection.term_input(&term, b"\x03".to_vec());
    futures::executor::block_on(connection.term_close(&term))?;
    println!("终端已结束");
    Ok(())
}

fn describe(item: &TermItem) -> String {
    match item {
        TermItem::Opened { term, .. } => format!("编号 {term}"),
        TermItem::Output(bytes) => format!("{} 字节输出", bytes.len()),
        TermItem::Marks(marks) => format!("{} 条消息刻度", marks.len()),
        TermItem::Ssh(_) => "SSH 会话的状态".into(),
        TermItem::Exited(code) => format!("程序结束（{code:?}）"),
        TermItem::Lagging => "落后了".into(),
    }
}

/// 在本机起一个 TCP 转发到 `host:port`，每个方向的数据晚 `one_way` 再送出。返回本机端口。
fn start_delay_proxy(host: &str, port: u16, one_way: Duration) -> Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let local = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let upstream = format!("{host}:{port}");
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("转发的运行时");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("转发的端口");
            while let Ok((inbound, _)) = listener.accept().await {
                let upstream = upstream.clone();
                tokio::spawn(async move {
                    let Ok(outbound) = tokio::net::TcpStream::connect(&upstream).await else {
                        return;
                    };
                    let _ = inbound.set_nodelay(true);
                    let _ = outbound.set_nodelay(true);
                    let (ri, wi) = inbound.into_split();
                    let (ro, wo) = outbound.into_split();
                    tokio::spawn(delayed(ri, wo, one_way));
                    tokio::spawn(delayed(ro, wi, one_way));
                });
            }
        });
    });
    Ok(local)
}

/// 从 `from` 读、晚 `delay` 写给 `to`，前后次序不变
async fn delayed(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    delay: Duration,
) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
    tokio::spawn(async move {
        while let Some((due, bytes)) = rx.recv().await {
            tokio::time::sleep_until(due).await;
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
        let _ = to.shutdown().await;
    });
    let mut buf = vec![0u8; 64 << 10];
    loop {
        match from.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let due = tokio::time::Instant::now() + delay;
                if tx.send((due, buf[..n].to_vec())).is_err() {
                    break;
                }
            }
        }
    }
}

/// 给了跳板机就经跳板机，否则直连（`FR_MOBILE_AUTO=1` 时自动选）。
fn via(route: &Route) -> Via {
    match (
        std::env::var_os("FR_MOBILE_AUTO").is_some(),
        route.jump.is_some(),
    ) {
        (true, _) => Via::Auto,
        (false, true) => Via::Jump,
        (false, false) => Via::Direct,
    }
}
