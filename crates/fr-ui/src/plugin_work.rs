//! 叫插件做一件事（菜单里的命令、页面里的按钮和表单）：做得久的在右下角出一张卡片，写做到哪了、能取消；做完
//! 照它回的复制、打开网址、跳过去、提示一句（[`settle`]）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Duration;

use fr_channel::{FormOwner, WorkItem};
use fr_core::i18n::tr;
use fr_core::plugins::{Open, Outcome, Progress};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use fr_front::view::ViewProgress;
use futures::channel::oneshot;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, Theme, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::Value;

use crate::app_state::AppState;
use crate::ui;

/// 做了这么久还没完的才出卡片
const SLOW: Duration = Duration::from_millis(800);

/// 卡片离窗口边、卡片之间隔多少。边和提示的一样
const EDGE: Pixels = px(16.);
const GAP: Pixels = px(8.);
const WIDTH: Pixels = px(312.);
/// 一条提示至少这么高：提示有多高这里不知道，照它让
const TIP: Pixels = px(56.);

/// 做的是什么：卡片上写的。
#[derive(Clone)]
pub struct Job {
    pub name: String,
    /// 是哪个插件的；随 Kuai 提供的是空的，不写
    pub by: String,
}

/// 右下角的一张卡片。
struct Card {
    id: u64,
    window: WindowId,
    owner: FormOwner,
    job: Job,
    progress: Option<ViewProgress>,
    stop: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Works {
    serial: u64,
    list: Vec<Card>,
    /// 正等着人填的（见 [`asking`]）
    asking: Vec<FormOwner>,
    /// 各窗口的提示要往上让多少（见 [`make_room`]）
    rooms: HashMap<WindowId, Pixels>,
    /// 各窗口靠底边的按钮这一帧画在哪（[`floor`]；不止一处）
    floors: HashMap<WindowId, Vec<Bounds<Pixels>>>,
    /// 各窗口的卡片往上让了多少
    lifts: HashMap<WindowId, Pixels>,
    /// 各窗口看着哪台主机（[`now_on`]）
    hosts: HashMap<WindowId, String>,
    /// 正在收尾的这件，点了以后窗口换了主机：不把窗口带回去，见 [`go`]
    moved: bool,
}

impl Global for Works {}

/// 这个窗口看着主机 `host` 了。
pub fn now_on(window: &Window, host: &str, cx: &mut App) {
    let at = window.window_handle().window_id();
    (cx.default_global::<Works>().hosts).insert(at, host.to_string());
}

/// 卡片、提示的标题：菜单、按钮上表示还要填的「…」不带。
pub fn titled(name: &str) -> &str {
    name.trim_end_matches('…')
}

/// 叫主机 `key` 上的插件做 `job`。`done` 收它的结果；取消了的是 None，出错的是原因。
pub fn run(
    app: &Entity<AppState>,
    key: &str,
    mut job: Job,
    (method, params): (&str, Value),
    window: &mut Window,
    cx: &mut App,
    done: impl FnOnce(Result<Option<Outcome>, String>, &mut Window, &mut App) + 'static,
) {
    let Some(conn) = app.read(cx).live_conn(key) else {
        // 叫的人多半正在更新自己：等更新完了再说
        window.defer(cx, move |window, cx| {
            done(Err(tr("主机未连接").to_string()), window, cx)
        });
        return;
    };
    job.name = titled(&job.name).to_string();
    let mut work = conn.plugin_work(method, params);
    let owner = work.owner;
    let works = cx.default_global::<Works>();
    works.serial += 1;
    let id = works.serial;
    let at = window.window_handle().window_id();
    let from = works.hosts.get(&at).cloned();
    let (stop, stopped) = oneshot::channel();
    window
        .spawn(cx, async move |cx| {
            let mut slow = cx.background_executor().timer(SLOW).fuse();
            let mut stopped = stopped.fuse();
            let mut card = Some((job, stop));
            let mut progress: Option<ViewProgress> = None;
            let got = loop {
                futures::select_biased! {
                    _ = stopped => break Ok(None),
                    item = work.next().fuse() => match item {
                        Some(Ok(WorkItem::Progress(now))) => {
                            progress = Some(shown(&now));
                            if card.is_none() {
                                let progress = progress.clone();
                                cx.update(|window, cx| {
                                    let works = cx.default_global::<Works>();
                                    if let Some(card) = works.list.iter_mut().find(|one| one.id == id) {
                                        card.progress = progress;
                                    }
                                    window.refresh();
                                })
                                .ok();
                            }
                        }
                        Some(Ok(WorkItem::Done(value))) => {
                            break fr_channel::plugin_outcome(value)
                                .map(Some)
                                .map_err(|err| format!("{err:#}"));
                        }
                        Some(Err(err)) if ApiError::code_of(&err) == Some(ErrorCode::Cancelled) => {
                            break Ok(None);
                        }
                        Some(Err(err)) => break Err(format!("{err:#}")),
                        None => break Err(tr("主机连接已断开").to_string()),
                    },
                    _ = slow => {
                        if let Some((job, stop)) = card.take() {
                            let card = Card {
                                id,
                                window: at,
                                owner,
                                job,
                                progress: progress.clone(),
                                stop: Some(stop),
                            };
                            cx.update(|window, cx| {
                                cx.default_global::<Works>().list.push(card);
                                window.refresh();
                            })
                            .ok();
                        }
                    }
                }
            };
            // 取消了的：请求跟着丢弃，主机那边停下
            drop(work);
            cx.update(|window, cx| {
                let works = cx.default_global::<Works>();
                works.list.retain(|one| one.id != id);
                works.moved = works.hosts.get(&at) != from.as_ref();
                window.refresh();
                done(got, window, cx);
                cx.default_global::<Works>().moved = false;
            })
            .ok();
        })
        .detach();
}

/// 这几件正等着人填：填的对话框里就能取消，不另出卡片。
pub fn asking(owners: Vec<FormOwner>, cx: &mut App) {
    cx.default_global::<Works>().asking = owners;
    cx.refresh_windows();
}

thread_local! {
    static ABOUT: RefCell<Vec<(FormOwner, String)>> = const { RefCell::new(Vec::new()) };
}

/// 那件事做完（丢掉）就不再认。
pub struct About(FormOwner);

impl Drop for About {
    fn drop(&mut self) {
        ABOUT.with_borrow_mut(|list| list.retain(|(owner, _)| *owner != self.0));
    }
}

/// `owner` 这件事是替主机 `name` 做的：途中要人填的写明是哪台。还没存下的主机（「测试连接」）没有
/// 编号，kuaid 说不出是哪台。
pub fn about(owner: FormOwner, name: String) -> About {
    ABOUT.with_borrow_mut(|list| list.push((owner, name)));
    About(owner)
}

/// `owner` 这件事是替哪台主机做的（见 [`about`]）。
pub fn about_whom(owner: FormOwner) -> Option<String> {
    ABOUT.with_borrow(|list| {
        let found = list.iter().find(|(of, _)| *of == owner);
        found.map(|(_, name)| name.clone())
    })
}

fn shown(progress: &Progress) -> ViewProgress {
    fr_front::view::progress(progress)
}

/// 照插件回的做：复制、插进会话、跳过去、打开网址、提示一句。`name` 是做了什么（提示的标题）；`errors` 由
/// 表单自己写，不归这里。
pub fn settle(
    app: &Entity<AppState>,
    key: &str,
    name: &str,
    done: &Outcome,
    window: &mut Window,
    cx: &mut App,
) {
    if !done.copy.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(done.copy.clone()));
    }
    let moved = cx.default_global::<Works>().moved;
    if let Some(insert) = &done.insert {
        // 插件另说了去哪的，不跳到插字的会话
        let stay = done.open.is_some() || moved;
        crate::hooks::plugin_insert(key, insert.clone(), stay, window, cx);
    }
    let inserted = done.insert.as_ref().map(|insert| Open {
        session: insert.session.clone(),
        ..Open::default()
    });
    match (&done.open, inserted) {
        (None, None) => {}
        (open, inserted) if moved => {
            let open = open.clone().or(inserted).unwrap_or_default();
            offer_go(key, name, done.note(), open, window, cx);
            return open_link(app, key, done, window, cx);
        }
        (Some(open), _) => go(key, open.clone(), window, cx),
        (None, Some(_)) => {}
    }
    open_link(app, key, done, window, cx);
    let text = done.note();
    if !text.is_empty() {
        let note = Notification::info(text).title(titled(name).to_string());
        window.push_notification(note, cx);
    }
}

fn open_link(app: &Entity<AppState>, key: &str, done: &Outcome, window: &mut Window, cx: &mut App) {
    if !done.url.is_empty() {
        open_url(app, key, &done.url, window, cx);
    }
}

/// 做完时窗口已经换了主机：不跳回去，提示一条带「前往」的。
fn offer_go(key: &str, name: &str, said: String, open: Open, window: &mut Window, cx: &mut App) {
    let text = match said.is_empty() {
        true => tf!("「{name}」已完成", name = titled(name)),
        false => said,
    };
    let key = key.to_string();
    let note = ui::action_note(NotificationType::Info, text, move |_, _, cx| {
        let (key, open, note) = (key.clone(), open.clone(), cx.entity().downgrade());
        Button::new("plugin-work-go")
            .small()
            .primary()
            .label(tr("前往"))
            .on_click(move |_, window, cx| {
                go(&key, open.clone(), window, cx);
                note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
            })
    });
    window.push_notification(note, cx);
}

/// 跳到主机 `key` 上的会话、文件、插件的页面。
pub fn go(key: &str, open: Open, window: &mut Window, cx: &mut App) {
    crate::hooks::plugin_open(key, open, window, cx);
}

/// 打开插件给的网址：主机上的本地地址（`http://localhost:3000`）先把端口转过来。
pub fn open_url(app: &Entity<AppState>, key: &str, url: &str, window: &mut Window, cx: &mut App) {
    let away = key != crate::machines::LOCAL && fr_core::term_link::loopback(url).is_some();
    match away {
        true => crate::port_forward::open(app.clone(), key.to_string(), url.into(), window, cx),
        false => crate::shell::report(crate::shell::open_link(url), window, cx),
    }
}

/// 一条进度：左边写在做什么，右边写几分之几，下面是条；不知道一共多少的只转。
pub fn progress_bar(
    id: impl Into<SharedString>,
    progress: &ViewProgress,
    size: f32,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let id: SharedString = id.into();
    let (muted, track, accent) = (theme.muted_foreground, theme.list_hover, theme.primary);
    v_flex()
        .text_size(ui::text_px(size))
        .child(
            h_flex()
                .min_h(px(20.))
                .gap(px(8.))
                .when(progress.percent.is_none(), |row| {
                    row.child(crate::marks::sticks(15.))
                })
                .child(ui::clipped(id, progress.text.clone()).flex_1())
                .when(!progress.count.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(size - 1.))
                            .text_color(muted)
                            .child(progress.count.clone()),
                    )
                }),
        )
        .children(progress.percent.map(|percent| {
            div()
                .w_full()
                .h(px(5.))
                .mt(px(5.))
                .rounded(px(3.))
                .bg(track)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative((percent as f32 / 100.).clamp(0., 1.)))
                        .rounded(px(3.))
                        .bg(accent),
                )
        }))
}

/// 右下角的提示往上让 `room`：让到卡片、靠底边的按钮上面。边距是各窗口共用的，按让得最多的那个窗口让。
fn make_room(at: WindowId, room: Pixels, window: &mut Window, cx: &mut App) {
    let works = cx.default_global::<Works>();
    if works.rooms.insert(at, room).unwrap_or_default() == room {
        return;
    }
    let open: Vec<WindowId> = cx.windows().iter().map(|one| one.window_id()).collect();
    let works = cx.default_global::<Works>();
    (works.rooms).retain(|one, _| *one == at || open.contains(one));
    works.floors.retain(|one, _| open.contains(one));
    works.lifts.retain(|one, _| open.contains(one));
    let most = (works.rooms.values()).fold(px(0.), |most, one| most.max(*one));
    // 正画着，等这一帧画完
    window.defer(cx, move |window, cx| {
        Theme::global_mut(cx).notification.margins.bottom = EDGE + most;
        window.refresh();
    });
}

/// 放进输入框、靠底边的一排按钮里：记下它画在哪，右下角的提示和卡片让到它上面，不盖住按钮。对话框画在提示上面，
/// 不用放。
pub fn floor() -> impl IntoElement {
    canvas(
        |bounds, window, cx| {
            let at = window.window_handle().window_id();
            let floors = &mut cx.default_global::<Works>().floors;
            floors.entry(at).or_default().push(bounds);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// 高 `height` 的卡片、提示要往上让多少：在角上会碰到靠底边的按钮的才让。
fn lift(room: Size<Pixels>, height: Pixels, floors: &[Bounds<Pixels>]) -> Pixels {
    let hit = floors.iter().filter(|floor| {
        floor.right() > room.width - EDGE - WIDTH && floor.bottom() > room.height - EDGE - height
    });
    hit.map(|floor| room.height - floor.top() + GAP - EDGE)
        .fold(px(0.), |most, up| most.max(up))
}

/// 这个窗口右下角的卡片，叠在内容上面。一张没有也要画：提示往上让多少在这里量。
pub fn cards(window: &mut Window, cx: &mut App) -> AnyElement {
    let at = window.window_handle().window_id();
    // 剩着的是上一帧画在它后面的：对话框的底栏
    let above = cx.default_global::<Works>().floors.remove(&at);
    let works = cx.global::<Works>();
    let mine: Vec<(u64, Job, Option<ViewProgress>)> = (works.list.iter())
        .filter(|card| card.window == at && !works.asking.contains(&card.owner))
        .map(|card| (card.id, card.job.clone(), card.progress.clone()))
        .collect();
    let up = works.lifts.get(&at).copied().unwrap_or_default();
    let theme = cx.theme();
    let (muted, popover, line) = (
        theme.muted_foreground,
        theme.popover,
        ui::tones(cx).line_strong,
    );
    let cards: Vec<AnyElement> = (mine.into_iter())
        .map(|(id, job, progress)| {
            let progress = progress.unwrap_or_else(|| ViewProgress {
                text: tr("正在执行…").to_string(),
                ..ViewProgress::default()
            });
            v_flex()
                .id(("plugin-work", id))
                .test_support()
                .occlude()
                .w_full()
                .px(px(14.))
                .py(px(12.))
                .gap(px(6.))
                .rounded(px(10.))
                .border_1()
                .border_color(line)
                .bg(popover)
                .shadow_lg()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            ui::clipped(("plugin-work-name", id), job.name)
                                .text_size(ui::text_px(13.5))
                                .font_weight(FontWeight::SEMIBOLD),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(job.by),
                        )
                        .child(
                            Button::new(("plugin-work-stop", id))
                                .secondary()
                                .small()
                                .label(tr("取消"))
                                .on_click(move |_, window, cx| {
                                    let works = cx.default_global::<Works>();
                                    let card = works.list.iter_mut().find(|one| one.id == id);
                                    if let Some(stop) = card.and_then(|card| card.stop.take()) {
                                        let _ = stop.send(());
                                    }
                                    window.refresh();
                                }),
                        ),
                )
                .child(progress_bar(
                    format!("plugin-work-text-{id}"),
                    &progress,
                    13.,
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    v_flex()
        .absolute()
        .right(EDGE)
        .bottom(EDGE + up)
        .w(WIDTH)
        .gap(GAP)
        .children(cards)
        .child(
            canvas(
                move |bounds, window, cx| {
                    let height = bounds.size.height;
                    let works = cx.default_global::<Works>();
                    // 内容先画：输入框、底下的按钮在的话这一帧已经记下了
                    let mut floors = works.floors.remove(&at).unwrap_or_default();
                    floors.extend(above.into_iter().flatten());
                    let up = lift(window.viewport_size(), height.max(TIP), &floors);
                    if works.lifts.insert(at, up).unwrap_or_default() != up {
                        window.defer(cx, |window, _| window.refresh());
                    }
                    let room = match height > px(0.) {
                        true => height + GAP + up,
                        false => up,
                    };
                    make_room(at, room, window, cx)
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    // `super::*` 带进来的 `test` 是 gpui 的
    use super::{Bounds, TIP, lift, point, px, size};

    #[test]
    fn 卡片和提示只在碰到靠底边的按钮时往上让() {
        let room = size(px(1200.), px(800.));
        let at = |left: f32, top: f32, width: f32, height: f32| {
            Bounds::new(point(px(left), px(top)), size(px(width), px(height)))
        };
        // 对话的输入框伸到角上：垫在它上面
        let chat = at(362., 680., 736., 106.);
        assert_eq!(lift(room, px(80.), &[chat]), px(800. - 680. + 8. - 16.));
        // 窗口宽，右边够放
        assert_eq!(lift(size(px(1700.), px(800.)), px(80.), &[chat]), px(0.));
        // 新建页的输入框在中间，够不着
        let new = at(362., 300., 736., 160.);
        assert_eq!(lift(room, px(80.), &[new]), px(0.));
        // 并排两个：让到高的那个上面
        let tall = at(730., 600., 440., 186.);
        assert_eq!(lift(room, px(80.), &[chat, tall]), px(192.));
        assert_eq!(lift(room, px(80.), &[]), px(0.));
        // 主机详情底下的「连接」「编辑…」，一条提示的高也要让
        let foot = at(880., 688., 320., 112.);
        assert_eq!(lift(room, TIP, &[foot]), px(800. - 688. + 8. - 16.));
        // 对话框在正中、离底边远
        let dialog = at(360., 500., 480., 48.);
        assert_eq!(lift(room, TIP, &[dialog]), px(0.));
    }
}
