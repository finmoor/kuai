//! 快捷命令页（左栏「快捷命令」）：窗口的那台主机上保存的一组命令。
//!
//! 「运行」把命令送进一台已连接主机的终端（它的第一个连着的终端）并切过去，「全部已连接的主机」
//! 是每台各送一份、留在这一页。终端顶栏的「快捷命令」送进眼前这个终端。主机表单的「连接后运行」
//! 选的也是这里的。

use fr_core::store::Snippet;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;

use super::table::{self, Col};
use super::*;

const NAME: Col = Col::Share(0.7, 130.);
const COMMAND: Col = Col::Share(2., 160.);
const ACTIONS: Col = Col::Fixed(118.);

/// 新建、编辑的那一行。
pub(super) struct Draft {
    /// 改哪一条；新建是 None
    id: Option<String>,
    name: Entity<InputState>,
    command: Entity<InputState>,
    _watch: [Subscription; 2],
}

/// 能运行命令的一个终端：主机名、终端。
#[derive(Clone)]
struct Target {
    host: SharedString,
    slot: TermSlot,
    term: TermId,
}

impl SshPage {
    pub(super) fn show_snippets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scene = Scene::Snippets;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn open_snippet_draft(
        &mut self,
        snippet: Option<&Snippet>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut field = |hint: &'static str, value: &str| {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value.to_string(), window, cx);
                state
            });
            let watch =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.save_snippet(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                });
            (input, watch)
        };
        let (name, name_watch) = field(tr("名称"), snippet.map_or("", |s| s.name.as_str()));
        let (command, command_watch) =
            field(tr("命令"), snippet.map_or("", |s| s.command.as_str()));
        name.focus_handle(cx).focus(window, cx);
        self.snippet_draft = Some(Draft {
            id: snippet.map(|snippet| snippet.id.clone()),
            name,
            command,
            _watch: [name_watch, command_watch],
        });
        cx.notify();
    }

    fn close_snippet_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.snippet_draft = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// 那一行里填的名称和命令；有一样空着就没有。
    fn snippet_typed(&self, cx: &App) -> Option<(String, String)> {
        let draft = self.snippet_draft.as_ref()?;
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let (name, command) = (read(&draft.name), read(&draft.command));
        (!name.is_empty() && !command.is_empty()).then_some((name, command))
    }

    fn save_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((name, command)) = self.snippet_typed(cx) else {
            return;
        };
        let id = (self.snippet_draft.as_ref()).and_then(|draft| draft.id.clone());
        let id = id.unwrap_or_else(|| self.app.read(cx).ssh_new_id(&self.home, 'c'));
        let (home, snippet) = (self.home.clone(), Snippet { id, name, command });
        if (self.app).update(cx, |app, cx| app.put_snippet(&home, snippet, cx)) {
            self.close_snippet_draft(window, cx);
        }
    }

    fn remove_snippet(&mut self, snippet: &Snippet, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.app.read(cx).ssh_hosts(&self.home);
        let users = (hosts.iter())
            .filter(|host| host.run.as_deref() == Some(snippet.id.as_str()))
            .count();
        let detail = match users {
            0 => String::new(),
            n => tf!("{n} 台主机的「连接后运行」将清空。", n = n.to_string()),
        };
        let (app, home, id) = (self.app.clone(), self.home.clone(), snippet.id.clone());
        fr_ui::ui::confirm(
            tf!("删除快捷命令 {name}？", name = snippet.name),
            detail,
            tr("删除"),
            true,
            window,
            cx,
            move |cx| {
                app.update(cx, |app, cx| {
                    app.remove_snippet(&home, &id, cx);
                })
            },
        );
    }

    /// 把命令送进终端 `term`，回车执行。
    fn send_command(&self, term: &TermId, command: &str, cx: &App) -> bool {
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            return false;
        };
        conn.term_input(&term.term, format!("{}\r", command.trim_end()).into_bytes());
        true
    }

    /// 各台主机里能运行命令的那个终端（第一个连着的）。
    fn snippet_targets(lines: &[HostLines]) -> Vec<Target> {
        let first = |host: &HostLines| {
            let line = host.live_term()?;
            Some(Target {
                host: host.name.clone(),
                slot: line.slot.clone(),
                term: line.id.clone()?,
            })
        };
        lines.iter().filter_map(first).collect()
    }

    /// 「运行」点开的菜单：各台已连接的主机，最后是全部。
    fn run_menu(
        &self,
        command: &str,
        targets: &[Target],
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, command, targets) = (
            cx.entity().downgrade(),
            command.to_string(),
            targets.to_vec(),
        );
        move |mut menu, _, _| {
            if targets.is_empty() {
                return menu.item(PopupMenuItem::new(tr("暂无已连接的主机")).disabled(true));
            }
            for target in &targets {
                let (this, command, target) = (this.clone(), command.clone(), target.clone());
                menu = menu.item(PopupMenuItem::new(target.host.clone()).on_click(
                    move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            if this.send_command(&target.term, &command, cx) {
                                this.show_in(target.slot.clone(), Look::Term, window, cx);
                                this.focus_scene(window, cx);
                            }
                        })
                        .ok();
                    },
                ));
            }
            let (this, command, targets) = (this.clone(), command.clone(), targets.clone());
            menu.separator()
                .item(
                    PopupMenuItem::new(tr("全部已连接的主机")).on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| {
                            for target in &targets {
                                this.send_command(&target.term, &command, cx);
                            }
                        })
                        .ok();
                    }),
                )
        }
    }

    /// 快捷命令的菜单：点一条就在 `terms` 这几个终端里运行；最后一项去快捷命令页。
    pub(super) fn snippet_menu(
        &self,
        terms: Vec<TermId>,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let snippets = self.app.read(cx).ssh_snippets(&self.home);
        let this = cx.entity().downgrade();
        move |mut menu, _, _| {
            for snippet in &snippets {
                let (this, terms) = (this.clone(), terms.clone());
                let command = snippet.command.clone();
                menu = menu.item(
                    PopupMenuItem::new(snippet.name.clone())
                        .disabled(terms.is_empty())
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| {
                                for term in &terms {
                                    this.send_command(term, &command, cx);
                                }
                            })
                            .ok();
                        }),
                );
            }
            if !snippets.is_empty() {
                menu = menu.separator();
            }
            let this = this.clone();
            menu.item(
                PopupMenuItem::new(tr("管理快捷命令…")).on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.show_snippets(window, cx))
                        .ok();
                }),
            )
        }
    }

    /// 终端顶栏的「快捷命令」：点一条就在 `terms` 里运行（平时是眼前这个终端，并排着同时输入时是各个）。
    pub(super) fn render_snippet_button(
        &self,
        terms: Vec<TermId>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id("ssh-snippets-tip")
            .flex_none()
            .tooltip(|window, cx| ui::tip(tr("快捷命令"), window, cx))
            .child(
                Button::new("ssh-snippets")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Zap))
                    .dropdown_menu_with_anchor(Anchor::TopRight, self.snippet_menu(terms, cx)),
            )
            .into_any_element()
    }

    fn render_snippet_draft(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let ready = self.snippet_typed(cx).is_some();
        table::add_row(cx)
            .child(div().flex_none().w(px(200.)).child(Input::new(&draft.name)))
            .child(div().flex_1().min_w_0().child(Input::new(&draft.command)))
            .child(
                Button::new("snippet-cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_snippet_draft(window, cx)),
                    ),
            )
            .child(
                Button::new("snippet-save")
                    .primary()
                    .label(tr("保存"))
                    .disabled(!ready)
                    .on_click(cx.listener(|this, _, window, cx| this.save_snippet(window, cx))),
            )
    }

    fn render_snippet_row(
        &self,
        index: usize,
        snippet: &Snippet,
        targets: &[Target],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let warning = cx.theme().warning;
        let this = cx.entity().downgrade();
        let (for_edit, for_remove) = (snippet.clone(), snippet.clone());
        let more = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let (edit, remove) = (this.clone(), this.clone());
            let (for_edit, for_remove) = (for_edit.clone(), for_remove.clone());
            menu.item(
                PopupMenuItem::new(tr("编辑")).on_click(move |_, window, cx| {
                    edit.update(cx, |this, cx| {
                        this.open_snippet_draft(Some(&for_edit), window, cx)
                    })
                    .ok();
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr("删除…")).on_click(move |_, window, cx| {
                    remove
                        .update(cx, |this, cx| this.remove_snippet(&for_remove, window, cx))
                        .ok();
                }),
            )
        };
        let run = Button::new(("snippet-run", index))
            .secondary()
            .small()
            .label(tr("运行"))
            .dropdown_caret(true)
            .dropdown_menu_with_anchor(
                Anchor::TopRight,
                self.run_menu(&snippet.command, targets, cx),
            );
        let tools = h_flex().justify_end().gap(px(4.)).child(run).child(
            Button::new(("snippet-more", index))
                .ghost()
                .small()
                .icon(ui::icon(IconName::Ellipsis))
                .dropdown_menu_with_anchor(Anchor::TopRight, more.clone()),
        );
        table::row(("snippet-row", index), cx)
            .child(NAME.cell().child(table::name_cell(
                ("snippet-name", index),
                IconName::Zap,
                warning,
                snippet.name.clone(),
            )))
            .child(COMMAND.cell().child(table::mono(
                ("snippet-command", index),
                snippet.command.clone(),
                cx,
            )))
            .child(ACTIONS.cell().child(tools))
            .context_menu(more)
            .into_any_element()
    }

    pub(super) fn render_snippets(
        &self,
        lines: &[HostLines],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let bg = cx.theme().background;
        let snippets = self.app.read(cx).ssh_snippets(&self.home);
        let targets = Self::snippet_targets(lines);
        let head = table::head(
            tr("快捷命令"),
            snippets.len().to_string().into(),
            self.kept_note(cx),
            cx,
        )
        .child(
            Button::new("snippet-new")
                .primary()
                .icon(ui::icon(IconName::Plus))
                .label(tr("新建…"))
                .on_click(
                    cx.listener(|this, _, window, cx| this.open_snippet_draft(None, window, cx)),
                ),
        );
        let draft = (self.snippet_draft.as_ref()).map(|draft| self.render_snippet_draft(draft, cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .children(draft);
        if snippets.is_empty() {
            return page
                .child(table::empty(tr("暂无快捷命令"), cx))
                .into_any_element();
        }
        let rows = (snippets.iter().enumerate())
            .map(|(index, snippet)| self.render_snippet_row(index, snippet, &targets, cx))
            .collect();
        page.child(table::header(
            &[(NAME, tr("名称")), (COMMAND, tr("命令")), (ACTIONS, "")],
            cx,
        ))
        .child(table::body("snippet-rows", rows))
        .into_any_element()
    }
}
