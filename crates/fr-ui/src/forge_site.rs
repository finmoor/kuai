//! 托管平台的几个对话框（同网页 `ManageForges.tsx`）：添加一个主机名、改一个，头一次用到时问它是哪种平台，要令牌的
//! 顺手填上。「管理此主机 › 托管平台」、Git 页的合并请求、「在网页上查看」都用它。指定的存在那台主机上。

use std::collections::HashMap;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::forge::{Board, Kind, SetAsk};
use fr_core::hosting;
use fr_core::i18n::tr;
use fr_core::ledger;
use fr_core::library::{ListAsk, Listed, Listing};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::hooks::PluginPlace;
use crate::leave::{self, Filling, Leave};
use crate::plugin_form::{self, Changed, Layout, PluginForm, Source};
use crate::plugin_host::HostPlugins;
use crate::{failure, hooks, ui};

/// 这台电脑现在几点。
pub fn clock() -> fr_front::forge::Clock {
    let now = chrono::Local::now();
    fr_front::forge::Clock {
        now: now.timestamp_millis().max(0) as u64,
        zone: now.offset().local_minus_utc() / 60,
    }
}

/// 开哪一个。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Add,
    Edit,
    /// 头一次用到：是哪种平台
    Ask,
}

/// 改好了。
pub struct Settled {
    /// 指定的是哪种平台；删掉了的是空的
    pub forge: String,
    /// 改完以后的整份
    pub board: Board,
}

type Done = Box<dyn FnOnce(Settled, &mut Window, &mut App)>;

/// 先读主机 `key` 的清单再打开；取消了的不叫 `done`。`host`：改、问的是哪个主机名。
pub fn open(
    app: &Entity<AppState>,
    key: &str,
    which: Which,
    host: &str,
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Settled, &mut Window, &mut App) + 'static,
) {
    let Some(conn) = app.read(cx).live_conn(key) else {
        window.push_notification(failure::from_text(tr("主机未连接")), cx);
        return;
    };
    let (app, key, host) = (app.clone(), key.to_string(), host.to_string());
    let read = conn.forges(false);
    window
        .spawn(cx, async move |cx| {
            let got = read.await;
            cx.update(|window, cx| match got {
                Ok(board) => show(app, key, which, host, board, Box::new(done), window, cx),
                Err(err) => window.push_notification(failure::from_text(&format!("{err:#}")), cx),
            })
            .ok();
        })
        .detach();
}

#[allow(clippy::too_many_arguments)]
fn show(
    app: Entity<AppState>,
    key: String,
    which: Which,
    host: String,
    board: Board,
    done: Done,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match which {
        Which::Add => tr("添加托管平台").to_string(),
        Which::Edit => tf!("编辑 {host}", host = host.as_str()),
        Which::Ask => tf!("{host} 使用哪种托管平台？", host = host.as_str()),
    };
    let saved = which == Which::Edit && board.site(&host).is_some_and(|site| site.saved);
    let form = cx.new(|cx| SiteForm::new(app, key, which, host, board, done, window, cx));
    let leave = {
        let form = form.clone();
        Leave::new(move |cx| form.read(cx).filling(cx))
    };
    let room = window.viewport_size().height;
    window.open_dialog(cx, move |dialog, window, cx| {
        let (save, enter, remove) = (form.clone(), form.clone(), form.clone());
        form.update(cx, |form, cx| form.focus_once(window, cx));
        let ready = form.read(cx).ready(cx);
        leave
            .on(dialog, cx)
            .title(title.clone())
            .w(px(480.))
            .on_ok(move |_, window, cx| {
                enter.update(cx, |form, cx| form.save(window, cx));
                false
            })
            .child(
                // 窗口矮时表单在里面滚，按钮留在下面
                div()
                    .id("forge-form")
                    .max_h((room - px(210.)).max(px(200.)))
                    .overflow_y_scroll()
                    .child(form.clone()),
            )
            .footer(
                DialogFooter::new()
                    .when(saved, |footer| {
                        footer.child(
                            Button::new("forge-delete")
                                .ghost()
                                .danger()
                                .label(tr("删除"))
                                .disabled(form.read(cx).waiting)
                                .on_click(move |_, window, cx| {
                                    remove.update(cx, |form, cx| form.ask_remove(window, cx))
                                }),
                        )
                    })
                    .child(div().flex_1())
                    .child(leave.button("cancel", cx))
                    .child(
                        Button::new("ok")
                            .primary()
                            .label(match which {
                                Which::Add => tr("添加"),
                                Which::Edit => tr("保存"),
                                Which::Ask => tr("确定"),
                            })
                            .disabled(!ready)
                            .on_click(move |_, window, cx| {
                                save.update(cx, |form, cx| form.save(window, cx))
                            }),
                    ),
            )
    });
}

/// 只能打开网页的平台，插件库里有认得它的插件：没装的去装，装着没启用的去管理。
pub struct PluginFor {
    pub name: String,
    /// 哪个插件源里的
    pub source: String,
    pub had: bool,
}

impl PluginFor {
    /// 它的介绍。
    pub fn place(&self) -> PluginPlace {
        PluginPlace::Intro {
            name: self.name.clone(),
            source: match self.had {
                true => String::new(),
                false => self.source.clone(),
            },
            had: self.had,
        }
    }
}

pub fn plugin_for(kind: &Kind, listing: &Listing, plugins: &HostPlugins) -> Option<PluginFor> {
    if !kind.features.is_empty() {
        return None;
    }
    let one = plugin_of(&kind.name, listing)?;
    Some(PluginFor {
        had: plugins.row(&one.item.name).is_some(),
        name: one.item.name.clone(),
        source: one.source.clone(),
    })
}

/// 目录里认得托管平台 `forge`（平台的名字）的插件。
fn plugin_of<'a>(forge: &str, listing: &'a Listing) -> Option<&'a Listed> {
    let knows = |given: &fr_core::library::Given| given.kind == "forge" && given.name == forge;
    (listing.plugins.iter()).find(|one| one.blocked.is_empty() && one.item.offers.iter().any(knows))
}

struct SiteForm {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    which: Which,
    /// 改、问的是哪个主机名；添加时在框里填
    host: String,
    typed: Entity<InputState>,
    board: Board,
    /// 选了哪种平台；还没选是空的，照主机名猜
    picked: String,
    /// 各种平台要填的：换来换去填着的都在
    forms: HashMap<String, Entity<PluginForm>>,
    plugins: Entity<HostPlugins>,
    listing: Listing,
    /// 正在等主机
    waiting: bool,
    /// 没填对、没存成的原因
    bad: Option<SharedString>,
    done: Option<Done>,
    focused: bool,
    _subscriptions: Vec<Subscription>,
}

impl SiteForm {
    #[allow(clippy::too_many_arguments)]
    fn new(
        app: Entity<AppState>,
        key: String,
        which: Which,
        host: String,
        board: Board,
        done: Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let typed =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("例如 git.example.com")));
        let plugins = HostPlugins::of(&app, &key, cx);
        let subscriptions = vec![
            // 还没选平台的照主机名猜，跟着填的变
            cx.subscribe_in(
                &typed,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.bad = None;
                        this.fit(window, cx);
                    }
                },
            ),
            cx.observe(&plugins, |_, _, cx| cx.notify()),
        ];
        if let Some(conn) = app.read(cx).live_conn(&key) {
            read_store(&conn, cx, |this: &mut Self, listing| this.listing = listing);
        }
        let picked = (board.site(&host)).map_or(String::new(), |site| site.forge.clone());
        let mut this = Self {
            app,
            key,
            which,
            host,
            typed,
            board,
            picked,
            forms: HashMap::new(),
            plugins,
            listing: Listing::default(),
            waiting: false,
            bad: None,
            done: Some(done),
            focused: false,
            _subscriptions: subscriptions,
        };
        this.fit(window, cx);
        this
    }

    /// 打开时光标在网址框里。
    fn focus_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.focused, true) && self.which == Which::Add {
            self.typed.focus_handle(cx).focus(window, cx);
        }
    }

    fn host(&self, cx: &App) -> String {
        match self.which {
            Which::Add => self.typed.read(cx).value().trim().to_string(),
            _ => self.host.clone(),
        }
    }

    /// 现在是哪种平台。
    fn forge(&self, cx: &App) -> String {
        match self.picked.is_empty() {
            true => fr_front::forge::guess(&self.host(cx), &self.board.kinds),
            false => self.picked.clone(),
        }
    }

    fn ready(&self, cx: &App) -> bool {
        !self.waiting && !self.host(cx).is_empty()
    }

    /// 填到哪了，见 [`Leave`]。
    fn filling(&self, cx: &App) -> Filling {
        let was = (self.board.site(&self.host)).map_or("", |site| site.forge.as_str());
        let form = self.forms.get(&self.forge(cx));
        Filling {
            changed: self.picked != was
                || !self.typed.read(cx).value().trim().is_empty()
                || form.is_some_and(|form| form.read(cx).edited(cx)),
            saving: self.waiting,
        }
    }

    fn pick(&mut self, forge: String, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = forge;
        self.bad = None;
        self.fit(window, cx);
    }

    /// 这种平台要填的几格：头一次选到时建。
    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let forge = self.forge(cx);
        if self.forms.contains_key(&forge) {
            return;
        }
        let Some(kind) = self
            .board
            .kind(&forge)
            .filter(|kind| !kind.fields.is_empty())
        else {
            return;
        };
        let site = (self.board.site(&self.host)).filter(|site| site.forge == forge);
        let (values, set) = site.map_or_else(Default::default, |site| {
            (site.values.clone(), site.set.clone())
        });
        let fields = kind.fields.clone();
        let source = Source::of("forge", &forge, &self.host);
        let (app, key) = (self.app.clone(), self.key.clone());
        let form = cx.new(|cx| {
            PluginForm::new(&fields, &values, &set, Layout::Stack, window, cx).on_host(
                &app,
                &key,
                Some(source),
                true,
                cx,
            )
        });
        self._subscriptions
            .push(cx.subscribe(&form, |this, _, _: &Changed, cx| {
                this.bad = None;
                cx.notify();
            }));
        self.forms.insert(forge, form);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forge = self.forge(cx);
        if !self.ready(cx) || forge.is_empty() {
            return;
        }
        let values = match self.forms.get(&forge).map(|form| form.read(cx).submit(cx)) {
            None => Default::default(),
            Some(Ok(values)) => values,
            Some(Err(problem)) => {
                self.bad = Some(problem.into());
                cx.notify();
                return;
            }
        };
        let ask = SetAsk {
            host: self.host(cx),
            forge: forge.clone(),
            values,
        };
        self.act(forge, move |conn| conn.set_forge(&ask), window, cx);
    }

    fn ask_remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (this, host) = (cx.entity().downgrade(), self.host.clone());
        let body = tf!(
            "将删除 {host} 的设置和令牌，此操作无法撤销。",
            host = host.as_str()
        );
        let key = ledger::key(ledger::FORGE, &host);
        let body = crate::sync::with_also(&self.app, &self.key, &key, body, cx);
        ui::confirm_in(
            tr("删除托管平台？").to_string(),
            body,
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                let host = host.clone();
                this.update(cx, |this, cx| {
                    this.act(
                        String::new(),
                        move |conn| conn.delete_forge(&host),
                        window,
                        cx,
                    )
                })
                .ok();
            },
        );
    }

    /// 让主机改，改成了关掉对话框。
    fn act<F: Future<Output = anyhow::Result<Board>> + 'static>(
        &mut self,
        forge: String,
        ask: impl FnOnce(&Arc<Connection>) -> F,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waiting {
            return;
        }
        cx.notify();
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.bad = Some(tr("主机未连接").into());
            return;
        };
        self.waiting = true;
        self.bad = None;
        let ask = ask(&conn);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            let done = this.update(cx, |this, cx| {
                cx.notify();
                this.waiting = false;
                match got {
                    Ok(board) => Some((this.done.take()?, board)),
                    Err(err) => {
                        this.bad = Some(format!("{err:#}").into());
                        None
                    }
                }
            });
            if let Ok(Some((done, board))) = done {
                cx.update(|window, cx| {
                    window.close_dialog(cx);
                    done(Settled { forge, board }, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    /// 只能打开网页的平台说一声，有插件的带上去装、去管理。
    fn only_web(&self, kind: &Kind, cx: &mut Context<Self>) -> Option<Div> {
        if !kind.features.is_empty() {
            return None;
        }
        let text = match kind.key == hosting::OTHER {
            true => tr("仅支持打开仓库首页。"),
            false => tr("仅支持打开网页。"),
        };
        let plugin = plugin_for(kind, &self.listing, self.plugins.read(cx));
        let link = plugin.map(|plugin| {
            let label = match plugin.had {
                true => tr("管理插件").to_string(),
                false => tf!("安装插件「{name}」", name = plugin.name.as_str()),
            };
            Button::new("forge-plugin")
                .link()
                .xsmall()
                .p_0()
                .h_auto()
                .label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let (key, place) = (this.key.clone(), plugin.place());
                    leave::go(this.filling(cx), window, cx, move |window, cx| {
                        window.close_dialog(cx);
                        hooks::plugin_place(&key, place.clone(), window, cx);
                    });
                }))
        });
        Some(
            h_flex()
                .flex_wrap()
                .gap(px(6.))
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .children(link),
        )
    }
}

/// 读主机的插件库目录：读不成当没有。
pub fn read_store<T: 'static>(
    conn: &Arc<Connection>,
    cx: &mut Context<T>,
    take: impl FnOnce(&mut T, Listing) + 'static,
) {
    let read = conn.plugin_store(&ListAsk::default());
    cx.spawn(async move |this, cx| {
        if let Ok(listing) = read.await {
            this.update(cx, |this, cx| {
                take(this, listing);
                cx.notify();
            })
            .ok();
        }
    })
    .detach();
}

impl Render for SiteForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, accent, danger) = (
            theme.muted_foreground,
            theme.list_hover,
            theme.primary,
            theme.danger,
        );
        let forge = self.forge(cx);
        let kind = self.board.kind(&forge).cloned();
        let form = self.forms.get(&forge).cloned();
        let mut body = v_flex().gap(px(12.)).text_sm();
        if self.which == Which::Ask {
            let rows: Vec<AnyElement> =
                (self.board.kinds.iter().enumerate())
                    .map(|(ix, one)| {
                        let (on, key) = (one.key == forge, one.key.clone());
                        h_flex()
                            .id(("forge-kind", ix))
                            .test_support()
                            .gap(px(10.))
                            .px(px(12.))
                            .py(px(7.))
                            .rounded(px(10.))
                            .when(on, |row| row.bg(cx.theme().list_active))
                            .when(!on, |row| row.hover(|s| s.bg(hover)))
                            .cursor_pointer()
                            .child(div().flex_none().size(px(14.)).rounded_full().map(
                                |dot| match on {
                                    true => dot.border_4().border_color(accent),
                                    false => dot.border_1().border_color(muted),
                                },
                            ))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(one.name.clone()),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick(key.clone(), window, cx)
                            }))
                            .into_any_element()
                    })
                    .collect();
            body = body
                .child(
                    div()
                        .text_color(muted)
                        .child(tr("「其他」仅支持打开仓库首页。")),
                )
                .child(v_flex().gap(px(6.)).children(rows))
                .children(form);
        } else {
            let this = cx.entity().downgrade();
            let kinds: Vec<(String, String)> = (self.board.kinds.iter())
                .map(|one| (one.key.clone(), one.name.clone()))
                .collect();
            let picked = forge.clone();
            let name = (kind.as_ref()).map_or(String::new(), |kind| kind.name.clone());
            let picker = Button::new("forge-kind-pick")
                .secondary()
                .w_full()
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .child(name)
                        .child(ui::icon_small(IconName::ChevronDown).text_color(muted)),
                )
                .dropdown_menu(move |mut menu, _, _| {
                    for (key, name) in &kinds {
                        let (this, key) = (this.clone(), key.clone());
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(key == picked)
                                .on_click(move |_, window, cx| {
                                    let key = key.clone();
                                    this.update(cx, |this, cx| this.pick(key, window, cx)).ok();
                                }),
                        );
                    }
                    menu
                });
            body = body
                .when(self.which == Which::Add, |body| {
                    body.child(plugin_form::stacked(
                        tr("网址"),
                        Input::new(&self.typed).aria_label(tr("网址")),
                        cx,
                    ))
                })
                .child(plugin_form::stacked(tr("平台"), picker, cx))
                .children(form)
                .children(kind.as_ref().and_then(|kind| self.only_web(kind, cx)));
        }
        body.children(self.bad.clone().map(|text| {
            div()
                .id("forge-bad")
                .test_support()
                .text_color(danger)
                .whitespace_normal()
                .child(text)
        }))
    }
}

#[cfg(test)]
mod tests {
    use fr_core::library::{Given, Item, Listed, Listing};

    use super::plugin_of;

    #[test]
    fn 照平台的名字找插件_装不了的不算() {
        let one = |name: &str, forge: &str, blocked: &str| Listed {
            item: Item {
                name: name.into(),
                offers: vec![Given {
                    kind: "forge".into(),
                    name: forge.into(),
                    ..Given::default()
                }],
                ..Item::default()
            },
            blocked: blocked.into(),
            ..Listed::default()
        };
        let listing = Listing {
            plugins: vec![
                one("old", "GitLab", "此主机不支持"),
                one("gitlab", "GitLab", ""),
            ],
            ..Listing::default()
        };
        let name = |forge: &str| plugin_of(forge, &listing).map(|one| one.item.name.as_str());
        assert_eq!(name("GitLab"), Some("gitlab"));
        assert_eq!(name("Gitea"), None);
    }
}
