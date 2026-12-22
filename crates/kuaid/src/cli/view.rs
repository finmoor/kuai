//! SSH 页主机的网页视图（`ssh connect --view web`）：写出地址，开到这个命令结束。带 `--host` 的开在那台
//! 主机上，经常驻进程转到这台来。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::plugins::{Up, ViewNow, ViewOpen, WebPage, method as pm};
use fr_core::protocol::{HostEvent, HostForward, method as m};
use fr_core::tf;
use serde_json::json;

use super::client::{Client, Writer};
use super::out::{self, Ctx};

pub fn web(ctx: &Ctx, client: &mut Client, host: &str) -> Result<()> {
    let ask = ViewOpen {
        host: host.to_string(),
        ..ViewOpen::default()
    };
    // 那台主机在这台名单里的键：网页要转过来
    let far = client.joined().map(str::to_string);
    let mut forward: Option<Forward> = None;
    let mut last = ViewNow::default();
    client.stream(pm::CONNECT_OPEN, json!(ask), |chunk| {
        let now = (chunk.result).and_then(|now| serde_json::from_value::<ViewNow>(now).ok());
        // 报进度的块不管
        let Some(mut now) = now.filter(|_| !chunk.last) else {
            return Ok(true);
        };
        if let Some(far) = &far
            && now.web.port != 0
        {
            if forward.as_ref().is_none_or(|one| one.far != now.web.port) {
                forward = None;
                forward = Some(Forward::start(far, now.web.port)?);
            }
            now.web.port = forward.as_ref().map_or(0, |one| one.near);
        }
        tell(ctx, &last, &now)?;
        last = now;
        Ok(true)
    })
}

fn address(web: &WebPage) -> Option<String> {
    (web.port != 0).then(|| format!("http://127.0.0.1:{}{}", web.port, web.path))
}

/// 地址写在标准输出，换了再写一行；断了、又连上了写在标准错误。
fn tell(ctx: &Ctx, last: &ViewNow, now: &ViewNow) -> Result<()> {
    let url = address(&now.web);
    if ctx.json {
        let mut value = json!(now);
        value["url"] = json!(url);
        return out::json_line(&value);
    }
    if let Some(url) = url.filter(|url| address(&last.web).as_ref() != Some(url)) {
        out::ids([url.as_str()])?;
        if !ctx.quiet && last.view.is_empty() {
            errln!("{}", tr("在浏览器中打开以上地址，按 Ctrl+C 关闭"));
        }
    }
    match (last.state, now.state, now.text.as_str()) {
        (Up::Up, Up::Up, _) => {}
        (_, Up::Up, _) => errln!("{}", tr("已重新连接")),
        (_, Up::Down, "") => errln!("{}", tr("连接已断开")),
        (_, Up::Down, why) => errln!("{}", tf!("连接已断开：{reason}", reason = why)),
    }
    Ok(())
}

/// 主机上的一个端口转到这台：另开一条连接，丢掉就停。
struct Forward {
    far: u16,
    near: u16,
    writer: Writer,
}

impl Drop for Forward {
    fn drop(&mut self) {
        self.writer.close();
    }
}

impl Forward {
    fn start(host: &str, port: u16) -> Result<Forward> {
        let mut client = Client::here()?;
        let writer = client.writer.clone();
        let ask = HostForward {
            host: host.to_string(),
            port,
            ipv4: true,
            ..HostForward::default()
        };
        let id = client.send(m::HOST_FORWARD, json!(ask), &[])?;
        let mut near = 0;
        while near == 0 {
            let (response, _) = client.next()?;
            if response.id != id {
                continue;
            }
            if let Some(err) = response.error {
                return Err(err.into());
            }
            near = (response.result)
                .and_then(|result| serde_json::from_value::<HostEvent>(result).ok())
                .and_then(|event| event.port)
                .unwrap_or_default();
            if near == 0 && !response.chunk {
                return Err(out::failed(tr("端口转发已断开")));
            }
        }
        // 接着读：心跳要有人收
        std::thread::spawn(move || while client.next().is_ok() {});
        Ok(Forward {
            far: port,
            near,
            writer,
        })
    }
}
