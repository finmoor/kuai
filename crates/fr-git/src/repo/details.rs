//! Git、文件两页的详情面板（`docs/design/git-files/`，同会话页第五版 `.card`）：主机和目录、用 VS Code
//! 打开、所属工作区，此仓库的会话和新建会话。顶栏右边的按钮开、关，浮在内容右上角，不记。

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::{floating, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{RepoEvent, RepoView};

/// 面板的宽度（同会话页）
const CARD_WIDTH: f32 = 280.;
const CARD_RADIUS: f32 = 16.;
/// 面板里一行的高度、圆角
const ROW_HEIGHT: f32 = 36.;
const ROW_RADIUS: f32 = 9.;
/// 会话最多列这么多个，再多的到会话页看
const SESSIONS_MAX: usize = 8;

/// 面板里的一行（第五版 `.cr`）：前面一个图标，里面的东西由各行放。不能点。
fn card_row_bare(id: impl Into<ElementId>, icon: Option<IconName>, cx: &App) -> Stateful<Div> {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .id(id)
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(10.))
        .gap(px(10.))
        .rounded(px(ROW_RADIUS))
        .children(icon.map(|icon| Icon::new(icon).size(px(16.)).flex_none().text_color(muted)))
}

/// 能点的一行：悬停垫一层底。
fn card_row(id: impl Into<ElementId>, icon: Option<IconName>, cx: &App) -> Stateful<Div> {
    let hover = cx.theme().list_hover;
    card_row_bare(id, icon, cx)
        .cursor_pointer()
        .hover(|s| s.bg(hover))
}

impl RepoView {
    /// 顶栏的按钮：开、关详情面板。
    pub(super) fn toggle_details(&mut self, cx: &mut Context<Self>) {
        self.details_open = !self.details_open;
        cx.notify();
    }

    /// 详情面板，浮在内容右上角。
    pub(super) fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, fg, hover) = (
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.secondary_hover,
        );
        let tones = ui::tones(cx);
        let app = self.app.read(cx);
        let server = (self.entry.server.as_deref())
            .and_then(|id| app.server(id))
            .cloned();
        let via = (self.entry.server.as_deref())
            .and_then(fr_ui::machines::split_relay)
            .map(|(via, _)| app.machine_name(via));
        let section = || v_flex().p(px(6.));
        // 主机和目录，行尾复制路径
        let path: SharedString = self.entry.path.clone().into();
        let copy_path = self.entry.path.clone();
        let host_row = card_row_bare("repo-details-host", Some(IconName::Monitor), cx)
            .child(
                div()
                    .flex_none()
                    .max_w(px(110.))
                    .truncate()
                    .child(self.place_label(cx)),
            )
            .child(
                ui::clipped("repo-details-path", path)
                    .flex_1()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .text_color(tones.dim),
            )
            .child(
                div()
                    .id("repo-details-copy")
                    .flex_none()
                    .size(px(26.))
                    .mr(px(-6.))
                    .rounded(px(7.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(muted)
                    .hover(|s| s.bg(hover).text_color(fg))
                    .child(Icon::new(IconName::Copy).size(px(14.)))
                    .tooltip(|window, cx| ui::tip(tr("复制仓库路径"), window, cx))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                    }),
            );
        // 用 VS Code 打开；箭头是别的打开方式（外部终端、资源管理器、托管平台的网页）
        let code_row = {
            let dir = self.entry.path.clone();
            let (open_dir, menu_dir) = (dir.clone(), dir.clone());
            let (open_server, menu_server, menu_via) =
                (server.clone(), server.clone(), via.clone());
            let app = self.app.clone();
            let web = self.web_menu(cx).map(std::rc::Rc::new);
            let disabled = via.is_some();
            let label = match &server {
                Some(_) => tr("在 VS Code 中打开（Remote-SSH）"),
                None => tr("在 VS Code 中打开"),
            };
            card_row("repo-details-code", Some(IconName::ExternalLink), cx)
                .when(disabled, |row| row.opacity(0.5).cursor_default())
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    Button::new("repo-details-open-in")
                        .ghost()
                        .xsmall()
                        .icon(ui::icon_small(IconName::ChevronDown))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
                            let menu = super::open_in_items(
                                menu,
                                &menu_dir,
                                &menu_via,
                                &menu_server,
                                &app,
                                cx,
                            );
                            match &web {
                                Some(web) => web(menu, window, cx),
                                None => menu,
                            }
                        }),
                )
                .when_some(via.clone(), |row, via| {
                    let tip = tf!("经由 {via} 连接的仓库不支持以上两项。", via = via);
                    row.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .when(!disabled, |row| {
                    row.on_click(move |_, window, cx| {
                        let result = match &open_server {
                            Some(server) => {
                                fr_ui::shell::open_vscode_remote(&server.destination, &open_dir)
                            }
                            None => fr_ui::shell::open_vscode(&open_dir),
                        };
                        fr_ui::shell::report(result, window, cx);
                    })
                })
        };
        // 所属工作区（子仓库跟着它所在的仓库，不单独加入）
        let home_row = self.sub_of.is_none().then(|| self.render_home_row(cx));
        v_flex()
            .id("repo-details")
            .absolute()
            .top(px(2.))
            .right(px(12.))
            .w(px(CARD_WIDTH))
            .max_h_full()
            .rounded(px(CARD_RADIUS))
            .border_1()
            .border_color(border)
            .bg(tones.card)
            .overflow_hidden()
            .shadow_lg()
            .occlude()
            .text_size(ui::text_px(13.5))
            .child(section().child(host_row).child(code_row).children(home_row))
            .child(
                section()
                    .border_t_1()
                    .border_color(border)
                    .child(self.render_session_rows(cx)),
            )
            .child(floating::mark(px(CARD_RADIUS)).inset(px(-1.)))
            .into_any_element()
    }

    /// 「工作区」那一行：所属的工作区（在几个里的后面写「+N」），点了去管理工作区；没加入的点开可以
    /// 添加。
    fn render_home_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let app = self.app.read(cx);
        let hint = self.home_hint.as_ref();
        let homes = fr_ui::ws_links::homes(app, &self.entry, hint);
        let end = match homes.first() {
            Some(key) => h_flex()
                .gap(px(6.))
                .child(ui::hue_mark(ui::hue(app.workspace_hue(key), cx), 7.))
                .child(
                    div()
                        .max_w(px(120.))
                        .truncate()
                        .child(app.workspace_name(key)),
                )
                .when(homes.len() > 1, |end| {
                    end.child(format!("+{}", homes.len() - 1))
                }),
            None => h_flex().child(tr("未加入")),
        };
        let button = Button::new("repo-details-home")
            .ghost()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px(px(10.))
            .rounded(px(ROW_RADIUS))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(10.))
                    .text_size(ui::text_px(13.5))
                    .child(
                        Icon::new(IconName::Layers)
                            .size(px(16.))
                            .flex_none()
                            .text_color(muted),
                    )
                    .child(div().flex_1().child(tr("工作区")))
                    .child(
                        end.flex_none()
                            .text_size(ui::text_px(12.5))
                            .text_color(muted),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(12.))
                            .flex_none()
                            .text_color(muted),
                    ),
            );
        fr_ui::ws_links::button(
            button,
            &self.app,
            &self.entry,
            self.home_hint.clone(),
            fr_ui::ws_links::plain_add(&self.app),
            Anchor::TopRight,
            false,
            cx,
        )
    }

    /// 此仓库的会话（点了到会话页看），最后「新建会话」。
    fn render_session_rows(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let rows = self.sessions(cx);
        let entry = self.entry.clone();
        let head = card_row("repo-details-sessions", None, cx)
            .h(px(30.))
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .child(tf!("此仓库的会话 · {n}", n = rows.len()))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(RepoEvent::Sessions(entry.clone()))));
        let items: Vec<AnyElement> = rows
            .iter()
            .take(SESSIONS_MAX)
            .enumerate()
            .map(|(at, row)| {
                let id = row.id.clone();
                card_row(("repo-details-session", at), None, cx)
                    .child(fr_term::term_look::agent_icon(row, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(fr_term::term_look::term_name(row, cx)),
                    )
                    .child(fr_term::term_look::row_status(row, false, cx))
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(RepoEvent::Terminal(id.clone()))),
                    )
                    .into_any_element()
            })
            .collect();
        let new = card_row("repo-details-new", Some(IconName::Plus), cx)
            .text_color(muted)
            .child(tr("新建会话"))
            .on_click(cx.listener(|this, _, window, cx| this.new_terminal(window, cx)));
        v_flex().child(head).children(items).child(new)
    }
}
