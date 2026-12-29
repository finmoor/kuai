//! 在看不见的窗口里开真的网页，数本机端口上来了哪些请求。要装了 WebView2 才能跑，平时跳过：
//! `cargo test -p fr-webview -- --ignored`。

use std::future::Future;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use gpui_kit::rgba;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use super::*;
use crate::policy::Origin;

/// 本机的一个小网页服务：每个地址都回 `page`，记下要过哪些地址。
struct Site {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Site {
    fn new(page: impl Into<String>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let (page, seen) = (page.into(), asked.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (page, seen) = (page.clone(), seen.clone());
                std::thread::spawn(move || {
                    let mut lines = BufReader::new(&stream).lines().map_while(|line| line.ok());
                    let Some(first) = lines.next() else { return };
                    lines.find(String::is_empty);
                    let path = first.split(' ').nth(1).unwrap_or_default();
                    seen.lock().unwrap().push(path.to_string());
                    let _ = write!(
                        &stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len(),
                    );
                });
            }
        });
        Self { port, asked }
    }

    fn count(&self, path: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|asked| *asked == path).count()
    }
}

/// 看不见的主窗口，里面开着一个网页。
struct Browser {
    window: HWND,
    page: Option<Page>,
    events: Rc<RefCell<Vec<Event>>>,
}

impl Browser {
    fn open(name: &str) -> Self {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                800,
                600,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let events = Rc::new(RefCell::new(Vec::new()));
        let heard = events.clone();
        let setup = Setup {
            data: data_dir(),
            language: "zh-CN".into(),
            space: name.into(),
            keys: Default::default(),
            ground: rgba(0xffffffff),
        };
        let report = Rc::new(move |event| heard.borrow_mut().push(event));
        let page = block_on(Page::open_in(window, setup, report)).expect("网页没打开");
        Self {
            window,
            page: Some(page),
            events,
        }
    }

    fn page(&self) -> &Page {
        self.page.as_ref().unwrap()
    }

    fn heard(&self, wanted: impl Fn(&Event) -> bool) -> bool {
        self.events.borrow().iter().any(wanted)
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.page = None;
        // 等浏览器的进程退掉，数据目录才删得了
        let mut gone = false;
        wait_until(|| {
            gone = std::fs::remove_dir_all(data_dir()).is_ok() || !data_dir().exists();
            gone
        });
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

fn data_dir() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("kuai-webview-test-{}", std::process::id()))
}

/// 收发一轮窗口消息：WebView2 的回调都从这里来。
fn pump() {
    let mut message = MSG::default();
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    std::thread::sleep(Duration::from_millis(5));
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut done = None;
    wait_until(|| {
        let polled = future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        if let Poll::Ready(value) = polled {
            done = Some(value);
        }
        done.is_some()
    });
    done.expect("等太久了")
}

/// 等到 `done`，最多半分钟。
fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(30) {
        if done() {
            return true;
        }
        pump();
    }
    false
}

fn wait_for(time: Duration) {
    let start = Instant::now();
    wait_until(|| start.elapsed() >= time);
}

#[test]
#[ignore = "开真的 WebView2"]
fn 静态的网页不跑脚本不联网() {
    let site = Site::new("");
    let at = |path: &str| format!("http://127.0.0.1:{}/{path}", site.port);
    let html = format!(
        "<!doctype html><meta http-equiv=refresh content='0;url={}'>\
         <link rel=stylesheet href='{}'><link rel=preload as=image href='{}'>\
         <script src='{}'></script><script>fetch('{}')</script>\
         <img src='{}' onerror=\"fetch('{}')\"><iframe src='{}'></iframe>\
         <object data='{}'></object><video src='{}'></video><p style=\"background:url({})\">a",
        at("refresh"),
        at("style.css"),
        at("preload.png"),
        at("script.js"),
        at("inline"),
        at("image.png"),
        at("onerror"),
        at("frame"),
        at("object"),
        at("video.mp4"),
        at("background.png"),
    );
    let browser = Browser::open("static");
    browser.page().show_html(html).unwrap();
    assert!(wait_until(|| {
        browser.heard(|event| matches!(event, Event::Load(Load::Done)))
    }));
    wait_for(Duration::from_secs(2));
    assert_eq!(*site.asked.lock().unwrap(), Vec::<String>::new());
    assert!(!browser.heard(|event| matches!(event, Event::Open(_))));
}

#[test]
#[ignore = "开真的 WebView2"]
fn 活的网页只在自己的来源里跳() {
    let other = Site::new("");
    // 先往外跳、开新窗口，都不成；过一会儿在自己的来源里跳
    let site = Site::new(format!(
        "<!doctype html><script>if (location.pathname === '/') {{\
         setInterval(() => fetch('/alive'), 100);\
         window.open('http://127.0.0.1:{0}/popup');\
         location.href = 'http://127.0.0.1:{0}/outside';\
         setTimeout(() => location.href = '/next', 1500) }}</script>",
        other.port
    ));
    let url = format!("http://127.0.0.1:{}/", site.port);
    let browser = Browser::open("live");
    let access = Access::Live(Origin::of_local(&url).unwrap());
    browser.page().show_url(&url, access).unwrap();
    assert!(wait_until(|| site.count("/next") > 0), "{:?}", site.asked);
    // 往外跳没成以后，原来那一页照样在跑
    assert!(site.count("/alive") > 5, "{:?}", site.asked);
    assert_eq!(*other.asked.lock().unwrap(), Vec::<String>::new());
    // 不是用户点的，不交给系统浏览器
    assert!(!browser.heard(|event| matches!(event, Event::Open(_))));
    assert!(!browser.heard(|event| matches!(event, Event::Load(Load::Failed(_)))));
}

#[test]
#[ignore = "开真的 WebView2"]
fn 从外面滚到标题_问得出滚到哪了() {
    let site = Site::new("");
    let mut html = format!(
        "<!doctype html><script>fetch('http://127.0.0.1:{}/ran')</script>",
        site.port
    );
    for at in 1..=9 {
        html += &format!("<h2 id=h-{at} onclick=1>{at}</h2><div style='height:900px'></div>");
    }
    let browser = Browser::open("outline");
    let area = crate::layout::Rect {
        left: 0,
        top: 0,
        right: 800,
        bottom: 600,
    };
    let frame = Frame {
        area,
        page: area,
        ..Frame::default()
    };
    browser.page().place(&frame, 1.);
    browser.page().show();
    browser.page().show_html(html).unwrap();
    assert!(wait_until(|| {
        browser.heard(|event| matches!(event, Event::Load(Load::Done)))
    }));
    let ids: Vec<SharedString> = (1..=9).map(|at| format!("h-{at}").into()).collect();
    let reached = || {
        browser.events.borrow_mut().clear();
        browser.page().ask_reached(&ids);
        let mut found = None;
        wait_until(|| {
            found = browser
                .events
                .borrow()
                .iter()
                .find_map(|event| match event {
                    Event::Reached { at, top } => Some((*at, *top)),
                    _ => None,
                });
            found.is_some()
        });
        found.expect("没问出来")
    };
    assert_eq!(reached(), (Some(0), 0.));
    browser.page().scroll_to("h-5");
    let (at, top) = reached();
    assert_eq!(at, Some(4));
    assert!(top > 3600., "{top}");
    // 没有的不动
    browser.page().scroll_to("h-99");
    assert_eq!(reached().0, Some(4));
    // 网页自己的脚本还是不跑
    assert_eq!(*site.asked.lock().unwrap(), Vec::<String>::new());
}
