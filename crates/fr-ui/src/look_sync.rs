//! 设置里各台主机共用的部分（[`Part`]，一页一部分）和本机 kuaid 存的那份（[`fr_core::store::Store::look`]）对着改：
//! 这边改了写过去，别处改的传过来以后用上。
//!
//! 存在这台电脑设置文件里的照旧是界面用的那份，本机 kuaid 连不上时也有。上次对过以后这边改了哪几项，照
//! [`Settings::look_seen`] 看出来，kuaid 存成了才记。头一次对，两边都写了、写得不一样的用各台现在用的那份：加进来的
//! 电脑照已有的主机。
//!
//! 提醒、系统通知升级时一律关：默认改成了关，原来存着的多半只是那时的默认。
//! [`Part::Power`] 是常驻进程自己用的，不在这边。

use std::time::Duration;

use fr_core::i18n::Language;
use fr_core::ledger::Fields;
use fr_core::look::{Part, SHELL};
use fr_core::protocol::CAP_SHARED;
use fr_core::store::Op;
use fr_core::tf;
use gpui_kit::Context;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::app_state::AppState;
use crate::machines::LOCAL;
use crate::mapping::Notice;
use crate::settings::{SessionShow, Settings, TermAlerts, ThemeChoice, UpdateChannel};

/// 一部分有哪几项，名字、写法和设置文件里的一样。
macro_rules! part {
    ($(#[$doc:meta])* $name:ident { $($field:ident: $kind:ty,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Serialize, Deserialize)]
        struct $name { $($field: $kind,)* }

        impl $name {
            fn of(settings: &Settings) -> $name {
                $name { $($field: settings.$field.clone(),)* }
            }

            fn put(self, settings: &mut Settings) {
                $(settings.$field = self.$field;)*
            }
        }
    };
}

part!(
    /// 常规：语言、退出、Git 和代码的选项、外部工具、更新。
    General {
        language: Language,
        start_at_login: Option<bool>,
        confirm_quit: bool,
        tab_close_button: bool,
        auto_fetch_minutes: u32,
        stash_before_switch: bool,
        pull_autostash: bool,
        confirm_discard: bool,
        changes_single: bool,
        diff_tool: String,
        diff_tool_cmd: String,
        merge_tool: String,
        merge_tool_cmd: String,
        check_updates: bool,
        update_channel: Option<UpdateChannel>,
    }
);

part!(
    /// 外观。
    Theme {
        theme: ThemeChoice,
        light_theme: String,
        dark_theme: String,
        ui_font: String,
        ui_font_size: u8,
        code_font_size: u8,
        tab_width: u8,
    }
);

part!(
    /// 对话：字体、字号，会话打开时先显示哪个。
    Chat {
        chat_font: String,
        chat_font_size: Option<u8>,
        session_show: SessionShow,
    }
);

part!(
    /// 通知：提醒、系统通知、静默多久算待查看。
    Notify {
        notify_terminal_stopped: bool,
        notify_terminal_system: bool,
        term_alerts: TermAlerts,
    }
);

/// `now` 里和 `base` 不一样的几项。
fn apart<T: Serialize>(now: &T, base: &T) -> Fields {
    let fields = |one: &T| -> Fields {
        let value = serde_json::to_value(one).unwrap_or_default();
        serde_json::from_value(value).unwrap_or_default()
    };
    let (mut out, base) = (fields(now), fields(base));
    out.retain(|name, value| base.get(name) != Some(value));
    out
}

/// `base` 照 `fields` 改；认不出的那项不动，别的照改。
fn filled<T: Serialize + DeserializeOwned>(mut base: T, fields: &Fields) -> T {
    for (name, value) in fields {
        let Ok(mut whole) = serde_json::to_value(&base) else {
            continue;
        };
        whole[name] = value.clone();
        if let Ok(now) = serde_json::from_value(whole) {
            base = now;
        }
    }
    base
}

impl Settings {
    /// 在这台电脑上开、关了登录时自动启动（启动项已经改好）。
    pub fn starts_at_login(&mut self, on: bool) {
        (self.start_at_login, self.start_applied) = (Some(on), Some(on));
    }

    /// 别的电脑改了登录时自动启动：这台的启动项要改成什么。只在它变的时候给一次：在系统的启动项里
    /// 另外关掉这台的，不再去打开。
    fn start_due(&mut self) -> Option<bool> {
        let due = (self.start_at_login).filter(|_| self.start_at_login != self.start_applied);
        self.start_applied = self.start_at_login;
        due
    }

    /// `part` 里和默认不一样的。
    pub fn look(&self, part: Part) -> Fields {
        let base = Settings::default();
        match part {
            Part::General => apart(&General::of(self), &General::of(&base)),
            Part::Theme => apart(&Theme::of(self), &Theme::of(&base)),
            Part::Chat => apart(&Chat::of(self), &Chat::of(&base)),
            Part::Notify => apart(&Notify::of(self), &Notify::of(&base)),
            Part::Power => Fields::new(),
            Part::Terminal => {
                let mut fields = apart(&self.terminal, &base.terminal);
                if !self.terminal_shell.is_empty() {
                    fields.insert(SHELL.into(), self.terminal_shell.as_str().into());
                }
                fields
            }
            Part::Keys => (self.keymap.iter())
                .map(|(action, keys)| (action.clone(), keys.clone().into()))
                .collect(),
            Part::Zone => (!self.zone.is_empty())
                .then(|| ("zone".to_string(), self.zone.clone().into()))
                .into_iter()
                .collect(),
        }
    }

    /// `part` 换成 `fields`，没写的是默认。
    fn set_look(&mut self, part: Part, fields: &Fields) {
        let base = Settings::default();
        match part {
            Part::General => filled(General::of(&base), fields).put(self),
            Part::Theme => filled(Theme::of(&base), fields).put(self),
            Part::Chat => filled(Chat::of(&base), fields).put(self),
            Part::Notify => filled(Notify::of(&base), fields).put(self),
            Part::Power => {}
            Part::Terminal => {
                let shell = fields.get(SHELL).and_then(|shell| shell.as_str());
                self.terminal_shell = shell.unwrap_or_default().to_string();
                self.terminal = filled(base.terminal, fields);
            }
            Part::Keys => {
                let known = |(action, keys): (&String, &serde_json::Value)| {
                    Some((action.clone(), serde_json::from_value(keys.clone()).ok()?))
                };
                self.keymap = fields.iter().filter_map(known).collect();
            }
            Part::Zone => {
                let zone = fields.get("zone").and_then(|zone| zone.as_str());
                self.zone = zone.unwrap_or_default().to_string();
            }
        }
        self.normalize();
    }
}

/// 两份合成一份：上次对过以后这边改了的（`mine` 和 `seen` 不一样）照这边，别的照 `theirs`。
///
/// 没对过的，两份并起来，都写了的照 `theirs`。kuaid 那份没有了的照这边。
fn settle(seen: Option<&Fields>, mine: &Fields, theirs: Option<&Fields>) -> Fields {
    let Some(theirs) = theirs else {
        return mine.clone();
    };
    let mut out = match seen {
        Some(_) => theirs.clone(),
        None => mine.clone(),
    };
    let Some(seen) = seen else {
        out.extend(theirs.clone());
        return out;
    };
    for name in seen.keys().chain(mine.keys()) {
        match (seen.get(name), mine.get(name)) {
            (was, now) if was == now => {}
            (_, Some(now)) => drop(out.insert(name.clone(), now.clone())),
            (_, None) => drop(out.remove(name)),
        }
    }
    out
}

/// 没存成的过这么久再交
const REST: Duration = Duration::from_secs(30);

/// 往本机 kuaid 交界面设置的情况。
#[derive(Default)]
pub(crate) struct LookSync {
    /// 正在交，或者刚没存成：等回话、等一会儿再对
    wait: bool,
    /// 上一次没存成，已经提示过
    failed: bool,
}

/// 要交给本机 kuaid 的。
#[derive(Default)]
struct Sending {
    ops: Vec<Op>,
    /// 存成以后记的 [`Settings::look_seen`]
    seen: Vec<(Part, Fields)>,
}

impl AppState {
    /// 和本机 kuaid 存的对一遍：设置改了、那边变了都来。没连着的、旧版的（正要换掉）等再连上。
    pub(crate) fn sync_look(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.machines.get(LOCAL).filter(|one| one.live && one.heard) else {
            return;
        };
        let known = (self.live_conn(LOCAL)).is_some_and(|conn| conn.can(CAP_SHARED));
        if self.look.wait || !known {
            return;
        }
        let store = local.store.look.clone();
        let mut sending = Sending::default();
        let (mut looks, mut noted) = (false, false);
        for part in Part::ALL {
            if part == Part::Power {
                continue;
            }
            let theirs = store.get(part.id());
            let seen = self.settings.look_seen.get(part.id());
            let mine = self.settings.look(part);
            if theirs.is_none() && mine.is_empty() {
                continue;
            }
            let agreed = settle(seen, &mine, theirs);
            if agreed != mine {
                self.settings.set_look(part, &agreed);
                looks = true;
            }
            // 别的版本写的、这里认不出的不在里面：不当成这边删了
            let now = self.settings.look(part);
            if theirs == Some(&agreed) {
                if self.settings.look_seen.get(part.id()) != Some(&now) {
                    self.settings.look_seen.insert(part.id().to_string(), now);
                    noted = true;
                }
                continue;
            }
            let fields = agreed;
            sending.ops.push(Op::SetLook { part, fields });
            sending.seen.push((part, now));
        }
        if let Some(on) = self.settings.start_due() {
            noted = true;
            if crate::autostart::enabled() != on
                && let Err(err) = crate::autostart::set(on)
            {
                log::warn!("Could not change start at sign-in: {err:#}");
            }
        }
        if looks {
            crate::hooks::settings_changed(&self.settings, cx);
            crate::keymap::sync(&self.settings, cx);
            cx.notify();
        }
        if looks || noted {
            self.save();
        }
        if !sending.ops.is_empty() {
            self.send_look(sending, cx);
        }
    }

    /// 交给本机 kuaid，存成了记下，再对一遍（交的时候各台又改了的）。没存成的提示一次，隔一会儿再交；交到一半
    /// 断开的（常驻进程正在更新）不提示。
    fn send_look(&mut self, sending: Sending, cx: &mut Context<Self>) {
        self.look.wait = true;
        let Sending { ops, seen } = sending;
        let conn = self.live_conn(LOCAL);
        cx.spawn(async move |this, cx| {
            let heard = this.update(cx, |this, cx| this.apply_heard(LOCAL, ops, cx));
            let Ok(heard) = heard else { return };
            let done = heard.await;
            let Err(err) = done else {
                this.update(cx, |this, cx| {
                    let seen = seen.into_iter().map(|(part, now)| (part.id().into(), now));
                    this.settings.look_seen.extend(seen);
                    this.save();
                    this.look = LookSync::default();
                    this.sync_look(cx);
                })
                .ok();
                return;
            };
            let told = this.update(cx, |this, cx| {
                let alive = conn.is_some_and(|conn| conn.is_alive());
                if alive && !std::mem::replace(&mut this.look.failed, true) {
                    cx.emit(Notice::Error(tf!("保存失败：{err}", err).into()));
                }
            });
            if told.is_err() {
                return;
            }
            cx.background_executor().timer(REST).await;
            this.update(cx, |this, cx| {
                this.look.wait = false;
                this.sync_look(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::TerminalCursor;
    use serde_json::json;

    fn fields(value: serde_json::Value) -> Fields {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn 登录时启动_别的电脑改了跟着改一次() {
        let mut settings = Settings::default();
        assert_eq!(settings.start_due(), None);
        assert_eq!(settings.look(Part::General), Fields::new());
        // 别处打开：这台打开一次；之后在系统里关掉的不再打开
        settings.set_look(Part::General, &fields(json!({ "start_at_login": true })));
        assert_eq!(settings.start_due(), Some(true));
        assert_eq!(settings.start_due(), None);
        // 这台自己关的，启动项已经改好；交给别处
        settings.starts_at_login(false);
        assert_eq!(settings.start_due(), None);
        assert_eq!(
            settings.look(Part::General),
            fields(json!({ "start_at_login": false }))
        );
        settings.set_look(Part::General, &fields(json!({ "start_at_login": true })));
        assert_eq!(settings.start_due(), Some(true));
    }

    #[test]
    fn 只写改过的_写回来一样() {
        let mut settings = Settings::default();
        for part in Part::ALL {
            assert_eq!(settings.look(part), Fields::new());
        }
        settings.theme = ThemeChoice::Light;
        settings.chat_font_size = Some(16);
        settings.terminal.cursor = TerminalCursor::Beam;
        settings.terminal.font_size = 15.;
        let keys = vec!["ctrl-alt-f".to_string()];
        settings.keymap.insert("palette".into(), keys);
        settings.zone = "Asia/Tokyo".into();
        let theme = settings.look(Part::Theme);
        assert_eq!(theme, fields(json!({ "theme": "light" })));
        assert_eq!(
            settings.look(Part::Chat),
            fields(json!({ "chat_font_size": 16 }))
        );
        assert_eq!(settings.look(Part::Terminal).len(), 2);

        let mut other = Settings::default();
        other.tab_width = 8;
        for part in Part::ALL {
            other.set_look(part, &settings.look(part));
            assert_eq!(other.look(part), settings.look(part));
        }
        assert_eq!(other.tab_width, Settings::default().tab_width);
        // 认不出的那项不带坏别的
        other.set_look(
            Part::Terminal,
            &fields(json!({ "cursor": "star", "font_size": 13.0, "later": 1 })),
        );
        assert_eq!(other.terminal.font_size, 13.);
        assert_eq!(other.terminal.cursor, TerminalCursor::Block);
    }

    #[test]
    fn 这边改了的照这边_没改的照各台的() {
        let seen = fields(json!({ "theme": "dark", "tab_width": 2 }));
        let theirs = fields(json!({ "theme": "dark", "tab_width": 8, "later": true }));
        // 这边没动
        assert_eq!(settle(Some(&seen), &seen, Some(&theirs)), theirs);
        // 这边换了主题
        let mine = fields(json!({ "theme": "light", "tab_width": 2 }));
        let both = fields(json!({ "theme": "light", "tab_width": 8, "later": true }));
        assert_eq!(settle(Some(&seen), &mine, Some(&theirs)), both);
        // 改回默认的
        let mine = fields(json!({ "tab_width": 2 }));
        let both = fields(json!({ "tab_width": 8, "later": true }));
        assert_eq!(settle(Some(&seen), &mine, Some(&theirs)), both);
        // 头一次：并起来
        let mine = fields(json!({ "theme": "light", "ui_font_size": 15 }));
        let both = fields(json!({
            "theme": "dark", "tab_width": 8, "ui_font_size": 15, "later": true
        }));
        assert_eq!(settle(None, &mine, Some(&theirs)), both);
        // 那边没有了
        assert_eq!(settle(Some(&seen), &mine, None), mine);
    }
}
