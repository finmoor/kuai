//! 连本机 OpenCode 服务用的 HTTP/1.1（只连 127.0.0.1，不要 TLS，所以自己写，不加依赖）：一问一答的 JSON。

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde_json::Value;

/// 连上最多等多久（服务没在听时快点知道）
const CONNECT_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Http {
    pub port: u16,
    /// `Authorization` 头的值
    auth: String,
}

impl Http {
    pub fn new(port: u16, user: &str, password: &str) -> Http {
        let auth = fr_core::b64::encode(format!("{user}:{password}").as_bytes());
        Http {
            port,
            auth: format!("Basic {auth}"),
        }
    }

    /// 取一个地址的内容，照原样。
    pub fn bytes(&self, path: &str, wait: Duration) -> Option<Vec<u8>> {
        let (status, bytes) = self.ask("GET", path, None, wait).ok()?;
        (status < 400).then_some(bytes)
    }

    /// 发一个请求，读回 JSON（空的回答是 `null`）。状态码 400 以上时报错：状态码和回答里的说法。
    pub fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        wait: Duration,
    ) -> Result<Value, (u16, String)> {
        let (status, bytes) =
            (self.ask(method, path, body, wait)).map_err(|err| (0, err.to_string()))?;
        let value: Value = match bytes.iter().all(u8::is_ascii_whitespace) {
            true => Value::Null,
            false => serde_json::from_slice(&bytes).map_err(|err| (status, err.to_string()))?,
        };
        if status >= 400 {
            let message = (value["message"].as_str())
                .or_else(|| value["error"]["message"].as_str())
                .or_else(|| value["data"]["message"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string());
            return Err((status, message));
        }
        Ok(value)
    }

    /// 发一个请求，读回状态码和正文。
    fn ask(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        wait: Duration,
    ) -> std::io::Result<(u16, Vec<u8>)> {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_WAIT)?;
        stream.set_read_timeout(Some(wait))?;
        let body = match body {
            Some(body) => serde_json::to_vec(body).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {}\r\nAccept: application/json\r\nConnection: close\r\n",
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
        let mut reader = BufReader::new(stream);
        let (status, chunked, length) = read_head(&mut reader)?;
        let mut bytes = Vec::new();
        match (chunked, length) {
            (true, _) => read_chunks(&mut reader, &mut bytes)?,
            (false, Some(len)) => {
                bytes.resize(len, 0);
                reader.read_exact(&mut bytes)?;
            }
            (false, None) => {
                reader.read_to_end(&mut bytes)?;
            }
        }
        Ok((status, bytes))
    }
}

/// 状态码、是不是分块、正文多长。
fn read_head(reader: &mut impl BufRead) -> std::io::Result<(u16, bool, Option<usize>)> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "bad http response");
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let status = (line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(bad)?;
    let (mut chunked, mut length) = (false, None);
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line.trim_end().is_empty() {
            break;
        }
        let Some((name, value)) = line.trim_end().split_once(':') else {
            continue;
        };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse().ok(),
            "transfer-encoding" => chunked = value.trim().eq_ignore_ascii_case("chunked"),
            _ => {}
        }
    }
    Ok((status, chunked, length))
}

/// 分块传输的正文。
fn read_chunks(reader: &mut impl BufRead, out: &mut Vec<u8>) -> std::io::Result<()> {
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "bad chunk size");
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        // 上一块后面的空行
        if line.trim().is_empty() {
            continue;
        }
        let size = line.trim().split(';').next().unwrap_or_default();
        let size = usize::from_str_radix(size, 16).map_err(|_| bad())?;
        if size == 0 {
            return Ok(());
        }
        let from = out.len();
        out.resize(from + size, 0);
        reader.read_exact(&mut out[from..])?;
    }
}
