//! 「管理此主机 → 托管平台」（同网页 `ManageForges.tsx`）：各主机名是哪种平台，令牌、接口的地址，用到它的仓库、
//! 能不能登录。

use fr_core::forge::Board;
use fr_core::i18n::tr;
use fr_core::library::Listing;
use fr_front::forge::{ForgeFix, SiteLine, sites};
use fr_ui::app_state::AppState;
use fr_ui::forge_site::{self, PluginFor, Which};
use fr_ui::hooks::{self, PluginPlace};
use fr_ui::plugin_host::HostPlugins;
use fr_ui::{lay, prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

pub struct ForgesPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；读到之前留着上次的
    board: Option<Board>,
    error: Option<String>,
    loading: bool,
    /// 正在逐个试登录
    checking: bool,
    /// 试着的时候又存了一个：试完再来一遍
    again: bool,
    /// 只能打开网页的平台，插件库里有没有认得它的
    listing: Listing,
    plugins: Entity<HostPlugins>,
}

impl ForgesPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let plugins = HostPlugins::of(&app, key, cx);
        cx.observe(&plugins, |_, _, cx| cx.notify()).detach();
        if let Some(conn) = app.read(cx).live_conn(key) {
            forge_site::read_store(&conn, cx, |this: &mut Self, listing| this.listing = listing);
        }
        let mut page = Self {
            app,
            key: key.to_string(),
            board: None,
            error: None,
            loading: false,
            checking: false,
            again: false,
            listing: Listing::default(),
            plugins,
        };
        page.load(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 有几个主机名：左栏后面的数。
    pub fn count(&self) -> Option<usize> {
        self.board.as_ref().map(|board| board.sites.len())
    }

    /// 读一遍，不去平台上试登录。
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.read(false, cx);
    }

    /// 打开了这一页：先列出来，再逐个试登录。
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.read(false, cx);
        self.read(true, cx);
    }

    fn read(&mut self, check: bool, cx: &mut Context<Self>) {
        let busy = if check { self.checking } else { self.loading };
        if busy {
            self.again |= check;
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        match check {
            true => self.checking = true,
            false => self.loading = true,
        }
        let ask = conn.forges(check);
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                match check {
                    true => this.checking = false,
                    false => this.loading = false,
                }
                match got {
                    // 试着登录的还在路上，先列出来的不盖掉它的结果
                    Ok(board) => {
                        this.board = Some(board);
                        this.error = None;
                    }
                    Err(err) => this.error = Some(format!("{err:#}")),
                }
                if check && std::mem::take(&mut this.again) {
                    this.read(true, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 添加（`host` 空着）、改一个；改完再逐个试登录。
    fn edit(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let which = match host.is_empty() {
            true => Which::Add,
            false => Which::Edit,
        };
        let this = cx.entity().downgrade();
        let (app, key) = (self.app.clone(), self.key.clone());
        forge_site::open(
            &app,
            &key,
            which,
            host,
            window,
            cx,
            move |settled, _, cx| {
                this.update(cx, |this, cx| {
                    this.board = Some(settled.board);
                    this.error = None;
                    this.read(true, cx);
                })
                .ok();
            },
        );
    }

    fn render_row(
        &self,
        ix: usize,
        site: &SiteLine,
        plugin: Option<PluginFor>,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = lay::Look::of(cx);
        let tone = match site.tone.as_str() {
            "warn" => look.warning,
            "bad" => look.danger,
            _ => look.muted,
        };
        // 哪种平台，哪几个仓库用到它（悬停看目录）
        let names: Vec<&str> = (site.repos.iter())
            .map(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()))
            .map(Option::unwrap_or_default)
            .collect();
        let small = [site.name.clone(), names.join(tr("、"))];
        let small: Vec<String> = small.into_iter().filter(|part| !part.is_empty()).collect();
        let (small, whole) = (small.join(" · "), site.repos.join("\n"));
        let tip = site.tip.clone();
        let (host, edit) = (site.host.clone(), site.host.clone());
        let fix = site.fix;
        let button = |label: String| prefs::button(("forge-fix", ix), label).disabled(off);
        let act = match (site.button.is_empty(), plugin) {
            (false, _) => Some(button(site.button.clone()).on_click(cx.listener(
                move |this, _, window, cx| match fix {
                    ForgeFix::Plugins => {
                        hooks::plugin_place(&this.key, PluginPlace::Installed, window, cx)
                    }
                    _ => this.edit(&host, window, cx),
                },
            ))),
            (true, Some(plugin)) => {
                let label = match plugin.had {
                    true => tr("管理插件"),
                    false => tr("安装插件…"),
                };
                Some(
                    button(label.to_string()).on_click(cx.listener(move |this, _, window, cx| {
                        hooks::plugin_place(&this.key, plugin.place(), window, cx)
                    })),
                )
            }
            (true, None) => None,
        };
        let whole = match whole.is_empty() {
            true => small.clone(),
            false => whole,
        };
        prefs::list_row(("forge-row", ix), cx)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::clipped(("forge-host", ix), site.host.clone())
                            .text_size(ui::text_px(13.5)),
                    )
                    .child(
                        ui::clipped_with_tip(("forge-repos", ix), small, whole)
                            .text_size(ui::text_px(12.))
                            .text_color(look.muted),
                    ),
            )
            .child(
                lay::cell(look)
                    .id(("forge-state", ix))
                    .test_support()
                    .text_color(tone)
                    .child(site.state.clone())
                    .when(!tip.is_empty(), |cell| {
                        cell.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                    }),
            )
            .child(
                h_flex().flex_none().gap(px(6.)).children(act).child(
                    prefs::button(("forge-edit", ix), tr("编辑…"))
                        .disabled(off)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.edit(&edit, window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }
}

impl Render for ForgesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = self.app.read(cx).live_conn(&self.key).is_none();
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .child(
                ui::busy(
                    Button::new("forges-refresh").ghost(),
                    IconName::RefreshCw,
                    "",
                    self.checking,
                )
                .small()
                .tooltip(tr("刷新"))
                .disabled(off || self.checking)
                .on_click(cx.listener(|this, _, _, cx| this.read(true, cx))),
            )
            .child(
                lay::create("forges-add", tr("添加…"))
                    .disabled(off || self.board.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.edit("", window, cx))),
            );
        let head = lay::page_head(tr("托管平台"), "", buttons, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(error) = &self.error {
            rows.push(prefs::nothing(error.clone(), cx));
        }
        match &self.board {
            None if off => rows.push(prefs::nothing(tr("主机未连接"), cx)),
            None if self.error.is_some() => {}
            None => rows.push(prefs::nothing(tr("正在读取…"), cx)),
            Some(board) if board.sites.is_empty() => {
                rows.push(prefs::nothing(tr("暂无托管平台"), cx))
            }
            Some(board) => {
                let lines = sites(board, forge_site::clock().now);
                rows.extend((lines.iter().zip(&board.sites).enumerate()).map(
                    |(ix, (line, site))| {
                        let plugins = self.plugins.read(cx);
                        let plugin = (board.kind(&site.forge))
                            .and_then(|kind| forge_site::plugin_for(kind, &self.listing, plugins));
                        self.render_row(ix, line, plugin, off, cx)
                    },
                ));
            }
        }
        let list = prefs::list(rows, cx).into_any_element();
        prefs::page("host-forges", head, prefs::WIDE, None, [list])
    }
}
