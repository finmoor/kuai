//! 升级在界面上的样子（原型在 docs/design/update/，选的是 A）：
//! 标题栏齿轮左边的小牌，点开一个小窗看说明、升级；「设置 → 关于」里的版本那一行。
//! 逻辑在 `update.rs`。

use std::sync::atomic::Ordering;
use std::time::SystemTime;

use fr_core::i18n::tr;
use fr_core::tf;
use fr_ui::text::human_size;
use fr_ui::ui::Faces as _;
use fr_ui::{marks, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::update::{self, Problem, Release, Stage, Updater};

/// 小牌只留图标时多宽
pub const PILL_BARE: f32 = 28.;
/// 小牌里字的大小
const PILL_TEXT: f32 = 12.5;

/// 小牌带字时多宽；没有小牌的是 None。比画出来的略宽，不会比它窄。
pub fn pill_width(updater: &Entity<Updater>, window: &Window, cx: &App) -> Option<f32> {
    let (_, text, ..) = pill_face(updater, cx)?;
    let run = TextRun {
        len: text.len(),
        ..window.text_style().to_run(text.len())
    };
    let size = ui::text_px(PILL_TEXT).to_pixels(window.rem_size());
    let line = (window.text_system()).shape_line(text.into(), size, &[run], None);
    // 图标 16、空隙 6、两边 8 和 10
    Some(f32::from(line.width).ceil() + 16. + 6. + 18. + 2.)
}

/// 小牌的图标、字、底色、字的颜色。
fn pill_face(updater: &Entity<Updater>, cx: &App) -> Option<(AnyElement, String, Hsla, Hsla)> {
    let this = updater.read(cx);
    if !this.needs_attention(cx) {
        return None;
    }
    let theme = cx.theme();
    let (fg, plain, danger) = (theme.foreground, theme.list_hover, theme.danger);
    let (ready, ready_fg) = (theme.button_primary, theme.button_primary_foreground);
    let icon = |name: IconName| ui::icon(name).into_any_element();
    Some(match &this.stage {
        Stage::Available(release) => (
            icon(IconName::CircleArrowUp),
            tf!("新版本 {version}", version = release.version),
            plain,
            fg,
        ),
        Stage::Downloading { release, got, .. } => (
            icon(IconName::Download),
            tf!(
                "正在下载 {percent}%",
                percent = percent(got.load(Ordering::Relaxed), release.asset.size)
            ),
            plain,
            fg,
        ),
        // .deb 的正在等管理员认证、apt 装
        Stage::Ready(_) if this.installing => (
            marks::sticks(15.).into_any_element(),
            tr("正在安装…").to_string(),
            plain,
            fg,
        ),
        Stage::Ready(_) => (
            icon(IconName::RotateCw),
            tr("重启以完成更新").to_string(),
            ready,
            ready_fg,
        ),
        Stage::Failed { .. } => (
            icon(IconName::TriangleAlert),
            tr("更新失败").to_string(),
            plain,
            danger,
        ),
        Stage::Idle => return None,
    })
}

/// 标题栏上的小牌：有新版本（没跳过）、正在下、下好了、出了错时才有。`bare`：放不下，只留图标。
pub fn title_pill(updater: &Entity<Updater>, bare: bool, cx: &App) -> Option<AnyElement> {
    let (mark, text, bg, color) = pill_face(updater, cx)?;
    let button = Button::new("update-pill")
        .ghost()
        .small()
        .h(px(26.))
        .rounded(px(8.))
        .bg(bg)
        .accessibility_label(text.clone())
        .map(|button| match bare {
            true => (button.w(px(PILL_BARE)).px(px(0.))).tooltip(text.clone()),
            false => button.pl(px(8.)).pr(px(10.)),
        })
        .child(
            h_flex()
                .gap(px(6.))
                .text_size(ui::text_px(PILL_TEXT))
                .text_color(color)
                .child(mark)
                .when(!bare, |pill| pill.child(text)),
        );
    let updater = updater.clone();
    Some(
        Popover::new("update-popover")
            .anchor(Anchor::TopRight)
            .trigger(button)
            .rounded(px(13.))
            .content(move |_, window, cx| {
                let popover = cx.entity();
                popover_body(&updater, &popover, window, cx)
            })
            .into_any_element(),
    )
}

/// 小牌点开的小窗。
fn popover_body(
    updater: &Entity<Updater>,
    popover: &Entity<PopoverState>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let this = updater.read(cx);
    let theme = cx.theme();
    let (muted, accent, danger, success) = (
        theme.muted_foreground,
        theme.link,
        theme.danger,
        theme.foreground,
    );
    let body = v_flex().w(px(340.)).gap_3().p_1();
    // 要点多、窗口矮（小屏幕、放大显示）时要点滚动，下面的按钮不能被挤出窗口：
    // 减去的是标题栏、小窗的边距、上面的版本号和下面的说明、按钮
    let notes_height = (window.viewport_size().height - px(300.)).max(px(80.));
    let body = match &this.stage {
        Stage::Available(release) => body
            .child(header(
                IconName::CircleArrowUp,
                accent,
                format!("Kuai {}", release.version),
                Some(release_meta(release)),
                cx,
            ))
            .child(
                div()
                    .id("update-notes")
                    .max_h(notes_height)
                    .overflow_y_scroll()
                    .child(notes(release, cx)),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(h_flex().child(page_link(release)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("需重启 Kuai，远程主机上的终端不受影响。")),
                    ),
            )
            .child(
                h_flex()
                    .justify_between()
                    .child(
                        Button::new("update-skip")
                            .ghost()
                            .small()
                            .label(tr("跳过此版本"))
                            .on_click(closing(popover, act(updater, |u, cx| u.skip(cx)))),
                    )
                    .child(download_button(updater)),
            ),
        Stage::Downloading { release, got, .. } => {
            let got = got.load(Ordering::Relaxed);
            body.child(header(
                IconName::Download,
                accent,
                tf!("正在下载 {version}", version = release.version),
                Some("github.com".into()),
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(bar(fraction(got, release.asset.size), px(332.), cx))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_xs()
                            .text_color(muted)
                            .child(format!(
                                "{} / {}",
                                human_size(got),
                                human_size(release.asset.size)
                            ))
                            .child(format!("{}%", percent(got, release.asset.size))),
                    ),
            )
            .child(h_flex().justify_end().child(cancel_button(updater)))
        }
        // .deb 的装好了、还没重启
        Stage::Ready(release) if this.installed => body
            .child(header(
                IconName::ShieldCheck,
                success,
                tf!("{version} 已安装", version = release.version),
                None,
                cx,
            ))
            .child(
                h_flex()
                    .justify_end()
                    .child(restart_button(updater, Some(popover), false)),
            ),
        Stage::Ready(release) => body
            .child(header(
                IconName::ShieldCheck,
                success,
                tf!("{version} 已下载", version = release.version),
                Some(tr("已通过 SHA-256 校验").into()),
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    // .deb 的启动时不会自己装（要管理员授权），还得点这个按钮
                    .child(match fr_ui::packaging::deb() {
                        true => tr("安装需管理员授权。"),
                        false => tr("下次启动 Kuai 时生效。"),
                    }),
            )
            .child(h_flex().justify_end().child(restart_button(
                updater,
                Some(popover),
                this.installing,
            ))),
        Stage::Failed { release, problem } => {
            let (title, detail) = problem_text(problem);
            let retry = matches!(
                problem,
                Problem::Download(_) | Problem::Digest | Problem::Install(_)
            ) && release.is_some();
            body.child(header(
                IconName::TriangleAlert,
                danger,
                title,
                Some(detail),
                cx,
            ))
            .children(problem_hint(problem, muted))
            .child(
                h_flex()
                    .justify_between()
                    .child(downloads_link(release.as_ref()))
                    .children(retry.then(|| {
                        Button::new("update-retry")
                            .primary()
                            .small()
                            .label(tr("重试"))
                            .loading(this.checking)
                            .on_click(act(updater, |u, cx| u.retry(cx)))
                    })),
            )
        }
        Stage::Idle => body,
    };
    body.into_any_element()
}

/// 「设置 → 关于」里的版本那一行：版本号、检查和升级的状态、按钮；有新版本时下面列出要点。
pub fn about_version(updater: &Entity<Updater>, cx: &App) -> AnyElement {
    let this = updater.read(cx);
    let theme = cx.theme();
    let (muted, danger) = (theme.muted_foreground, theme.danger);
    let status = |text: SharedString| div().text_sm().text_color(muted).child(text);
    let check_button = || {
        Button::new("update-check")
            .secondary()
            .small()
            .label(tr("检查更新"))
            .on_click(act(updater, |u, cx| u.check(true, cx)))
    };
    let right = h_flex().flex_none().gap_2().items_center();
    let right = match &this.stage {
        _ if crate::update::disabled() => {
            let name = fr_core::profile::dev_name().unwrap_or_default();
            right.child(status(
                tf!("开发版（{name}），不检查更新", name = name).into(),
            ))
        }
        _ if this.checking => right.child(status(tr("正在检查更新…").into())),
        Stage::Idle => {
            let text = match (this.checked_at, &this.updated_from) {
                (Some(at), _) => tf!("已是最新版本 · {when}检查", when = ago(at)),
                (None, Some(from)) => tf!("已从 {from} 更新", from = from.as_str()),
                (None, None) => String::new(),
            };
            right.child(status(text.into())).child(check_button())
        }
        Stage::Available(release) => {
            let text = if this.skipped(release, cx) {
                tf!("新版本 {version} · 已跳过", version = release.version)
            } else {
                tf!("新版本 {version}", version = release.version)
            };
            right
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.link)
                        .child(text),
                )
                .child(download_button(updater))
        }
        Stage::Downloading { release, got, .. } => {
            let got = got.load(Ordering::Relaxed);
            right
                .child(bar(fraction(got, release.asset.size), px(200.), cx))
                .child(status(
                    format!("{}%", percent(got, release.asset.size)).into(),
                ))
                .child(cancel_button(updater))
        }
        Stage::Ready(release) => right
            .child(status(
                match this.installed {
                    true => tf!("{version} 已安装", version = release.version),
                    false => tf!("{version} 已下载", version = release.version),
                }
                .into(),
            ))
            .child(restart_button(updater, None, this.installing)),
        Stage::Failed { release, problem } => {
            let (title, detail) = problem_text(problem);
            let text = div()
                .max_w(px(360.))
                .text_sm()
                .text_color(danger)
                .child(ui::clipped(
                    "update-problem",
                    tf!("{title}：{detail}", title, detail),
                ));
            match problem {
                Problem::Check(_) => right.child(text).child(check_button()),
                Problem::NotWritable(_) | Problem::DevBuild => {
                    right.child(text).child(downloads_link(release.as_ref()))
                }
                _ => right.child(text).child(
                    Button::new("update-retry")
                        .secondary()
                        .small()
                        .label(tr("重试"))
                        .on_click(act(updater, |u, cx| u.retry(cx))),
                ),
            }
        }
    };
    let release = match &this.stage {
        Stage::Available(r) | Stage::Ready(r) | Stage::Downloading { release: r, .. } => Some(r),
        _ => None,
    };
    let notes_box = release.map(|release| {
        v_flex()
            .gap(px(6.))
            .px(px(16.))
            .py(px(12.))
            .rounded(px(14.))
            .card_face(cx)
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{} · {}", release.version, release_meta(release)))
                    .child(page_link(release)),
            )
            .child(notes(release, cx))
    });
    let name = v_flex()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(ui::text_px(20.))
                .line_height(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Kuai"),
        )
        .child(
            div()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(tf!("版本 {version}", version = env!("CARGO_PKG_VERSION"))),
        );
    v_flex()
        .w_full()
        .pt(px(6.))
        .gap(px(14.))
        .child(
            h_flex()
                .w_full()
                .gap(px(16.))
                .child(img(crate::workspace::kuai_logo()).flex_none().size(px(56.)))
                .child(name)
                .child(right),
        )
        .children(notes_box)
        .into_any_element()
}

// ---------- 小零件 ----------

/// 按钮点了以后对 Updater 做的事。
/// 点了先收起小窗再做事：重启要弹确认框，跳过以后小牌就没了。
fn closing(
    popover: &Entity<PopoverState>,
    f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let popover = popover.downgrade();
    move |event, window, cx| {
        popover.update(cx, |p, cx| p.dismiss(window, cx)).ok();
        f(event, window, cx)
    }
}

fn act(
    updater: &Entity<Updater>,
    f: impl Fn(&mut Updater, &mut Context<Updater>) + 'static,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let updater = updater.clone();
    move |_, _, cx| updater.update(cx, |u, cx| f(u, cx))
}

fn download_button(updater: &Entity<Updater>) -> Button {
    Button::new("update-download")
        .primary()
        .small()
        .icon(ui::icon(IconName::Download))
        .label(tr("更新"))
        .on_click(act(updater, |u, cx| u.download(cx)))
}

fn cancel_button(updater: &Entity<Updater>) -> Button {
    Button::new("update-cancel")
        .secondary()
        .small()
        .label(tr("取消"))
        .on_click(act(updater, |u, cx| u.cancel(cx)))
}

/// `popover`：在小窗里的，点了先收起小窗，不然它压在接着弹的确认框上面。
/// 「重启完成升级」。`installing`：.deb 的正在等管理员认证、apt 装，按钮转圈、点不了。
fn restart_button(
    updater: &Entity<Updater>,
    popover: Option<&Entity<PopoverState>>,
    installing: bool,
) -> Button {
    let restart = act(updater, |u, cx| u.restart(cx));
    let label = match installing {
        true => tr("正在安装…"),
        false => tr("重启以完成更新"),
    };
    let button = Button::new("update-restart").primary().small();
    let button = ui::busy(button, IconName::RotateCw, label, installing).disabled(installing);
    match popover {
        Some(popover) => button.on_click(closing(popover, restart)),
        None => button.on_click(restart),
    }
}

/// 「完整的更新说明」：打开发布页。
fn page_link(release: &Release) -> Button {
    let page = release.page();
    Button::new("update-page")
        .link()
        .small()
        .label(tr("完整更新说明"))
        .on_click(move |_, window, cx| {
            fr_ui::shell::report(fr_ui::shell::open_url(&page), window, cx)
        })
}

/// 「去下载页」：知道是哪一版就开那一版的发布页，不知道就开发布列表。
fn downloads_link(release: Option<&Release>) -> Button {
    let page = release.map_or_else(|| format!("{}/releases", update::repo_url()), Release::page);
    Button::new("update-downloads")
        .link()
        .small()
        .label(tr("前往下载页"))
        .on_click(move |_, window, cx| {
            fr_ui::shell::report(fr_ui::shell::open_url(&page), window, cx)
        })
}

/// 左边一块带底色的图标，右边标题和一行小字。
fn header(
    icon: IconName,
    color: Hsla,
    title: impl Into<SharedString>,
    meta: Option<SharedString>,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .gap_2p5()
        .items_start()
        .child(
            div()
                .flex_none()
                .size(px(30.))
                .rounded(px(8.))
                .bg(color.opacity(0.14))
                .flex()
                .items_center()
                .justify_center()
                .child(ui::icon(icon).text_color(color)),
        )
        .child(
            v_flex()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .children(meta.map(|meta| {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(meta)
                })),
        )
}

/// 发布说明里的要点，一条一行。
fn notes(release: &Release, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    v_flex().gap_1().children(release.notes.iter().map(|note| {
        h_flex()
            .gap_2()
            .items_start()
            .text_sm()
            .child(div().flex_none().text_color(muted).child("•"))
            .child(div().min_w_0().whitespace_normal().child(note.clone()))
    }))
}

/// 「11 月 20 日发布 · 18.4 MB」那一行。
fn release_meta(release: &Release) -> SharedString {
    let size = human_size(release.asset.size);
    match &release.date {
        Some(date) => tf!("{date} · {size}", date = date.as_str(), size).into(),
        None => size.into(),
    }
}

fn problem_text(problem: &Problem) -> (SharedString, SharedString) {
    let (title, detail): (&str, String) = match problem {
        Problem::Check(err) => (tr("检查更新失败"), err.clone()),
        Problem::Download(err) => (tr("下载失败"), err.clone()),
        Problem::Digest => (
            tr("校验失败"),
            tr("下载文件校验值与 GitHub 记录不符").into(),
        ),
        Problem::NotWritable(_) => (tr("无法安装"), tr("Kuai 所在目录不可写").into()),
        Problem::DevBuild => (
            tr("开发版不支持自动更新"),
            tf!("当前程序不是发布版的 {exe}", exe = crate::update::EXE),
        ),
        Problem::Install(err) => (tr("安装失败"), err.clone()),
    };
    (title.into(), detail.into())
}

/// 文件夹不能写时多说一句怎么办。
fn problem_hint(problem: &Problem, muted: Hsla) -> Option<Div> {
    let Problem::NotWritable(dir) = problem else {
        return None;
    };
    Some(
        v_flex()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .child(
                div()
                    .font_family(fr_ui::fonts::mono())
                    .child(dir.to_string_lossy().to_string()),
            )
            .child(
                div()
                    .whitespace_normal()
                    .child(tr("请在下载页手动下载，或将 Kuai 移至可写目录后重试。")),
            ),
    )
}

/// 进度条。
fn bar(fraction: f32, width: Pixels, cx: &App) -> Div {
    let (primary, track) = (cx.theme().primary, cx.theme().secondary);
    div()
        .flex_none()
        .w(width)
        .h(px(5.))
        .rounded(px(3.))
        .bg(track)
        .child(
            div()
                .h_full()
                .rounded(px(3.))
                .w(width * fraction)
                .bg(primary),
        )
}

fn fraction(got: u64, total: u64) -> f32 {
    if total == 0 {
        0.
    } else {
        (got as f32 / total as f32).clamp(0., 1.)
    }
}

fn percent(got: u64, total: u64) -> u64 {
    (fraction(got, total) * 100.).round() as u64
}

/// 「刚才」「5 分钟前」「3 小时前」。
fn ago(at: SystemTime) -> String {
    let minutes = at.elapsed().unwrap_or_default().as_secs() / 60;
    match minutes {
        0 => tr("刚刚").into(),
        1..60 => tf!("{n} 分钟前", n = minutes),
        _ => tf!("{n} 小时前", n = minutes / 60),
    }
}
