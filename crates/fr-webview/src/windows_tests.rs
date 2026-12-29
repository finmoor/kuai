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
    /// 浏览器放数据的目录：几条测试同时跑，各用各的，用完删掉
    data: std::path::PathBuf,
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
        let data = format!("kuai-webview-test-{}-{name}", std::process::id());
        let data = std::env::temp_dir().join(data);
        let setup = Setup {
            data: data.clone(),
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
            data,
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
            gone = std::fs::remove_dir_all(&self.data).is_ok() || !self.data.exists();
            gone
        });
        let _ = unsafe { DestroyWindow(self.window) };
    }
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

/// 一份 PDF，每页一行字。
fn pdf(pages: &[&str]) -> Vec<u8> {
    let kids: Vec<String> = (0..pages.len())
        .map(|at| format!("{} 0 R", 4 + at * 2))
        .collect();
    let mut objects = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!(
            "<</Type/Pages/Count {}/Kids[{}]>>",
            pages.len(),
            kids.join(" ")
        ),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    for (at, text) in pages.iter().enumerate() {
        let draw = format!("BT /F1 24 Tf 72 700 Td ({text}) Tj ET");
        objects.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents {} 0 R\
             /Resources<</Font<</F1 3 0 R>>>>>>",
            5 + at * 2
        ));
        objects.push(format!(
            "<</Length {}>>stream\n{draw}\nendstream",
            draw.len()
        ));
    }
    let mut out = "%PDF-1.4\n".to_string();
    let mut table = String::new();
    for (at, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{object}endobj\n", at + 1);
    }
    let (start, count) = (out.len(), objects.len() + 1);
    out += &format!(
        "xref\n0 {count}\n0000000000 65535 f \n{table}\
         trailer<</Size {count}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF"
    );
    out.into_bytes()
}

#[test]
#[ignore = "开真的 WebView2"]
fn 看_pdf_的那一页_画得出来_查找递得进去_再开一遍停在原处() {
    if !fr_ui::pdf_page::included() {
        return;
    }
    let root = std::env::temp_dir().join(format!("kuai-webview-pdf-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.pdf"), pdf(&["first", "second", "third"])).unwrap();
    let entry = fr_ui::settings::RepoEntry {
        server: None,
        path: root.to_string_lossy().into_owned(),
    };
    let url = || {
        let setup = fr_core::pdf::Setup {
            name: "a.pdf".into(),
            words: fr_core::pdf::words(),
            ..Default::default()
        };
        fr_ui::web_serve::pdf_url_for(&entry, fr_channel::Channel::Local, "a.pdf", setup).unwrap()
    };
    let other = Site::new("");
    let browser = Browser::open("pdf");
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
    let show = || {
        let url = url();
        let access = Access::Live(Origin::of_local(&url).unwrap());
        browser.page().show_url(&url, access).unwrap();
    };
    let ask = |script: &str| {
        let said = Rc::new(RefCell::new(None));
        let heard = said.clone();
        browser
            .page()
            .run("test", script, move |json| *heard.borrow_mut() = Some(json));
        wait_until(|| said.borrow().is_some());
        said.take().unwrap_or_default()
    };
    let wait = |script: &str, wanted: &str| {
        let mut said = String::new();
        let done = wait_until(|| {
            said = ask(script);
            said == wanted
        });
        assert!(done, "{script}：{said}");
    };
    const TEXT: &str =
        "document.querySelector('.page[data-page-number=\"1\"] .textLayer')?.textContent";
    const PAGE: &str = "document.getElementById('page').value";
    show();
    wait(TEXT, "\"first\"");
    wait("document.querySelectorAll('.page').length", "3");
    // 除了自己的服务哪也连不了
    ask(&format!(
        "fetch('http://127.0.0.1:{0}/leak').catch(()=>0);new Image().src='http://127.0.0.1:{0}/leak'",
        other.port
    ));
    wait("document.getElementById('find').hidden", "true");
    browser.page().press_ctrl("f");
    wait("document.getElementById('find').hidden", "false");
    // 往下翻，再开一遍（换了主题、文件变了）还在那一页
    ask("document.getElementById('box').scrollTop = 1e6");
    wait(PAGE, "\"3\"");
    ask("window.before = 1");
    show();
    wait(
        "window.before === undefined && document.querySelectorAll('.page').length",
        "3",
    );
    wait(PAGE, "\"3\"");
    assert_eq!(*other.asked.lock().unwrap(), Vec::<String>::new());
    drop(browser);
    let _ = std::fs::remove_dir_all(&root);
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
