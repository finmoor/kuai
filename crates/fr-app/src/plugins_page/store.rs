//! 「插件」页的插件库和一个插件的介绍（原型 plugin-store.html、plugin-sources.html、file-viewers.html）。一行
//! 一行、按钮、介绍写什么由 [`fr_front::store`] 算，有哪些由主机去各个插件源取。插件库排成卡片或列表，随时切换。

use std::rc::Rc;

use anyhow::Result;
use fr_core::i18n::tr;
use fr_core::library::{Intro, ListAsk, Listing, ShowAsk};
use fr_core::plugins::Plugins;
use fr_core::tf;
use fr_front::store::{
    IntroView, SourceRow, StoreAct, StoreHere, StoreLayout, StoreRow, StoreTag, StoreView,
    intro_view, layouts, source_rows, store_view,
};
use fr_ui::ui::{self, Faces as _};
use fr_ui::{lay, prefs};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::InputState;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::batch::{self, Tick};
use super::shots::{COVER, Cut, Frame, GAP};
use super::{PluginsPage, Shown, WIDE, chip, stop_key};
use crate::plugin_view::parts::glyph;

/// 窗口窄过它：插件库不列用途
const NARROW: f32 = 760.;
/// 一张卡片最窄多宽：放不下就少一列
const CARD: f32 = 272.;

/// 只要主机手上的，不等它去读。
pub(super) const KEPT: ListAsk = ListAsk {
    query: String::new(),
    refresh: false,
    kept: true,
};

/// 一个插件的说明和更新记录：读到的，和上一次没读成的原因。
#[derive(Default)]
pub(super) struct Read {
    got: Option<Rc<Intro>>,
    error: String,
}

/// 行首的图标：照插件提供的第一样。
pub(super) fn mark(icon: &str, look: lay::Look) -> Icon {
    glyph(icon).size(px(17.)).flex_none().text_color(look.muted)
}

/// 列表里勾选框那一格：没有勾选框的也占着，各行对齐。
pub(super) fn tick_cell(tick: Option<AnyElement>) -> Div {
    (div().flex_none().size(px(30.)))
        .ml(px(-9.))
        .mr(px(-11.))
        .children(tick)
}

/// 「用途」一格；窄的窗口没有。
pub(super) fn kinds_cell(
    id: (&'static str, usize),
    kinds: &str,
    width: f32,
    look: lay::Look,
) -> Option<Div> {
    let wide = match width > WIDE {
        true => 150.,
        false => 116.,
    };
    let text = ui::clipped(id, kinds.to_string());
    let cell = div()
        .flex_none()
        .w(px(wide))
        .child(text.text_size(ui::text_px(12.5)).text_color(look.muted));
    (width > NARROW).then_some(cell)
}

/// 「搜索插件」：按 Esc 清空。
pub(super) fn find_field(find: &Entity<InputState>, cx: &mut App) -> AnyElement {
    let clear = find.clone();
    div()
        .id("store-find")
        .test_support()
        .w(px(240.))
        .capture_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" && !clear.read(cx).value().is_empty() {
                cx.stop_propagation();
                clear.update(cx, |find, cx| find.set_value("", window, cx));
                cx.refresh_windows();
            }
        })
        .child(ui::search_field(find, cx))
        .into_any_element()
}

/// 按用途筛选的一行；`pick` 是选了一个。
pub(super) fn tags(
    id: &'static str,
    tags: &[StoreTag],
    now: &str,
    pick: fn(&mut PluginsPage, String),
    cx: &mut Context<PluginsPage>,
) -> Div {
    let chips = tags.iter().enumerate().map(|(at, one)| {
        let to = one.id.clone();
        let count = Some(one.count as usize);
        ui::pick_chip((id, at), one.label.clone(), count, one.id == now, cx).on_click(cx.listener(
            move |this, _, _, cx| {
                pick(this, to.clone());
                cx.notify();
            },
        ))
    });
    (h_flex().flex_wrap().gap(px(3.))).children(chips.collect::<Vec<_>>())
}

impl PluginsPage {
    /// 读目录；`refresh` 是让主机再去取一遍。连不上主机的也写成没读成。头一次先画主机手上的，再照常读：
    /// 有的插件源很慢。
    pub(super) fn load_store(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(conn) = self.live(cx) else {
            return;
        };
        if self.reading {
            return;
        }
        self.reading = true;
        if refresh {
            self.retry_shots(cx);
        }
        let kept = (self.listing.is_none()).then(|| conn.plugin_store(&KEPT));
        let ask = conn.plugin_store(&ListAsk {
            refresh,
            ..ListAsk::default()
        });
        cx.spawn(async move |this, cx| {
            if let Some(kept) = kept
                && let Ok(listing) = kept.await
            {
                this.update(cx, |this, cx| {
                    this.listing.get_or_insert(listing);
                    cx.notify();
                })
                .ok();
            }
            let mut got = ask.await;
            while let Ok(true) = this.update(cx, |this, _| std::mem::take(&mut this.again)) {
                got = conn.plugin_store(&KEPT).await;
            }
            this.update(cx, |this, cx| {
                this.reading = false;
                this.take(got, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 插件源加了、移除了，`listing` 是那以后主机手上的。
    pub(super) fn moved(&mut self, listing: Result<Listing>, cx: &mut Context<Self>) {
        self.again |= self.reading;
        self.take(listing, cx);
    }

    fn take(&mut self, got: Result<Listing>, cx: &mut Context<Self>) {
        match got {
            Ok(listing) => {
                // 内容换了一份：装着的有没有新版，主机照它又看了一遍
                if listing.moved(self.listing.as_ref()) {
                    self.host.update(cx, |host, cx| host.load(cx));
                }
                self.listing = Some(listing);
            }
            Err(err) => (self.listing.get_or_insert_default()).fail(&format!("{err:#}")),
        }
        cx.notify();
    }

    /// 插件源各是什么样；还没读到过是空的。
    pub(super) fn origins(&self, cx: &App) -> Vec<SourceRow> {
        let (host, none) = (self.host.read(cx), Plugins::default());
        let plugins = host.plugins().unwrap_or(&none);
        let rows = |all| source_rows(all, plugins, &self.here(cx));
        self.listing.as_ref().map_or_else(Vec::new, rows)
    }

    /// 读插件源 `source` 里插件 `name` 的说明；装着的版本变了再读一次。
    pub(super) fn load_intro(&mut self, name: &str, source: &str, cx: &mut Context<Self>) {
        let Some(conn) = self.live(cx) else {
            return;
        };
        let key = self.intro_key(name, source, cx);
        let own = (self.intro(name, source, None, cx)).is_some_and(|view| view.installed);
        let ask = conn.plugin_intro(&ShowAsk {
            name: name.to_string(),
            // 装着的读它自己的：它的源可能已经移除了
            source: match own {
                true => String::new(),
                false => source.to_string(),
            },
        });
        self.asked = Some(key.clone());
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                let read = this.intros.entry(key).or_default();
                match got {
                    Ok(intro) => {
                        *read = Read {
                            got: Some(Rc::new(intro)),
                            error: String::new(),
                        }
                    }
                    Err(err) => read.error = format!("{err:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 介绍画成什么；目录、装着的里都没有的是 None。
    fn intro(
        &self,
        name: &str,
        source: &str,
        intro: Option<&Intro>,
        cx: &App,
    ) -> Option<IntroView> {
        let (host, none) = (self.host.read(cx), Plugins::default());
        let empty = Listing::default();
        intro_view(
            name,
            source,
            self.listing.as_ref().unwrap_or(&empty),
            host.plugins().unwrap_or(&none),
            host.works(),
            &self.here(cx),
            intro,
        )
    }

    fn intro_key(&self, name: &str, source: &str, cx: &App) -> String {
        let version = self.host.read(cx).row(name).map(|row| row.version.clone());
        format!("{name} {source} {}", version.unwrap_or_default())
    }

    /// 装着的版本变了、重新连上：说明再读一次。
    pub(super) fn follow_intro(&mut self, cx: &mut Context<Self>) {
        let Shown::Intro { name, source, .. } = &self.shown else {
            return;
        };
        let (name, source) = (name.clone(), source.clone());
        if self.asked.as_ref() != Some(&self.intro_key(&name, &source, cx)) {
            self.load_intro(&name, &source, cx);
        }
    }

    pub(super) fn here(&self, cx: &App) -> StoreHere {
        let conn = self.live(cx);
        let now = chrono::Local::now();
        StoreHere {
            os: conn.map(|conn| conn.hello.os.clone()).unwrap_or_default(),
            now: now.timestamp_millis().max(0) as u64,
            zone: now.offset().local_minus_utc() / 60,
        }
    }

    fn drawn(&self, cx: &App) -> Option<StoreView> {
        let (host, none) = (self.host.read(cx), Plugins::default());
        let query = (self.find.as_ref()).map(|find| find.read(cx).value());
        let query = query.unwrap_or_default();
        let (listing, here) = (self.listing.as_ref()?, self.here(cx));
        let (plugins, works) = (host.plugins().unwrap_or(&none), host.works());
        let (tag, from) = (&self.tag, &self.from);
        let mut view = store_view(listing, plugins, works, &here, &query, tag, from);
        (host.batch()).store(&mut view, listing, plugins, works, &here);
        Some(view)
    }

    /// 目录是什么时候取的。
    pub(super) fn store_when(&self, cx: &App) -> String {
        self.drawn(cx).map(|view| view.fetched).unwrap_or_default()
    }

    /// 插件库的页头右边：刷新，插件源。
    pub(super) fn store_tools(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let live = self.live(cx).is_some();
        let narrow = window.viewport_size().width.as_f32() <= NARROW;
        let sources = match narrow {
            true => Button::new("store-sources")
                .ghost()
                .small()
                .icon(ui::icon(IconName::FolderGit2).text_color(cx.theme().muted_foreground))
                .tooltip(tr("插件源…")),
            false => lay::aside("store-sources", tr("插件源…")),
        };
        h_flex()
            .gap(px(6.))
            .child(
                lay::refresh("store-refresh", self.reading && self.listing.is_some(), cx)
                    .disabled(!live || self.reading)
                    .on_click(cx.listener(|this, _, _, cx| this.load_store(true, cx))),
            )
            .child(
                sources
                    .disabled(!live)
                    .on_click(cx.listener(|this, _, window, cx| this.sources_dialog(window, cx))),
            )
    }

    /// 右边那一格：能点的是按钮，不能点的只写字。`source` 是哪个插件源里的，`big` 是介绍里的。
    fn act_cell(
        &self,
        at: usize,
        (name, source): (&str, &str),
        act: &StoreAct,
        big: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if act.label.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        if !act.act.is_empty() {
            let live = self.live(cx).is_some();
            let (name, source) = (name.to_string(), source.to_string());
            let what = act.act.clone();
            let button = Button::new(("store-act", at))
                .secondary()
                .label(act.label.clone())
                .map(|button| match act.primary {
                    true => button.primary(),
                    false => button.secondary(),
                })
                .when(!big, |button| button.small())
                .disabled(!live || self.busy(cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.host.update(cx, |host, cx| match what.as_str() {
                        "install" => host.install(&name, &source, cx),
                        "update" => host.update(name.clone(), window, cx),
                        _ => host.enable_dialog(&name, window, cx),
                    })
                }));
            return Some(button.into_any_element());
        }
        let tip = SharedString::from(act.tip.clone());
        Some(
            h_flex()
                .id(("store-state", at))
                .test_support()
                .aria_label(act.label.clone())
                .gap(px(6.))
                .text_size(ui::text_px(12.5))
                .text_color(if act.tone == "bad" { danger } else { muted })
                .when(act.tone == "busy", |row| {
                    row.child(fr_ui::marks::sticks(15.))
                })
                .child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .text_right()
                        .child(act.label.clone()),
                )
                .when(!tip.is_empty(), |row| {
                    row.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .into_any_element(),
        )
    }

    /// 插件库：分栏那一行后面接的（搜索、来源、排法），下面的列表，底部那一条。
    pub(super) fn render_store(
        &mut self,
        find: Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, AnyElement, Option<Div>) {
        let muted = cx.theme().muted_foreground;
        let live = self.live(cx).is_some();
        let Some(view) = self.drawn(cx).filter(|view| !view.waiting) else {
            let text = match live {
                true => tr("正在读取…"),
                false => tr("主机未连接"),
            };
            return (Vec::new(), prefs::lead(text, cx).into_any_element(), None);
        };
        let retry = |cx: &mut Context<Self>| {
            Button::new("store-retry")
                .secondary()
                .small()
                .label(match self.reading {
                    true => tr("正在读取…"),
                    false => tr("重试"),
                })
                .disabled(!live || self.reading)
                .on_click(cx.listener(|this, _, _, cx| this.load_store(true, cx)))
        };
        if !view.failed.is_empty() {
            let page = v_flex()
                .min_h(px(420.))
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(20.))
                .text_color(muted)
                .child(ui::empty_mark(
                    Icon::new(IconName::CloudOff).size(px(28.)),
                    cx,
                ))
                .child(
                    div()
                        .text_size(ui::text_px(15.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().foreground)
                        .child(tr("无法加载插件库")),
                )
                .child(
                    div()
                        .id("store-failed")
                        .test_support()
                        .max_w(px(640.))
                        .text_size(ui::text_px(13.))
                        .text_center()
                        .whitespace_normal()
                        .child(view.failed.clone()),
                )
                .child(
                    h_flex().gap(px(8.)).child(retry(cx).primary()).child(
                        Button::new("store-add")
                            .small()
                            .secondary()
                            .label(tr("从目录或 git 地址安装…"))
                            .disabled(!live)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_dialog(window, cx)),
                            ),
                    ),
                )
                .into_any_element();
            return (Vec::new(), page, None);
        }
        let warning = cx.theme().warning;
        let stale = (!view.stale.is_empty()).then(|| {
            // 几个源里有没读到的，去看是哪几个、为什么
            let button = match view.stale_act.act == "sources" {
                true => Button::new("store-look")
                    .secondary()
                    .small()
                    .label(view.stale_act.label.clone())
                    .disabled(!live)
                    .on_click(cx.listener(|this, _, window, cx| this.sources_dialog(window, cx))),
                false => retry(cx),
            };
            div()
                .id("store-stale")
                .test_support()
                .aria_label(view.stale.clone())
                .mb(px(12.))
                .child(warn(vec![view.stale.clone()], warning, cx).child(button.secondary()))
        });
        let layout = self.app.read(cx).settings.plugin_layout;
        let looks = h_flex()
            .flex_none()
            .ml_auto()
            .gap(px(8.))
            .children(self.source_pick(&view, cx))
            .child(self.layout_switch(layout, cx));
        let top = vec![find_field(&find, cx), looks.into_any_element()];
        let picking = view.bar.is_some();
        let rows = view.rows.iter().enumerate();
        let list = match layout {
            _ if view.rows.is_empty() => {
                let empty = (!view.empty.is_empty()).then(|| prefs::nothing(view.empty, cx));
                prefs::list(empty, cx)
            }
            StoreLayout::Cards => {
                let cards: Vec<AnyElement> = rows
                    .map(|(at, row)| self.store_card(at, row, picking, window, cx))
                    .collect();
                let columns = ((self.room(window) + GAP) / (CARD + GAP)).max(1.) as u16;
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap(px(GAP))
                    .w_full()
                    .children(cards)
            }
            StoreLayout::List => {
                let rows: Vec<AnyElement> = rows
                    .map(|(at, row)| self.store_row(at, row, picking, window, cx))
                    .collect();
                prefs::list(rows, cx)
            }
        };
        let pick = |this: &mut Self, id: String| this.tag = id;
        let tags = tags("store-tag", &view.tags, &self.tag, pick, cx);
        let body = v_flex()
            .relative()
            .w_full()
            .child(self.gauge(cx))
            .children(view.note.map(|note| self.render_note(&note, cx)))
            .children(stale)
            .child(tags.ml(px(-11.)).mb(px(10.)))
            .child(list);
        let bar = view.bar.map(|bar| self.render_bar(&bar, cx));
        (top, body.into_any_element(), bar)
    }

    /// 卡片、列表两种排法，选的记在这台电脑上。
    fn layout_switch(&self, now: StoreLayout, cx: &mut Context<Self>) -> Div {
        let options = layouts(now.id()).options.into_iter().enumerate();
        let options = options.map(|(at, one)| {
            let layout = StoreLayout::of(&one.id);
            let icon = match layout {
                StoreLayout::Cards => IconName::LayoutGrid,
                StoreLayout::List => IconName::List,
            };
            ui::toggle_button(Button::new(("store-layout", at)), layout == now, cx)
                .small()
                .icon(ui::icon(icon))
                .tooltip(one.label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.led.clear();
                    (this.app).update(cx, |app, cx| {
                        app.update_settings(cx, |settings| settings.plugin_layout = layout)
                    })
                }))
        });
        let options: Vec<Button> = options.collect();
        h_flex().flex_none().gap(px(2.)).children(options)
    }

    /// 只看一个插件源里的；只有一个源时没有。
    fn source_pick(&self, view: &StoreView, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picked = view.sources.iter().find(|one| one.id == view.source)?;
        let this = cx.entity().downgrade();
        let (all, source) = (view.sources.clone(), view.source.clone());
        let pick = ui::field_button(Button::new("store-source"), cx)
            .small()
            .child(ui::clipped("store-source-name", picked.label.clone()).max_w(px(210.)))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                all.iter().enumerate().fold(menu, |menu, (at, one)| {
                    let (this, id, label) = (this.clone(), one.id.clone(), one.label.clone());
                    let count = (!id.is_empty()).then(|| one.count.to_string());
                    let item = PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .id(("store-source-pick", at))
                            .test_support()
                            .aria_label(label.clone())
                            .w_full()
                            .min_w(px(170.))
                            .max_w(px(420.))
                            .gap(px(16.))
                            .child(ui::clipped(("store-source-label", at), label.clone()).flex_1())
                            .children(count.clone().map(|count| {
                                (div().flex_none().text_xs())
                                    .text_color(cx.theme().muted_foreground)
                                    .child(count)
                            }))
                    });
                    menu.item(item.checked(one.id == source).on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| {
                            this.from = id.clone();
                            cx.notify();
                        })
                        .ok();
                    }))
                })
            });
        Some(pick.into_any_element())
    }

    /// 一张卡片、一行点了打开介绍，按空格勾选。
    fn open_row(
        row: &StoreRow,
    ) -> impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static {
        let (name, source) = (row.name.clone(), row.source.clone());
        let can = !row.pick.act.is_empty();
        move |this, space, window, cx| match space {
            true if can && !this.busy(cx) => this.toggle(&name, &source, cx),
            true => {}
            false => this.enter(&name, &source, window, cx),
        }
    }

    fn cover<'a>(row: &'a StoreRow, at: usize, cut: Cut, icon_size: f32) -> Frame<'a> {
        Frame {
            ids: ("store-pic", "store-mark", at),
            shot: row.shot.as_ref(),
            cut,
            icon: &row.icon,
            icon_size,
            ratio: COVER,
        }
    }

    /// 插件库的一张卡片：封面，名称和按钮，一句介绍。`picking`：有勾着的，各张都画勾选框。
    fn store_card(
        &mut self,
        at: usize,
        row: &StoreRow,
        picking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = lay::Look::of(cx);
        let stop = self.stop(stop_key(&row.name, &row.source), window, cx);
        let (tick, whose) = (("store-tick", at), (row.name.as_str(), row.source.as_str()));
        let ticked = picking || stop.lit;
        let tick_box = self.tick(tick, whose, &row.pick, Tick::Card, ticked, cx);
        let cover = self.frame(Self::cover(row, at, Cut::Card, 42.), cx);
        let act = self.act_cell(at, whose, &row.act, false, cx);
        let hover = ui::tones(cx).card_hover;
        let head = h_flex()
            .mt(px(10.))
            .mx(px(4.))
            .min_h(px(24.))
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(72.))
                    .gap(px(8.))
                    .child(
                        ui::clipped(("store-name", at), row.name.clone())
                            .text_size(ui::text_px(13.5))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .children(from_chip(at, &row.from, &row.source, cx)),
            )
            .children(act.map(|act| div().flex_shrink(1.).min_w_0().child(act)));
        let card = v_flex()
            .id(("store-row", at))
            .test_support()
            .aria_label(row.name.clone())
            .group(batch::group(tick))
            .relative()
            .min_w_0()
            .px(px(10.))
            .pt(px(10.))
            .pb(px(12.))
            .rounded(px(14.))
            .cursor_pointer()
            .map(|card| match row.pick.on {
                true => batch::ringed(card, cx),
                false => card.card_face(cx).hover(move |s| s.bg(hover)),
            })
            .child(cover)
            .child(head)
            .child(
                ui::clamped(("store-about", at), row.about.clone(), 3)
                    .test_support()
                    .aria_label(row.about.clone())
                    .mt(px(3.))
                    .mx(px(4.))
                    .whitespace_normal()
                    .text_size(ui::text_px(12.5))
                    .line_height(relative(1.55))
                    .text_color(if row.failed { look.danger } else { look.muted }),
            )
            .children(
                tick_box.map(|tick| (div().absolute().left(px(14.)).top(px(14.))).child(tick)),
            );
        let open = Self::open_row(row);
        self.reach(card, &stop, open, cx).into_any_element()
    }

    fn store_row(
        &mut self,
        at: usize,
        row: &StoreRow,
        picking: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = window.viewport_size().width.as_f32();
        let look = lay::Look::of(cx);
        let (muted, danger) = (look.muted, look.danger);
        let about = SharedString::from(row.about.clone());
        let stop = self.stop(stop_key(&row.name, &row.source), window, cx);
        let (tick, whose) = (("store-tick", at), (row.name.as_str(), row.source.as_str()));
        let ticked = picking || stop.lit;
        let tick_box = self.tick(tick, whose, &row.pick, Tick::Row, ticked, cx);
        let cover = self.frame(Self::cover(row, at, Cut::Row, 26.), cx);
        let line = prefs::list_row(("store-row", at), cx)
            .test_support()
            .aria_label(row.name.clone())
            .group(batch::group(tick))
            .relative()
            .py(px(10.))
            .cursor_pointer()
            .when(row.pick.on, |line| line.bg(look.selected))
            .child(tick_cell(tick_box))
            .child(cover.w(px(128.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        name_line(at, &row.name, &row.version, 13.5, cx).children(from_chip(
                            at,
                            &row.from,
                            &row.source,
                            cx,
                        )),
                    )
                    .child(
                        ui::clipped_with_tip(("store-about", at), about.clone(), about.clone())
                            .test_support()
                            .aria_label(about)
                            .text_size(ui::text_px(12.))
                            .text_color(if row.failed { danger } else { muted }),
                    ),
            )
            .children(kinds_cell(("store-kinds", at), &row.kinds, width, look))
            .child(
                h_flex()
                    .flex_none()
                    .w(ui::text_px(124.))
                    .justify_end()
                    .children(self.act_cell(at, whose, &row.act, false, cx)),
            );
        let open = Self::open_row(row);
        self.reach(line, &stop, open, cx).into_any_element()
    }

    /// 插件源 `source` 里一个插件的介绍；`store` 是从插件库来的（返回到那里）。
    pub(super) fn render_intro(
        &mut self,
        name: &str,
        source: &str,
        store: bool,
        wide: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = lay::Look::of(cx);
        let (muted, danger, warning) = (look.muted, look.danger, look.warning);
        let back = Button::new("intro-back")
            .ghost()
            .small()
            .icon(
                Icon::new(IconName::ArrowLeft)
                    .size(px(14.))
                    .text_color(muted),
            )
            .child(
                div()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(match store {
                        true => tr("插件库"),
                        false => tr("已安装"),
                    }),
            )
            .on_click(cx.listener(|this, _, window, cx| this.close_intro(window, cx)));
        let head = h_flex().flex_none().min_h(px(48.)).px(px(16.)).child(back);
        let scroll = self.scroll.clone();
        let live = self.live(cx).is_some();
        let read = self.intros.get(&self.intro_key(name, source, cx));
        let intro = read.and_then(|read| read.got.clone());
        let unread = read.is_none();
        let error = read.map(|read| read.error.clone()).unwrap_or_default();
        let view = self.intro(name, source, intro.as_deref(), cx);
        let Some(view) = view else {
            // 目录、装着的都还没读到
            let waits =
                self.listing.is_none() || self.host.read(cx).plugins().is_none() || self.reading;
            let text = match (live, waits) {
                (false, _) => tr("主机未连接").to_string(),
                (_, true) => tr("正在读取…").to_string(),
                _ => tf!("插件库中没有「{name}」", name),
            };
            let said = prefs::lead(text, cx).into_any_element();
            return prefs::page("host-plugins", head, prefs::WIDE, Some(&scroll), [said])
                .into_any_element();
        };
        let doc = v_flex()
            .flex_1()
            .min_w_0()
            .w_full()
            .map(|doc| match unread {
                true => doc.child(wait(tr("正在读取…"), muted)),
                false => doc.child(self.readme(&view)),
            })
            .when(!error.is_empty(), |doc| {
                doc.child(
                    wait(tf!("无法读取说明：{err}", err = error), muted)
                        .when(!view.readme.is_empty(), |text| text.mt(px(10.))),
                )
            })
            .children(changes(&view, cx));
        let aside = aside(&view, &self.app.clone(), &self.key, cx);
        let body = match wide {
            true => h_flex()
                .items_start()
                .gap(px(36.))
                .child(doc)
                .child(aside.flex_none().w(px(268.))),
            false => v_flex().gap(px(22.)).child(aside.w_full()).child(doc),
        };
        let notes = |texts: Vec<String>, color: Hsla| {
            let cx: &App = cx;
            div().pt(px(14.)).child(warn(texts, color, cx))
        };
        let (trouble, wrong) = (
            (!view.trouble.is_empty()).then(|| notes(vec![view.trouble.clone()], danger)),
            (!view.wrong.is_empty()).then(|| notes(view.wrong.clone(), warning)),
        );
        let page = v_flex()
            .relative()
            .w_full()
            .child(self.gauge(cx))
            .child(self.intro_head(&view, live, cx))
            .children(trouble)
            .children(wrong)
            .children(self.render_shots(&view.shots, &view.icon, window, cx))
            .child(body.pt(px(20.)))
            .into_any_element();
        prefs::page("host-plugins", head, prefs::WIDE, Some(&scroll), [page])
            .tab_group()
            .track_focus(&self.inside)
            .children(self.render_zoom(&view.shots, cx))
            .into_any_element()
    }

    fn intro_head(&self, view: &IntroView, live: bool, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        // 装着的可能是别的源里同名的那一个
        let row = (self.host.read(cx).row(&view.name))
            .filter(|_| view.installed)
            .cloned();
        let settings = row.as_ref().is_some_and(|row| row.settings.is_some());
        let name = view.name.clone();
        h_flex()
            .gap(px(14.))
            .child(tile(&view.icon, 48., 23., 12., cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .id("intro-name")
                            .test_support()
                            .aria_label(view.name.clone())
                            .flex_wrap()
                            .gap(px(8.))
                            .child(name_line(usize::MAX, &view.name, &view.version, 18., cx))
                            .when(!view.resident.is_empty(), |line| {
                                line.child(chip(view.resident.clone(), "", cx))
                            })
                            .children(from_chip(usize::MAX, &view.from, &view.from_tip, cx))
                            .when(!view.state.is_empty(), |line| {
                                line.child(chip(view.state.clone(), &view.tone, cx))
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(view.about.clone()),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .children(self.act_cell(
                        usize::MAX,
                        (&view.name, &view.source),
                        &view.act,
                        true,
                        cx,
                    ))
                    .when(settings, |tools| {
                        tools.child(
                            Button::new("intro-settings")
                                .secondary()
                                .label(tr("设置"))
                                .disabled(!live || self.busy(cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.host.update(cx, |host, cx| {
                                        host.settings_dialog(&name, None, window, cx)
                                    })
                                })),
                        )
                    })
                    .children(row.map(|row| self.menu_button(usize::MAX, &row, true, cx))),
            )
    }

    fn readme(&self, view: &IntroView) -> TextView {
        let (app, host) = (self.app.clone(), self.key.clone());
        let text = TextView::markdown("intro-readme", view.readme.clone());
        fr_ui::code_copy::code_blocks(text, StyleRefinement::default())
            .selectable(true)
            .w_full()
            .text_size(ui::text_px(14.))
            .line_height(relative(1.65))
            .on_link_click(move |url, _, window, cx| {
                fr_ui::plugin_work::open_url(&app, &host, url, window, cx)
            })
    }
}

/// 第三方插件源的名字，悬停看它的地址；官方的没有。和名称排在一行，放不下时先截它。
fn from_chip(at: usize, from: &str, url: &str, cx: &App) -> Option<AnyElement> {
    let url = SharedString::from(url.to_string());
    (!from.is_empty()).then(|| {
        chip(from.to_string(), "", cx)
            .id(("store-from", at))
            .test_support()
            .aria_label(from.to_string())
            .flex_shrink(9999.)
            .min_w(px(44.))
            .max_w(px(240.))
            .tooltip(move |window, cx| ui::full_text_tip(url.clone(), window, cx))
            .into_any_element()
    })
}

/// 图标的底：`size` 见方，图标 `glyph_size`。
pub(super) fn tile(icon: &str, size: f32, glyph_size: f32, radius: f32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(theme.list_active)
        .text_color(theme.link)
        .child(glyph(icon).size(px(glyph_size)))
}

fn name_line(at: usize, name: &str, version: &str, size: f32, cx: &App) -> Div {
    h_flex()
        .min_w_0()
        .items_baseline()
        .gap(px(8.))
        .child(
            ui::clipped(("store-name", at), name.to_string())
                .min_w_0()
                .text_size(ui::text_px(size))
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            div()
                .flex_none()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(version.to_string()),
        )
}

pub(super) fn message(text: String, muted: Hsla) -> Stateful<Div> {
    div()
        .id("store-message")
        .px(px(14.))
        .py(px(12.))
        .text_color(muted)
        .whitespace_normal()
        .child(text)
}

fn wait(text: impl Into<SharedString>, muted: Hsla) -> Div {
    div()
        .text_sm()
        .text_color(muted)
        .whitespace_normal()
        .child(text.into())
}

/// 一条提醒：几行字，前面一个三角。
fn warn(lines: Vec<String>, color: Hsla, cx: &App) -> Div {
    lay::strip(IconName::TriangleAlert, color, cx).child(
        v_flex().flex_1().min_w_0().children(
            lines
                .into_iter()
                .map(|line| div().whitespace_normal().child(line)),
        ),
    )
}

fn title(text: &'static str, first: bool, muted: Hsla) -> Div {
    div()
        .when(!first, |title| title.mt(px(22.)))
        .mb(px(8.))
        .text_size(ui::text_px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(muted)
        .child(text)
}

fn bullets(lines: &[String], gap: f32) -> Div {
    let lines = lines.iter().map(|line| {
        h_flex()
            .items_start()
            .gap(px(8.))
            .child(div().flex_none().w(px(8.)).child("•"))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .child(line.clone()),
            )
    });
    v_flex()
        .gap(px(gap))
        .text_size(ui::text_px(13.5))
        .line_height(relative(1.6))
        .children(lines)
}

fn changes(view: &IntroView, cx: &App) -> Option<Div> {
    if view.changes.is_empty() {
        return None;
    }
    let muted = cx.theme().muted_foreground;
    let rows = view.changes.iter().enumerate().map(|(at, one)| {
        h_flex()
            .id(("intro-change", at))
            .test_support()
            .aria_label(format!("{} {}", one.version, one.items.join(" ")))
            .items_start()
            .gap(px(14.))
            .py(px(7.))
            .child(
                v_flex()
                    .flex_none()
                    .w(px(92.))
                    .gap(px(2.))
                    .text_xs()
                    .child(
                        div()
                            .font_family(fr_ui::fonts::mono())
                            .child(one.version.clone()),
                    )
                    .child(div().text_color(muted).child(one.date.clone())),
            )
            .child(bullets(&one.items, 0.).flex_1().min_w_0())
    });
    Some(
        v_flex()
            .child(title(tr("更新记录"), false, muted))
            .children(rows),
    )
}

/// 右边那一栏：提供哪些、启用后能做什么、信息。
fn aside(view: &IntroView, app: &Entity<fr_ui::app_state::AppState>, key: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, warning) = (theme.muted_foreground, theme.warning);
    let mut first = true;
    let mut head = move |text| title(text, std::mem::take(&mut first), muted);
    let gives = (!view.gives.is_empty()).then(|| {
        let rows = view.gives.iter().enumerate().map(|(at, one)| {
            h_flex()
                .min_h(px(28.))
                .gap(px(8.))
                .text_size(ui::text_px(13.5))
                .child(glyph(&one.icon).size(px(14.)).text_color(muted))
                .child(
                    ui::clipped(("intro-kind", at), one.kind.clone())
                        .flex_none()
                        .max_w(relative(0.6))
                        .text_color(muted),
                )
                .child(
                    div().flex_1().min_w_0().flex().justify_end().child(
                        ui::clipped(("intro-give", at), one.name.clone())
                            .when(!one.known, |name| name.text_color(warning)),
                    ),
                )
        });
        v_flex().child(head(tr("提供"))).children(rows)
    });
    let points = (!view.points.is_empty()).then(|| {
        v_flex()
            .child(head(tr("启用后")))
            .child(bullets(&view.points, 3.))
    });
    let facts = (!view.facts.is_empty()).then(|| {
        let rows = view.facts.iter().enumerate().map(|(at, fact)| {
            let value = div()
                .id(("intro-fact", at))
                .test_support()
                .aria_label(fact.value.clone())
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .when(fact.mono, |value| {
                    value.text_xs().font_family(fr_ui::fonts::mono())
                })
                .child(fact.value.clone())
                .when(!fact.url.is_empty(), |value| {
                    let (app, key, url) = (app.clone(), key.to_string(), fact.url.clone());
                    value.cursor_pointer().hover(|s| s.underline()).on_click(
                        move |_, window, cx| {
                            fr_ui::plugin_work::open_url(&app, &key, &url, window, cx)
                        },
                    )
                });
            h_flex()
                .items_start()
                .gap(px(12.))
                .py(px(4.))
                .text_size(ui::text_px(13.5))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(56.))
                        .text_color(muted)
                        .child(fact.name.clone()),
                )
                .child(value)
        });
        v_flex().child(head(tr("信息"))).children(rows)
    });
    v_flex().children(gives).children(points).children(facts)
}
