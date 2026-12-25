//! 插件加的链接（工单号、`#12` 这些，规则在 [`fr_core::link_rule`]）：终端、对话、提交说明共用的部分。认链接用
//! 哪些规则（[`PluginLinks::rules`]），没写网址的点了交给插件打开（[`open`]）。

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use fr_channel::Connection;
use fr_core::link_rule::{Rules, wants_web};
use fr_core::offers;
use fr_core::plugins::{LinkAsk, Outcome, WebAsk, method};
use fr_core::protocol::CAP_SHELLS;
use fr_core::term_link::Target;
use fr_core::tf;
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::json;

use crate::plugin_work::{self, Job};

/// 在哪台主机（设备键）的哪个会话、哪个目录里：插件打开链接时对着它。有会话的不用目录。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkAt {
    pub machine: String,
    pub session: String,
    pub cwd: String,
}

/// 一处认链接的地方留着的：规则的网址里要用的仓库网页首页（`{web}`），用得到才问主机。
#[derive(Default)]
pub struct PluginLinks(Rc<RefCell<Known>>);

#[derive(Default)]
struct Known {
    /// 上次认的规则：断开时照旧认
    rules: Rules,
    /// 问的是哪条连接上的哪一处：换了重问
    asked: Option<(Weak<Connection>, LinkAt)>,
    /// 仓库的网页首页；没有、没问到是空的
    web: String,
    task: Option<Task<()>>,
}

impl PluginLinks {
    /// `at` 那里现在认的规则；`program` 是里面跑的程序（编号），没有是空的。要问仓库网页的，问到了重画。
    pub fn rules<T: 'static>(&self, at: &LinkAt, program: &str, cx: &mut Context<T>) -> Rules {
        let conn = crate::hooks::app(cx).and_then(|app| app.read(cx).live_conn(&at.machine));
        let Some(conn) = conn else {
            return self.0.borrow().rules.clone();
        };
        let host = &conn.hello.machine;
        let asks = !(at.session.is_empty() && at.cwd.is_empty());
        if asks && conn.can(CAP_SHELLS) && wants_web(host) {
            self.ask(&conn, at, cx);
        }
        let mut known = self.0.borrow_mut();
        known.rules = Rules::of(host, program, &known.web);
        known.rules.clone()
    }

    fn ask<T: 'static>(&self, conn: &Arc<Connection>, at: &LinkAt, cx: &mut Context<T>) {
        let mut known = self.0.borrow_mut();
        let same = known
            .asked
            .as_ref()
            .is_some_and(|(on, of)| of == at && std::ptr::eq(on.as_ptr(), Arc::as_ptr(conn)));
        if same {
            return;
        }
        known.asked = Some((Arc::downgrade(conn), at.clone()));
        let call = conn.plugin_link_web(&WebAsk {
            session: at.session.clone(),
            cwd: at.cwd.clone(),
        });
        let slot = Rc::downgrade(&self.0);
        known.task = Some(cx.spawn(async move |this, cx| {
            // 问不到的照没有的算
            let web = call.await.unwrap_or_default();
            let Some(slot) = slot.upgrade() else { return };
            if std::mem::replace(&mut slot.borrow_mut().web, web.clone()) != web {
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        }));
    }
}

/// 点了插件加的、没写网址的链接 `text`：交给插件，照它回的办。
pub fn open(link: &str, text: &str, at: &LinkAt, window: &mut Window, cx: &mut App) {
    let Some(app) = crate::hooks::app(cx) else {
        return;
    };
    // 做久了的卡片、提示的标题写这条规则的名字
    let host = (app.read(cx).live_conn(&at.machine)).map(|conn| conn.hello.machine.clone());
    let name = (host.iter())
        .flat_map(|host| fr_core::offers::of(host, "link"))
        .find(|offer| offer.key() == link)
        .map_or_else(|| link.to_string(), |offer| offer.shown().to_string());
    let job = Job {
        name: name.clone(),
        by: offers::by(link).to_string(),
    };
    let ask = json!(LinkAsk {
        link: link.to_string(),
        text: text.to_string(),
        session: at.session.clone(),
        cwd: match at.session.is_empty() {
            true => at.cwd.clone(),
            false => String::new(),
        },
    });
    let (on, key, text) = (app.clone(), at.machine.clone(), text.to_string());
    let done = move |done: Result<Option<Outcome>, String>, window: &mut Window, cx: &mut App| {
        match done {
            Ok(None) => {}
            Ok(Some(done)) => plugin_work::settle(&on, &key, &name, &done, window, cx),
            Err(err) => {
                let title = tf!("无法打开「{name}」", name = text);
                window.push_notification(crate::failure::failed(title, &err), cx);
            }
        }
    };
    let ask = (method::LINK_OPEN, ask);
    plugin_work::run(&app, &at.machine, job, ask, window, cx, done);
}

/// 停在链接 `url`（[`fr_core::md_link::dest`]）上时的提示：插件加的写是哪个插件（[`offers::by`]），别的不出。
pub fn tip(url: &SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    let by = match fr_core::md_link::parse_dest(url) {
        Some(Target::Rule { link, .. }) => offers::by(&link).to_string(),
        _ => String::new(),
    };
    match by.is_empty() {
        true => cx.new(|_| Empty).into(),
        false => crate::ui::tip(by, window, cx),
    }
}
