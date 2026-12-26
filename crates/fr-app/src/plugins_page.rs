//! 「管理此主机 → 插件」（见 [`fr_core::plugins`]）：「已安装」是此主机上的插件，启用（先确认）、停用、更新、
//! 设置、复制、卸载；「插件库」和介绍在 [`store`]。「AI 程序」页的提供方读的也是同一份
//! （[`PluginsPage::view`]），经这里改（[`PluginsPage::pick`]）。

mod sources;
mod store;

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use fr_channel::Connection;
use fr_core::i18n::{tr, tr_key, trc};
use fr_core::library::Listing;
use fr_core::plugins::{Pick, PluginRow, Source, View, method};
use fr_ui::app_state::AppState;
use fr_ui::hooks::PluginPlace;
use fr_ui::ui;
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
use serde_json::{Value, json};

use crate::plugin_host::HostPlugins;

/// 窗口宽过它：已安装的「用途」一列、「设置」「停用」按钮排得下，介绍分两栏
const WIDE: f32 = 1100.;

pub enum PluginsEvent {
    /// 到主机（设备键）的插件页：复制过去的插件要在那里启用
    Show(String),
}

impl EventEmitter<PluginsEvent> for PluginsPage {}

/// 看的是哪一页。
#[derive(Clone, PartialEq, Eq)]
enum Shown {
    Installed,
    Store,
    /// 一个插件的介绍；`source` 是哪个插件源里的，空的先看装着的；`store` 是从插件库来的，返回到那里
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
    /// 读的路上插件源加了、移除了：那一份里没有，读完再要一遍
    again: bool,
    /// 搜索框；画过插件库才有。搜索的字、选着的用途、滚到哪了，看完介绍回来还在
    find: Option<Entity<InputState>>,
    tag: String,
    /// 选着的插件源（地址）；空的是「全部来源」
    from: String,
    /// 「插件源」对话框；打开过才有
    sources: Option<Entity<sources::Sources>>,
    scrolled: Point<Pixels>,
    /// 外面那一块的滚动（归「管理此主机」页）
    scroll: ScrollHandle,
    /// 读到的说明，按名字、版本记着
    intros: HashMap<String, store::Read>,
    /// 读过（正在读）说明的是哪个
    asked: Option<String>,
    _watch: [Subscription; 2],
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
        Self {
            _watch: [
                cx.observe(&host, |this, _, cx| {
                    this.follow_intro(cx);
                    cx.notify()
                }),
                cx.observe(&app, |this, _, cx| this.follow_conn(cx)),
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
            from: String::new(),
            sources: None,
            scrolled: Point::default(),
            scroll,
            intros: HashMap::new(),
            asked: None,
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
        if store || intro {
            self.load_store(false, cx);
        }
        if intro {
            self.asked = None;
            self.follow_intro(cx);
        }
        cx.notify();
    }

    fn open_intro(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        let to = Shown::Intro {
            name: name.to_string(),
            source: source.to_string(),
            store: self.shown == Shown::Store,
        };
        self.go(to, cx);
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

    fn close_intro(&mut self, cx: &mut Context<Self>) {
        let store = matches!(self.shown, Shown::Intro { store: true, .. });
        self.go(
            if store {
                Shown::Store
            } else {
                Shown::Installed
            },
            cx,
        );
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
                    v_flex().gap_1().child(Input::new(&input)).child(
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

    /// 「复制到…」：选其他主机。
    fn copy_dialog(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let show = move |key: String, _: &mut Window, cx: &mut App| {
            page.update(cx, |_, cx| cx.emit(PluginsEvent::Show(key)))
                .ok();
        };
        crate::plugins_copy::open(&self.app.clone(), &self.key, name, show, window, cx);
    }

    /// 「更多操作」：一个装着的插件能做的都在里面，行里、介绍里另给常用的几个按钮。没有能做的是 None。
    fn menu_button(
        &self,
        at: usize,
        row: &PluginRow,
        big: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // 只有这一台主机时没有别处可复制
        let elsewhere = !self.key.is_empty() || !self.app.read(cx).settings.servers().is_empty();
        let copy = row.copy && elsewhere;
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
                    .when(row.disable, |menu| {
                        menu.item(item(
                            "plugin-menu-disable",
                            tr("停用"),
                            false,
                            |this, name, window, cx| {
                                this.host
                                    .update(cx, |host, cx| host.disable(name, window, cx))
                            },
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
                    .when(copy, |menu| {
                        menu.item(item(
                            "plugin-menu-copy",
                            tr("复制到…"),
                            false,
                            |this, name, window, cx| this.copy_dialog(name, window, cx),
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

    fn render_row(&self, index: usize, row: &PluginRow, wide: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, accent) = (theme.muted_foreground, theme.border, theme.primary);
        let live = self.live(cx).is_some();
        let working = (self.host.read(cx).works().iter())
            .any(|one| one.name == row.name && one.error.is_empty());
        let busy = self.busy(cx) || working || !live;
        let open = row.name.clone();
        let name = v_flex()
            .min_w_0()
            .child(
                // 放不下时小牌折到下一行，名称不截
                h_flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .gap_y(px(2.))
                    .child(
                        ui::clipped(("plugin-name", index), row.name.clone())
                            .aria_label(row.name.clone())
                            .test_support()
                            .flex_none()
                            .max_w_full()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(row.intro, |name| {
                                name.cursor_pointer().hover(|s| s.underline()).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.open_intro(&open, "", cx)
                                    }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_family(fr_ui::fonts::mono())
                            .text_color(muted)
                            .child(row.version.clone()),
                    )
                    .when(!row.resident.is_empty(), |line| {
                        line.child(chip(row.resident.clone(), "", cx))
                    })
                    .when(!row.newer.is_empty(), |line| {
                        line.child(
                            div()
                                .id(("plugin-newer", index))
                                .test_support()
                                .flex_none()
                                .px(px(6.))
                                .rounded(px(8.))
                                .bg(accent.opacity(0.14))
                                .text_size(ui::text_px(11.5))
                                .text_color(ui::pick_tint(cx).mark)
                                .child(row.newer.clone()),
                        )
                    }),
            )
            .when(!row.source.is_empty(), |cell| {
                cell.child(
                    ui::clipped(("plugin-source", index), row.source.clone())
                        .text_xs()
                        .font_family(fr_ui::fonts::mono())
                        .text_color(muted),
                )
            });
        let state = v_flex()
            .items_start()
            .gap(px(2.))
            .child(chip(row.state.clone(), row.tone, cx))
            .when(!row.note.is_empty(), |cell| {
                cell.child(
                    ui::clipped(("plugin-note", index), row.note.clone())
                        .max_w_full()
                        .text_xs()
                        .text_color(muted),
                )
            });
        let button = |id: &'static str, text: SharedString| {
            Button::new((id, index))
                .secondary()
                .small()
                .label(text)
                .disabled(busy)
        };
        let mut actions = h_flex().gap(px(6.)).justify_end();
        if working {
            actions = actions.child(
                h_flex()
                    .id(("plugin-updating", index))
                    .test_support()
                    .gap(px(6.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(fr_ui::marks::sticks(15.))
                    .child(tr("正在更新…")),
            );
        } else {
            if let Some(enable) = &row.enable {
                let name = row.name.clone();
                let button = button("plugin-enable", enable.label.clone().into());
                actions = actions.child(
                    match enable.primary {
                        true => button.primary(),
                        false => button.secondary(),
                    }
                    .on_click(cx.listener(move |this, _, window, cx| {
                        (this.host).update(cx, |host, cx| host.enable_dialog(&name, window, cx))
                    })),
                );
            }
            // 来源里有新版本的突出它；没有的在菜单里
            if row.update && !row.newer.is_empty() {
                let name = row.name.clone();
                actions = actions.child(
                    button("plugin-update", tr("更新").into())
                        .primary()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            (this.host).update(cx, |host, cx| host.update(name.clone(), window, cx))
                        })),
                );
            }
            if wide && row.settings.is_some() {
                let name = row.name.clone();
                actions =
                    actions.child(
                        button("plugin-settings", tr("设置").into())
                            .secondary()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.settings(&name, window, cx)
                            })),
                    );
            }
            if wide && row.disable {
                let name = row.name.clone();
                actions = actions.child(
                    button("plugin-disable", tr("停用").into())
                        .secondary()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            (this.host)
                                .update(cx, |host, cx| host.disable(name.clone(), window, cx))
                        })),
                );
            }
        }
        let actions = actions.child(self.menu_button(index, row, false, cx));
        cells(
            border,
            wide,
            [
                name.into_any_element(),
                ui::clipped(("plugin-program", index), row.program.clone()).into_any_element(),
                ui::clipped(("plugin-groups", index), row.groups.clone()).into_any_element(),
                state.into_any_element(),
                actions.into_any_element(),
            ],
        )
    }

    fn render_installed(&mut self, wide: bool, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.sidebar);
        let head = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr(text))
                .into_any_element()
        };
        let message = |text: String| {
            div()
                .px(px(14.))
                .py(px(12.))
                .border_t_1()
                .border_color(border)
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let table = v_flex()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(panel)
            .text_sm()
            .child(
                cells(
                    border,
                    wide,
                    [
                        head(tr_key("名称")),
                        head(tr_key("用途")),
                        head(tr_key("提供")),
                        head(tr_key("状态")),
                        div().into_any_element(),
                    ],
                )
                .min_h(px(32.))
                .border_t_0(),
            );
        let host = self.host.read(cx);
        match (host.view(), host.error()) {
            (Some(view), _) => {
                let rows = view.rows.clone();
                let rows: Vec<Div> = (rows.iter().enumerate())
                    .map(|(index, row)| self.render_row(index, row, wide, cx))
                    .collect();
                table.children(rows)
            }
            (None, Some(err)) => table.child(message(err.to_string())),
            (None, None) => table.child(message(tr("正在读取…").to_string())),
        }
    }

    /// 「已安装｜插件库」。
    fn render_switch(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (track, fg, muted, ring) = (
            theme.list_hover,
            theme.foreground,
            theme.muted_foreground,
            theme.border,
        );
        let lift = ui::tones(cx).lift;
        let part = |id: &'static str, text: &'static str, to: Shown| {
            let on = self.shown == to;
            div()
                .id(id)
                .test_support()
                .aria_label(text)
                .aria_selected(on)
                .h(px(24.))
                .px(px(13.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .text_size(ui::text_px(13.))
                .cursor_pointer()
                .map(|part| match on {
                    true => (part.bg(lift).text_color(fg)).shadow(vec![
                        BoxShadow::new(px(0.), px(0.), ring).spread_radius(px(1.)),
                    ]),
                    false => part.text_color(muted),
                })
                .on_click(cx.listener(move |this, _, _, cx| this.go(to.clone(), cx)))
                .child(text)
        };
        h_flex()
            .flex_none()
            .ml(px(12.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(track)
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

/// 一块小牌：状态、「常驻」。`tone` 是 `ok`、`warn`、`bad`；空的不上色。
fn chip(text: impl Into<SharedString>, tone: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let (color, border) = match tone {
        "ok" => (theme.success, theme.success.opacity(0.4)),
        "warn" => (theme.warning, theme.warning.opacity(0.4)),
        "bad" => (theme.danger, theme.danger.opacity(0.4)),
        _ => (theme.muted_foreground, theme.border),
    };
    div()
        .flex_none()
        .max_w_full()
        .truncate()
        .px(px(7.))
        .py(px(1.))
        .rounded(px(9.))
        .border_1()
        .border_color(border)
        .text_size(ui::text_px(11.5))
        .text_color(color)
        .child(text.into())
}

/// 表格的一行：名称、用途、提供、状态、按钮。`wide` 不成立时不列用途，按钮那一列也窄。
fn cells(border: Hsla, wide: bool, parts: [AnyElement; 5]) -> Div {
    let [name, program, groups, state, act] = parts;
    let act_width = if wide { 214. } else { 140. };
    h_flex()
        .gap(px(12.))
        .px(px(14.))
        .py(px(6.))
        .min_h(px(44.))
        .border_t_1()
        .border_color(border)
        .child(div().flex_1().min_w(px(160.)).child(name))
        .when(wide, |line| {
            line.child(div().w(px(120.)).min_w_0().child(program))
        })
        .child(div().w(px(170.)).min_w_0().child(groups))
        .child(div().w(px(170.)).min_w_0().child(state))
        .child(div().flex_none().w(ui::text_px(act_width)).child(act))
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
            return self.render_intro(name, source, *store, wide, cx);
        }
        let store = shown == Shown::Store;
        if !store {
            self.say_failed(window, cx);
        }
        let find = store.then(|| self.query(window, cx));
        let live = self.live(cx).is_some();
        let busy = self.busy(cx);
        // 和「仓库」「常驻进程」一样：标题一行，按钮靠右
        let head = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trc("列表", "插件")),
            )
            .child(self.render_switch(cx))
            .child(div().flex_1())
            .when(store, |head| head.child(self.store_tools(window, cx)))
            .when(!store, |head| {
                head.child(
                    Button::new("plugins-check")
                        .small()
                        .ghost()
                        .label(tr("检查更新"))
                        .disabled(!live || busy)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.run(method::OUTDATED, json!({}), window, cx)
                        })),
                )
            })
            .child(
                Button::new("plugins-add")
                    .small()
                    .secondary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("安装插件…"))
                    .disabled(!live || busy)
                    .on_click(cx.listener(|this, _, window, cx| this.add_dialog(window, cx))),
            );
        let body = match find {
            Some(find) => self.render_store(find, window, cx),
            None => self.render_installed(wide, cx).into_any_element(),
        };
        v_flex()
            .gap(px(16.))
            .child(head)
            .child(body)
            .into_any_element()
    }
}
