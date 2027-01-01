//! 「设置 → 插件」（见 [`fr_core::plugins`]）：「已安装」是此主机上的插件，启用（先确认）、停用、更新、
//! 设置、复制、卸载；「插件库」和介绍在 [`store`]，几个一起装、启用在 [`batch`]。「AI 程序」页的提供方读的也是
//! 同一份（[`PluginsPage::view`]），经这里改（[`PluginsPage::pick`]）。
//!
//! 键盘：Tab 在各行、各张卡片和它们的按钮之间走，Enter 打开介绍，空格勾选。

mod batch;
mod shots;
mod store;

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::ledger::{self, Class};
use fr_core::library::Listing;
use fr_core::plugins::{Pick, PluginRow, Plugins, Source, View, method};
use fr_core::sync_view::Odd;
use fr_core::tf;
use fr_front::store::{InstalledRow, installed_view};
use fr_ui::app_state::AppState;
use fr_ui::hooks::PluginPlace;
use fr_ui::images::KeptImage;
use fr_ui::strip::{Chosen, Strip};
use fr_ui::sync::HostSync;
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::plugin_host::HostPlugins;
use batch::{Tick, UNDER};
use shots::Shots;

/// 窗口宽过它：介绍分两栏
const WIDE: f32 = 1100.;

/// 看的是哪一页。
#[derive(Clone, PartialEq, Eq)]
enum Shown {
    Installed,
    Store,
    /// 一个插件的介绍；`source` 是哪个来源里的，空的先看装着的；`store` 是从插件库来的，返回到那里
    Intro {
        name: String,
        source: String,
        store: bool,
    },
}

pub struct PluginsPage {
    app: Entity<AppState>,
    host: Entity<HostPlugins>,
    /// 哪台主机
    key: String,
    /// 上一次读的时候是哪条连接：重连上了再读
    conn: Weak<Connection>,
    shown: Shown,
    /// 读到的目录；还没读到过是 None
    listing: Option<Listing>,
    /// 正在读目录
    reading: bool,
    /// 读的路上来源加了、移除了：那一份里没有，读完再要一遍
    again: bool,
    /// 搜索框，「已安装」和插件库同一个。搜索的字、选着的用途、滚到哪了，看完介绍回来还在
    find: Option<Entity<InputState>>,
    tag: String,
    /// 「已安装」选着的用途
    mine: String,
    /// 选着的来源（地址）；空的是全部
    from: String,
    /// 插件库上面那一排来源
    origins: Entity<Strip>,
    scrolled: Point<Pixels>,
    /// 外面那一块的滚动（归「管理此主机」页）
    scroll: ScrollHandle,
    /// 读到的说明，按名字、版本记着
    intros: HashMap<String, store::Read>,
    /// 读过（正在读）说明的是哪个
    asked: Option<String>,
    /// 配图，各台主机共用一份
    shots: Entity<Shots>,
    /// 介绍里点开的：第几张，和正画着的那张
    zoom: Option<(usize, Option<KeptImage>)>,
    /// 内容那一列多宽：排版时量的，头一次画之前是 0
    room: f32,
    /// 键盘走得到的各处，和上一次滚到了哪一处（见 [`batch::Stop`]）
    stops: HashMap<String, FocusHandle>,
    led: String,
    /// 整页：点了一行打开介绍，那一行没了，焦点放到它上面，接着按 Tab 从页首开始走
    inside: FocusHandle,
    _watch: [Subscription; 4],
}

impl PluginsPage {
    pub fn new(
        app: Entity<AppState>,
        key: &str,
        scroll: ScrollHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let host = HostPlugins::of(&app, key, cx);
        host.update(cx, |host, cx| host.load(cx));
        let conn =
            (app.read(cx).live_conn(key)).map_or_else(Weak::new, |conn| Arc::downgrade(&conn));
        let origins = cx.new(|cx| Strip::tabs("store-source", cx));
        let shots = Shots::all(cx);
        shots.update(cx, |shots, _| shots.retry(key));
        Self {
            _watch: [
                cx.observe(&host, |this, _, cx| {
                    this.follow_intro(cx);
                    cx.notify()
                }),
                cx.observe(&app, |this, _, cx| this.follow_conn(cx)),
                cx.observe(&shots, |_, _, cx| cx.notify()),
                cx.subscribe(&origins, |this, _, Chosen(from), cx| {
                    this.from = from.clone();
                    cx.notify();
                }),
            ],
            app,
            key: key.to_string(),
            conn,
            host,
            shown: Shown::Installed,
            listing: None,
            reading: false,
            again: false,
            find: None,
            tag: String::new(),
            mine: String::new(),
            from: String::new(),
            origins,
            scrolled: Point::default(),
            scroll,
            intros: HashMap::new(),
            asked: None,
            shots,
            zoom: None,
            room: 0.,
            stops: HashMap::new(),
            led: String::new(),
            inside: cx.focus_handle().tab_index(0).tab_stop(false),
        }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 读到的那一份；没读到是 None。
    pub fn view<'a>(&self, cx: &'a App) -> Option<&'a View> {
        self.host.read(cx).view()
    }

    /// 等着确认的有几个（左栏「插件」后面的数）。
    pub fn waiting(&self, cx: &App) -> usize {
        self.view(cx).map_or(0, |view| view.waiting)
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.host.read(cx).busy()
    }

    fn live(&self, cx: &App) -> Option<Arc<Connection>> {
        self.app.read(cx).live_conn(&self.key)
    }

    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.host.update(cx, |host, cx| host.load(cx));
    }

    /// 断开、重新连上：再读一遍。
    fn follow_conn(&mut self, cx: &mut Context<Self>) {
        let now = self.live(cx);
        let same = match (&now, self.conn.upgrade()) {
            (Some(now), Some(last)) => Arc::ptr_eq(now, &last),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.conn = now.as_ref().map_or_else(Weak::new, Arc::downgrade);
        self.retry_shots(cx);
        if now.is_some() {
            self.asked = None;
            self.load(cx);
            if self.shown != Shown::Installed {
                self.load_store(false, cx);
            }
            self.follow_intro(cx);
        }
        cx.notify();
    }

    /// 从左栏点进来的：回到「已安装」。
    pub fn home(&mut self, cx: &mut Context<Self>) {
        self.go(Shown::Installed, cx);
    }

    /// 换到 `to`；各页各从头看起，插件库回到原来滚到的地方。
    fn go(&mut self, to: Shown, cx: &mut Context<Self>) {
        if self.shown == to {
            return;
        }
        if self.shown == Shown::Store {
            self.scrolled = self.scroll.offset();
        }
        let store = to == Shown::Store;
        self.scroll.set_offset(match store {
            true => self.scrolled,
            false => Point::default(),
        });
        let intro = matches!(to, Shown::Intro { .. });
        self.shown = to;
        self.zoom = None;
        self.led.clear();
        self.retry_shots(cx);
        if store || intro {
            self.load_store(false, cx);
        }
        if intro {
            self.asked = None;
            self.follow_intro(cx);
        }
        cx.notify();
    }

    /// 没取成的配图可以再试。
    fn retry_shots(&self, cx: &mut Context<Self>) {
        (self.shots).update(cx, |shots, _| shots.retry(&self.key));
    }

    fn open_intro(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        let to = Shown::Intro {
            name: name.to_string(),
            source: source.to_string(),
            store: self.shown == Shown::Store,
        };
        self.go(to, cx);
    }

    /// 点了一行、一张卡片。
    fn enter(&mut self, name: &str, source: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.open_intro(name, source, cx);
        window.focus(&self.inside, cx);
    }

    /// 从别处来的。
    pub fn show_place(&mut self, place: PluginPlace, cx: &mut Context<Self>) {
        let to = match place {
            PluginPlace::Installed => Shown::Installed,
            PluginPlace::Store => Shown::Store,
            PluginPlace::Intro { name, source, had } => Shown::Intro {
                name,
                source,
                store: !had,
            },
        };
        self.go(to, cx);
    }

    /// 返回来的那一页。用键盘返回的，焦点回到打开它的那一处。
    fn close_intro(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (to, from) = match &self.shown {
            Shown::Intro {
                name,
                source,
                store: true,
            } => (Shown::Store, stop_key(name, source)),
            Shown::Intro { name, source, .. } => (Shown::Installed, stop_key(name, source)),
            _ => return,
        };
        self.go(to, cx);
        if window.last_input_was_keyboard()
            && let Some(focus) = self.stops.get(&from)
        {
            window.focus(focus, cx);
        }
    }

    /// 内容那一列多宽；还没量过的照窗口估。
    fn room(&self, window: &Window) -> f32 {
        const SIDE: f32 = 264.;
        match self.room > 0. {
            true => self.room,
            false => (window.viewport_size().width.as_f32() - SIDE - 48.).clamp(1., prefs::WIDE),
        }
    }

    /// 量一量内容那一列多宽，变了再画一遍。
    fn gauge(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (page, had) = (cx.entity().downgrade(), self.room);
        canvas(
            move |bounds, _, cx| {
                let now = bounds.size.width.as_f32();
                if (now - had).abs() < 1. {
                    return;
                }
                cx.defer(move |cx| {
                    page.update(cx, |page, cx| {
                        page.room = now;
                        cx.notify();
                    })
                    .ok();
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn run(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        (self.host).update(cx, |host, cx| host.run(method, params, window, cx));
    }

    /// 指定 `program`（`group` 不空时是其中一个组）由 `plugin` 提供；`plugin` 空着是自动（组上是跟随整家）。
    pub fn pick(
        &mut self,
        program: &str,
        group: &str,
        plugin: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = Pick {
            program: program.to_string(),
            group: group.to_string(),
            plugin: plugin.to_string(),
        };
        self.run(method::PICK, json!(ask), window, cx);
    }

    /// 「安装插件…」：填主机上的目录或 git 地址。
    fn add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("此主机上的目录，或 git 地址")));
        let page = cx.entity().downgrade();
        let first_build = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let submit = {
                let (input, page) = (input.clone(), page.clone());
                move |window: &mut Window, cx: &mut App| {
                    let source = input.read(cx).value().trim().to_string();
                    if source.is_empty() {
                        return;
                    }
                    window.close_dialog(cx);
                    let ask = json!(Source {
                        source,
                        ..Source::default()
                    });
                    page.update(cx, |page, cx| page.run(method::ADD, ask, window, cx))
                        .ok();
                }
            };
            let enter = submit.clone();
            dialog
                .title(tr("安装插件"))
                .w(px(520.))
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    false
                })
                .child(
                    v_flex().gap_1().child(ui::input(&input, cx)).child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("安装后为「未确认」，启用前不会运行。")),
                    ),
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
                                .primary()
                                .label(tr("安装"))
                                .on_click(move |_, window, cx| submit(window, cx)),
                        ),
                )
        });
    }

    /// 「更多操作」：一个装着的插件能做的都在里面，行里、介绍里另给常用的几个按钮。没有能做的是 None。
    fn menu_button(
        &self,
        at: usize,
        row: &PluginRow,
        big: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let live = self.live(cx).is_some();
        let (this, row) = (cx.entity().downgrade(), row.clone());
        Button::new(("plugin-more", at))
            .ghost()
            .icon(ui::icon(IconName::Ellipsis))
            .when(!big, |button| button.small())
            .tooltip(tr("更多"))
            .disabled(!live || self.busy(cx))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                type Go = fn(&mut PluginsPage, String, &mut Window, &mut Context<PluginsPage>);
                let item = |id: &'static str, text: &'static str, red: bool, go: Go| {
                    let (this, name) = (this.clone(), row.name.clone());
                    PopupMenuItem::element(move |_, cx| {
                        div()
                            .id(id)
                            .test_support()
                            .when(red, |item| item.text_color(cx.theme().danger))
                            .child(text)
                    })
                    .on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| go(this, name.clone(), window, cx))
                            .ok();
                    })
                };
                menu.min_w(px(140.))
                    .when(row.settings.is_some(), |menu| {
                        menu.item(item(
                            "plugin-menu-settings",
                            tr("设置…"),
                            false,
                            |this, name, window, cx| this.settings(&name, window, cx),
                        ))
                    })
                    .when(row.update, |menu| {
                        menu.item(item(
                            "plugin-menu-update",
                            tr("更新"),
                            false,
                            |this, name, window, cx| {
                                this.host
                                    .update(cx, |host, cx| host.update(name, window, cx))
                            },
                        ))
                    })
                    .item(item(
                        "plugin-menu-log",
                        tr("查看日志"),
                        false,
                        |this, name, window, cx| {
                            crate::plugin_log::open(&this.app, &this.key, &name, window, cx)
                        },
                    ))
                    .when(row.remove.is_some(), |menu| {
                        menu.separator().item(item(
                            "plugin-menu-remove",
                            tr("卸载…"),
                            true,
                            |this, name, window, cx| {
                                this.host
                                    .update(cx, |host, cx| host.remove_dialog(&name, window, cx))
                            },
                        ))
                    })
            })
            .into_any_element()
    }

    fn settings(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        (self.host).update(cx, |host, cx| host.settings_dialog(name, None, window, cx));
    }

    /// 装着的一个：名称、版本，下面一句说它做什么；右边是不寻常的状态、更新、设置、开关、「⋯」。
    ///
    /// `odd`：别的主机上换了，这台正照着换，或者没换成。`picking`：有勾着的，各行都画勾选框。
    fn render_row(
        &mut self,
        index: usize,
        (row, shown): (&PluginRow, &InstalledRow),
        odd: Option<&Odd>,
        picking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = window.viewport_size().width.as_f32();
        let stop = self.stop(stop_key(&row.name, ""), window, cx);
        let tick = ("plugin-tick", index);
        let ticked = picking || stop.lit;
        let tick_box = self.tick(tick, (&row.name, ""), &shown.pick, Tick::Row, ticked, cx);
        let look = lay::Look::of(cx);
        let live = self.live(cx).is_some();
        let own = (self.host.read(cx).works().iter())
            .any(|one| one.name == row.name && one.error.is_empty());
        let working = match odd {
            Some(odd) if !odd.failed => Some(odd.text.clone()),
            _ if !shown.doing.is_empty() => Some(shown.doing.clone()),
            _ => own.then(|| tr("正在更新…").to_string()),
        };
        let failed = odd.filter(|odd| odd.failed);
        let busy = self.busy(cx) || working.is_some() || !live;
        let aside = |text: String| {
            div()
                .flex_none()
                .text_size(ui::text_px(12.))
                .text_color(look.muted)
                .child(text)
        };
        let open = row.name.clone();
        let title = h_flex()
            .min_w_0()
            .items_baseline()
            .gap(px(8.))
            .child(
                ui::clipped(("plugin-name", index), row.name.clone())
                    .aria_label(row.name.clone())
                    .test_support()
                    .flex_shrink(1.)
                    .text_size(ui::text_px(13.5))
                    .when(row.intro, |name| {
                        name.cursor_pointer()
                            .hover(|s| s.underline())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_intro(&open, "", cx)
                            }))
                    }),
            )
            .child(aside(row.version.clone()))
            .when(!row.resident.is_empty(), |line| {
                line.child(aside(row.resident.clone()))
            })
            .when(!row.newer.is_empty(), |line| {
                line.child(
                    aside(row.newer.clone())
                        .id(("plugin-newer", index))
                        .test_support()
                        .text_color(look.fg),
                )
            });
        // 做什么；没写的写它给哪家程序、提供哪几样。悬停看全，另装的后面写来源
        let gives = [row.program.as_str(), row.groups.as_str()];
        let gives: Vec<&str> = gives.into_iter().filter(|part| !part.is_empty()).collect();
        let gives = gives.join(" · ");
        // 一起启用时没成的写原因
        let small = match (shown.failed.is_empty(), row.about.is_empty()) {
            (false, _) => shown.failed.clone(),
            (_, true) => gives.clone(),
            _ => row.about.clone(),
        };
        let whole: Vec<&str> = [
            shown.failed.as_str(),
            row.about.as_str(),
            gives.as_str(),
            row.source.as_str(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect();
        let whole = whole.join("\n");
        // 平常启用着的不写状态
        let rare = row.enable.is_some() || matches!(row.tone, "warn" | "bad");
        let state = if rare { row.state.as_str() } else { "" };
        let said: Vec<&str> = match failed {
            Some(odd) => vec![odd.text.as_str()],
            None => [state, row.note.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect(),
        };
        let said = (!said.is_empty()).then(|| {
            ui::clipped(("plugin-note", index), said.join(" · "))
                .flex_shrink(1.)
                .max_w(px(260.))
                .text_size(ui::text_px(12.5))
                .text_color(match (row.tone, row.note.is_empty()) {
                    _ if failed.is_some() => look.danger,
                    ("bad", _) => look.danger,
                    ("warn", _) | (_, false) => look.warning,
                    _ => look.muted,
                })
        });
        let mut tools = h_flex()
            .flex_none()
            .gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        if let Some(doing) = working {
            tools = tools.child(doing_now(index, doing, look));
        } else {
            if let Some(odd) = failed {
                tools = tools.child(self.retry_button(index, odd, busy, cx));
            }
            // 来源里有新版本的给按钮；没有的在菜单里
            if row.update && !row.newer.is_empty() {
                let name = row.name.clone();
                tools = tools.child(
                    prefs::button(("plugin-update", index), tr("更新"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            (this.host).update(cx, |host, cx| host.update(name.clone(), window, cx))
                        })),
                );
            }
            if row.settings.is_some() {
                let name = row.name.clone();
                tools =
                    tools.child(
                        Button::new(("plugin-settings", index))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Settings).text_color(look.muted))
                            .tooltip(tr("设置…"))
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings(&name, window, cx)
                            })),
                    );
            } else {
                // 留着齿轮的位置，前面那一列各行对齐
                tools = tools.child(div().flex_none().w(px(24.)));
            }
            tools = tools.child(
                div()
                    .flex_none()
                    .w(px(170.))
                    .children(self.hosts_cell(index, row, busy, cx)),
            );
        }
        let tools = tools.child(self.menu_button(index, row, false, cx));
        let (go, intro, can) = (
            row.name.clone(),
            row.intro,
            !shown.pick.act.is_empty() && !busy,
        );
        let line = prefs::list_row(("plugin-row", index), cx)
            .test_support()
            .aria_label(row.name.clone())
            .relative()
            .group(batch::group(tick))
            .when(shown.pick.on, |line| line.bg(look.selected))
            .child(store::tick_cell(tick_box))
            .child(store::mark(&shown.icon, look))
            .child(
                v_flex().flex_1().min_w_0().child(title).child(
                    ui::clipped_with_tip(("plugin-about", index), small.clone(), whole)
                        .test_support()
                        .aria_label(small)
                        .text_size(ui::text_px(12.))
                        .text_color(match shown.failed.is_empty() {
                            true => look.muted,
                            false => look.danger,
                        }),
                ),
            )
            .children(said)
            .children(store::kinds_cell(
                ("plugin-kinds", index),
                &shown.kinds,
                width,
                look,
            ))
            .child(tools)
            .when(intro, |line| line.cursor_pointer());
        let act = move |this: &mut Self, space, window: &mut Window, cx: &mut Context<Self>| {
            match space {
                true if can => this.toggle(&go, "", cx),
                false if intro => this.enter(&go, "", window, cx),
                _ => {}
            }
        };
        self.reach(line, &stop, act, cx).into_any_element()
    }

    /// 用在哪几台主机上的标签；还没确认的是「启用…」，确认了才有。都不能的是 None。
    fn hosts_cell(
        &self,
        index: usize,
        row: &PluginRow,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let name = row.name.clone();
        if let Some(enable) = row.enable.as_ref().filter(|enable| enable.primary) {
            let button = prefs::button(("plugin-enable", index), enable.label.clone())
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    (this.host).update(cx, |host, cx| host.enable_dialog(&name, window, cx));
                    cx.notify();
                }));
            return Some(button.into_any_element());
        }
        if row.enable.is_none() && !row.disable {
            return None;
        }
        let host = self.host.clone();
        let set: fr_ui::sync::SetSpan = Rc::new(move |span, window, cx| {
            host.update(cx, |host, cx| host.spread(name.clone(), span, window, cx));
        });
        let key = fr_core::ledger::key(fr_core::ledger::PLUGIN, &row.name);
        Some(fr_ui::sync::host_cell(
            &self.app,
            &self.key,
            (format!("plugin-hosts-{index}").into(), &row.name),
            (&key, &row.span),
            (tr("已停用"), row.alone),
            (!busy).then_some(set),
            cx,
        ))
    }

    /// 照别的主机没换成的：再试一次。
    fn retry_button(&self, index: usize, odd: &Odd, off: bool, cx: &mut Context<Self>) -> Button {
        let key = odd.key.clone();
        prefs::button(("plugin-retry", index), tr("重试"))
            .disabled(off)
            .on_click(cx.listener(move |this, _, window, cx| {
                let sync = HostSync::of(&this.app, &this.key, cx);
                sync.update(cx, |sync, cx| sync.retry(&key, window, cx));
            }))
    }

    /// 别的主机上装了、这台还没装上的一个。
    fn render_coming(&self, index: usize, odd: &Odd, cx: &mut Context<Self>) -> AnyElement {
        let look = lay::Look::of(cx);
        let line = prefs::list_row(("plugin-coming", index), cx).child(
            ui::clipped(("plugin-coming-name", index), odd.name.clone())
                .flex_1()
                .text_size(ui::text_px(13.5)),
        );
        match odd.failed {
            true => line
                .child(
                    ui::clipped(("plugin-coming-note", index), odd.text.clone())
                        .flex_shrink(1.)
                        .max_w(px(320.))
                        .text_size(ui::text_px(12.5))
                        .text_color(look.danger),
                )
                .child(self.retry_button(index, odd, self.live(cx).is_none(), cx)),
            false => line.child(doing_now(index, odd.text.clone(), look)),
        }
        .into_any_element()
    }

    /// 「已安装」：列表，和底部那一条。
    fn render_installed(
        &mut self,
        find: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<Div>) {
        let here = self.here(cx);
        let (mut note, mut bar) = (None, None);
        let sync = HostSync::of(&self.app, &self.key, cx);
        let odds = sync.read(cx).odds(Class::Plugins, cx);
        let of = |name: &str| {
            let key = ledger::key(ledger::PLUGIN, name);
            odds.iter().find(|odd| odd.key == key)
        };
        let host = self.host.clone();
        let host = host.read(cx);
        let mut tags = None;
        let mut picks = None;
        let rows: Vec<AnyElement> = match (host.view(), host.error()) {
            (Some(view), _) => {
                let rows = view.rows.clone();
                let query = find.read(cx).value();
                let (none, empty) = (Plugins::default(), Listing::default());
                let plugins = host.plugins().unwrap_or(&none);
                let mut shown = installed_view(plugins, &query, &self.mine);
                let listing = self.listing.as_ref().unwrap_or(&empty);
                (host.batch()).installed(&mut shown, listing, plugins, host.works(), &here);
                picks = shown.bar.take();
                note = shown.note.take();
                let picking = picks.is_some();
                let mut all: Vec<AnyElement> = (shown.rows.iter())
                    .filter_map(|one| Some((rows.iter().find(|row| row.name == one.name)?, one)))
                    .enumerate()
                    .map(|(index, row)| {
                        let odd = of(&row.0.name);
                        self.render_row(index, row, odd, picking, window, cx)
                    })
                    .collect();
                if !shown.empty.is_empty() {
                    all.push(prefs::nothing(shown.empty.clone(), cx));
                }
                // 正在装的还不知道是什么用途：只在没筛、没搜的时候列
                let whole = shown.tag.is_empty() && query.trim().is_empty();
                if !rows.is_empty() {
                    let pick = |this: &mut Self, id: String| this.mine = id;
                    let bar = store::tags("plugins-tag", &shown.tags, &shown.tag, pick, cx);
                    tags = Some(bar.ml(px(-11.)).mb(px(10.)));
                }
                let coming = odds.iter().filter(|odd| {
                    let id = ledger::id_of(&odd.key);
                    let plugin = odd.key == ledger::key(ledger::PLUGIN, id);
                    whole && plugin && !rows.iter().any(|row| row.name == id)
                });
                let coming = coming.enumerate();
                all.extend(coming.map(|(ix, odd)| self.render_coming(rows.len() + ix, odd, cx)));
                all
            }
            (None, Some(err)) => vec![prefs::nothing(err.to_string(), cx)],
            (None, None) => vec![prefs::nothing(tr("正在读取…"), cx)],
        };
        if let Some(picks) = &picks {
            bar = Some(self.render_bar(picks, cx));
        }
        let note = note.map(|note| self.render_note(&note, cx));
        let body = v_flex()
            .w_full()
            .children(note)
            .children(tags)
            .child(prefs::list(rows, cx))
            .into_any_element();
        (body, bar)
    }

    /// 「全部更新 3」：两个以上有新版才有。
    fn update_all(&self, cx: &mut Context<Self>) -> Option<Button> {
        let host = self.host.read(cx);
        let works = host.works();
        let newer = |row: &&PluginRow| row.update && !row.newer.is_empty();
        let names: Vec<String> = (host.view()?.rows.iter())
            .filter(newer)
            .map(|row| row.name.clone())
            .collect();
        let busy = (works.iter()).any(|one| one.update && one.error.is_empty());
        (names.len() > 1).then(|| {
            lay::aside("plugins-update-all", tf!("全部更新 {n}", n = names.len()))
                .loading(busy)
                .disabled(busy || self.live(cx).is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let names = names.clone();
                    (this.host).update(cx, |host, cx| host.update_all(names, window, cx))
                }))
        })
    }

    /// 「自动更新」，各台共用。
    fn render_auto(&self, cx: &mut Context<Self>) -> Option<Div> {
        let conn = self.live(cx)?;
        if !conn.can(fr_core::protocol::CAP_PLUGIN_AUTO) {
            return None;
        }
        let app = self.app.read(cx);
        let on = app
            .machine(&self.key)
            .is_some_and(|own| !own.store.plugin_auto_off);
        let label = trc("开关", "自动更新");
        let tip = tr("官方插件有新版本时自动更新。来自其他来源的需手动更新。");
        let switch = Switch::new("plugins-auto")
            .small()
            .accessibility_label(label)
            .checked(on)
            .on_click(cx.listener(move |this, _: &bool, _, cx| {
                let key = this.key.clone();
                (this.app).update(cx, |app, cx| app.set_plugin_auto(&key, !on, cx));
            }));
        Some(
            h_flex().ml_auto().child(
                h_flex()
                    .id("plugins-auto-line")
                    .gap(px(8.))
                    .text_size(ui::text_px(13.))
                    .child(label)
                    .child(switch)
                    .tooltip(move |window, cx| ui::tip(tip, window, cx)),
            ),
        )
    }

    /// 「已安装｜插件库」。
    fn render_switch(&self, cx: &mut Context<Self>) -> Div {
        let part = |id: &'static str, text: &'static str, to: Shown| {
            let on = self.shown == to;
            ui::seg(id, text, on, cx)
                .test_support()
                .aria_label(text)
                .aria_selected(on)
                .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
        };
        ui::segs(cx)
            .child(part("plugins-installed", tr("已安装"), Shown::Installed))
            .child(part("plugins-store", tr("插件库"), Shown::Store))
    }

    fn query(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(find) = &self.find {
            return find.clone();
        }
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索插件")));
        cx.subscribe(&find, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.find = Some(find.clone());
        find
    }

    /// 不在插件库里更新的，没成的原因弹出来说（插件库、介绍里写在那一行）。
    fn say_failed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let failed = self.host.read(cx).works().iter();
        let failed = failed.filter(|one| one.update && !one.error.is_empty());
        if failed.count() == 0 {
            return;
        }
        let host = self.host.clone();
        window.defer(cx, move |window, cx| {
            for text in host.update(cx, |host, _| host.take_failed()) {
                window.push_notification(fr_ui::failure::from_text(&text), cx);
            }
        });
    }
}

/// 来源 `source` 里的 `name` 那一处（[`batch::Stop`]）；「已安装」里的没有源。
fn stop_key(name: &str, source: &str) -> String {
    format!("{source} {name}")
}

/// 正在做的：两根筷子，写在做什么。
fn doing_now(index: usize, doing: String, look: lay::Look) -> AnyElement {
    h_flex()
        .id(("plugin-updating", index))
        .test_support()
        .flex_none()
        .gap(px(6.))
        .text_size(ui::text_px(12.5))
        .text_color(look.muted)
        .child(fr_ui::marks::sticks(15.))
        .child(doing)
        .into_any_element()
}

/// 一块小牌：状态、「常驻」、来自哪个来源。`tone` 是 `ok`、`warn`、`bad`；空的不上色。
fn chip(text: impl Into<SharedString>, tone: &str, cx: &App) -> Div {
    let look = lay::Look::of(cx);
    div()
        .flex_none()
        .max_w_full()
        .truncate()
        .px(px(7.))
        .rounded(px(6.))
        .bg(look.selected)
        .text_size(ui::text_px(12.))
        .line_height(px(20.))
        .text_color(match tone {
            "warn" => look.warning,
            "bad" => look.danger,
            _ => look.muted,
        })
        .child(text.into())
}

impl Render for PluginsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wide = window.viewport_size().width.as_f32() > WIDE;
        let shown = self.shown.clone();
        if let Shown::Intro {
            name,
            source,
            store,
        } = &shown
        {
            return self.render_intro(name, source, *store, wide, window, cx);
        }
        let store = shown == Shown::Store;
        if !store {
            self.say_failed(window, cx);
        }
        let find = self.query(window, cx);
        let live = self.live(cx).is_some();
        let busy = self.busy(cx);
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .when(store, |head| head.child(self.store_tools(window, cx)))
            .when(!store, |head| {
                head.children(self.update_all(cx)).child(
                    lay::aside("plugins-check", tr("检查更新"))
                        .disabled(!live || busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run(method::OUTDATED, json!({}), window, cx)
                        })),
                )
            })
            .child(
                lay::create("plugins-add", tr("安装插件…"))
                    .disabled(!live || busy)
                    .on_click(cx.listener(|this, _, window, cx| this.add_dialog(window, cx))),
            );
        let when = match store {
            true => self.store_when(cx),
            false => String::new(),
        };
        let bar = h_flex()
            .w_full()
            .flex_wrap()
            .gap(px(10.))
            .child(self.render_switch(cx));
        let (bar, (body, picks)) = match store {
            true => {
                let (more, body, picks) = self.render_store(find, window, cx);
                (bar.children(more), (body, picks))
            }
            false => {
                let any = (self.host.read(cx).view()).is_some_and(|view| !view.rows.is_empty());
                let field = any.then(|| store::find_field(&find, cx));
                let auto = self.render_auto(cx);
                (
                    bar.children(field).children(auto),
                    self.render_installed(&find, window, cx),
                )
            }
        };
        // 分栏、搜索不跟着滚
        let head = v_flex()
            .flex_none()
            .child(lay::page_head(trc("列表", "插件"), when, buttons, cx))
            .child(prefs::column(prefs::WIDE).pb(px(6.)).child(bar));
        // 底部那一条盖着的，列表末尾让出来
        let body = [
            Some(body),
            (picks.as_ref()).map(|_| div().flex_none().h(px(UNDER - 24.)).into_any_element()),
        ];
        let page = prefs::page(
            "host-plugins",
            head,
            prefs::WIDE,
            Some(&self.scroll),
            body.into_iter().flatten(),
        );
        page.relative()
            .tab_group()
            .track_focus(&self.inside)
            .children(picks)
            .into_any_element()
    }
}
