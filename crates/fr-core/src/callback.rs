//! 登录 MCP 服务时在本机收浏览器跳回来的那一下（[`crate::oauth`]）：开着浏览器的那台上听，电脑版、命令行、安卓自己
//! 听，网页的由它连着的 kuaid 听。只听 `127.0.0.1`，收到一次就关。

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::oauth::{self, PATH, PORT};

/// 隔多久看一眼有没有人来、要不要停
const LOOK: Duration = Duration::from_millis(100);
/// 一个请求最多等多久
const SLOW: Duration = Duration::from_secs(5);

/// 开着的一个。丢掉就不听了。
pub struct Listening {
    listener: TcpListener,
    port: u16,
    stop: Arc<AtomicBool>,
}

/// 让 [`Listening::wait`] 停下的把手。
#[derive(Clone)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// 开始听：先用登记过的端口，被占了用别的。
pub fn listen() -> std::io::Result<Listening> {
    let at = |port| TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    let listener = at(PORT).or_else(|_| at(0))?;
    listener.set_nonblocking(true)?;
    Ok(Listening {
        port: listener.local_addr()?.port(),
        listener,
        stop: Arc::default(),
    })
}

impl Listening {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn redirect(&self) -> String {
        oauth::redirect(self.port)
    }

    pub fn stopper(&self) -> Stop {
        Stop(self.stop.clone())
    }

    /// 等浏览器跳回来，回那个网址；等了 `limit` 还没有、叫停了的是 None。
    pub fn wait(self, limit: Duration) -> Option<String> {
        let until = Instant::now() + limit;
        while Instant::now() < until && !self.stop.load(Ordering::SeqCst) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Some(target) = answer(stream) {
                        return Some(format!("http://127.0.0.1:{}{target}", self.port));
                    }
                }
                Err(_) => std::thread::sleep(LOOK),
            }
        }
        None
    }
}

/// 答一个请求；是回调的回它的路径和查询串。
fn answer(stream: TcpStream) -> Option<String> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(SLOW)).ok()?;
    stream.set_write_timeout(Some(SLOW)).ok()?;
    let mut lines = BufReader::new((&stream).take(64 << 10));
    let mut first = String::new();
    lines.read_line(&mut first).ok()?;
    // 读完请求头再答：没读完就关，浏览器会当成连接断了
    let mut line = String::new();
    while lines.read_line(&mut line).ok()? > 0 && !line.trim().is_empty() {
        line.clear();
    }
    let target = (first.strip_prefix("GET ")).and_then(|rest| rest.split(' ').next());
    let found = target
        .filter(|target| target.split('?').next() == Some(PATH) && oauth::back(target).is_some());
    let (status, text) = match found.and_then(oauth::back) {
        Some(back) if back.error.is_some() => ("200 OK", tr("登录未完成，请返回 Kuai 查看。")),
        Some(_) => ("200 OK", tr("请返回 Kuai，可以关闭此页。")),
        None => ("404 Not Found", ""),
    };
    let page = page(text);
    let _ = write!(
        &stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
        page.len(),
    );
    found.map(str::to_string)
}

fn page(text: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=utf-8><meta name=viewport content=\"width=device-width\">\
         <meta name=color-scheme content=\"light dark\"><title>Kuai</title></head>\
         <body style=\"font:16px system-ui,sans-serif;display:grid;place-items:center;min-height:90vh;margin:0\">\
         <p>{text}</p></body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        write!(stream, "GET {target} HTTP/1.1\r\nHost: x\r\nA: b\r\n\r\n").unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).unwrap();
        said
    }

    #[test]
    fn 收到一次就关_别的请求不算() {
        let one = listen().unwrap();
        let port = one.port();
        assert_eq!(one.redirect(), format!("http://127.0.0.1:{port}/callback"));
        // 端口被占了换一个
        let other = listen().unwrap();
        assert_ne!(other.port(), port);
        let stop = other.stopper();
        let waiting = std::thread::spawn(move || other.wait(Duration::from_secs(20)));
        stop.stop();
        assert_eq!(waiting.join().unwrap(), None);

        let waiting = std::thread::spawn(move || one.wait(Duration::from_secs(20)));
        assert!(get(port, "/favicon.ico").starts_with("HTTP/1.1 404"));
        assert!(get(port, "/callback").starts_with("HTTP/1.1 404"));
        assert!(get(port, "/callback?code=a&state=b").starts_with("HTTP/1.1 200"));
        let url = format!("http://127.0.0.1:{port}/callback?code=a&state=b");
        assert_eq!(waiting.join().unwrap(), Some(url));
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port)).is_err());
    }
}
