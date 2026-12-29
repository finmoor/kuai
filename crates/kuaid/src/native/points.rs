//! 功能点里各端来问的（`plugin.run`、`plugin.link.open`、`plugin.field.options`、`plugin.using`）、连主机时要问的
//! （`reach.command`），和插件回的 [`Outcome`] 交给各端以前的核对。

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::offers::What;
use fr_core::plugins::{LinkAsk, Open, Options, OptionsAsk, Outcome, RunAsk, State, Target, Using};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::store::Reach;
use fr_core::tf;
use fr_plugin::proto::{CommandRun, FieldAsk, LinkOpen, ReachAsk, ReachCommand};
use fr_plugin::rpc::RpcError;
use serde_json::Value;

use super::Native;
use super::running::{exited, find_in, search_path};

/// 一个字段最多给几个选项
const OPTIONS: usize = 1000;

/// 插件没做成：原话进日志（取消的不记），给人看的回给各端。
pub(super) fn failed(plugin: &str, what: &str) -> impl Fn(RpcError) -> ApiError {
    move |err| {
        let code = match err.is(RpcError::CANCELLED) {
            true => ErrorCode::Cancelled,
            false => {
                crate::daemon::log(&format!(
                    "Plugin {plugin}, operation {what} failed: {}",
                    err.log_message()
                ));
                ErrorCode::Failed
            }
        };
        // 做到一半它退出了：管子断了是我们这边的说法
        let err = match err.is(RpcError::CLOSED) {
            true => exited(),
            false => err,
        };
        ApiError::new(code, err.said())
    }
}

/// 事情已经做完了，插件要的一样没做成：别的照样回，提示里附一句。
fn add(done: &mut Outcome, missed: &str) {
    done.message = match done.message.is_empty() {
        true => missed.to_string(),
        false => format!("{}\n{missed}", done.message),
    };
}

impl Native {
    /// 插件 `plugin` 没有要的那一样。装着、没在用的，写明是没启用还是要重新确认；别的是 `none`。
    fn lacks(&self, plugin: &str, none: &str) -> ApiError {
        let why = match self.0.plugins.state(plugin) {
            Some(State::Disabled | State::Unconfirmed) => {
                tf!("插件「{name}」未启用", name = plugin)
            }
            Some(State::Changed) => {
                tf!(
                    "插件「{name}」的文件已更改，请重新确认并启用",
                    name = plugin
                )
            }
            Some(State::Broken) => tf!("插件「{name}」无法使用", name = plugin),
            Some(State::Enabled) => none.to_string(),
            None => tf!("插件「{name}」未安装", name = plugin),
        };
        ApiError::new(ErrorCode::NotFound, why)
    }

    /// `plugin.run`：运行一条。`fill`：核对、补齐对着的对象。
    pub fn run_command(
        &self,
        ask: RunAsk,
        fill: impl Fn(Target) -> Result<Target>,
    ) -> Result<Outcome> {
        let plugins = &self.0.plugins;
        let known = (plugins.offer(&ask.plugin, "command", &ask.command))
            .ok_or_else(|| self.lacks(&ask.plugin, tr("没有这条命令")))?;
        let fits = matches!(&known.what,
            What::Command { wheres, .. } if wheres.contains(&ask.target.kind));
        if !fits {
            return Err(ApiError::new(ErrorCode::BadRequest, tr("此命令不适用于所选对象")).into());
        }
        let target = fill(ask.target)?;
        let session = target.session.clone();
        let run = CommandRun {
            command: ask.command,
            target,
            by: Default::default(),
        };
        let done: Outcome = (plugins.get(&ask.plugin))
            .and_then(|running| running.call("command.run", &run))
            .map_err(failed(&ask.plugin, "command"))?;
        self.finish(done, &session)
    }

    /// `plugin.link.open`：点了一处交给插件的链接。`cwd` 由调用的人填好。各端报的字照规则再认一遍：回复里
    /// 能写出指向任何字的链接，插件只收得到它的正则对得上的。
    pub fn open_link(&self, ask: LinkAsk) -> Result<Outcome> {
        let plugins = &self.0.plugins;
        let (plugin, id) = ask.link.split_once('/').unwrap_or((&ask.link, ""));
        let known = (plugins.offer(plugin, "link", id))
            .ok_or_else(|| self.lacks(plugin, tr("没有这种链接")))?;
        let groups = match &known.what {
            What::Link { pattern, url, .. } if url.is_empty() => {
                fr_core::link_rule::groups(pattern, &ask.text)
            }
            _ => None,
        };
        let groups =
            groups.ok_or_else(|| ApiError::new(ErrorCode::BadRequest, tr("此文字不是这种链接")))?;
        let open = LinkOpen {
            link: known.id,
            text: ask.text,
            groups,
            session: ask.session.clone(),
            cwd: ask.cwd,
            by: Default::default(),
        };
        let done: Outcome = (plugins.get(&known.plugin))
            .and_then(|running| running.call("link.open", &open))
            .map_err(failed(&known.plugin, "link"))?;
        self.finish(done, &ask.session)
    }

    /// 插件回的查一遍，做不到的去掉、附一句，剩下的由发起的那一端做。`session`：对着哪个会话做的。
    pub fn finish(&self, mut done: Outcome, session: &str) -> Result<Outcome> {
        // 只让各端打开网页地址
        if !(done.url.starts_with("https://") || done.url.starts_with("http://")) {
            done.url.clear();
        }
        done.local = fr_core::term_link::loopback(&done.url).is_some();
        let alive = |id: &str| {
            (self.0.terms.get().and_then(|terms| terms.get(id))).is_some_and(|term| term.is_alive())
        };
        if let Some(mut insert) = done.insert.take() {
            if insert.session.is_empty() {
                insert.session = session.to_string();
            }
            insert.text = fr_core::keys::insertable(&insert.text, true);
            match insert.session.as_str() {
                _ if insert.text.is_empty() => {}
                "" => add(&mut done, tr("没有可插入的会话")),
                id if alive(id) => done.insert = Some(insert),
                _ => add(&mut done, tr("会话已结束，未能插入文字")),
            }
        }
        if let Some(open) = &done.open
            && let Err(missed) = self.reachable(open, alive)
        {
            done.open = None;
            add(&mut done, &missed);
        }
        Ok(done)
    }

    /// 要跳过去看的那一样还在不在；不在了的说一句。
    fn reachable(&self, open: &Open, alive: impl Fn(&str) -> bool) -> Result<(), String> {
        let (session, file, page) = (&open.session, &open.file, &open.page);
        match (session.is_empty(), file.is_empty(), page.is_empty()) {
            (false, true, true) if alive(session) => Ok(()),
            (false, true, true) => Err(tr("会话已结束").to_string()),
            (true, false, true) => match std::path::Path::new(file) {
                path if path.is_absolute() && path.exists() => Ok(()),
                _ => Err(tf!("文件不存在：{file}", file)),
            },
            (true, true, false) => {
                let (plugin, id) = page.split_once('/').unwrap_or((page, ""));
                match self.0.plugins.offer(plugin, "page", id) {
                    Some(_) => Ok(()),
                    None => Err(tf!("页面不存在：{page}", page)),
                }
            }
            _ => Err(tr("打开目标无效").to_string()),
        }
    }

    /// `reach.command`：不经 ssh 怎么进到 `reach`。命令照 [`search_path`] 找好，把它带上。`wake`：没
    /// 开着的可不可以开起来。
    pub fn reach(&self, reach: &Reach, wake: bool) -> Result<ReachCommand> {
        let plugins = &self.0.plugins;
        let name = &reach.plugin;
        let kind = (plugins.offer(name, "reach", &reach.id)).ok_or_else(|| {
            let missing = tf!("插件「{name}」未安装或未启用", name);
            ApiError::new(ErrorCode::Unsupported, missing)
        })?;
        let values = fr_core::form::filled(&kind.fields, &reach.values);
        fr_core::form::check(&kind.fields, &values)
            .map_err(|said| ApiError::new(ErrorCode::Failed, said))?;
        let ask = ReachAsk {
            reach: reach.id.clone(),
            values,
            wake,
            by: Default::default(),
        };
        let mut reached: ReachCommand = (plugins.get(name))
            .and_then(|running| running.call("reach.command", &ask))
            .map_err(failed(name, "access method"))?;
        let program = (reached.prefix.first_mut()).filter(|program| !program.is_empty());
        let program = program.ok_or_else(|| {
            let empty = tf!("插件「{name}」未给出接入命令", name);
            ApiError::new(ErrorCode::Failed, empty)
        })?;
        if let Some(path) = search_path() {
            if let Some(found) = find_in(&path, program) {
                *program = found.to_string_lossy().into_owned();
            }
            let known = (reached.env.keys()).any(|name| name.eq_ignore_ascii_case("PATH"));
            if !known {
                reached.env.insert("PATH".into(), path);
            }
        }
        Ok(reached)
    }

    /// `plugin.field.options`：由插件给选项的字段现在有哪些。
    pub fn field_options(&self, mut ask: OptionsAsk) -> Result<Options> {
        let plugins = &self.0.plugins;
        let missing = || self.lacks(&ask.plugin, tr("没有这个字段"));
        let (kind, id) = ask.of.split_once('/').unwrap_or((&ask.of, ""));
        // 密码类的存在哪一份里（见 `Plugins::whole`）
        let (fields, kept) = match kind {
            "setting" => (plugins.settings_fields(&ask.plugin), "setting".to_string()),
            _ => {
                let offer = (plugins.offer(&ask.plugin, kind, id)).ok_or_else(missing)?;
                let kept = match kind {
                    "notify" => format!("notify/{}", ask.saved),
                    _ => ask.of.clone(),
                };
                (offer.fields, kept)
            }
        };
        if !(fields.iter()).any(|field| field.id == ask.field && field.source) {
            return Err(missing().into());
        }
        // 空着的密码类照存着的
        ask.values.retain(|_, value| *value != Value::from(""));
        let values = plugins.whole(&ask.plugin, &kept, &fields, &ask.values);
        let values = (plugins.reveal(&fields, values)).map_err(failed(&ask.plugin, "options"))?;
        let running = (plugins.get(&ask.plugin)).map_err(failed(&ask.plugin, "options"))?;
        running.hide(&fields, &values);
        let asked = FieldAsk {
            of: ask.of,
            field: ask.field,
            values: fr_core::form::filled(&fields, &values),
            query: ask.query,
            by: Default::default(),
        };
        let mut found: Options =
            (running.call("field.options", &asked)).map_err(failed(&ask.plugin, "options"))?;
        found.options.truncate(OPTIONS);
        Ok(found)
    }

    /// `plugin.using`：插件 `plugin` 现在开着的。
    pub fn using(&self, plugin: &str) -> Result<Using> {
        if !self.0.plugins.installed(plugin) {
            let missing = tf!("插件「{name}」未安装", name = plugin);
            return Err(ApiError::new(ErrorCode::NotFound, missing).into());
        }
        let instance = self.0.plugins.instance(plugin);
        Ok(Using {
            items: self.0.plugins.opens.using(plugin, instance),
        })
    }
}
