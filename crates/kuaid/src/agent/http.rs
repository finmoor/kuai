//! 连本机 OpenCode 服务用的 HTTP/1.1（只连 127.0.0.1，不要 TLS，所以自己写，不加依赖）：一问一答的
//! JSON 请求，和读事件流（SSE）。

use fr_core::i18n::tr;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

/// 一问一答最多等多久
const CALL_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub(crate) struct Http {
    pub port: u16,
    /// `Authorization` 头的值
    pub auth: String,
}

impl Http {
    pub fn new(port: u16, user: &str, password: &str) -> Http {
        Http {
            port,
            auth: format!(
                "Basic {}",
                fr_core::b64::encode(format!("{user}:{password}").as_bytes())
            ),
        }
    }

    fn connect(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        accept: &str,
    ) -> Result<BufReader<TcpStream>> {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port))
            .with_context(|| format!("127.0.0.1:{}", self.port))?;
        let body = match body {
            Some(body) => serde_json::to_vec(body)?,
            None => Vec::new(),
        };
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {}\r\nAccept: {accept}\r\nConnection: close\r\n",
            self.port, self.auth
        );
        if method != "GET" {
            head.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&body)?;
        stream.flush()?;
        Ok(BufReader::new(stream))
    }

    /// 发一个请求，读回 JSON（空的回答是 `null`）。状态码 400 以上时报错，带上回答里的说法。
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut reader = self.connect(method, path, body, "application/json")?;
        reader.get_ref().set_read_timeout(Some(CALL_WAIT))?;
        let head = read_head(&mut reader)?;
        let mut bytes = Vec::new();
        match (head.chunked, head.length) {
            (true, _) => {
                Chunked::new(reader).read_to_end(&mut bytes)?;
            }
            (false, Some(len)) => {
                bytes.resize(len, 0);
                reader.read_exact(&mut bytes)?;
            }
            (false, None) => {
                reader.read_to_end(&mut bytes)?;
            }
        }
        let value: Value = match bytes.iter().all(u8::is_ascii_whitespace) {
            true => Value::Null,
            false => serde_json::from_slice(&bytes).with_context(|| {
                String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).to_string()
            })?,
        };
        if head.status >= 400 {
            let message = value["message"]
                .as_str()
                .or_else(|| value["error"]["message"].as_str())
                .or_else(|| value["data"]["message"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string());
            bail!("HTTP {}: {message}", head.status);
        }
        Ok(value)
    }

    /// 读事件流：每个事件的 `data` 交给 `on_event`，返回 false 就停。连接断了返回。
    pub fn events(&self, path: &str, mut on_event: impl FnMut(&str) -> bool) -> Result<()> {
        let mut reader = self.connect("GET", path, None, "text/event-stream")?;
        let head = read_head(&mut reader)?;
        if head.status >= 400 {
            bail!("HTTP {}", head.status);
        }
        let lines: Box<dyn BufRead> = match head.chunked {
            true => Box::new(BufReader::new(Chunked::new(reader))),
            false => Box::new(reader),
        };
        let mut data = String::new();
        for line in lines.lines() {
            let line = line?;
            let line = line.trim_end_matches('\r');
            if line.is_empty() {
                if !data.is_empty() && !on_event(&data) {
                    return Ok(());
                }
                data.clear();
            } else if let Some(rest) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        Ok(())
    }
}

struct Head {
    status: u16,
    length: Option<usize>,
    chunked: bool,
}

fn read_head(reader: &mut impl BufRead) -> Result<Head> {
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .context(tr("HTTP 响应无效"))?;
    let mut head = Head {
        status,
        length: None,
        chunked: false,
    };
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim_end();
        if text.is_empty() {
            break;
        }
        let Some((name, value)) = text.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => head.length = value.parse().ok(),
            "transfer-encoding" => head.chunked = value.eq_ignore_ascii_case("chunked"),
            _ => {}
        }
    }
    Ok(head)
}

/// 分块传输的正文。
struct Chunked<R> {
    inner: R,
    left: usize,
    done: bool,
}

impl<R: BufRead> Chunked<R> {
    fn new(inner: R) -> Self {
        Chunked {
            inner,
            left: 0,
            done: false,
        }
    }
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.done || buf.is_empty() {
            return Ok(0);
        }
        if self.left == 0 {
            let mut line = String::new();
            if self.inner.read_line(&mut line)? == 0 {
                self.done = true;
                return Ok(0);
            }
            // 上一块后面的空行
            if line.trim().is_empty() {
                line.clear();
                if self.inner.read_line(&mut line)? == 0 {
                    self.done = true;
                    return Ok(0);
                }
            }
            let size = line.trim().split(';').next().unwrap_or("");
            self.left = usize::from_str_radix(size, 16).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size")
            })?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let want = buf.len().min(self.left);
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            self.done = true;
            return Ok(0);
        }
        self.left -= n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 分块的正文() {
        let raw = b"5\r\nhello\r\n7;x=1\r\n, world\r\n0\r\n\r\n";
        let mut out = String::new();
        Chunked::new(&raw[..]).read_to_string(&mut out).unwrap();
        assert_eq!(out, "hello, world");
    }

    #[test]
    fn 和本机服务一问一答_读事件流() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut auth = String::new();
                let mut length = 0;
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    if line.starts_with("Authorization:") {
                        auth = line.trim().to_string();
                    }
                    if let Some(n) = line.strip_prefix("Content-Length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                // 正文读完再回：没读的留在缓冲里时关掉连接，Windows 会发 RST
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let reply = match n {
                    0 => format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{{\"auth\":{}}}",
                        (auth == "Authorization: Basic dTpw") as u8
                    ),
                    1 => {
                        "HTTP/1.1 404 Not Found\r\nContent-Length: 18\r\n\r\n{\"message\":\"nope\"}"
                            .to_string()
                    }
                    _ => "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                          f\r\ndata: {\"a\":1}\n\n\r\n\
                          b\r\ndata: {\"b\":\r\n\
                          4\r\n2}\n\n\r\n0\r\n\r\n"
                        .to_string(),
                };
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        let http = Http::new(port, "u", "p");
        assert_eq!(http.call("GET", "/x", None).unwrap()["auth"], 1);
        let err = http
            .call("POST", "/y", Some(&serde_json::json!({})))
            .unwrap_err();
        assert!(format!("{err}").contains("nope"), "{err}");
        let mut got = Vec::new();
        http.events("/api/event", |data| {
            got.push(data.to_string());
            true
        })
        .unwrap();
        assert_eq!(got, [r#"{"a":1}"#, r#"{"b":2}"#]);
    }
}
