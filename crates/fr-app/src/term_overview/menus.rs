//! 会话页的右键菜单：终端、仓库、并排查看那一项，以及放进工作区。

use super::*;

/// 终端的右键菜单（标签上、侧栏里终端的那一行上）。四组：看（打开仓库、并排、固定、在对话中搜索）、这个会话（重命名、
/// 发送文件、定时任务、转交、导出）、运行（休眠或继续、不自动休眠、重启）、结束（归档、结束并删除）。管仓库的（打开
/// 工作区、新建终端）在仓库那一行的右键里。
pub(super) fn term_menu(
    view: WeakEntity<TermOverview>,
    slot: TermSlot,
    pinned: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static {
    move |menu, window, cx| {
        let at = |view: &WeakEntity<TermOverview>| (view.clone(), slot.clone());
        let (go, pin, attach, restart, end) =
            (at(&view), at(&view), at(&view), at(&view), at(&view));
        let (rename, archive) = (at(&view), at(&view));
        let Some(this) = view.upgrade() else {
            return menu;
        };
        let row = this.read(cx).find(&slot, cx);
        // 休眠那一组：AI 会话、主机认得（见 `fr_core::session_state::sleep_items`）
        let sleep = match &row {
            Some(row) if row.online => this.read(cx).board.read(cx).sleep_items(&row.id),
            _ => Default::default(),
        };
        let id = row.as_ref().map(|row| row.id.clone());
        // 主机的 kuaid 能归档：「归档」，原来的「结束」叫「结束并删除」
        let archives = row
            .as_ref()
            .is_some_and(|row| this.read(cx).can_archive(row, cx));
        let split = this.read(cx).split_entry(&slot, cx);
        let term = row.as_ref().map(|row| row.id.term.clone());

        // 看
        let menu = menu.item(open_item(&go.0, &go.1.entry, cx));
        let menu = split_item(menu, split, &view, &slot, window, cx).item(
            PopupMenuItem::new(if pinned {
                tr("取消固定")
            } else {
                tr("固定")
            })
            .on_click(move |_, _, cx| {
                pin.0
                    .update(cx, |this, cx| this.toggle_pin_term(&pin.1, cx))
                    .ok();
            }),
        );

        let find = (id.as_ref()).is_some_and(|id| this.read(cx).findable(id, cx));
        let menu = menu.when(find, |menu| {
            let key = fr_ui::keymap::label("git.find", cx).unwrap_or_default();
            let view = view.clone();
            let item = keyed_item("menu-find", tr("在此对话中搜索…"), key);
            menu.item(item.on_click(move |_, window, cx| {
                view.update(cx, |this, cx| this.find_in_talk(window, cx))
                    .ok();
            }))
        });

        // 这个会话
        let key = fr_ui::keymap::label("hub.rename", cx).unwrap_or_default();
        let menu = menu
            .separator()
            .item(
                keyed_item("menu-rename", tr("重命名…"), key).on_click(move |_, window, cx| {
                    rename
                        .0
                        .update(cx, |this, cx| this.start_rename(&rename.1, window, cx))
                        .ok();
                }),
            )
            .item(
                PopupMenuItem::new(tr("发送图片或文件…")).on_click(move |_, window, cx| {
                    attach
                        .0
                        .update(cx, |this, cx| this.attach(&attach.1, window, cx))
                        .ok();
                }),
            );
        // 「设为定时任务…」：带入预设、仓库和第一条消息。定时任务开出来的终端不在这一页（在任务页）
        let menu = {
            let (view, slot) = (view.clone(), slot.clone());
            menu.item(
                PopupMenuItem::new(tr("设为定时任务…")).on_click(move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.make_task(&slot, term.as_deref(), window, cx)
                    })
                    .ok();
                }),
            )
        };
        // 「转交 ▸」：和顶栏的按钮同一个菜单
        let menu = match row
            .as_ref()
            .filter(|row| this.read(cx).can_hand_off(row, cx))
        {
            Some(row) => {
                let choices = TermOverview::handoff_menu(view.clone(), row, cx);
                menu.submenu(tr("转交"), window, cx, choices)
            }
            None => menu,
        };
        // 「导出对话…」：连着对话的、休眠了而对话读得出的
        let menu = match row.as_ref().filter(|row| {
            row.online && fr_core::export::exportable(row.talk.is_some(), row.slept.as_ref())
        }) {
            Some(row) => {
                let (view, id) = (view.clone(), row.id.clone());
                let title = fr_term::term_look::term_name(row, cx);
                menu.item(
                    PopupMenuItem::new(tr("导出对话…")).on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.export_chat(&id.machine, &id.term, &title, window, cx)
                        })
                        .ok();
                    }),
                )
            }
            None => menu,
        };

        // 运行
        let board = this.read(cx).board.clone();
        let mut running: Vec<PopupMenuItem> = Vec::new();
        if let Some(id) = id.clone().filter(|_| sleep.sleep) {
            let board = board.clone();
            running.push(
                PopupMenuItem::new(tr("休眠")).on_click(move |_, window, cx| {
                    board.update(cx, |board, cx| board.sleep_now(&id, window, cx));
                }),
            );
        }
        if let Some(id) = id.clone().filter(|_| sleep.wake) {
            let board = board.clone();
            running.push(
                PopupMenuItem::new(tr("继续")).on_click(move |_, window, cx| {
                    board.update(cx, |board, cx| board.wake(&id, window, cx));
                }),
            );
        }
        if let (Some(id), Some(on)) = (id.clone(), sleep.no_sleep) {
            let board = board.clone();
            running.push(PopupMenuItem::new(tr("不自动休眠")).checked(on).on_click(
                move |_, window, cx| {
                    board.update(cx, |board, cx| board.set_no_sleep(&id, !on, window, cx));
                },
            ));
        }
        running.push(
            PopupMenuItem::new(tr("重启")).on_click(move |_, window, cx| {
                restart
                    .0
                    .update(cx, |this, cx| this.restart(&restart.1, window, cx))
                    .ok();
            }),
        );
        let mut menu = menu;
        if !running.is_empty() {
            menu = menu.separator();
            for item in running {
                menu = menu.item(item);
            }
        }

        // 结束
        let menu = menu
            .separator()
            .when(archives, |menu| {
                menu.item(
                    PopupMenuItem::new(tr("归档")).on_click(move |_, window, cx| {
                        archive
                            .0
                            .update(cx, |this, cx| this.archive_term(&archive.1, window, cx))
                            .ok();
                    }),
                )
            })
            .item(
                PopupMenuItem::new(match archives {
                    true => tr("结束并删除"),
                    // 和行尾 × 的提示同一个叫法
                    false => tr("结束终端"),
                })
                .on_click(move |_, window, cx| {
                    end.0
                        .update(cx, |this, cx| this.end(&end.1, window, cx))
                        .ok();
                }),
            );

        // 插件带来的命令
        let Some(id) = id else {
            return menu;
        };
        let target = fr_core::plugins::Target {
            kind: "session".to_string(),
            session: id.term.clone(),
            ..Default::default()
        };
        let app = this.read(cx).app.clone();
        fr_ui::plugin_commands::items(menu, &app, &id.machine, target, cx)
    }
}

/// 右边写着快捷键的菜单项（「重命名…　F2」）：键是空的只写名字。
fn keyed_item(id: &'static str, text: &'static str, key: String) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id(id)
            .test_support()
            .w_full()
            .gap(px(16.))
            .child(div().flex_1().min_w_0().child(text))
            .when(!key.is_empty(), |row| {
                row.child(
                    div()
                        .flex_none()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(key.clone()),
                )
            })
    })
}

/// 菜单里选了要运行的程序：在这个仓库里新建终端。
/// 终端的右键菜单里并排查看的那一项。
pub(super) enum SplitEntry {
    /// 并排着，它在里面：「移出并排」
    Remove,
    /// 并排着，它不在里面：「加入并排」
    Add,
    /// 没并排，右键的不是显示着的那个：「与「显示着的」并排」
    With { base: TermSlot, name: SharedString },
    /// 没并排，右键的就是显示着的那个（或者没有显示着的）：「并排查看 ▸」里挑一个
    Choose,
    /// 没有别的终端
    Nothing,
}

/// 右键菜单里并排查看的那一项（见 [`SplitEntry`]）。
pub(super) fn split_item(
    menu: PopupMenu,
    entry: SplitEntry,
    view: &WeakEntity<TermOverview>,
    slot: &TermSlot,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (view, slot) = (view.clone(), slot.clone());
    match entry {
        SplitEntry::Remove => menu.item(PopupMenuItem::new(tr("移出并排")).on_click(
            move |_, window, cx| {
                view.update(cx, |this, cx| this.toggle_pick(&slot, window, cx))
                    .ok();
            },
        )),
        SplitEntry::Add => menu.item(PopupMenuItem::new(tr("加入并排")).on_click(
            move |_, window, cx| {
                view.update(cx, |this, cx| this.split_pair(None, &slot, window, cx))
                    .ok();
            },
        )),
        SplitEntry::With { base, name } => menu.item(
            PopupMenuItem::new(tf!("与「{name}」并排", name = name)).on_click(
                move |_, window, cx| {
                    view.update(cx, |this, cx| {
                        this.split_pair(Some(&base), &slot, window, cx)
                    })
                    .ok();
                },
            ),
        ),
        SplitEntry::Choose => {
            menu.submenu(tr("并排查看"), window, cx, split_menu(view, Some(slot)))
        }
        SplitEntry::Nothing => menu,
    }
}

/// 挑一个终端来并排的菜单（工具栏的「并排」、并排时的「添加」、右键的「并排查看 ▸」）：按仓库分组，
/// 行尾写状态。`base`：要和它并排的那个；没有时是显示着的那个。
pub(super) fn split_menu(
    view: WeakEntity<TermOverview>,
    base: Option<TermSlot>,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static {
    type Choice = (TermSlot, SharedString, SharedString, Hsla);
    move |mut menu, _, cx| {
        let Some(this) = view.upgrade() else {
            return menu;
        };
        // 要写的先都算出来：菜单项里拿不到这一页
        let groups: Vec<(SharedString, Vec<Choice>)> = {
            let this = this.read(cx);
            let hub = this.hub(cx);
            let app = this.app.read(cx);
            this.split_choices(&hub, base.as_ref(), cx)
                .iter()
                .map(|(_, rows)| {
                    let place = rows
                        .first()
                        .map(|row| TermOverview::cell_place(app, row))
                        .unwrap_or_default();
                    let rows = rows
                        .iter()
                        .map(|row| {
                            (
                                row.slot(),
                                fr_term::term_look::term_name(row, cx),
                                fr_term::term_look::state_text(row),
                                fr_term::term_look::state_color(row, cx),
                            )
                        })
                        .collect();
                    (place, rows)
                })
                .collect()
        };
        if groups.is_empty() {
            return menu.item(PopupMenuItem::new(tr("没有其他终端")).disabled(true));
        }
        menu = menu.min_w(px(240.)).max_w(px(400.));
        if groups.iter().map(|(_, rows)| rows.len() + 1).sum::<usize>() > 14 {
            menu = menu.max_h(px(440.)).scrollable(true);
        }
        for (at, (place, rows)) in groups.into_iter().enumerate() {
            if at > 0 {
                menu = menu.separator();
            }
            menu = menu.label(place);
            for (slot, name, state, color) in rows {
                let (view, base) = (view.clone(), base.clone());
                menu = menu.item(term_split::choice(name, state, color).on_click(
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            this.split_pair(base.as_ref(), &slot, window, cx)
                        })
                        .ok();
                    },
                ));
            }
        }
        menu
    }
}

pub(super) fn on_start_in(view: &WeakEntity<TermOverview>, entry: RepoEntry) -> presets::OnStart {
    let view = view.clone();
    Rc::new(move |start, window, cx| {
        view.update(cx, |this, cx| {
            this.new_terminal_with(entry.clone(), start, window, cx)
        })
        .ok();
    })
}

/// 仓库那一行的右键菜单。
pub(super) fn repo_menu(
    view: WeakEntity<TermOverview>,
    entry: RepoEntry,
    pinned: bool,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + Clone + 'static {
    move |menu, window, cx| {
        let at = |view: &WeakEntity<TermOverview>| (view.clone(), entry.clone());
        let (pin, new, go) = (at(&view), at(&view), at(&view));
        let schedule = at(&view);
        let place = view
            .upgrade()
            .map(|view| view.read(cx).app.read(cx).repo_name(&entry))
            .unwrap_or_default();
        let menu = menu
            .item(
                PopupMenuItem::new(if pinned {
                    tr("取消固定")
                } else {
                    tr("固定")
                })
                .on_click(move |_, _, cx| {
                    pin.0
                        .update(cx, |this, cx| this.toggle_pin_repo(&pin.1, cx))
                        .ok();
                }),
            )
            .separator()
            .submenu(
                tr("新建终端"),
                window,
                cx,
                presets::menu_builder(
                    fr_ui::machines::machine_of(&new.1).to_string(),
                    place,
                    on_start_in(&new.0, new.1.clone()),
                ),
            )
            .item(
                PopupMenuItem::new(tr("新建定时任务…")).on_click(move |_, window, cx| {
                    schedule
                        .0
                        .update(cx, |this, cx| this.new_task_in(&schedule.1, window, cx))
                        .ok();
                }),
            );
        let menu = menu.item(open_item(&go.0, &go.1, cx));
        // 它有归档：「查看归档」到归档页、露出它那一组
        let archived = view
            .upgrade()
            .map_or(0, |view| view.read(cx).archived_in(&entry, cx));
        let menu = match archived {
            0 => menu,
            n => menu.item(archives_item(&view, archive::Place::Repo(entry.clone()), n)),
        };
        let menu = workspace_items(menu, &view, &entry, true, window, cx);
        // 插件带来的命令：不是仓库的目录没有
        let Some(this) = view.upgrade() else {
            return menu;
        };
        match this.read(cx).is_git_repo(&entry, cx) {
            true => {
                let app = this.read(cx).app.clone();
                fr_ui::plugin_commands::repo_items(menu, &app, &entry, cx)
            }
            false => menu,
        }
    }
}

/// 「打开仓库」；会话开在的不是仓库（「其他目录…」、临时会话）时是「在文件页中打开」。
fn open_item(view: &WeakEntity<TermOverview>, entry: &RepoEntry, cx: &App) -> PopupMenuItem {
    let is_repo = (view.upgrade()).is_none_or(|view| view.read(cx).is_git_repo(entry, cx));
    let label = match is_repo {
        true => tr("打开仓库"),
        false => tr("在文件页中打开"),
    };
    let (view, entry) = (view.clone(), entry.clone());
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        let entry = entry.clone();
        view.update(cx, |this, cx| cx.emit(this.go_to(entry, cx)))
            .ok();
    })
}

/// 「查看归档」和后面的条数（仓库行、「临时会话」那一行的右键菜单）：到归档页，露出 `place` 那一组。
pub(super) fn archives_item(
    view: &WeakEntity<TermOverview>,
    place: archive::Place,
    count: usize,
) -> PopupMenuItem {
    let view = view.clone();
    PopupMenuItem::element(move |_, cx| {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .id("menu-archives")
            .test_support()
            .w_full()
            .gap(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(fr_core::i18n::trc("菜单", "查看归档")),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.))
                    .text_color(muted)
                    .child(count.to_string()),
            )
    })
    .on_click(move |_, window, cx| {
        let place = place.clone();
        view.update(cx, |this, cx| this.show_archives(Some(place), window, cx))
            .ok();
    })
}

/// 右键菜单里的「打开工作区」（在几个工作区里是子菜单）；`more` 时后面跟「添加到其他工作区 ▸」，
/// 一个都不在时是「添加到工作区 ▸」（见 `ws_links`）。放进去以后挪到那个工作区那一节、选中它。
pub(super) fn workspace_items(
    menu: PopupMenu,
    view: &WeakEntity<TermOverview>,
    entry: &RepoEntry,
    more: bool,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(this) = view.upgrade() else {
        return menu;
    };
    let app = this.read(cx).app.clone();
    let first = this.read(cx).listed_under(entry, cx);
    let add = add_here(view);
    fr_ui::ws_links::context_items(menu, &app, entry, first.as_ref(), more, &add, window, cx)
}

/// 在这一页放进工作区：挪到那一节、选中它（[`TermOverview::add_to_workspace`]）。
pub(super) fn add_here(view: &WeakEntity<TermOverview>) -> fr_ui::ws_links::AddTo {
    let view = view.clone();
    Rc::new(move |key, entry, window, cx| {
        view.update(cx, |this, cx| this.add_to_workspace(key, entry, window, cx))
            .ok();
    })
}
