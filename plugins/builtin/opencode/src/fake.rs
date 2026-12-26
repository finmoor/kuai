//! 测试用的假服务：照登记的页面回，记下别的请求。

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::http::Http;

#[derive(Default)]
struct Shelf {
    /// 地址（不带 `?` 后面的）→ 回什么。没登记的 GET 回 404，别的方法回空
    pages: HashMap<String, Value>,
    /// 收到、不回答就断开的：`方法 地址`，一次一条
    lost: Vec<String>,
    /// 改动的请求：`方法 地址`、正文
    told: Vec<(String, Value)>,
    /// 问过的地址，带着 `?` 后面的
    asked: Vec<String>,
}

#[derive(Clone)]
pub struct Fake {
    pub http: Http,
    pub port: u16,
    shelf: Arc<Mutex<Shelf>>,
}

impl Fake {
    pub fn new() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let fake = Fake {
            http: Http::new(port, "opencode", "p"),
            port,
            shelf: Arc::default(),
        };
        fake.page("/api/info", json!({ "version": "2.5.1" }));
        let shelf = fake.shelf.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                serve(&shelf, stream.unwrap());
            }
        });
        fake
    }

    fn shelf(&self) -> MutexGuard<'_, Shelf> {
        self.shelf.lock().unwrap()
    }

    /// `path` 回 `value`。
    pub fn page(&self, path: &str, value: Value) {
        self.shelf().pages.insert(path.to_string(), value);
    }

    /// `path` 回 `{"data": value}`。会话的消息（`…/message`）写成旧的在前，照 `limit`、`cursor` 分页回。
    pub fn data(&self, path: &str, value: Value) {
        self.page(path, json!({ "data": value }));
    }

    /// 下一个 `what`（`方法 地址`）收到了不回答。
    pub fn lose(&self, what: &str) {
        self.shelf().lost.push(what.to_string());
    }

    /// 收到的改动，取走。
    pub fn told(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.shelf().told)
    }

    /// 问过几次 `path`。
    pub fn asked(&self, path: &str) -> Vec<String> {
        let shelf = self.shelf();
        let same = |one: &&String| one.split('?').next() == Some(path);
        shelf.asked.iter().filter(same).cloned().collect()
    }
}

fn serve(shelf: &Mutex<Shelf>, mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut line, mut len) = (String::new(), String::new(), 0);
    reader.read_line(&mut first).unwrap();
    while reader.read_line(&mut line).unwrap() > 2 {
        if let Some(rest) = line.to_lowercase().strip_prefix("content-length:") {
            len = rest.trim().parse().unwrap();
        }
        line.clear();
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let mut words = first.split(' ');
    let (method, whole) = (words.next().unwrap(), words.next().unwrap());
    let (path, query) = whole.split_once('?').unwrap_or((whole, ""));
    let what = format!("{method} {path}");
    let mut shelf = shelf.lock().unwrap();
    match method {
        "GET" => shelf.asked.push(whole.to_string()),
        _ => (shelf.told).push((
            what.clone(),
            serde_json::from_slice(&body).unwrap_or_default(),
        )),
    }
    if let Some(at) = shelf.lost.iter().position(|one| *one == what) {
        shelf.lost.remove(at);
        return;
    }
    let (status, value) = match shelf.pages.get(path) {
        Some(page) if path.ends_with("/message") => (200, paged(page, query)),
        Some(page) => (200, page.clone()),
        None if method == "GET" => (404, Value::Null),
        None => (200, Value::Null),
    };
    let body = value.to_string();
    let head = "Connection: close\r\nContent-Length: ";
    let _ = write!(
        stream,
        "HTTP/1.1 {status} x\r\n{head}{}\r\n\r\n{body}",
        body.len()
    );
}

/// 一页消息，新的在前；游标是跳过了几条。
fn paged(page: &Value, query: &str) -> Value {
    let get = |name: &str| {
        (query.split('&'))
            .find_map(|one| one.strip_prefix(name)?.strip_prefix('='))
            .map(|value| value.parse::<usize>().unwrap())
    };
    let (from, limit) = (get("cursor").unwrap_or(0), get("limit").unwrap());
    let all = page["data"].as_array().unwrap();
    let list: Vec<&Value> = all.iter().rev().skip(from).take(limit).collect();
    let next = (from + list.len() < all.len()).then(|| (from + limit).to_string());
    json!({ "data": list, "cursor": { "next": next } })
}
