//! 「管理此主机 → 通知」和任务的触发器。

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::*;

/// 收 Webhook 的小服务：地址、收到的各条正文。只收头 `count` 条，后面连不上。
fn hook(count: usize) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/hook",
        listener.local_addr().unwrap().port()
    );
    let got: Arc<Mutex<Vec<String>>> = Arc::default();
    let bodies = got.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().take(count) {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let (mut text, mut buffer) = (Vec::new(), [0; 4096]);
            loop {
                let n = stream.read(&mut buffer).unwrap_or(0);
                text.extend_from_slice(&buffer[..n]);
                let shown = String::from_utf8_lossy(&text).into_owned();
                let whole = shown.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    let length = (head.lines())
                        .filter_map(|line| line.split_once(':'))
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, n)| n.trim().parse::<usize>().ok());
                    length.is_some_and(|length| body.len() >= length)
                });
                if whole || n == 0 {
                    let body = shown.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                    bodies.lock().unwrap().push(body.to_string());
                    break;
                }
            }
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok");
        }
    });
    (url, got)
}

fn list(ui: &Ui) -> Vec<serde_json::Value> {
    let board: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["notify", "list", "--json"])).unwrap();
    board["destinations"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[gpui_kit::test]
async fn 通知页添加渠道_发测试通知_停用_发不出去写原因_删除(
    cx: &mut TestAppContext,
) {
    let ui = Ui::new(cx);
    // 对话框里测试一次、列表里测试一次，第三次起连不上
    let (url, got) = hook(2);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| {
            ws.open_host_section(crate::manager::Section::Notify, window, cx)
        })
    });
    let closed = |window: &mut gpui_kit::Window, _: &mut gpui_kit::App| {
        window.find_all("notify-save").is_empty() && window.find_all("ok").is_empty()
    };

    // 地址没填：存不了，写是哪一项
    cx.wait_for(handle, WAIT, |window, _| ready(window, "notify-add"))
        .await;
    in_window(cx, handle, |window, cx| window.click("notify-add", cx));
    cx.wait_for(handle, WAIT, settled("notify-save")).await;
    in_window(cx, handle, |window, cx| window.click("notify-save", cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "notify-bad"))
        .await;
    assert!(list(&ui).is_empty());

    // 填了先发测试的：照填着的发，还没存
    in_window(cx, handle, |window, cx| {
        window.click(("plugin-field", 0usize), cx);
        window.input(&url, cx);
        window.click("notify-test-draft", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| shown(window, "notify-good"))
        .await;
    assert_eq!(got.lock().unwrap().len(), 1);
    assert!(list(&ui).is_empty(), "发测试的不存");
    in_window(cx, handle, |window, cx| window.click("notify-save", cx));
    cx.wait_for(handle, WAIT, closed).await;
    let kept = list(&ui);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0]["values"]["url"], url.as_str());

    // 列表里再发一条
    let test = ("notify-test", 0usize);
    cx.wait_for(handle, WAIT, |window, _| ready(window, test))
        .await;
    in_window(cx, handle, |window, cx| window.click(test, cx));
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, ("notify-note", 0usize))
    })
    .await;
    assert_eq!(got.lock().unwrap().len(), 2);
    assert_eq!(list(&ui)[0]["error"], serde_json::Value::Null);

    // 连不上了：状态写「发送失败」，不弹通知
    cx.wait_for(handle, WAIT, |window, _| ready(window, test))
        .await;
    in_window(cx, handle, |window, cx| window.click(test, cx));
    let deadline = std::time::Instant::now() + WAIT;
    while list(&ui)[0]["error"].is_null() {
        assert!(std::time::Instant::now() < deadline, "没记下原因");
        cx.executor().timer(Duration::from_millis(200)).await;
    }
    cx.wait_for(handle, WAIT, |window, _| {
        ready(window, test) && shown(window, ("notify-note", 0usize))
    })
    .await;

    // 停用、启用
    let toggle = ("notify-toggle", 0usize);
    cx.wait_for(handle, WAIT, |window, _| ready(window, toggle))
        .await;
    in_window(cx, handle, |window, cx| window.click(toggle, cx));
    let deadline = std::time::Instant::now() + WAIT;
    while list(&ui)[0]["enabled"] != false {
        assert!(std::time::Instant::now() < deadline, "没停用");
        cx.executor().timer(Duration::from_millis(200)).await;
    }

    // 删除：在「⋯」里，先确认
    let more = ("notify-more", 0usize);
    cx.wait_for(handle, WAIT, |window, _| ready(window, more))
        .await;
    in_window(cx, handle, |window, cx| window.click(more, cx));
    cx.wait_for(handle, WAIT, |window, _| shown(window, "notify-remove"))
        .await;
    in_window(cx, handle, |window, cx| window.click("notify-remove", cx));
    cx.wait_for(handle, WAIT, settled("ok")).await;
    assert_eq!(list(&ui).len(), 1, "还没确认");
    in_window(cx, handle, |window, cx| window.click("ok", cx));
    cx.wait_for(handle, WAIT, |window, _| !shown(window, more))
        .await;
    assert!(list(&ui).is_empty());
    ui.finish(cx);
}

#[gpui_kit::test]
async fn 任务编辑里选触发器_目录不存在时详情写原因(cx: &mut TestAppContext) {
    let ui = Ui::new(cx);
    let (handle, ws, app) = ui.workspace(Ui::settings(), cx);
    ui.local_ready(&app, cx).await;
    let task = ui.kuai(&[
        "task", "add", "--name", "nightly", "--preset", "claude", "--prompt", "hi", "--repo", "-",
        "-q",
    ]);
    let task = task.trim().to_string();
    cx.wait_for(handle, WAIT, |_, cx| ws.read(cx).knows_task(&task, cx))
        .await;
    in_window(cx, handle, |window, cx| {
        ws.update(cx, |ws, cx| ws.select_task(&task, window, cx))
    });
    cx.wait_for(handle, WAIT, |window, _| ready(window, "task-edit"))
        .await;
    in_window(cx, handle, |window, cx| window.click("task-edit", cx));
    cx.wait_for(handle, WAIT, settled("task-save")).await;
    in_window(cx, handle, |window, cx| {
        window.click(("task-page", 1usize), cx)
    });
    cx.wait_for(handle, WAIT, settled("task-trigger")).await;
    in_window(cx, handle, |window, cx| window.click("task-trigger", cx));
    cx.wait_for(handle, WAIT, |window, _| {
        dump(window).contains("文件有改动")
    })
    .await;
    in_window(cx, handle, |window, cx| {
        click_label(window, "文件有改动", cx)
    });
    let field = ("plugin-field", 0usize);
    cx.wait_for(handle, WAIT, |window, _| ready(window, field))
        .await;
    let none = ui.dir.join("none").to_string_lossy().into_owned();
    in_window(cx, handle, |window, cx| {
        window.click(field, cx);
        window.input(&none, cx);
        window.click("task-save", cx);
    });
    cx.wait_for(handle, WAIT, |window, _| {
        shown(window, "task-trigger-error")
    })
    .await;
    let shown: serde_json::Value =
        serde_json::from_str(&ui.kuai(&["task", "show", &task, "--json"])).unwrap();
    assert!(shown.to_string().contains("triggers-official"), "{shown}");
    ui.finish(cx);
}
