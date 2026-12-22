//! 网关用的 HTTP/1.1：读请求、写回应。只有网页要的那一点：GET 静态文件、几个 JSON 接口、升级
//! WebSocket。不支持分块的请求体、管线化；头和体都有上限。

use std::io::{self, BufRead, Read, Write};

/// 请求行加全部头最多这么长
const HEAD_LIMIT: usize = 16 << 10;
/// 请求体最多这么长（只有登录这类小 JSON）
const BODY_LIMIT: u64 = 64 << 10;

#[derive(Debug, Default)]
pub struct Request {
    pub method: String,
    /// 路径，不含 `?` 以后的，已解开 `%XX`
    pub path: String,
    /// 请求行里原样的路径，带 `?` 以后的
    pub target: String,
    /// 头，名字已转小写
    pub headers: Vec<(String, String)>,
    /// 请求体有多长
    pub length: u64,
    /// 请求体；转发给插件的不读进来（见 [`super::views`]）
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        (self.headers.iter())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    /// 头里逗号隔开的几项里有没有这一项（不分大小写），如 `Connection: keep-alive, Upgrade`。
    pub fn header_has(&self, name: &str, token: &str) -> bool {
        self.header(name).is_some_and(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
    }

    /// 名为 `name` 的 Cookie。
    pub fn cookie(&self, name: &str) -> Option<&str> {
        (self.headers.iter())
            .filter(|(key, _)| key == "cookie")
            .flat_map(|(_, value)| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    /// 回应完这个请求以后连接还留不留。
    pub fn keep_alive(&self) -> bool {
        !self.header_has("connection", "close")
    }
}

/// 读不了请求时回什么。
#[derive(Debug)]
pub enum Bad {
    /// 连接断了（或者还没发就关了）：不用回
    Gone,
    /// 回这个状态码再关
    Status(u16),
}

impl From<io::Error> for Bad {
    fn from(_: io::Error) -> Bad {
        Bad::Gone
    }
}

/// 读一个请求的头，体还没读（[`body`]）。对方没再发、关了连接是 `Bad::Gone`。
pub fn head(input: &mut impl BufRead) -> Result<Request, Bad> {
    let mut used = 0;
    let mut line = String::new();
    let mut next = |line: &mut String| -> Result<bool, Bad> {
        line.clear();
        let got = input
            .by_ref()
            .take((HEAD_LIMIT - used + 1) as u64)
            .read_line(line)?;
        used += got;
        if used > HEAD_LIMIT {
            return Err(Bad::Status(431));
        }
        if got == 0 || !line.ends_with('\n') {
            return Err(Bad::Gone);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']).len();
        line.truncate(trimmed);
        Ok(!line.is_empty())
    };
    // 请求行前面的空行不算（上一个请求后多发的换行）
    while !next(&mut line)? {}
    let mut parts = line.split(' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(Bad::Status(400));
    };
    if !version.starts_with("HTTP/1.") || !target.starts_with('/') {
        return Err(Bad::Status(400));
    }
    let path = target.split(['?', '#']).next().unwrap_or("/");
    let mut request = Request {
        method: method.to_string(),
        path: unescape(path).ok_or(Bad::Status(400))?,
        target: target.to_string(),
        ..Default::default()
    };
    while next(&mut line)? {
        let (name, value) = line.split_once(':').ok_or(Bad::Status(400))?;
        request
            .headers
            .push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
    }
    if request.header("transfer-encoding").is_some() {
        return Err(Bad::Status(501));
    }
    if let Some(length) = request.header("content-length") {
        request.length = length.parse().map_err(|_| Bad::Status(400))?;
    }
    Ok(request)
}

/// 把请求体读进来；太长的不收。
pub fn body(input: &mut impl BufRead, request: &mut Request) -> Result<(), Bad> {
    if request.length > BODY_LIMIT {
        return Err(Bad::Status(413));
    }
    request.body = vec![0; request.length as usize];
    Ok(input.read_exact(&mut request.body)?)
}

/// 解开路径里的 `%XX`。解出来不是 UTF-8、含 0 字节的不要。
pub fn unescape(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = path.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    if out.contains(&0) {
        return None;
    }
    String::from_utf8(out).ok()
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn json(status: u16, value: &serde_json::Value) -> Response {
        Response::new(status)
            .header("Content-Type", "application/json")
            .header("Cache-Control", "no-store")
            .body(value.to_string().into_bytes())
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Response {
        self.headers.push((name, value.into()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Response {
        self.body = body;
        self
    }

    /// 写出去。`head_only`：HEAD 请求，只写头。
    pub fn write(&self, out: &mut impl Write, keep_alive: bool, head_only: bool) -> io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (name, value) in &self.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        // 101 没有内容，也不能带长度
        if self.status != 101 {
            head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
            if !keep_alive {
                head.push_str("Connection: close\r\n");
            }
        }
        head.push_str("\r\n");
        out.write_all(head.as_bytes())?;
        if !head_only && self.status != 101 {
            out.write_all(&self.body)?;
        }
        out.flush()
    }
}

pub fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        426 => "Upgrade Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        _ => "Error",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Request, Bad> {
        let mut input = text.as_bytes();
        let mut request = head(&mut input)?;
        body(&mut input, &mut request)?;
        Ok(request)
    }

    #[test]
    fn 读请求行_头_体() {
        let request = parse(
            "POST /api/login?x=1 HTTP/1.1\r\nHost: localhost:5824\r\nCookie: a=1; kuai_ab=tok\r\n\
             Connection: keep-alive, Upgrade\r\nContent-Length: 4\r\n\r\nbodyEXTRA",
        )
        .unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/api/login");
        assert_eq!(request.target, "/api/login?x=1");
        assert_eq!(request.header("host"), Some("localhost:5824"));
        assert_eq!(request.cookie("kuai_ab"), Some("tok"));
        assert_eq!(request.cookie("kuai"), None);
        assert!(request.header_has("connection", "upgrade"));
        assert!(request.keep_alive());
        assert_eq!(request.body, b"body");
    }

    #[test]
    fn 路径解开转义() {
        assert_eq!(
            parse("GET /s/%E4%BD%A0 HTTP/1.1\r\n\r\n").unwrap().path,
            "/s/你"
        );
        assert!(matches!(
            parse("GET /a%00 HTTP/1.1\r\n\r\n"),
            Err(Bad::Status(400))
        ));
        assert!(matches!(
            parse("GET /a%zz HTTP/1.1\r\n\r\n"),
            Err(Bad::Status(400))
        ));
    }

    #[test]
    fn 太长的_分块的_不完整的不收() {
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(HEAD_LIMIT));
        assert!(matches!(parse(&long), Err(Bad::Status(431))));
        let big = format!(
            "POST / HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            BODY_LIMIT + 1
        );
        assert!(matches!(parse(&big), Err(Bad::Status(413))));
        let chunked = "POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n";
        assert!(matches!(parse(chunked), Err(Bad::Status(501))));
        assert!(matches!(parse(""), Err(Bad::Gone)));
        assert!(matches!(parse("GET / HTTP/1.1\r\nHost: x"), Err(Bad::Gone)));
        assert!(matches!(
            parse("GET http://x/ HTTP/1.1\r\n\r\n"),
            Err(Bad::Status(400))
        ));
    }

    #[test]
    fn 写回应() {
        let mut out = Vec::new();
        Response::json(401, &serde_json::json!({"left": 3}))
            .write(&mut out, false, false)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 401 Unauthorized\r\n"), "{text}");
        assert!(text.contains("Content-Length: 10\r\n"), "{text}");
        assert!(text.contains("Connection: close\r\n"), "{text}");
        assert!(text.ends_with("\r\n\r\n{\"left\":3}"), "{text}");
    }
}
