//! 主机页的「AI 程序」「插件」（同电脑版「管理此主机」的那两页，见 [`fr_core::plugins`]）：此主机上的插件和
//! 它们的设置（安装、更新这些在 [`crate::store`]）；各家程序的版本、登录状态和提供方。手机上只改整家的提供方，
//! 单个组在电脑版、网页里改。会话各组这一次由谁提供也在这里。

use std::collections::HashMap;

use fr_core::form;
use fr_core::i18n::tr;
use fr_core::offers;
use fr_core::plugins::{Choice, Configure, Named, Pick, Plugins, View, method};
use fr_core::programs::{Login, ProgramsAsk};
use fr_core::protocol::{CAP_PLUGINS, CAP_PROGRAMS, CAP_SYSTEM};
use fr_core::tf;
use fr_front::store;
use serde_json::{Value, json};

use crate::app::{Core, CoreError};
use crate::form::FormCell;
use crate::ssh::runtime;

/// 「插件」页。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginList {
    pub plugins: Vec<PluginLine>,
    /// 等着确认的有几个（未确认、文件变了）
    pub waiting: u32,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginLine {
    pub name: String,
    /// 图标：照它提供的第一样
    pub icon: String,
    pub version: String,
    /// 另装的：从哪装的
    pub source: String,
    /// 「常驻」；不是的是空的
    pub resident: String,
    /// 「有新版本」；没有是空的
    pub newer: String,
    /// 能「复制到…」
    pub copy: bool,
    /// 开着同步的，别的主机跟着装、跟着卸：不用再「复制到…」
    pub travels: bool,
    /// 「设置」那一页；没有设置的没有
    pub settings: Option<PluginSettings>,
    /// 做哪家程序（名字）
    pub program: String,
    /// 做哪几个组（「、」连着）
    pub groups: String,
    /// 「内置」，另装的是状态
    pub state: String,
    /// 状态的颜色：`ok`、`warn`、`bad`；空的不上色
    pub tone: String,
    /// 不能用的原因
    pub note: String,
    pub builtin: bool,
    /// 点开看介绍
    pub intro: bool,
    /// 「启用」「重新确认」
    pub enable: Option<EnableAsk>,
    /// 能「停用」
    pub disable: bool,
    /// 能「更新」
    pub update: bool,
    /// 「卸载」前的确认；内置的没有
    pub remove: Option<RemoveAsk>,
    /// 「正在更新…」；没在更新是空的
    pub working: String,
    /// 刚才更新没成的原因
    pub failed: String,
}

/// 插件的设置。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PluginSettings {
    pub title: String,
    pub cells: Vec<FormCell>,
    /// 启用着，必填的还没填全：刚启用的直接打开它
    pub lacks: bool,
}

/// 「复制到…」列的一台主机。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CopyHost {
    pub host: String,
    pub name: String,
    pub can: bool,
    /// 不能选的原因（未连接、已安装哪一版）
    pub note: String,
}

/// 一个会话的一个组这一次由谁提供。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionProvider {
    pub group: String,
    /// 「内置」、插件的名字
    pub by: String,
    /// 内置的是空的
    pub version: String,
}

/// 卸载前的确认框。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoveAsk {
    pub title: String,
    pub body: String,
    /// 「同时删除它保存的数据」那个勾选项上的字；空的不出这一项
    pub data: String,
}

/// 启用前的确认框。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct EnableAsk {
    /// 按钮上的字
    pub label: String,
    /// 等着确认的（未确认、文件变了）
    pub primary: bool,
    /// 先确认；内置的不用，点了就启用，下面几样是空的
    pub asks: bool,
    pub title: String,
    /// 它能做什么、怎么运行、从哪来
    pub body: String,
    /// 确认的是哪一份
    pub digest: String,
}

/// 「AI 程序」页的一家。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProgramLine {
    /// 程序表里的编号（图标按它）
    pub id: String,
    pub name: String,
    /// 装的版本；没装是空的
    pub version: String,
    /// 有新版本时是新版本
    pub latest: String,
    /// `yes`、`no`；不知道、没装是空的
    pub login: String,
    /// 登录的账号、订阅
    pub who: String,
    /// 提供方：「内置」、插件的名字、「仅终端」；主机没有插件这项功能是空的
    pub provider: String,
    /// 能改整家的提供方时：有哪几个可选
    pub choice: Option<ProviderChoice>,
    pub groups: Vec<GroupLine>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProviderChoice {
    /// 选着的那一项的值
    pub picked: String,
    /// 头一项是「自动」，值是空的
    pub options: Vec<ProviderOption>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ProviderOption {
    pub value: String,
    pub label: String,
}

/// 一家程序的一个组由谁提供。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GroupLine {
    /// 组的编号（`session`、`screen`……）
    pub group: String,
    pub label: String,
    /// 由谁做、怎么定的（「内置 · 自动」）；没人做是空的
    pub by: String,
    /// 没人做的原因
    pub missing: String,
}

/// 图标的名字：和介绍页、插件库里的同一个（照它提供的第一样）。
fn icon(plugins: &Plugins, name: &str) -> String {
    let plugin = plugins.plugins.iter().find(|one| one.name == name);
    let kind = plugin.map_or("", |plugin| match plugin.program.is_empty() {
        false => "agent",
        true => (plugin.offers.iter().map(|one| one.what.kind()))
            .find(|kind| !kind.is_empty())
            .unwrap_or_default(),
    });
    offers::icon(kind).to_string()
}

pub(crate) fn plugin_list(plugins: &Plugins) -> PluginList {
    let view: View = plugins.view();
    PluginList {
        waiting: view.waiting as u32,
        plugins: (view.rows.into_iter())
            .map(|row| PluginLine {
                enable: row.enable.map(|enable| {
                    let asks = enable.confirm.is_some();
                    let confirm = enable.confirm.unwrap_or_default();
                    let mut body = vec![confirm.lead];
                    body.extend(confirm.points.iter().map(|point| format!("• {point}")));
                    if !confirm.run.is_empty() {
                        body.push(String::new());
                        body.push(tf!("运行：{run}", run = confirm.run.as_str()));
                    }
                    if !confirm.source.is_empty() {
                        body.push(tf!("来源：{source}", source = confirm.source.as_str()));
                    }
                    EnableAsk {
                        label: enable.label,
                        primary: enable.primary,
                        asks,
                        title: confirm.title,
                        body: body.join("\n"),
                        digest: confirm.digest,
                    }
                }),
                icon: icon(plugins, &row.name),
                name: row.name,
                version: row.version,
                source: row.source,
                resident: row.resident,
                newer: row.newer,
                copy: row.copy,
                travels: row.travels,
                settings: row.settings.map(|settings| PluginSettings {
                    cells: form::cells(&settings.fields, &settings.values, &settings.set)
                        .into_iter()
                        .map(FormCell::from)
                        .collect(),
                    title: settings.title,
                    lacks: settings.lacks,
                }),
                program: row.program,
                groups: row.groups,
                state: row.state,
                tone: row.tone.to_string(),
                note: row.note,
                builtin: row.builtin,
                intro: row.intro,
                disable: row.disable,
                update: row.update,
                remove: row.remove.map(|remove| RemoveAsk {
                    title: remove.title,
                    body: remove.body,
                    data: remove.data,
                }),
                working: String::new(),
                failed: String::new(),
            })
            .collect(),
    }
}

fn choice(choice: &Choice) -> ProviderChoice {
    ProviderChoice {
        picked: choice.picked.clone(),
        options: (choice.options.iter())
            .map(|option| ProviderOption {
                value: option.value.clone(),
                label: option.label.clone(),
            })
            .collect(),
    }
}

impl Core {
    fn plugin_call(&self, host: &str, method: &str, params: Value) -> Result<Plugins, CoreError> {
        let conn = self.live(host)?;
        Ok(runtime().block_on(conn.plugins(method, params))?)
    }

    fn plugin_change(
        &self,
        host: &str,
        method: &str,
        params: Value,
    ) -> Result<PluginList, CoreError> {
        Ok(plugin_list(&self.plugin_call(host, method, params)?))
    }
}

#[uniffi::export]
impl Core {
    /// 主机页有没有「概览」、「AI 程序」「插件」两行：连着、主机有这几项功能。
    pub fn host_extras(&self, host: String) -> Vec<String> {
        let Some(conn) = self.inner.conn_of(&host) else {
            return Vec::new();
        };
        [CAP_SYSTEM, CAP_PROGRAMS, CAP_PLUGINS]
            .into_iter()
            .filter(|cap| conn.can(cap))
            .map(str::to_string)
            .collect()
    }

    /// 此主机上的插件（主机顺带核对一遍各个插件的文件变没变）。
    pub fn plugins(&self, host: String) -> Result<PluginList, CoreError> {
        self.plugin_change(&host, method::LIST, json!({}))
    }

    /// 启用：`digest` 是确认的那一份（[`EnableAsk::digest`]），对不上的不启用。
    pub fn plugin_enable(
        &self,
        host: String,
        name: String,
        digest: String,
    ) -> Result<PluginList, CoreError> {
        let ask = Named {
            name,
            digest,
            ..Named::default()
        };
        self.plugin_change(&host, method::ENABLE, json!(ask))
    }

    /// 存插件的设置：`typed` 是各格里写着的（编号 → 文字）；密码类空着是不改。
    pub fn plugin_configure(
        &self,
        host: String,
        name: String,
        typed: HashMap<String, String>,
    ) -> Result<PluginList, CoreError> {
        let list = self.plugin_call(&host, method::LIST, json!({}))?;
        let one = (list.plugins.iter())
            .find(|one| one.name == name)
            .ok_or_else(|| anyhow::anyhow!(tf!("插件「{name}」未安装", name = name.as_str())))?;
        let values = form::submit(&one.settings, &typed.into_iter().collect(), &one.set)
            .map_err(|err| anyhow::anyhow!(err))?;
        let ask = Configure { name, values };
        self.plugin_change(&host, method::CONFIGURE, json!(ask))
    }

    /// 改插件 `name` 的设置会断开、关闭几个：写在「保存」上面；没有的是空的。
    pub fn plugin_saves(&self, host: String, name: String) -> String {
        let using = (self.inner.conn_of(&host))
            .and_then(|conn| runtime().block_on(conn.plugin_using(&name)).ok());
        using.map_or(String::new(), |using| store::using_note(&using))
    }

    /// 插件 `name` 能复制到哪几台：`host` 以外的各台主机（一起问，等最慢的一台）。
    pub fn plugin_copy_hosts(&self, host: String, name: String) -> Vec<CopyHost> {
        let asks = (self.inner.host_views().0.into_iter())
            .filter(|one| one.id != host)
            .map(|one| {
                let conn = self.inner.conn_of(&one.id);
                let name = name.clone();
                async move {
                    let target = match conn {
                        None => Err(tr("未连接").to_string()),
                        Some(conn) if !conn.can(CAP_PLUGINS) => {
                            Err(tr("对方的常驻进程版本过旧").to_string())
                        }
                        Some(conn) => (conn.plugins(method::LIST, json!({})).await)
                            .map(|list| list.copy_target(&name))
                            .map_err(|err| format!("{err:#}")),
                    };
                    let (can, note) = match target {
                        Ok(target) => (target.can, target.note),
                        Err(note) => (false, note),
                    };
                    CopyHost {
                        host: one.id,
                        name: one.name,
                        can,
                        note,
                    }
                }
            });
        runtime().block_on(futures::future::join_all(asks))
    }

    /// 把插件 `name` 复制到主机 `to`；到了那边是「未确认」。
    pub fn plugin_copy(&self, host: String, name: String, to: String) -> Result<(), CoreError> {
        let (from, to) = (self.live(&host)?, self.live(&to)?);
        let shown = (self.inner.host_views().0.into_iter())
            .find(|one| one.id == host)
            .map_or(host, |one| one.name);
        runtime().block_on(from.plugin_copy(&shown, &name, to))?;
        Ok(())
    }

    /// 会话这一次运行各组由谁提供；里面没有程序、没有插件在做的是空的。
    pub fn session_providers(&self, host: String, session: String) -> Vec<SessionProvider> {
        (self.inner)
            .read_board(&host, |board| {
                let talk = board.info(&session)?.talk.as_ref()?;
                let rows = talk.by.iter().map(|one| {
                    let (group, by) = one.shown();
                    SessionProvider {
                        group,
                        by,
                        version: match one.builtin {
                            true => String::new(),
                            false => one.version.clone(),
                        },
                    }
                });
                Some(rows.collect())
            })
            .flatten()
            .unwrap_or_default()
    }

    /// 各家程序的版本、登录状态和提供方；`refresh` 时不用主机存着的。
    pub fn programs(&self, host: String, refresh: bool) -> Result<Vec<ProgramLine>, CoreError> {
        let conn = self.live(&host)?;
        let status = runtime().block_on(conn.programs_status(&ProgramsAsk { refresh }))?;
        // 主机没有插件这项功能：不写提供方
        let view = match conn.can(CAP_PLUGINS) {
            true => Some(self.plugin_call(&host, method::LIST, json!({}))?.view()),
            false => None,
        };
        let lines = (status.items.iter())
            .map(|state| {
                let installed = !state.version.is_empty();
                let provider = (view.iter())
                    .flat_map(|view| view.providers.iter())
                    .find(|one| one.program == state.program.id);
                ProgramLine {
                    id: state.program.id.to_string(),
                    name: state.program.spec().name.to_string(),
                    version: state.version.clone(),
                    latest: match state.outdated() {
                        true => state.latest.clone(),
                        false => String::new(),
                    },
                    login: match (installed, state.login) {
                        (true, Login::Yes) => "yes",
                        (true, Login::No) => "no",
                        _ => "",
                    }
                    .to_string(),
                    who: [state.account.as_str(), state.plan.as_str()]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · "),
                    provider: match (&view, provider) {
                        (None, _) => String::new(),
                        (Some(_), None) => tr("仅终端").to_string(),
                        (Some(_), Some(one)) => match &one.choice {
                            Some(choice) => choice.label().to_string(),
                            None => one.text.clone(),
                        },
                    },
                    choice: provider.and_then(|one| one.choice.as_ref()).map(choice),
                    groups: (provider.iter())
                        .flat_map(|one| one.groups.iter())
                        .map(|group| GroupLine {
                            group: group.group.clone(),
                            label: group.label.clone(),
                            by: match group.by.is_empty() {
                                true => String::new(),
                                false => format!("{} · {}", group.by, group.why),
                            },
                            missing: group.missing.clone(),
                        })
                        .collect(),
                }
            })
            .collect();
        Ok(lines)
    }

    /// 指定一家程序由哪个插件提供；`plugin` 空着是自动。
    pub fn pick_provider(
        &self,
        host: String,
        program: String,
        plugin: String,
    ) -> Result<(), CoreError> {
        let ask = Pick {
            program,
            group: String::new(),
            plugin,
        };
        self.plugin_call(&host, method::PICK, json!(ask))?;
        Ok(())
    }
}
