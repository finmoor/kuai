//! 一台主机上的插件（[`fr_core::plugins`]）：读到的那一份，改动和几个对话框（启用前的确认、设置、复制、卸载）。
//! 「管理此主机 → 插件」、「AI 程序」页的提供方、插件的页面、标题栏标签的菜单用的是同一份（[`HostPlugins::of`]）。
//!
//! 更新、停用、卸载、改设置会断开它正开着的连接、页面：先说清楚断开哪些。几个一起装、启用的在 [`batch`]。

mod batch;

use std::collections::HashMap;
use std::rc::Rc;

use crate::app_state::AppState;
use crate::{leave, ui};
use fr_core::i18n::{tr, tr_key};
use fr_core::plugins::{
    Configure, Confirm, Named, PluginRow, Plugins, Remove, Source, Spread, Using, View, method,
};
use fr_core::span::Span;
use fr_front::batch::Batch;
use fr_front::store::{StoreWork, store_ask, store_ask_all, using_text};
use futures::channel::oneshot;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

pub struct HostPlugins {
    app: Entity<AppState>,
    key: String,
    /// 主机回的整份，和照它算好的
    list: Option<(Plugins, View)>,
    /// 上一次没读成的原因
    error: Option<String>,
    loading: bool,
    /// 读的时候又要读：正在路上的那份可能是变之前的，读完再读一遍
    again: bool,
    /// 正在等主机做完一个改动：按钮灰着
    busy: bool,
    /// 这一端正在装、正在更新的，和没成的：写在那一行
    works: Vec<StoreWork>,
    /// 「插件」页上勾着的几个和它们做到哪了：各个窗口看的是同一份
    batch: Batch,
    /// 正在逐个做勾着的
    running: bool,
    /// 确认框开在哪个窗口
    asking: Option<AnyWindowHandle>,
    /// 照主机报的第几份读的（[`fr_core::program::turn`]）、第几次变过时读的（自动更新过、别的主机传来的）
    turn: (u64, u64),
    _watch: Subscription,
}

/// 各台主机的，按设备键。
#[derive(Default)]
struct All(HashMap<String, Entity<HostPlugins>>);

impl Global for All {}

/// 对话框关了以后做的事。
pub type After = Rc<dyn Fn(&mut Window, &mut App)>;

impl HostPlugins {
    /// 主机 `key` 的那一份；第一次用到时建，先读一遍。
    pub fn of(app: &Entity<AppState>, key: &str, cx: &mut App) -> Entity<HostPlugins> {
        if let Some(one) = cx.default_global::<All>().0.get(key) {
            return one.clone();
        }
        let one = cx.new(|cx| {
            let mut this = HostPlugins {
                app: app.clone(),
                key: key.to_string(),
                list: None,
                error: None,
                loading: false,
                again: false,
                busy: false,
                works: Vec::new(),
                batch: Batch::default(),
                running: false,
                asking: None,
                turn: Self::now(app, key, cx),
                _watch: cx.observe(app, |this: &mut HostPlugins, _, cx| this.follow(cx)),
            };
            this.load(cx);
            this
        });
        let all = cx.default_global::<All>();
        all.0.insert(key.to_string(), one.clone());
        one
    }

    fn now(app: &Entity<AppState>, key: &str, cx: &App) -> (u64, u64) {
        let sync = app.read(cx).machine(key).map_or(0, |own| own.store.sync);
        (fr_core::program::turn(), sync)
    }

    /// 主机上的插件在别处改了（另一端、命令行）：再读一遍。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let turn = Self::now(&self.app, &self.key, cx);
        if std::mem::replace(&mut self.turn, turn) != turn && self.list.is_some() {
            self.load(cx);
        }
    }

    /// 读到的那一份；没读到是 None。
    pub fn view(&self) -> Option<&View> {
        self.list.as_ref().map(|(_, view)| view)
    }

    /// 主机回的整份。
    pub fn plugins(&self) -> Option<&Plugins> {
        self.list.as_ref().map(|(list, _)| list)
    }

    /// 没读成的原因；读到过的是 None（留着上次的）。
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref().filter(|_| self.list.is_none())
    }

    pub fn row(&self, name: &str) -> Option<&PluginRow> {
        self.view()?.rows.iter().find(|row| row.name == name)
    }

    pub fn busy(&self) -> bool {
        self.busy || self.running
    }

    pub fn works(&self) -> &[StoreWork] {
        &self.works
    }

    /// 取走更新没成的几个的原因。
    pub fn take_failed(&mut self) -> Vec<String> {
        let failed = |one: &mut StoreWork| one.update && !one.error.is_empty();
        self.works
            .extract_if(.., failed)
            .map(|one| one.error)
            .collect()
    }

    fn take(&mut self, list: Plugins) {
        let view = list.view();
        self.list = Some((list, view));
        self.error = None;
    }

    /// 一个改动做完了，回的是 `list`。还有一次读在路上的，它可能是改之前的：读完再读一遍。
    fn changed(&mut self, list: Plugins) {
        self.again |= self.loading;
        self.take(list);
    }

    /// 问主机（它顺带核对一遍各个插件的文件变没变）；读到之前留着上次的。
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            self.again = true;
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.list = None;
            self.error = Some(tr("主机未连接").to_string());
            cx.notify();
            return;
        };
        self.loading = true;
        let ask = conn.plugins(method::LIST, json!({}));
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match got {
                    Ok(list) => this.take(list),
                    Err(err) => {
                        this.list = None;
                        this.error = Some(format!("{err:#}"));
                    }
                }
                if std::mem::take(&mut this.again) {
                    this.load(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 让主机做一个改动（回的是改完以后的整份）；出错弹一条不自动消失的通知，再读一遍。
    pub fn run(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let asking = self.ask(method, params, cx);
        leave::wait(asking, window, cx, |_, got, window, cx| {
            if let Err(err) = got {
                window.push_notification(crate::failure::from_text(&err), cx);
            }
        });
    }

    /// 让主机做一个改动，等它回话。没连着、正在做别的也回原因。各窗口共用这一份：点的那个窗口关了，
    /// 结果照收。
    fn ask(
        &mut self,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) -> Task<Result<(), String>> {
        if self.busy() {
            return Task::ready(Err(tr("正在执行其他插件操作。请稍后重试。").to_string()));
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return Task::ready(Err(tr("主机未连接").to_string()));
        };
        self.busy = true;
        cx.notify();
        let ask = conn.plugins(method, params);
        let (told, heard) = oneshot::channel();
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            let got = this.update(cx, |this, cx| {
                this.busy = false;
                cx.notify();
                match got {
                    Ok(list) => {
                        this.changed(list);
                        Ok(())
                    }
                    Err(err) => {
                        log::warn!("Plugin method {method} failed: {err:#}");
                        this.load(cx);
                        Err(format!("{err:#}"))
                    }
                }
            });
            told.send(got.unwrap_or(Ok(()))).ok();
        })
        .detach();
        cx.background_executor()
            .spawn(async move { heard.await.unwrap_or(Ok(())) })
    }

    /// 正在做 `name`：它那一行转着。已经在做的是 false。
    fn begin(&mut self, name: &str, source: &str, update: bool, live: bool) -> bool {
        let doing = |one: &StoreWork| one.name == name && one.error.is_empty();
        if self.works.iter().any(doing) {
            return false;
        }
        self.works.retain(|one| one.name != name);
        self.works.push(StoreWork {
            name: name.to_string(),
            source: source.to_string(),
            update,
            error: match live {
                true => String::new(),
                false => tr("主机未连接").to_string(),
            },
        });
        true
    }

    /// 装、更新一个：别的按钮不用等它；没成的原因写在它那一行。`source` 见 [`StoreWork::source`]。
    fn work(
        &mut self,
        name: &str,
        source: &str,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
    ) {
        let conn = self.app.read(cx).live_conn(&self.key);
        if !self.begin(name, source, method == method::UPDATE, conn.is_some()) {
            return;
        }
        let name = name.to_string();
        cx.notify();
        let Some(conn) = conn else {
            return;
        };
        let ask = conn.plugins(method, params);
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| this.finish(&name, method, got, cx))
                .ok();
        })
        .detach();
    }

    /// `name` 做完了。
    fn finish(
        &mut self,
        name: &str,
        method: &str,
        got: anyhow::Result<Plugins>,
        cx: &mut Context<Self>,
    ) {
        match got {
            Ok(list) => {
                self.works.retain(|one| one.name != name);
                self.changed(list);
            }
            Err(err) => {
                log::warn!("Plugin {name}, method {method} failed: {err:#}");
                if let Some(one) = self.works.iter_mut().find(|one| one.name == name) {
                    one.error = format!("{err:#}");
                }
                self.load(cx);
            }
        }
        cx.notify();
    }

    /// 装插件源 `source`（[`fr_core::library::Origin::url`]）里的 `name`。
    pub fn install(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        let ask = json!(Source {
            store: name.to_string(),
            source: source.to_string(),
            ..Source::default()
        });
        self.work(name, source, method::ADD, ask, cx);
    }

    /// 插件 `name` 现在开着的；问不到当作没有。
    fn using(&self, name: &str, cx: &App) -> impl Future<Output = Using> + use<> {
        let asking = (self.app.read(cx).live_conn(&self.key)).map(|conn| conn.plugin_using(name));
        async move {
            match asking {
                None => Using::default(),
                Some(asking) => asking.await.unwrap_or_else(|err| {
                    log::warn!("Could not list active plugins: {err:#}");
                    Using::default()
                }),
            }
        }
    }

    /// 有开着的连接、页面才先问一句，写明断开哪几个；没有的直接做。
    fn may_close(
        &mut self,
        name: String,
        what: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl Fn(&mut Self, &str, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let using = self.using(&name, cx);
        cx.spawn_in(window, async move |this, cx| {
            let using = using.await;
            this.update_in(cx, |this, window, cx| {
                let ask = (this.plugins()).and_then(|all| store_ask(all, &name, what, &using));
                let Some(ask) = ask else {
                    return go(this, &name, window, cx);
                };
                let this = cx.entity().downgrade();
                let (title, body) = (ask.title, ask.body);
                ui::confirm_in(
                    title,
                    body,
                    ask.button,
                    false,
                    window,
                    cx,
                    move |window, cx| {
                        this.update(cx, |this, cx| go(this, &name, window, cx)).ok();
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// 插件 `name` 改成用在 `span` 这几台上；这台不再用的，有开着的先问一句。
    pub fn spread(
        &mut self,
        name: String,
        span: Span,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = self.row(&name).is_some_and(|row| row.disable);
        let here = span.on(self.app.read(cx).machine_id(&self.key));
        let ask = json!(Spread {
            name: name.clone(),
            span
        });
        match on && !here {
            true => self.may_close(name, "disable", window, cx, move |this, _, window, cx| {
                this.run(method::SPAN, ask.clone(), window, cx)
            }),
            false => self.run(method::SPAN, ask, window, cx),
        }
    }

    /// 停用插件 `name`。
    pub fn disable(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.may_close(name, "disable", window, cx, |this, name, window, cx| {
            this.run(method::DISABLE, named(name, ""), window, cx)
        });
    }

    /// 更新插件 `name`；没成的原因写在它那一行、介绍里。
    pub fn update(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.may_close(name, "update", window, cx, |this, name, _, cx| {
            let ask = json!(Source {
                name: name.to_string(),
                ..Source::default()
            });
            this.work(name, "", method::UPDATE, ask, cx)
        });
    }

    /// 一起更新 `names`，一个一个来；要断开连接的合在一起先问一句。没成的原因写在各自那一行。
    pub fn update_all(&mut self, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let asking: Vec<_> = names.iter().map(|name| self.using(name, cx)).collect();
        cx.spawn_in(window, async move |this, cx| {
            let mut using = Using::default();
            for one in asking {
                using.items.extend(one.await.items);
            }
            this.update_in(cx, |this, window, cx| {
                let Some(ask) = store_ask_all(names.len() as u32, &using) else {
                    return this.update_each(names, cx);
                };
                let this = cx.entity().downgrade();
                let go = move |_: &mut Window, cx: &mut App| {
                    let names = names.clone();
                    this.update(cx, |this, cx| this.update_each(names, cx)).ok();
                };
                ui::confirm_in(ask.title, ask.body, ask.button, false, window, cx, go);
            })
            .ok();
        })
        .detach();
    }

    fn update_each(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        let live = self.app.read(cx).live_conn(&self.key);
        let names: Vec<String> = (names.into_iter())
            .filter(|name| self.begin(name, "", true, live.is_some()))
            .collect();
        cx.notify();
        let Some(conn) = live else { return };
        cx.spawn(async move |this, cx| {
            for name in names {
                let ask = json!(Source {
                    name: name.clone(),
                    ..Source::default()
                });
                let got = conn.plugins(method::UPDATE, ask).await;
                let done = this.update(cx, |this, cx| this.finish(&name, method::UPDATE, got, cx));
                if done.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// 启用前的确认：它能做什么、怎么运行、从哪来。回车不算，要点「启用」。内置的不用确认，直接启用。
    pub fn enable_dialog(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(enable) = self.row(name).and_then(|row| row.enable.clone()) else {
            return;
        };
        let name = name.to_string();
        let Some(confirm): Option<Confirm> = enable.confirm else {
            return self.enable(&name, "", window, cx);
        };
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let field = |label: &'static str, value: &str| {
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(52.))
                            .flex_none()
                            .text_color(muted)
                            .child(tr(label)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .font_family(mono.clone())
                            .child(value.to_string()),
                    )
            };
            let (page, name, digest) = (page.clone(), name.clone(), confirm.digest.clone());
            dialog
                .title(confirm.title.clone())
                .w(px(520.))
                .on_ok(|_, _, _| false)
                .child(
                    v_flex()
                        .gap(px(8.))
                        .text_sm()
                        .child(div().whitespace_normal().child(confirm.lead.clone()))
                        .child(points(&confirm.points, muted))
                        .when(!confirm.run.is_empty(), |body| {
                            body.child(field(tr_key("运行"), &confirm.run))
                        })
                        .when(!confirm.source.is_empty(), |body| {
                            body.child(field(tr_key("来源"), &confirm.source))
                        }),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").primary().label(tr("启用")).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                page.update(cx, |page, cx| page.enable(&name, &digest, window, cx))
                                    .ok();
                            },
                        )),
                )
        });
    }

    /// 启用；必填的设置还没填的，接着打开它。
    fn enable(&mut self, name: &str, digest: &str, window: &mut Window, cx: &mut Context<Self>) {
        let asking = self.ask(method::ENABLE, named(name, digest), cx);
        let name = name.to_string();
        leave::wait(asking, window, cx, move |this, got, window, cx| {
            if let Err(err) = got {
                window.push_notification(crate::failure::from_text(&err), cx);
                return;
            }
            let settings = this.row(&name).and_then(|row| row.settings.as_ref());
            if settings.is_some_and(|settings| settings.lacks) && !window.has_active_dialog(cx) {
                this.settings_dialog(&name, None, window, cx);
            }
        });
    }

    /// 「设置」：清单里声明的几样；存下后插件照新的重新起。`after`：关了以后（存好了、没改）接着做的。
    pub fn settings_dialog(
        &mut self,
        name: &str,
        after: Option<After>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = self.row(name).and_then(|row| row.settings.clone()) else {
            return;
        };
        let using = self.using(name, cx);
        let host = cx.entity();
        let page = host.downgrade();
        let asked = name.to_string();
        let save = move |values: fr_core::form::Values, cx: &mut App| {
            let ask = json!(Configure {
                name: asked.clone(),
                values,
            });
            page.update(cx, |page, cx| page.ask(method::CONFIGURE, ask, cx))
                .unwrap_or(Task::ready(Ok(())))
        };
        let at = (self.app.clone(), self.key.clone());
        crate::plugins_settings::open(at, name, settings, using, save, after, window, cx);
    }

    /// 卸载前的确认：删什么；它存过数据的多一个勾选项（默认不删）。回车不算。
    pub fn remove_dialog(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.row(name).and_then(|row| row.remove.clone()) else {
            return;
        };
        let (name, mut confirm): (String, Remove) = (name.to_string(), confirm);
        if self.row(&name).is_some_and(|row| !row.alone) {
            confirm.body = crate::sync::with_also(&self.app, &self.key, confirm.body, cx);
        }
        let page = cx.entity().downgrade();
        let data = Rc::new(std::cell::Cell::new(false));
        // 断开哪些：问到了写在前面
        let closes = Rc::new(std::cell::RefCell::new(String::new()));
        let (using, said) = (self.using(&name, cx), closes.clone());
        cx.spawn_in(window, async move |_, cx| {
            let text = using_text(&using.await);
            cx.update(|window, _| {
                *said.borrow_mut() = text;
                window.refresh();
            })
            .ok();
        })
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            let data_box = (!confirm.data.is_empty()).then(|| {
                let data = data.clone();
                Checkbox::new("plugin-remove-data")
                    .label(confirm.data.clone())
                    .checked(data.get())
                    .on_click(move |checked: &bool, window, _| {
                        data.set(*checked);
                        window.refresh();
                    })
            });
            let body = format!("{}{}", closes.borrow(), confirm.body);
            let (page, name, data) = (page.clone(), name.clone(), data.clone());
            dialog
                .title(confirm.title.clone())
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .child(
                    v_flex()
                        .gap_3()
                        .text_sm()
                        .child(div().whitespace_normal().child(body))
                        .children(data_box),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .with_variant(ButtonVariant::Danger)
                                .label(tr("卸载"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let ask = json!(Named {
                                        name: name.clone(),
                                        data: data.get(),
                                        ..Named::default()
                                    });
                                    page.update(cx, |page, cx| {
                                        page.run(method::REMOVE, ask, window, cx)
                                    })
                                    .ok();
                                }),
                        ),
                )
        });
    }
}

/// 启用后能做什么，一条一行。
fn points(all: &[String], muted: Hsla) -> Div {
    let lines = all.iter().map(|point| {
        h_flex()
            .items_start()
            .gap(px(8.))
            .child(div().flex_none().text_color(muted).child("•"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(point.clone()),
            )
    });
    v_flex().gap(px(3.)).children(lines)
}

pub fn named(name: &str, digest: &str) -> Value {
    json!(Named {
        name: name.to_string(),
        digest: digest.to_string(),
        ..Named::default()
    })
}
