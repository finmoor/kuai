//! 谁在占着：会话、进程、端口三栏。会话一栏上面是内存各占多少；进程、端口能搜，列表自己滚，只画看得见的行。

use std::ops::Range;

use fr_core::i18n::{tr, trc};
use fr_core::system::EndAsk;
use fr_core::tf;
use fr_front::uses::{self, Ending, SessionTag, SessionUse, Text, UseRow};
use fr_term::term_board::TermId;
use fr_term::term_look;
use fr_ui::machines::LOCAL;
use fr_ui::{failure, hooks, port_forward, shell, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{OverviewEvent, OverviewPage, tile};

/// 一行多高，列表最高多少
const ROW: f32 = 32.;
const TALLEST: f32 = 432.;
/// 各列多宽：CPU、内存、后面的按钮、访问范围
const CPU: f32 = 58.;
const MEM: f32 = 68.;
const ACTS: f32 = 56.;
const SCOPE: f32 = 92.;

/// 看哪一栏。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Sessions,
    Procs,
    Ports,
}

impl OverviewPage {
    /// 照最近一份、搜的、点开的排一遍。
    pub(super) fn arrange(&mut self, cx: &mut Context<Self>) {
        let Some((sample, _)) = &self.uses else {
            return;
        };
        let board = self.board.read(cx);
        let conn = board.conn(&self.key);
        let can = |cap: &str| conn.as_ref().is_some_and(|conn| conn.can(cap));
        let app = self.app.read(cx);
        let tag = |term: &str| -> Option<SessionTag> {
            let row = board.row(&self.id(term))?;
            let info = (board.infos(&self.key)?).find(|info| info.term == term)?;
            let plain = row.ssh.is_some() || fr_core::protocol::is_session_dir(&row.entry.path);
            let place = match plain {
                true => String::new(),
                false => app.repo_name(&row.entry).to_string(),
            };
            let title = term_look::term_name(&row, cx).to_string();
            Some(SessionTag::of(info, title, place, can))
        };
        self.seen = uses::view(sample, &self.look, tag);
        cx.notify();
    }

    fn id(&self, term: &str) -> TermId {
        TermId {
            machine: self.key.clone(),
            term: term.into(),
        }
    }

    fn show_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        let whole = |tab: Tab| tab == Tab::Procs;
        let other = whole(self.tab) != whole(tab);
        self.tab = tab;
        self.rolled = UniformListScrollHandle::new();
        let hint = hint(tab);
        (self.search).update(cx, |search, cx| search.set_placeholder(hint, window, cx));
        if other {
            self.read_uses(cx);
        }
        cx.notify();
    }

    /// 点开、收起一行。
    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        match self.look.open.iter().position(|open| open == key) {
            Some(at) => drop(self.look.open.remove(at)),
            None => self.look.open.push(key.to_string()),
        }
        self.arrange(cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.look.query.clear();
        self.arrange(cx);
    }

    /// 问过以后结束它。
    fn end(&mut self, end: &Ending, window: &mut Window, cx: &mut Context<Self>) {
        let (me, ask) = (
            cx.weak_entity(),
            EndAsk {
                pid: end.pid,
                started: end.started,
            },
        );
        ui::confirm_in(
            end.title.clone(),
            end.lines.join("\n"),
            tr("结束"),
            true,
            window,
            cx,
            move |window, cx| {
                let call = me.read_with(cx, |this, cx| {
                    this.conn(cx).map(|conn| conn.system_end(ask))
                });
                let Ok(Some(call)) = call else { return };
                window
                    .spawn(cx, async move |cx| {
                        if let Err(err) = call.await {
                            let text = format!("{err:#}");
                            cx.update(|window, cx| {
                                window.push_notification(failure::from_text(&text), cx)
                            })
                            .ok();
                        }
                    })
                    .detach();
            },
        );
    }

    /// 在浏览器中打开：其他主机的先转发到本机。
    fn open_port(&self, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        let (url, host) = (format!("http://localhost:{port}"), self.key.clone());
        match host == LOCAL {
            true => shell::report(shell::open_link(&url), window, cx),
            false => hooks::with_app(cx, move |app, window, cx| {
                port_forward::open(app, host, url, window, cx);
            }),
        }
    }

    // ---------- 画 ----------

    pub(super) fn who(&self, thin: bool, cx: &mut Context<Self>) -> Div {
        let counts = match &self.uses {
            Some((sample, _)) => [
                self.seen.sessions.len() as u32,
                sample.count,
                self.seen.ports.all,
            ],
            None => [0; 3],
        };
        let muted = cx.theme().muted_foreground;
        let tabs = [
            (Tab::Sessions, "overview-tab-sessions", tr("会话")),
            (Tab::Procs, "overview-tab-procs", trc("分栏", "进程")),
            (Tab::Ports, "overview-tab-ports", trc("分栏", "端口")),
        ];
        let segs: Vec<_> = (tabs.into_iter().zip(counts))
            .map(|((tab, id, name), count)| {
                let on = self.tab == tab;
                ui::seg(id, name, on, cx)
                    .test_support()
                    .aria_label(format!("{name} {count}"))
                    .when(count > 0, |seg| {
                        seg.child(
                            div()
                                .text_size(ui::text_px(11.5))
                                .opacity(0.7)
                                .child(count.to_string()),
                        )
                    })
                    .when(!on, |seg| {
                        seg.on_click(cx.listener(move |this, _, window, cx| {
                            this.show_tab(tab, window, cx);
                        }))
                    })
            })
            .collect();
        let found = match self.tab {
            Tab::Sessions => None,
            Tab::Procs => Some(&self.seen.procs),
            Tab::Ports => Some(&self.seen.ports),
        };
        let search = found.map(|found| {
            let count = found.count.clone();
            let clear = (!self.look.query.is_empty()).then(|| {
                ui::icon_button(
                    "overview-find-clear",
                    IconName::Close,
                    false,
                    (20., 12.),
                    cx,
                )
                .test_support()
                .aria_label(tr("清除"))
                .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx)))
            });
            div()
                .id("overview-find")
                .test_support()
                .flex_1()
                .min_w_0()
                .max_w(px(280.))
                .ml_auto()
                .relative()
                .child(
                    h_flex()
                        .h(px(30.))
                        .rounded(px(8.))
                        .bg(ui::tones(cx).card)
                        .child(
                            Input::new(&self.search)
                                .appearance(false)
                                .small()
                                .aria_label(hint(self.tab))
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .size(px(14.))
                                        .text_color(ui::tones(cx).dim),
                                )
                                .suffix(
                                    h_flex()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .id("overview-found")
                                                .test_support()
                                                .aria_label(count.clone())
                                                .text_size(ui::text_px(12.))
                                                .text_color(muted)
                                                .child(count),
                                        )
                                        .children(clear),
                                ),
                        )
                        .child(ui::FieldLine::new(self.search.focus_handle(cx), 8.)),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && !this.look.query.is_empty() {
                        cx.stop_propagation();
                        this.clear(window, cx);
                    }
                }))
        });
        let head = h_flex()
            .flex_none()
            .min_h(px(30.))
            .gap(px(10.))
            .child(ui::segs(cx).children(segs))
            .children(search);
        let whole = self.uses.as_ref().is_some_and(|(_, all)| *all);
        let body = match self.tab {
            _ if self.uses.is_none() => nothing(tr("正在读取…"), cx).into_any_element(),
            Tab::Sessions => self.sessions(cx).into_any_element(),
            Tab::Procs if !whole => nothing(tr("正在读取…"), cx).into_any_element(),
            Tab::Procs | Tab::Ports => self.list(thin, cx).into_any_element(),
        };
        tile(cx).min_h(px(420.)).child(head).child(body)
    }

    fn sessions(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (fg, muted, primary) = (theme.foreground, theme.muted_foreground, theme.primary);
        let colors = [primary, fg.opacity(0.34), fg.opacity(0.12)];
        let split =
            (!self.seen.split.is_empty()).then(|| {
                let parts = self.seen.split.iter().zip(colors);
                let bar = h_flex().mt(px(14.)).h(px(8.)).gap(px(2.)).children(
                    parts.clone().enumerate().map(|(index, (share, color))| {
                        div()
                            .h_full()
                            .w(relative(share.part))
                            .bg(color)
                            .when(index == 0, |el| el.rounded_l(px(4.)))
                            .when(index + 1 == self.seen.split.len(), |el| {
                                el.rounded_r(px(4.))
                            })
                    }),
                );
                let words = h_flex()
                    .flex_wrap()
                    .gap(px(18.))
                    .mt(px(9.))
                    .mb(px(6.))
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .children(parts.map(|(share, color)| {
                        h_flex()
                            .gap(px(6.))
                            .whitespace_nowrap()
                            .child(div().size(px(8.)).rounded(px(2.5)).bg(color))
                            .child(format!("{} {}", share.name, share.size))
                    }));
                v_flex().child(bar).child(words)
            });
        let body = v_flex().children(split);
        if self.seen.sessions.is_empty() {
            return body.child(nothing(tr("没有打开的会话"), cx));
        }
        let head = heading(cx)
            .child(div().flex_1().child(tr("会话")))
            .child(cell(CPU, "CPU"))
            .child(cell(MEM, tr("内存")))
            .child(div().flex_none().w(px(ACTS)));
        let rows: Vec<AnyElement> = (self.seen.sessions.iter())
            .map(|one| self.session(one, cx))
            .collect();
        body.child(head).children(rows)
    }

    fn session(&self, one: &SessionUse, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover, warning) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.warning,
        );
        let tag = &one.tag;
        let (term, open) = (tag.term.clone(), !one.procs.is_empty());
        let group = SharedString::from(format!("overview-session-{term}"));
        let logo =
            (self.board.read(cx).row(&self.id(&term))).map(|row| term_look::agent_icon(&row, cx));
        let state = (!tag.state.is_empty()).then(|| {
            div()
                .flex_none()
                .px(px(7.))
                .rounded(px(8.))
                .bg(fg.opacity(0.09))
                .text_size(ui::text_px(12.))
                .line_height(px(17.))
                .text_color(if tag.ask { warning } else { muted })
                .child(tag.state.clone())
        });
        let acts = h_flex()
            .flex_none()
            .w(px(ACTS))
            .justify_end()
            .gap(px(2.))
            .children(tag.sleep.then(|| {
                let id = self.id(&term);
                let sleep = id_of("overview-sleep", &term);
                act(sleep, IconName::Moon, tr("休眠，释放内存"), &group, cx)
                    .test_support()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        (this.board).update(cx, |board, cx| board.sleep_now(&id, window, cx));
                    }))
            }))
            .child({
                let id = self.id(&term);
                let go = id_of("overview-go", &term);
                act(go, IconName::ArrowRight, tr("打开会话"), &group, cx)
                    .test_support()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(OverviewEvent::Session(id.clone()));
                    }))
            });
        let key = term.clone();
        let row = h_flex()
            .id(group.clone())
            .group(group)
            .test_support()
            .aria_label(tag.title.clone())
            .aria_expanded(open)
            .h(px(34.))
            .when(!open, |el| el.mx(px(-8.)))
            .px(px(8.))
            .gap(px(12.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .hover(|s| s.bg(hover))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(turned(open, cx))
                    .children(logo)
                    .child(
                        ui::clipped(id_of("overview-session-name", &term), tag.title.clone())
                            .flex_shrink(1.),
                    )
                    .child(
                        div()
                            .flex_shrink(4.)
                            .min_w_0()
                            .truncate()
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .child(tag.place.clone()),
                    )
                    .children(state),
            )
            .child(cell(CPU, one.cpu.clone()).text_color(muted))
            .child(cell(MEM, one.mem.clone()))
            .child(acts)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)));
        if !open {
            return row.into_any_element();
        }
        let inner: Vec<AnyElement> = (one.procs.iter())
            .map(|one| self.row(one, 45., false, true, cx))
            .collect();
        v_flex()
            .mx(px(-8.))
            .rounded(px(9.))
            .bg(fg.opacity(0.04))
            .child(row)
            .children(inner)
            .into_any_element()
    }

    /// 进程、端口两栏。
    fn list(&self, thin: bool, cx: &mut Context<Self>) -> Div {
        let ports = self.tab == Tab::Ports;
        let found = if ports {
            &self.seen.ports
        } else {
            &self.seen.procs
        };
        let muted = cx.theme().muted_foreground;
        let head = heading(cx).child(div().flex_1().child(match ports {
            true => tr("端口"),
            false => tr("名称"),
        }));
        let head = head.when(!thin, |head| head.child(div().flex_1().child(tr("会话"))));
        let head = match ports {
            true => head.when(!thin, |head| {
                head.child(div().flex_none().w(px(SCOPE)).child(tr("访问范围")))
            }),
            false => {
                let by = |id: &'static str, name: &'static str, width: f32, by_mem: bool| {
                    let on = self.look.by_mem == by_mem;
                    h_flex()
                        .id(id)
                        .test_support()
                        .aria_label(name)
                        .aria_selected(on)
                        .flex_none()
                        .w(px(width))
                        .justify_end()
                        .gap(px(2.))
                        .cursor_pointer()
                        .when(on, |el| el.text_color(cx.theme().foreground))
                        .child(name)
                        .when(on, |el| {
                            el.child(
                                Icon::new(IconName::ArrowDown)
                                    .size(px(11.))
                                    .text_color(muted),
                            )
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.look.by_mem = by_mem;
                            this.rolled = UniformListScrollHandle::new();
                            this.arrange(cx);
                        }))
                };
                head.child(by("overview-by-cpu", "CPU", CPU, false))
                    .child(by("overview-by-mem", tr("内存"), MEM, true))
            }
        };
        let head = head.child(div().flex_none().w(px(ACTS)));
        if found.rows.is_empty() {
            let text = match ports {
                _ if self.look.query.is_empty() => tr("没有正在监听的端口"),
                true => tr("没有匹配的端口"),
                false => tr("没有匹配的进程"),
            };
            let again = (!self.look.query.is_empty()).then(|| {
                Button::new("overview-clear")
                    .small()
                    .label(tr("清除搜索"))
                    .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx)))
            });
            return v_flex()
                .child(head)
                .child(nothing(text, cx).pb(px(12.)))
                .child(h_flex().justify_center().children(again));
        }
        let count = found.rows.len();
        // 换了搜的、换了排法，从头看起
        let id = SharedString::from(format!(
            "overview-list-{ports}-{}-{}",
            self.look.by_mem, self.look.query
        ));
        let rows = uniform_list(
            id,
            count,
            cx.processor(move |this, range: Range<usize>, _, cx| {
                let found = if ports {
                    &this.seen.ports
                } else {
                    &this.seen.procs
                };
                let rows = found.rows.get(range).unwrap_or_default();
                (rows.iter())
                    .map(|row| this.row(row, 0., !thin, false, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.rolled)
        .size_full();
        let list = div()
            .relative()
            .mx(px(-8.))
            .h(px((count as f32 * ROW).min(TALLEST)))
            .child(rows)
            .vertical_scrollbar(&self.rolled);
        v_flex().child(head).child(list)
    }

    /// 一行。`indent`：往里缩多少；`who`：写哪个会话起的；`inside`：在会话点开的下面。
    fn row(
        &self,
        row: &UseRow,
        indent: f32,
        who: bool,
        inside: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover, act_color) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_hover,
            theme.link,
        );
        let ports = !inside && self.tab == Tab::Ports;
        let key = SharedString::from(row.key.clone());
        let group = SharedString::from(format!("overview-row-{}", row.key));
        let mono = fr_ui::fonts::mono();
        let port = (!row.port.is_empty()).then(|| {
            let text = div().child(marked(&row.port, cx));
            match ports {
                true => (text.flex_none().whitespace_nowrap().min_w(px(46.)))
                    .font_weight(FontWeight::MEDIUM),
                // 窄了先截端口，名字最后
                false => (text.flex_shrink(1000.).min_w(px(28.)).truncate())
                    .text_size(ui::text_px(12.))
                    .text_color(act_color),
            }
        });
        let note = div()
            .flex_none()
            .whitespace_nowrap()
            .text_size(ui::text_px(12.))
            .text_color(muted)
            .child(marked(&row.note, cx));
        let script = (!row.script.is_empty()).then(|| {
            div()
                .id(id_of("overview-script", &key))
                .flex_shrink(1.)
                .min_w_0()
                .truncate()
                .text_size(ui::text_px(12.))
                .text_color(fg.opacity(0.75))
                .child(marked(&row.script, cx))
        });
        let (first, last) = match ports {
            true => (port, None),
            false => (None, port),
        };
        let names = h_flex()
            .flex_1()
            .min_w_0()
            .pl(px(indent + if row.sub && !inside { 19. } else { 0. }))
            .gap(px(8.))
            .when(!inside && !ports && !row.sub, |names| match row.open {
                Some(open) => names.child(turned(open, cx)),
                None => names.child(div().flex_none().w(px(12.))),
            })
            .children(first)
            .child(
                div()
                    .flex_shrink(0.5)
                    .min_w(px(40.))
                    .truncate()
                    .font_family(mono)
                    .text_size(ui::text_px(12.5))
                    .child(marked(&row.name, cx)),
            )
            .children(script)
            .child(note)
            .children(last);
        let by = who.then(|| {
            let slot = h_flex().flex_1().min_w_0();
            match row.by.as_ref().filter(|_| !row.sub) {
                Some(tag) => slot.child(self.owner(tag, &key, cx)),
                None if row.sub => slot,
                None => slot.child(div().text_color(muted).child("—")),
            }
        });
        let acts = h_flex()
            .flex_none()
            .w(px(ACTS))
            .justify_end()
            .gap(px(2.))
            .children(row.web.map(|port| {
                let tip = match self.key == LOCAL {
                    true => tr("在浏览器中打开"),
                    false => tr("转发到本机并打开"),
                };
                act(
                    id_of("overview-web", &key),
                    IconName::Globe,
                    tip,
                    &group,
                    cx,
                )
                .test_support()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_port(port, window, cx);
                }))
            }))
            .children(row.end.clone().map(|end| {
                let tip = tf!("结束 {name}", name = row.name.whole());
                act(
                    id_of("overview-end", &key),
                    IconName::Close,
                    tip,
                    &group,
                    cx,
                )
                .test_support()
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.end(&end, window, cx);
                }))
            }));
        let opens = row.open.is_some().then(|| row.key.clone());
        h_flex()
            .id(group.clone())
            .group(group)
            .test_support()
            .aria_label(row.name.whole())
            .w_full()
            .h(px(ROW))
            .when(inside, |el| el.h(px(29.)))
            .px(px(8.))
            .gap(px(12.))
            .rounded(px(8.))
            .text_size(ui::text_px(13.))
            .hover(|s| s.bg(hover))
            .child(names)
            .children(by)
            .map(|el| match ports {
                true => el.when(who, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .w(px(SCOPE))
                            .text_size(ui::text_px(12.5))
                            .text_color(muted)
                            .child(row.scope.clone()),
                    )
                }),
                false => el
                    .child(cell(CPU, row.cpu.clone()).text_color(muted))
                    .child(cell(MEM, row.mem.clone())),
            })
            .child(acts)
            .when_some(opens, |el, key| {
                el.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&key, cx)))
            })
            .into_any_element()
    }

    /// 哪个会话起的：点了去那里。
    fn owner(&self, tag: &SessionTag, key: &SharedString, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, act) = (theme.muted_foreground, theme.link);
        let id = self.id(&tag.term);
        let logo = (self.board.read(cx).row(&id)).map(|row| term_look::agent_icon(&row, cx));
        let tip = tf!("打开会话：{name}", name = tag.title);
        h_flex()
            .id(id_of("overview-owner", &key))
            .test_support()
            .min_w_0()
            .gap(px(7.))
            .cursor_pointer()
            .text_size(ui::text_px(12.5))
            .text_color(muted)
            .hover(|s| s.text_color(act))
            .children(logo)
            .child(div().min_w_0().truncate().child(tag.title.clone()))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(OverviewEvent::Session(id.clone()));
            }))
            .into_any_element()
    }
}

/// 表头。
fn heading(cx: &App) -> Div {
    h_flex()
        .flex_none()
        .mt(px(6.))
        .h(px(28.))
        .gap(px(12.))
        .text_size(ui::text_px(12.))
        .text_color(cx.theme().muted_foreground)
}

/// 靠右的一格数。
fn cell(width: f32, text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .whitespace_nowrap()
        .text_right()
        .child(text.into())
}

/// 点开、收起的尖。
fn turned(open: bool, cx: &App) -> Icon {
    let icon = match open {
        true => IconName::ChevronDown,
        false => IconName::ChevronRight,
    };
    Icon::new(icon)
        .size(px(12.))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
}

/// 指着那一行才出来的按钮。
fn act(
    id: SharedString,
    icon: IconName,
    tip: impl Into<SharedString>,
    group: &SharedString,
    cx: &App,
) -> Stateful<Div> {
    let tip: SharedString = tip.into();
    ui::icon_button(id, icon, false, (26., 14.), cx)
        .aria_label(tip.clone())
        .opacity(0.)
        .group_hover(group.clone(), |s| s.opacity(1.))
        .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
}

/// 标出搜到的字。
fn marked(text: &Text, cx: &App) -> StyledText {
    let from = text.before.len();
    let mark = HighlightStyle {
        background_color: Some(ui::found(false, cx)),
        ..Default::default()
    };
    let marks = (!text.hit.is_empty()).then(|| (from..from + text.hit.len(), mark));
    StyledText::new(text.whole()).with_highlights(marks)
}

fn id_of(what: &str, key: &str) -> SharedString {
    format!("{what}-{key}").into()
}

/// 搜索框里没写字时的提示。
pub(super) fn hint(tab: Tab) -> &'static str {
    match tab {
        Tab::Ports => tr("搜索端口、程序、会话"),
        _ => tr("搜索名称、PID、端口、会话"),
    }
}

fn nothing(text: &'static str, cx: &App) -> Div {
    div()
        .pt(px(56.))
        .text_center()
        .text_size(ui::text_px(13.))
        .text_color(cx.theme().muted_foreground)
        .child(text)
}
