//! 技能页里按来源分的组、各程序自有的，和它们的对话框：由 Kuai 接管（[`AdoptDialog`]）、整组停止管理（[`ReleaseDialog`]）、
//! 放好的链接被人动过（`mend_dialog`）、看内容（[`OwnDialog`]）。

use std::collections::BTreeSet;

use fr_core::skills::{Adopt, Drop, Mend};
use fr_core::source::{self, Set};
use fr_core::tf;
use fr_front::skills::{SkillAdopt, SkillGive, SkillGroup, SkillRelease};
use fr_ui::leave::{self, Filling, Leave};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;

use super::reader::Reader;
use super::*;
use crate::mcp_page::{bad_line, menu_item, rolling};
use crate::memory_page::Host;
use crate::ways::ways;

/// 点不动的：没装，内容就在它的目录里。
pub(super) fn stuck(seat: &SkillSeat) -> bool {
    matches!(seat.look, SkillLook::Absent | SkillLook::Fixed)
}

impl SkillsPage {
    /// 整组开、关一家：有没开的先都开。
    fn flip_all(
        &mut self,
        group: &SkillGroup,
        seat: &SkillSeat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = !seat.on || !seat.note.is_empty();
        let asks: Vec<Value> = (group.rows.iter())
            .filter(|row| {
                let mut seats = row.seats.iter();
                seats.any(|one| one.id == seat.id && one.on != on && !stuck(one))
            })
            .map(|row| {
                json!(Turn {
                    name: row.name.clone(),
                    program: seat.id.clone(),
                    on,
                })
            })
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            for ask in asks {
                let ask = this.update(cx, |this, cx| this.call(method::SWITCH, ask, cx));
                let Ok(ask) = ask else { return };
                let got = ask.await;
                let done = this.update_in(cx, |this, window, cx| this.took(got, window, cx));
                if !matches!(done, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// 来源里新增的技能自动加入、不再自动加入。
    fn join(&mut self, url: &str, auto: bool, window: &mut Window, cx: &mut Context<Self>) {
        let set = json!(Set {
            url: url.to_string(),
            auto: Some(auto),
            ..Set::default()
        });
        let ask = self.call::<Value>(source::method::SET, set, cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(why) = got {
                    window.push_notification(fr_ui::failure::from_text(&why), cx);
                }
                this.load(cx);
            })
            .ok();
        })
        .detach();
    }

    /// 从同一个来源加的几个：组头是来源，整组的菜单和开关。`first` 是头一个技能在清单里排第几。
    pub(super) fn render_group(
        &self,
        (nth, first): (usize, usize),
        group: &SkillGroup,
        off: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = Look::of(cx);
        let icon = match group.icon.as_str() {
            "folder" => IconName::Folder,
            _ => IconName::GitBranch,
        };
        let count = group.rows.len().to_string();
        let title = h_flex()
            .min_w_0()
            .gap(px(8.))
            .child(
                ui::clipped(("skill-group-name", nth), group.title.clone())
                    .flex_shrink(1.)
                    .text_size(ui::text_px(13.5)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(look.muted)
                    .child(count),
            );
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(title)
            .when(!group.at.is_empty(), |words| {
                words.child(mono(("skill-group-at", nth), &group.at, look.muted))
            });
        let note = (!group.note.is_empty()).then(|| lay::cell(look).child(group.note.clone()));
        let seats = {
            let own = group.clone();
            let id = format!("skill-group-seat-{nth}");
            self.seats(
                id,
                &group.seats,
                true,
                off,
                cx,
                move |this, seat, window, cx| this.flip_all(&own, seat, window, cx),
            )
        };
        let head = h_flex()
            .id(("skill-group", nth))
            .test_support()
            .aria_label(group.title.clone())
            .w_full()
            .min_h(px(44.))
            .px(px(16.))
            .pb(px(6.))
            .gap(px(12.))
            .child(ui::icon(icon).flex_none().text_color(look.muted))
            .child(words)
            .children(note)
            .child(self.group_menu(nth, group, off, cx))
            .child(seats);
        let rows = group.rows.iter().zip(first..);
        let rows: Vec<_> = rows
            .map(|(row, at)| self.skill_row(at, row, true, off, cx))
            .collect();
        v_flex()
            .w_full()
            .mb(px(18.))
            .child(head)
            .child(prefs::list(rows, cx))
            .into_any_element()
    }

    fn group_menu(
        &self,
        nth: usize,
        group: &SkillGroup,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let shelf = self.shelf.as_ref();
        let release = shelf.and_then(|shelf| skills::releasing(shelf, &group.id, ""));
        let release = release.map(|one| format!("{}…", one.action));
        let (page, url) = (cx.entity().downgrade(), group.id.clone());
        let (joins, auto) = (group.joins, group.auto);
        // 文件夹的完整路径；仓库的空着
        let (host, dir) = (Host::new(self.app.clone(), &self.key), group.at.clone());
        lay::more(("skill-group-more", nth))
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let join = {
                    let (page, url) = (page.clone(), url.clone());
                    menu_item("skill-group-auto", tr("自动加入新增的技能"), false)
                        .checked(auto)
                        .on_click(move |_, window, cx| {
                            page.update(cx, |page, cx| page.join(&url, !auto, window, cx))
                                .ok();
                        })
                };
                let files = (!dir.is_empty()).then(|| {
                    let (host, dir) = (host.clone(), dir.clone());
                    let text = tr("在文件页中打开");
                    menu_item("skill-group-files", text, false)
                        .on_click(move |_, _, cx| host.open_files(&dir, cx))
                });
                let release = release.clone().map(|text| {
                    let (page, url) = (page.clone(), url.clone());
                    menu_item("skill-group-release", text, true).on_click(move |_, window, cx| {
                        page.update(cx, |page, cx| page.release_dialog(&url, window, cx))
                            .ok();
                    })
                });
                menu.min_w(px(180.))
                    .when(joins, |menu| menu.item(join))
                    .when_some(files, |menu, files| menu.item(files))
                    .when(release.is_some(), |menu| menu.separator())
                    .when_some(release, |menu, release| menu.item(release))
            })
    }

    // ---------- 各程序自有 ----------

    /// 各程序目录里、不归 Kuai 管的：看内容，接管，去掉。还没读到的是 None。
    fn own_part(&self, cx: &mut Context<Self>) -> Option<Part> {
        let (page, off) = (skills::page(self.shelf.as_ref()?), !self.live(cx));
        Some(Part {
            count: page.own_count as usize,
            rows: (page.own.iter().enumerate())
                .map(|(at, one)| self.own_row(at, one, off, cx))
                .collect(),
            side: None,
        })
    }

    /// 别的主机 `name` 上留在原处、只有它能用的。
    fn render_there(&self, name: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(page) = self.shelf.as_ref().map(|shelf| skills::there(shelf, name)) else {
            return Vec::new();
        };
        let off = !self.live(cx);
        let rows = page.rows.iter().enumerate();
        let rows: Vec<AnyElement> = rows
            .map(|(at, row)| self.skill_row(at, row, false, off, cx))
            .collect();
        let mut parts = Vec::new();
        if !rows.is_empty() {
            parts.push(prefs::section(None, prefs::list(rows, cx), cx).into_any_element());
        }
        let mut first = page.rows.len();
        for (nth, group) in page.groups.iter().enumerate() {
            parts.push(self.render_group((nth, first), group, off, cx));
            first += group.rows.len();
        }
        parts
    }

    /// 别的主机上单有的，和各程序自有的。
    pub(super) fn render_hosts(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // 窗口这台的那一份才有
        let Some(mut by) = self.by.take() else {
            return Vec::new();
        };
        let app = self.app.clone();
        let hosts = by.hosts(cx, |host, cx| Self::on(app.clone(), &host.key, cx));
        let mut parts: Vec<AnyElement> = Vec::new();
        for host in &hosts {
            let Some(peer) = by.peer(host) else { continue };
            let made = peer.update(cx, |peer, cx| peer.render_there(&host.name, cx));
            if !made.is_empty() {
                let id = SharedString::from(format!("there-{}", host.id));
                let part = v_flex().id(id).w_full().children(made);
                parts.push(part.into_any_element());
            }
        }
        let own = by.section(
            &hosts,
            Words {
                title: tr("各程序自有"),
                note: tr("照常生效，不受以上开关控制"),
                none: tr("此主机上没有程序自有的技能"),
                stays: false,
            },
            None,
            None,
            |peer, cx| match peer {
                Some(peer) => peer.update(cx, |peer, cx| peer.own_part(cx)),
                None => self.own_part(cx),
            },
            cx,
        );
        parts.extend(own);
        self.by = Some(by);
        parts
    }

    /// 一个，或者链接到同一个文件夹的几个；失效的只能移除。
    fn own_row(&self, at: usize, one: &SkillOwn, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let many = one.count > 0;
        let mark = match many {
            true => folder_tile(look),
            false => tile(&one.mark, 28., cx),
        };
        let name = h_flex()
            .min_w_0()
            .gap(px(8.))
            .child(
                ui::clipped(("skill-own-name", at), one.name.clone())
                    .flex_shrink(1.)
                    .text_size(ui::text_px(13.5)),
            )
            .when(many, |name| {
                name.child(
                    div()
                        .flex_none()
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted)
                        .child(tf!("{n} 个技能", n = one.count)),
                )
            });
        let color = if one.dead { look.danger } else { look.muted };
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(name)
            .when(!one.about.is_empty(), |words| {
                words.child(
                    ui::clipped(("skill-own-about", at), one.about.clone())
                        .text_size(ui::text_px(12.))
                        .text_color(look.muted),
                )
            })
            .child(mono(("skill-own-path", at), &one.at, color));
        let seats = (!one.dead).then(|| {
            let by = SharedString::from(one.by.clone());
            let seats = one.seats.iter().map(|seat| {
                let icon = logo(seat.logo.clone(), None, 15.).plain(!seat.on);
                let cell = div().flex().items_center().justify_center().size(px(28.));
                cell.when(!seat.on, |cell| cell.opacity(0.16)).child(icon)
            });
            h_flex()
                .id(("skill-own-by", at))
                .test_support()
                .aria_label(by.clone())
                .flex_none()
                .gap(px(2.))
                .children(seats.collect::<Vec<_>>())
                .tooltip(move |window, cx| ui::tip(by.clone(), window, cx))
        });
        // 失效的一点就去掉，不用问
        let (label, dead) = match one.dead {
            true => (one.drop.clone(), true),
            false => (one.adopt.clone(), false),
        };
        let act = (!label.is_empty()).then(|| {
            let own = one.clone();
            prefs::button(("skill-adopt", at), label)
                .flex_none()
                .disabled(off)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    match dead {
                        true => this.drop_own(&own, window, cx),
                        false => this.adopt_dialog(&own, window, cx),
                    }
                }))
        });
        let more = (!dead).then(|| self.own_menu(at, one, off, cx));
        let own = one.clone();
        prefs::list_row(("skill-own", at), cx)
            .test_support()
            .aria_label(one.name.clone())
            .when(!dead, |row| {
                row.cursor_pointer().on_click(
                    cx.listener(move |this, _, window, cx| this.own_dialog(&own, window, cx)),
                )
            })
            .child(mark)
            .child(words)
            .children(seats)
            .children(act)
            // 点在按钮旁边、菜单上：不打开这一行
            .children(more.map(|more| {
                div()
                    .id(("skill-own-side", at))
                    .flex_none()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(more)
            }))
            .into_any_element()
    }

    fn own_menu(
        &self,
        at: usize,
        one: &SkillOwn,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (page, own) = (cx.entity().downgrade(), one.clone());
        lay::more(("skill-own-more", at))
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let see = {
                    let (page, own) = (page.clone(), own.clone());
                    menu_item("skill-own-see", tr("查看内容"), false).on_click(
                        move |_, window, cx| {
                            page.update(cx, |page, cx| page.own_dialog(&own, window, cx))
                                .ok();
                        },
                    )
                };
                let drop = (!own.drop.is_empty()).then(|| {
                    let (page, own) = (page.clone(), own.clone());
                    menu_item("skill-own-drop", own.drop.clone(), true).on_click(
                        move |_, window, cx| {
                            page.update(cx, |page, cx| page.drop_own(&own, window, cx))
                                .ok();
                        },
                    )
                });
                menu.min_w(px(150.))
                    .item(see)
                    .when(drop.is_some(), |menu| menu.separator())
                    .when_some(drop, |menu, drop| menu.item(drop))
            })
    }

    /// 去掉各程序自有的一行。
    fn drop_own(&mut self, own: &SkillOwn, window: &mut Window, cx: &mut Context<Self>) {
        let ask = json!(Drop {
            paths: own.paths.clone(),
        });
        if own.dead {
            return self.change(method::DROP, ask, window, cx, |_, _, _, _| {});
        }
        let shelf = self.shelf.as_ref();
        if let Some(said) = shelf.and_then(|shelf| skills::dropping(shelf, &own.paths)) {
            self.ask(said, true, method::DROP, ask, window, cx);
        }
    }

    /// 看内容。几个的先列出来。
    fn own_dialog(&mut self, own: &SkillOwn, window: &mut Window, cx: &mut Context<Self>) {
        let shelf = self.shelf.as_ref();
        let list = match own.count {
            0 => Vec::new(),
            _ => shelf
                .and_then(|shelf| skills::adopting(shelf, &own.paths))
                .map_or(Vec::new(), |view| view.picks),
        };
        let (page, own) = (cx.entity(), own.clone());
        let form = cx.new(|cx| {
            let mut form = OwnDialog {
                page,
                own,
                list,
                open: None,
            };
            if form.own.count == 0 {
                let path = form.own.paths[0].clone();
                form.show(form.own.name.clone(), &path, cx);
            }
            form
        });
        let room = window.viewport_size().height;
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let now = form.read(cx);
            let back = (now.own.count > 0 && now.open.is_some()).then(|| {
                let form = form.clone();
                Button::new("skill-own-back")
                    .ghost()
                    .label(tr("返回"))
                    .on_click(move |_, _, cx| {
                        form.update(cx, |form, cx| {
                            form.open = None;
                            cx.notify();
                        })
                    })
            });
            let adopt = (!now.own.adopt.is_empty()).then(|| {
                let (page, own) = (now.page.clone(), now.own.clone());
                Button::new("skill-own-adopt")
                    .primary()
                    .label(own.adopt.clone())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        page.update(cx, |page, cx| page.adopt_dialog(&own, window, cx));
                    })
            });
            dialog
                .title(SharedString::from(now.title().to_string()))
                .w(px(820.))
                .on_ok(|_, _, _| false)
                .child(rolling("skill-own-body", room, form.clone()))
                .footer(
                    DialogFooter::new()
                        .children(back)
                        .child(div().flex_1())
                        .child(super::dialogs::close_button())
                        .children(adopt),
                )
        });
    }

    fn adopt_dialog(&mut self, own: &SkillOwn, window: &mut Window, cx: &mut Context<Self>) {
        let shelf = self.shelf.as_ref();
        let Some(view) = shelf.and_then(|shelf| skills::adopting(shelf, &own.paths)) else {
            return;
        };
        let title = SharedString::from(view.title.clone());
        let action = SharedString::from(view.action.clone());
        let (page, paths) = (cx.entity(), own.paths.clone());
        let form = cx.new(|_| AdoptDialog {
            page,
            paths,
            picked: view.picks.iter().map(|one| one.path.clone()).collect(),
            stay: view.ways.first().is_none_or(|way| way.stay),
            auto: true,
            view,
            waiting: false,
            bad: None,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        let room = window.viewport_size().height;
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let (enter, send) = (form.clone(), form.clone());
            let (waiting, ready) = (form.read(cx).waiting, form.read(cx).ready());
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(540.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |form, cx| form.send(window, cx));
                    false
                })
                .child(rolling("skill-adopt-body", room, form.clone()))
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("ok")
                            .primary()
                            .label(action.clone())
                            .loading(waiting)
                            .disabled(!ready)
                            .on_click(move |_, window, cx| {
                                send.update(cx, |form, cx| form.send(window, cx))
                            }),
                    ),
                )
        });
    }

    /// 整个来源的停止管理、删除。
    fn release_dialog(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shelf) = &self.shelf else { return };
        let Some(first) = skills::releasing(shelf, url, "") else {
            return;
        };
        let also = match first.names.is_empty() {
            true => String::new(),
            false => fr_ui::sync::with_also(&self.app, &self.key, String::new(), cx),
        };
        let Some(view) = skills::releasing(shelf, url, &also) else {
            return;
        };
        let title = SharedString::from(view.title.clone());
        let action = SharedString::from(view.action.clone());
        let page = cx.entity();
        let form = cx.new(|_| ReleaseDialog {
            page,
            view,
            keep: false,
            waiting: false,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let send = form.clone();
            let waiting = form.read(cx).waiting;
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(440.))
                // 去掉的要明确点按钮
                .on_ok(|_, _, _| false)
                .child(form.clone())
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("ok")
                            .danger()
                            .label(action.clone())
                            .loading(waiting)
                            .disabled(waiting)
                            .on_click(move |_, window, cx| {
                                send.update(cx, |form, cx| form.send(window, cx))
                            }),
                    ),
                )
        });
    }

    /// 放好的链接被人动过：恢复，还是保持现状。
    pub(super) fn mend_dialog(
        &mut self,
        name: &str,
        program: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shelf = self.shelf.as_ref();
        let Some(view) = shelf.and_then(|shelf| skills::mending(shelf, name, program)) else {
            return;
        };
        let ask = |back: bool| {
            json!(Mend {
                name: name.to_string(),
                program: program.to_string(),
                back,
            })
        };
        let (leave, back) = (ask(false), ask(true));
        let page = cx.entity();
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, _, _| {
            let button = |id: &'static str, text: &str, ask: &Value| {
                let (page, ask) = (page.clone(), ask.clone());
                Button::new(id)
                    .label(text.to_string())
                    .on_click(move |_, window, cx| {
                        window.close_dialog(cx);
                        let ask = ask.clone();
                        page.update(cx, |page, cx| {
                            page.change(method::MEND, ask, window, cx, |_, _, _, _| {})
                        });
                    })
            };
            dialog
                .title(SharedString::from(view.title.clone()))
                .w(px(420.))
                .on_ok(|_, _, _| false)
                .child(
                    div()
                        .whitespace_normal()
                        .text_size(ui::text_px(13.))
                        .child(view.body.clone()),
                )
                .footer(
                    DialogFooter::new()
                        .child(button("skill-mend-leave", &view.leave, &leave).secondary())
                        .child(button("skill-mend-back", &view.back, &back).primary()),
                )
        });
    }
}

/// 等宽小字，一行。
fn mono(id: (&'static str, usize), text: &str, color: Hsla) -> Stateful<Div> {
    ui::clipped(id, text.to_string())
        .font_family(fr_ui::fonts::mono())
        .text_size(ui::text_px(12.))
        .text_color(color)
}

/// 几个的方块：一个文件夹。
fn folder_tile(look: Look) -> Div {
    div()
        .flex_none()
        .size(px(28.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .bg(look.chip)
        .child(
            ui::icon(IconName::Folder)
                .size(px(14.))
                .text_color(look.muted),
        )
}

// ---------- 看内容 ----------

struct OwnDialog {
    page: Entity<SkillsPage>,
    own: SkillOwn,
    /// 几个的：各个
    list: Vec<SkillGive>,
    /// 看着哪一个
    open: Option<(String, Entity<Reader>)>,
}

impl OwnDialog {
    fn title(&self) -> &str {
        let open = self.open.as_ref();
        open.map_or(self.own.name.as_str(), |(name, _)| name.as_str())
    }

    fn show(&mut self, name: String, path: &str, cx: &mut Context<Self>) {
        let page = self.page.read(cx);
        let (app, key) = (page.app.clone(), page.key.clone());
        let reader = cx.new(|cx| Reader::new(app, &key, json!({ "path": path }), "", cx));
        self.open = Some((name, reader));
        cx.notify();
    }
}

impl Render for OwnDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((_, reader)) = &self.open {
            return reader.clone().into_any_element();
        }
        let look = Look::of(cx);
        let rows: Vec<AnyElement> = (self.list.iter().enumerate())
            .map(|(at, one)| {
                let (name, path) = (one.name.clone(), one.path.clone());
                prefs::list_row(("skill-own-one", at), cx)
                    .test_support()
                    .aria_label(one.name.clone())
                    .cursor_pointer()
                    .on_click(cx.listener(move |form, _, _, cx| form.show(name.clone(), &path, cx)))
                    .child(named(
                        ("skill-own-one-name", at),
                        &one.name,
                        &[],
                        "",
                        &one.about,
                        look,
                    ))
                    .child(
                        ui::icon(IconName::ChevronRight)
                            .size(px(14.))
                            .text_color(look.muted),
                    )
                    .into_any_element()
            })
            .collect();
        prefs::list(rows, cx).into_any_element()
    }
}

// ---------- 由 Kuai 接管 ----------

struct AdoptDialog {
    page: Entity<SkillsPage>,
    paths: Vec<String>,
    view: SkillAdopt,
    /// 几个的：勾着哪几个
    picked: BTreeSet<String>,
    /// 留在原处
    stay: bool,
    /// 文件夹里新增的自动加入
    auto: bool,
    waiting: bool,
    bad: Option<SharedString>,
}

impl AdoptDialog {
    fn ready(&self) -> bool {
        !self.waiting && (self.view.picks.is_empty() || !self.picked.is_empty())
    }

    fn full(&self) -> bool {
        self.picked.len() == self.view.picks.len()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready() {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let auto = !self.view.auto.is_empty() && self.stay && self.full() && self.auto;
        let ask = json!(Adopt {
            paths: match self.view.picks.is_empty() {
                true => self.paths.clone(),
                false => self.picked.iter().cloned().collect(),
            },
            stay: Some(self.stay),
            auto,
        });
        let ask = (self.page.read(cx)).call::<Shelf>(method::ADOPT, ask, cx);
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(shelf) => {
                    form.page.update(cx, |page, cx| {
                        page.put(shelf);
                        cx.notify();
                    });
                    window.close_dialog(cx);
                }
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }

    /// 勾哪几个：名称，右边是说明。
    fn picks(&self, cx: &mut Context<Self>) -> Option<Div> {
        let look = Look::of(cx);
        let rows = self.view.picks.iter().enumerate().map(|(at, one)| {
            let path = one.path.clone();
            let tick = Checkbox::new(("skill-adopt-pick", at))
                .label(one.name.clone())
                .checked(self.picked.contains(&path))
                .disabled(self.waiting)
                .on_click(cx.listener(move |form, on: &bool, _, cx| {
                    match on {
                        true => drop(form.picked.insert(path.clone())),
                        false => drop(form.picked.remove(&path)),
                    }
                    cx.notify();
                }));
            h_flex()
                .min_h(px(32.))
                .gap(px(14.))
                .child(div().flex_none().child(tick))
                .child(div().flex_1())
                .child(
                    ui::clipped(("skill-adopt-about", at), one.about.clone())
                        .min_w_0()
                        .flex_shrink(1.)
                        .text_size(ui::text_px(12.5))
                        .text_color(look.muted),
                )
        });
        let rows: Vec<_> = rows.collect();
        (!rows.is_empty()).then(|| {
            let list = v_flex().w_full().children(rows);
            div()
                .px(px(14.))
                .py(px(4.))
                .rounded(px(12.))
                .bg(look.hover)
                .child(list)
        })
    }
}

impl Render for AdoptDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let at = code_text("skill-adopt-at", &self.view.at, look.muted)
            .test_support()
            .max_w_full();
        // 只有一种办法的不用选，写清楚就行
        let ways = match self.view.ways.as_slice() {
            [only] => div()
                .id("skill-adopt-only")
                .test_support()
                .aria_label(only.note.clone())
                .whitespace_normal()
                .text_color(look.muted)
                .child(only.note.clone())
                .into_any_element(),
            many => {
                let list = many.iter().cloned();
                let list = list.map(|way| (way.stay, way.title, way.note));
                let pick = |form: &mut Self, stay| form.stay = stay;
                ways("skill-adopt-way", list, &self.stay, pick, cx).into_any_element()
            }
        };
        let auto = (!self.view.auto.is_empty() && self.stay).then(|| {
            let full = self.full();
            Checkbox::new("skill-adopt-auto")
                .label(self.view.auto.clone())
                .checked(self.auto && full)
                .disabled(self.waiting || !full)
                .on_click(cx.listener(|form, on: &bool, _, cx| {
                    form.auto = *on;
                    cx.notify();
                }))
        });
        v_flex()
            .w_full()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(h_flex().min_w_0().child(at))
            .children(self.picks(cx))
            .child(ways)
            .children(auto)
            .children(bad_line(self.bad.clone(), cx))
    }
}

// ---------- 整组停止管理、删除 ----------

struct ReleaseDialog {
    page: Entity<SkillsPage>,
    view: SkillRelease,
    /// 链接留着
    keep: bool,
    waiting: bool,
}

impl ReleaseDialog {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        self.waiting = true;
        cx.notify();
        let ask = json!({ "names": self.view.names, "keep": self.keep });
        self.page.update(cx, |page, cx| {
            page.change(method::REMOVE, ask, window, cx, |_, _, window, cx| {
                window.close_dialog(cx)
            })
        });
    }
}

impl Render for ReleaseDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let keep = (!self.view.keep.is_empty()).then(|| {
            Checkbox::new("skill-release-keep")
                .label(self.view.keep.clone())
                .checked(self.keep)
                .disabled(self.waiting)
                .on_click(cx.listener(|form, on: &bool, _, cx| {
                    form.keep = *on;
                    cx.notify();
                }))
        });
        let body = self.view.body.clone();
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .when(!body.is_empty(), |el| {
                el.child(div().whitespace_normal().child(body))
            })
            .children(keep)
    }
}
