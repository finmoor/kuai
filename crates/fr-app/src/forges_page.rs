//! 「管理此主机 → 托管平台」（同网页 `ManageForges.tsx`）：各主机名是哪种平台，令牌、接口的地址，用到它的仓库、
//! 能不能登录。

use fr_core::forge::Board;
use fr_core::i18n::{tr, tr_key};
use fr_core::library::Listing;
use fr_front::forge::{ForgeFix, SiteLine, sites};
use fr_ui::app_state::AppState;
use fr_ui::forge_site::{self, PluginFor, Which};
use fr_ui::hooks::{self, PluginPlace};
use fr_ui::plugin_host::HostPlugins;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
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
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let tone = match site.tone.as_str() {
            "warn" => theme.warning,
            "bad" => theme.danger,
            "mute" => muted,
            _ => theme.foreground,
        };
        let names: Vec<&str> = (site.repos.iter())
            .map(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty()))
            .map(Option::unwrap_or_default)
            .collect();
        let (names, whole) = (names.join(tr("、")), site.repos.join("\n"));
        let tip = site.tip.clone();
        let (host, edit) = (site.host.clone(), site.host.clone());
        let fix = site.fix;
        let button = |label: String| {
            Button::new(("forge-fix", ix))
                .small()
                .secondary()
                .label(label)
                .disabled(off)
        };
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
        cells(
            compact,
            ui::clipped(("forge-host", ix), site.host.clone())
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(13.))
                .into_any_element(),
            ui::clipped(("forge-name", ix), site.name.clone()).into_any_element(),
            div()
                .id(("forge-repos", ix))
                .truncate()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(names)
                .when(!whole.is_empty(), |cell| {
                    cell.tooltip(move |window, cx| ui::tip(whole.clone(), window, cx))
                })
                .into_any_element(),
            div()
                .id(("forge-state", ix))
                .test_support()
                .truncate()
                .text_size(ui::text_px(13.))
                .text_color(tone)
                .child(site.state.clone())
                .when(!tip.is_empty(), |cell| {
                    cell.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .into_any_element(),
            h_flex()
                .justify_end()
                .gap(px(6.))
                .children(act)
                .child(
                    Button::new(("forge-edit", ix))
                        .small()
                        .ghost()
                        .icon(ui::icon_small(IconName::Pencil))
                        .tooltip(tr("编辑"))
                        .disabled(off)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.edit(&edit, window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }
}

/// 窗口窄过它：不画「仓库」一列（同网页）
const NARROW_BELOW: f32 = 1000.;

/// 表格的一行：网址、平台、仓库、状态、按钮。
fn cells(
    compact: bool,
    host: AnyElement,
    name: AnyElement,
    repos: AnyElement,
    state: AnyElement,
    act: AnyElement,
) -> Div {
    let grow = |share: f32| div().flex_1().flex_grow(share).min_w_0();
    h_flex()
        .gap(px(14.))
        .px(px(14.))
        .min_h(px(44.))
        .child(grow(1.3).child(host))
        .child(div().flex_none().w(px(120.)).min_w_0().child(name))
        .when(!compact, |row| row.child(grow(1.).child(repos)))
        .child(div().flex_none().w(px(116.)).child(state))
        .child(div().flex_none().w(px(136.)).child(act))
}

impl Render for ForgesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let compact = window.viewport_size().width.as_f32() <= NARROW_BELOW;
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.sidebar);
        let off = self.app.read(cx).live_conn(&self.key).is_none();
        let head = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("托管平台")),
            )
            .child(
                ui::busy(
                    Button::new("forges-refresh").secondary(),
                    IconName::RefreshCw,
                    "",
                    self.checking,
                )
                .small()
                .ghost()
                .tooltip(tr("刷新"))
                .disabled(off || self.checking)
                .on_click(cx.listener(|this, _, _, cx| this.read(true, cx))),
            )
            .child(
                Button::new("forges-add")
                    .small()
                    .secondary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("添加…"))
                    .disabled(off || self.board.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.edit("", window, cx))),
            );
        let title = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .whitespace_nowrap()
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
        let mut table = v_flex()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(panel)
            .text_sm()
            .child(
                cells(
                    compact,
                    title(tr_key("网址")),
                    title(tr_key("平台")),
                    title(tr_key("仓库")),
                    title(tr_key("状态")),
                    div().into_any_element(),
                )
                .min_h(px(32.)),
            );
        if let Some(error) = &self.error {
            table = table.child(message(error.clone()));
        }
        table = match &self.board {
            None if off => table.child(message(tr("主机未连接").to_string())),
            None if self.error.is_some() => table,
            None => table.child(message(tr("正在读取…").to_string())),
            Some(board) if board.sites.is_empty() => {
                table.child(message(tr("暂无托管平台").to_string()))
            }
            Some(board) => {
                let lines = sites(board, forge_site::clock().now);
                let rows: Vec<Div> = (lines.iter().zip(&board.sites).enumerate())
                    .map(|(ix, (line, site))| {
                        let plugins = self.plugins.read(cx);
                        let plugin = (board.kind(&site.forge))
                            .and_then(|kind| forge_site::plugin_for(kind, &self.listing, plugins));
                        self.render_row(ix, line, plugin, off, compact, cx)
                            .border_t_1()
                            .border_color(border)
                    })
                    .collect();
                table.children(rows)
            }
        };
        v_flex().gap(px(10.)).child(head).child(table)
    }
}
