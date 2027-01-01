//! MCP 页的几个对话框：添加和编辑一个（[`FormDialog`]），接管各程序自己配的（[`AdoptDialog`]），确认会话里加的
//! （[`AllowDialog`]）。

use fr_core::i18n::tr;
use fr_core::mcp::{Adopted, method};
use fr_front::mcp::{
    self, McpAdopt, McpAllow, McpChoice, McpChosen, McpDraft, McpField, McpGroup, McpNote, McpTook,
};
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::ui::Faces as _;
use gpui_kit::component::Icon;
use gpui_kit::component::dialog::DialogFooter;

use super::*;
use crate::ways::ways;

/// 对话框里名称那一列多宽
const LABEL: f32 = 72.;
/// 英文这些写得长
const LABEL_WIDE: f32 = 104.;

/// 窗口矮时内容在里面滚，按钮留在下面。
pub(crate) fn rolling(id: &'static str, room: Pixels, body: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .max_h((room - px(210.)).max(px(200.)))
        .overflow_y_scroll()
        .child(body)
}

pub(crate) fn bad_line(why: Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    why.map(|why| {
        div()
            .id("mcp-form-bad")
            .test_support()
            .aria_label(why.clone())
            .whitespace_normal()
            .text_size(ui::text_px(13.))
            .text_color(cx.theme().danger)
            .child(why)
    })
}

// ---------- 添加、编辑 ----------

struct FormDialog {
    page: Entity<McpPage>,
    /// 打开时的样子
    first: McpDraft,
    name: Entity<InputState>,
    at: Entity<InputState>,
    vars: Vec<Row>,
    /// 自己登记的登录客户端：ID、密钥。没填过的先收着
    client: Entity<InputState>,
    client_secret: Entity<InputState>,
    client_open: bool,
    /// 主机上存着密钥：空着就是不改
    client_kept: bool,
    client_note: SharedString,
    /// 已经给出去的行号
    given: usize,
    /// 变量下面的几句
    notes: Vec<McpNote>,
    /// 加好以后回清单
    home: bool,
    waiting: bool,
    bad: Option<SharedString>,
    focused: bool,
    _heard: [Subscription; 4],
}

/// 一个环境变量、请求头。
struct Row {
    id: usize,
    name: Entity<InputState>,
    value: Entity<InputState>,
    prefix: String,
    secret: bool,
    /// 发布者写的说明
    hint: String,
    /// 主机上存着值：空着就是不改
    kept: bool,
    _heard: [Subscription; 2],
}

impl FormDialog {
    fn new(
        page: Entity<McpPage>,
        draft: McpDraft,
        home: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |text: &str, hint: &'static str, window: &mut Window, cx: &mut App| {
            let text = text.to_string();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let name = input(&draft.name, "", window, cx);
        let hint = match draft.cmd {
            true => tr("例如 npx -y some-mcp"),
            false => tr("例如 https://mcp.example.com/mcp"),
        };
        let at = input(&draft.at, hint, window, cx);
        let client = input(&draft.client, "", window, cx);
        let client_secret = input(&draft.client_secret, "", window, cx);
        client_secret.update(cx, |secret, cx| secret.set_masked(true, window, cx));
        let heard = [&name, &at, &client, &client_secret]
            .map(|input| cx.subscribe_in(input, window, Self::typed));
        let mut form = Self {
            page,
            name,
            at,
            vars: Vec::new(),
            client,
            client_secret,
            client_open: !draft.client.is_empty(),
            client_kept: false,
            client_note: SharedString::default(),
            given: 0,
            notes: Vec::new(),
            home,
            waiting: false,
            bad: None,
            focused: false,
            _heard: heard,
            first: draft,
        };
        for var in form.first.vars.clone() {
            form.push(var, window, cx);
        }
        form
    }

    /// 多一行。
    fn push(&mut self, var: McpField, window: &mut Window, cx: &mut Context<Self>) {
        let hint = match self.first.cmd {
            true => tr("例如 API_KEY"),
            false => tr("例如 Authorization"),
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(hint)
                .default_value(var.name)
        });
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("值"))
                .default_value(var.value)
                .masked(var.secret)
        });
        self.given += 1;
        self.vars.push(Row {
            id: self.given,
            _heard: [&name, &value].map(|input| cx.subscribe_in(input, window, Self::typed)),
            name,
            value,
            prefix: var.prefix,
            secret: var.secret,
            hint: var.hint,
            kept: false,
        });
    }

    fn typed(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(event, InputEvent::Change) {
            self.touched(window, cx);
        }
    }

    /// 填的变了：上一次的错误收掉，下面的几句跟着换。
    fn touched(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bad = None;
        self.fit(window, cx);
        cx.notify();
    }

    fn fit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        let Some(board) = &self.page.read(cx).board else {
            return;
        };
        let said = mcp::check(board, &draft);
        self.notes = said.notes;
        self.client_note = said.client_note.into();
        if std::mem::replace(&mut self.client_kept, said.client_kept) != said.client_kept {
            let hint = match said.client_kept {
                true => tr("已填，留空则不修改"),
                false => "",
            };
            (self.client_secret).update(cx, |secret, cx| secret.set_placeholder(hint, window, cx));
        }
        for (row, kept) in self.vars.iter_mut().zip(said.kept) {
            if std::mem::replace(&mut row.kept, kept) != kept {
                let hint = match kept {
                    true => tr("已填，留空则不修改"),
                    false => tr("值"),
                };
                (row.value).update(cx, |value, cx| value.set_placeholder(hint, window, cx));
            }
        }
    }

    /// 打开时：照填着的写下面的几句，光标在名称里。
    fn focus_once(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.focused, true) {
            self.fit(window, cx);
            self.name.update(cx, |name, cx| name.focus(window, cx));
        }
    }

    fn draft(&self, cx: &App) -> McpDraft {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        McpDraft {
            name: text(&self.name),
            at: text(&self.at),
            vars: (self.vars.iter())
                .map(|row| McpField {
                    name: text(&row.name),
                    value: text(&row.value),
                    prefix: row.prefix.clone(),
                    secret: row.secret,
                    hint: row.hint.clone(),
                })
                .collect(),
            client: text(&self.client),
            client_secret: text(&self.client_secret),
            ..self.first.clone()
        }
    }

    fn filling(&self, cx: &App) -> Filling {
        Filling {
            changed: self.draft(cx) != self.first,
            saving: self.waiting,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        cx.notify();
        let draft = self.draft(cx);
        let page = self.page.read(cx);
        let Some(board) = &page.board else {
            return;
        };
        let save = match mcp::save(board, &draft) {
            Ok(save) => save,
            Err(why) => return self.bad = Some(why.into()),
        };
        let ask = page.call::<Board>(method::SAVE, json!(save), cx);
        self.waiting = true;
        self.bad = None;
        leave::wait(ask, window, cx, |this, got, window, cx| {
            this.waiting = false;
            cx.notify();
            match got {
                Err(why) => this.bad = Some(why.into()),
                Ok(board) => {
                    window.close_dialog(cx);
                    let (id, home) = (this.first.id.clone(), this.home);
                    this.page.update(cx, |page, cx| {
                        page.saved(board, &id, window, cx);
                        if home {
                            page.home(cx);
                        }
                    });
                }
            }
        });
    }

    /// 「登录客户端」：多半用不着，收着，点开再填。
    fn render_client(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        if !self.client_open {
            let open = Button::new("mcp-client-open")
                .ghost()
                .small()
                .label(tr("填写…"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.client_open = true;
                    (this.client).update(cx, |client, cx| client.focus(window, cx));
                    cx.notify();
                }));
            return v_flex().child(h_flex().child(open));
        }
        let field = |id: &'static str, name: &'static str, input: &Entity<InputState>| {
            h_flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .w(relative(0.36))
                        .whitespace_normal()
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(name),
                )
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(ui::input(input, cx).aria_label(name)),
                )
        };
        let note = div()
            .whitespace_normal()
            .text_size(ui::text_px(12.5))
            .line_height(px(19.))
            .text_color(muted)
            .child(self.client_note.clone());
        v_flex()
            .gap(px(6.))
            .child(field("mcp-client", tr("客户端 ID"), &self.client))
            .child(field(
                "mcp-client-secret",
                tr("客户端密钥（可选）"),
                &self.client_secret,
            ))
            .child(note)
    }

    fn render_var(&self, at: usize, row: &Row, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let (lock, gone) = (row.id, row.id);
        let find = move |this: &mut Self, id: usize| this.vars.iter().position(|row| row.id == id);
        let prefix = (!row.prefix.is_empty()).then(|| {
            // 固定的一段后面的空格画不出来：让开一点
            let text = row.prefix.trim_end().to_string();
            div().text_color(muted).child(text)
        });
        let hint = (!row.hint.is_empty()).then(|| {
            div()
                .id(("mcp-var-hint", at))
                .test_support()
                .aria_label(row.hint.clone())
                .font_family(cx.theme().font_family.clone())
                .whitespace_normal()
                .text_size(ui::text_px(12.5))
                .line_height(px(19.))
                .text_color(muted)
                .child(row.hint.clone())
        });
        let line = h_flex()
            .w_full()
            .gap(px(6.))
            .child(
                div()
                    .id(("mcp-var-name", at))
                    .test_support()
                    .w(relative(0.36))
                    .flex_none()
                    .child(ui::input(&row.name, cx).aria_label(tr("名称"))),
            )
            .child(
                div()
                    .id(("mcp-var-text", at))
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .child(
                        ui::input(&row.value, cx)
                            .aria_label(tr("值"))
                            .when_some(prefix, |input, prefix| input.prefix(prefix)),
                    ),
            )
            .child(
                ui::toggle_button(Button::new(("mcp-var-lock", at)), row.secret, cx)
                    .small()
                    .icon(ui::icon(IconName::Lock))
                    .tooltip(tr("作为密钥保管"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(at) = find(this, lock) else { return };
                        let row = &mut this.vars[at];
                        row.secret = !row.secret;
                        let secret = row.secret;
                        (row.value).update(cx, |value, cx| value.set_masked(secret, window, cx));
                        this.touched(window, cx);
                    })),
            )
            .child(
                Button::new(("mcp-var-drop", at))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::X))
                    .tooltip(tr("移除"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(at) = find(this, gone) else { return };
                        this.vars.remove(at);
                        this.touched(window, cx);
                    })),
            );
        v_flex().w_full().gap(px(3.)).child(line).children(hint)
    }
}

impl Render for FormDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let cmd = self.first.cmd;
        let wide = match fr_core::i18n::lang() {
            fr_core::i18n::Lang::Zh => LABEL,
            _ => LABEL_WIDE,
        };
        let line = |label: &'static str, body: Div| {
            h_flex()
                .w_full()
                .items_start()
                .gap(px(12.))
                .child(
                    div()
                        .flex_none()
                        .w(px(wide))
                        .pt(px(6.))
                        .line_height(px(20.))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(label),
                )
                .child(body.flex_1().min_w_0())
        };
        let where_label = match cmd {
            true => tr("命令"),
            false => tr("网址"),
        };
        let mono = fr_ui::fonts::mono();
        let small = |text: SharedString, warn: bool| {
            div()
                .whitespace_normal()
                .text_size(ui::text_px(12.5))
                .line_height(px(19.))
                .text_color(if warn { warning } else { muted })
                .child(text)
        };
        let name = v_flex().child(ui::input(&self.name, cx).aria_label(tr("名称")));
        let at = v_flex()
            .gap(px(6.))
            .child(
                div()
                    .font_family(mono)
                    .child(ui::input(&self.at, cx).aria_label(where_label)),
            )
            .when(cmd, |body| {
                body.child(small(tr("将在使用它的每台主机上运行").into(), false))
            });
        let vars: Vec<Div> = (self.vars.iter().enumerate())
            .map(|(at, row)| self.render_var(at, row, cx))
            .collect();
        let link = self.first.link.clone();
        let more = h_flex()
            .gap(px(6.))
            .child(
                Button::new("mcp-var-add")
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("添加"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let var = McpField {
                            secret: true,
                            ..McpField::default()
                        };
                        this.push(var, window, cx);
                        this.touched(window, cx);
                    })),
            )
            .when(!link.is_empty(), |row| {
                row.child(
                    Button::new("mcp-key-link")
                        .ghost()
                        .small()
                        .label(tr("获取密钥"))
                        .on_click(move |_, _, cx| cx.open_url(&link)),
                )
            });
        let notes = (self.notes.iter()).map(|note| small(note.text.clone().into(), note.warn));
        let vars = v_flex()
            .gap(px(6.))
            .child(v_flex().gap(px(6.)).font_family(mono).children(vars))
            .child(more)
            .children(notes.collect::<Vec<_>>());
        let label = match cmd {
            true => tr("环境变量"),
            false => tr("请求头"),
        };
        let client = (!cmd).then(|| self.render_client(cx));
        v_flex()
            .gap(px(14.))
            .text_size(ui::text_px(13.))
            .child(line(tr("名称"), name))
            .child(line(where_label, at))
            .child(line(label, vars))
            .children(client.map(|client| line(tr("登录客户端"), client)))
            .children(bad_line(self.bad.clone(), cx))
    }
}

impl McpPage {
    /// 改清单里的 `id`。
    pub(super) fn edit(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let board = self.board.as_ref();
        if let Some(draft) = board.and_then(|board| mcp::draft_edit(board, id)) {
            self.form_dialog(draft, false, window, cx);
        }
    }

    /// 添加、编辑一个；`home`：加好以后回清单。
    pub(super) fn form_dialog(
        &mut self,
        draft: McpDraft,
        home: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = SharedString::from(draft.title.clone());
        let action = match draft.id.is_empty() {
            true => tr("添加"),
            false => tr("保存"),
        };
        let page = cx.entity();
        // 表单建的时候读不了这一页（正在改着）：打开时再读
        let form = cx.new(|cx| FormDialog::new(page, draft, home, window, cx));
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| form.read(cx).filling(cx))
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, window, cx| {
            form.update(cx, |form, cx| form.focus_once(window, cx));
            let (enter, save) = (form.clone(), form.clone());
            let waiting = form.read(cx).waiting;
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(560.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |form, cx| form.save(window, cx));
                    false
                })
                .child(rolling("mcp-form", room, form.clone()))
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("mcp-save")
                            .primary()
                            .label(action)
                            .loading(waiting)
                            .disabled(waiting)
                            .on_click(move |_, window, cx| {
                                save.update(cx, |form, cx| form.save(window, cx))
                            }),
                    ),
                )
        });
    }

    /// 由 Kuai 接管 `only` 那一行（[`McpOwn::key`]），空着是全部。
    pub(super) fn adopt_dialog(&mut self, only: &str, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        let form = cx.new(|_| AdoptDialog {
            page,
            only: only.to_string(),
            chosen: Vec::new(),
            waiting: false,
            bad: None,
            done: None,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| form.read(cx).filling())
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, cx| {
            let (enter, send) = (form.clone(), form.clone());
            let (done, waiting) = {
                let form = form.read(cx);
                (form.done.is_some(), form.waiting)
            };
            let dialog = leave
                .on(dialog, cx)
                .w(px(560.))
                // 接管前的回车不算答应；看完结果的关掉
                .on_ok(move |_, _, cx| enter.read(cx).done.is_some())
                .child(rolling("mcp-adopt-form", room, form.clone()));
            if done {
                let close = Button::new("mcp-adopt-done")
                    .primary()
                    .label(tr("完成"))
                    .disabled(waiting)
                    .on_click(|_, window, cx| window.close_dialog(cx));
                let footer = DialogFooter::new().child(close);
                return dialog.title(tr("接管结果")).footer(footer);
            }
            let view = form.read(cx).view(cx);
            let go = Button::new("ok")
                .primary()
                .label(view.action)
                .loading(waiting)
                .disabled(waiting || view.count == 0)
                .on_click(move |_, window, cx| {
                    send.update(cx, |form, cx| form.send(None, window, cx))
                });
            dialog.title(SharedString::from(view.title)).footer(
                DialogFooter::new()
                    .child(leave.button("cancel", cx))
                    .child(go),
            )
        });
    }

    /// 确认会话里加的、改的：写出全部内容，「移除」「允许」。
    pub(super) fn allow_dialog(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.board.as_ref().and_then(|board| mcp::allow(board, id));
        self.confirm(view, window, cx);
    }

    /// 换成目录里的新版：写出新的整条命令，「更新」。
    pub(super) fn renew_dialog(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.board.as_ref().and_then(|board| mcp::renew(board, id));
        self.confirm(view, window, cx);
    }

    /// 看到的是打开时的那一版：之后又变了的，主机不认，重新来过。
    fn confirm(&mut self, view: Option<McpAllow>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = view else {
            return;
        };
        let (renew, action) = (
            !view.renew.is_empty(),
            SharedString::from(view.action.clone()),
        );
        let page = cx.entity();
        let title = SharedString::from(view.title.clone());
        let form = cx.new(|_| AllowDialog {
            page,
            view,
            waiting: false,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, cx| {
            let (remove, allow) = (form.clone(), form.clone());
            let waiting = form.read(cx).waiting;
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(520.))
                // 回车不算允许：要明确点按钮
                .on_ok(|_, _, _| false)
                .child(rolling("mcp-allow-form", room, form.clone()))
                .footer(
                    DialogFooter::new()
                        .children((!renew).then(|| {
                            Button::new("mcp-allow-remove")
                                .ghost()
                                .danger()
                                .label(tr("移除"))
                                .disabled(waiting)
                                .on_click(move |_, window, cx| {
                                    remove.update(cx, |form, cx| form.answer(false, window, cx))
                                })
                        }))
                        .child(div().flex_1())
                        .child(leave.button("cancel", cx))
                        .child(
                            Button::new("mcp-allow")
                                .primary()
                                .label(action.clone())
                                .disabled(waiting)
                                .on_click(move |_, window, cx| {
                                    allow.update(cx, |form, cx| form.answer(true, window, cx))
                                }),
                        ),
                )
        });
    }
}

// ---------- 由 Kuai 接管 ----------

/// 逐条选用哪一种内容、放在哪；有没做成的才逐条写结果。
struct AdoptDialog {
    page: Entity<McpPage>,
    /// 只接管这一行；空着是全部
    only: String,
    /// 改过的几条；没改的照默认
    chosen: Vec<McpChosen>,
    waiting: bool,
    bad: Option<SharedString>,
    done: Option<Vec<McpTook>>,
}

impl AdoptDialog {
    fn filling(&self) -> Filling {
        Filling {
            changed: self.done.is_none() && !self.chosen.is_empty(),
            saving: self.waiting,
        }
    }

    fn view(&self, cx: &App) -> McpAdopt {
        let board = self.page.read(cx).board.as_ref();
        let view = board.map(|board| mcp::adopting(board, &self.only, &self.chosen));
        view.unwrap_or_default()
    }

    /// 改一条：勾没勾、用哪一种内容、放在哪。
    fn set(&mut self, group: &McpGroup, change: impl FnOnce(&mut McpChosen)) {
        let mut one = McpChosen {
            key: group.key.clone(),
            on: group.on,
            pick: group.pick,
            stay: group.stay,
        };
        change(&mut one);
        self.chosen.retain(|one| one.key != group.key);
        self.chosen.push(one);
    }

    /// 交给主机，回来的逐条写成字；`again` 是单独重试第几条。
    fn send(&mut self, again: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page.read(cx);
        let ask = match (again, &self.done, &page.board) {
            (Some(at), Some(done), _) if at < done.len() => mcp::retry(&done[at].pick),
            (None, None, Some(board)) => mcp::adopt_items(board, &self.only, &self.chosen),
            _ => return,
        };
        if self.waiting || ask.items.is_empty() {
            return;
        }
        let ask = page.call::<Adopted>(method::ADOPT, json!(ask), cx);
        self.waiting = true;
        self.bad = None;
        cx.notify();
        leave::wait(ask, window, cx, move |this, got, window, cx| {
            this.waiting = false;
            cx.notify();
            let got = match got {
                Ok(got) => got,
                Err(why) => return this.bad = Some(why.into()),
            };
            let mut list = mcp::took(&got);
            (this.page).update(cx, |page, cx| page.saved(got.board, "", window, cx));
            match (again, &mut this.done) {
                (Some(at), Some(done)) if !list.is_empty() => done[at] = list.swap_remove(0),
                (Some(_), _) => {}
                // 都成了就回清单
                (None, _) if list.iter().all(|one| !one.bad) => window.close_dialog(cx),
                (None, done) => *done = Some(list),
            }
        });
    }

    fn render_done(&self, done: &[McpTook], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, act, danger, line) = (
            theme.muted_foreground,
            theme.link,
            theme.danger,
            theme.border,
        );
        let rows = done.iter().enumerate().map(|(at, one)| {
            let (icon, color) = match one.bad {
                true => (IconName::CircleX, danger),
                false => (IconName::Check, act),
            };
            let small = |text: &str, color: Hsla| {
                (!text.is_empty()).then(|| {
                    div()
                        .whitespace_normal()
                        .text_size(ui::text_px(12.5))
                        .line_height(px(19.))
                        .text_color(color)
                        .child(text.to_string())
                })
            };
            let retry = one.bad.then(|| {
                prefs::button(("mcp-retry", at), tr("重试"))
                    .flex_none()
                    .disabled(self.waiting)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.send(Some(at), window, cx)),
                    )
            });
            h_flex()
                .id(("mcp-took", at))
                .test_support()
                .aria_label(one.text.clone())
                .items_start()
                .gap(px(11.))
                .px(px(14.))
                .py(px(10.))
                .when(at > 0, |row| row.border_t_1().border_color(line))
                .child(
                    Icon::new(icon)
                        .size(px(15.))
                        .flex_none()
                        .mt(px(3.))
                        .text_color(color),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(div().min_w_0().truncate().child(one.name.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(ui::text_px(12.))
                                        .text_color(muted)
                                        .child(one.program.clone()),
                                ),
                        )
                        .children(small(&one.text, if one.bad { danger } else { muted }))
                        .children(small(&one.backup, muted)),
                )
                .children(retry)
        });
        let rows: Vec<_> = rows.collect();
        v_flex().rounded(px(12.)).card_face(cx).children(rows)
    }

    /// 全部接管时的一条：勾没勾，右边选放在哪。
    fn render_head(&self, at: usize, group: &McpGroup, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let own = group.clone();
        let live = !self.waiting;
        let tick = h_flex()
            .id(("mcp-group", at))
            .test_support()
            .aria_label(group.name.clone())
            .aria_selected(group.on)
            .flex_1()
            .min_w_0()
            .min_h(px(28.))
            .gap(px(8.))
            .when(live, |tick| {
                tick.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set(&own, |one| one.on = !one.on);
                        cx.notify();
                    }))
            })
            .child(ui::check_box(
                ("mcp-group-tick", at),
                Some(group.on),
                live,
                cx,
            ))
            .child(div().min_w_0().truncate().child(group.name.clone()))
            .child(
                ui::clipped(("mcp-group-note", at), group.note.clone())
                    .min_w_0()
                    .flex_shrink(2.)
                    .text_size(ui::text_px(12.5))
                    .text_color(muted),
            );
        let now = group.ways.iter().find(|way| way.stay == group.stay);
        let now = now.map_or(String::new(), |way| way.title.clone());
        let (form, own) = (cx.entity().downgrade(), group.clone());
        let way = prefs::button(("mcp-group-way", at), now)
            .flex_none()
            .dropdown_caret(true)
            .disabled(!live || !group.on)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let items = own.ways.iter().enumerate().map(|(at, way)| {
                    let (form, own, stay) = (form.clone(), own.clone(), way.stay);
                    let (title, note) = (way.title.clone(), way.note.clone());
                    let item = PopupMenuItem::element(move |_, cx| {
                        let note = div()
                            .whitespace_normal()
                            .text_size(ui::text_px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(note.clone());
                        v_flex()
                            .id(("mcp-way", at))
                            .test_support()
                            .w(px(280.))
                            .py(px(4.))
                            .child(title.clone())
                            .child(note)
                    });
                    item.checked(own.stay == stay).on_click(move |_, _, cx| {
                        form.update(cx, |form, cx| {
                            form.set(&own, |one| one.stay = stay);
                            cx.notify();
                        })
                        .ok();
                    })
                });
                items.fold(menu.min_w(px(300.)), |menu, item| menu.item(item))
            });
        h_flex().gap(px(10.)).child(tick).child(way)
    }

    fn render_group(&self, at: usize, group: &McpGroup, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let alone = !self.only.is_empty();
        let small = |text: &str| {
            div()
                .whitespace_normal()
                .text_size(ui::text_px(12.5))
                .line_height(px(19.))
                .text_color(look.muted)
                .child(text.to_string())
        };
        // 全部接管时让到勾选框右边
        let inset = if alone { 0. } else { 24. };
        let head = match alone {
            true => {
                (group.choices.len() > 1).then(|| small(&group.note).mb(px(6.)).into_any_element())
            }
            false => Some(self.render_head(at, group, cx).into_any_element()),
        };
        let body = match &group.choices[..] {
            [one] => choice_body((at, 0), one, cx).ml(px(inset)),
            many => {
                let cards = many.iter().enumerate().map(|(pick, one)| {
                    let on = pick as u32 == group.pick;
                    let own = group.clone();
                    let icon = fr_ui::logo::logo(one.logo.clone(), None, 14.);
                    let head = h_flex()
                        .gap(px(7.))
                        .mb(px(5.))
                        .child(icon)
                        .child(div().min_w_0().truncate().child(one.by.clone()));
                    let hover = cx.theme().list_hover;
                    v_flex()
                        .id(SharedString::from(format!("mcp-choice-{at}-{pick}")))
                        .test_support()
                        .aria_label(one.by.clone())
                        .aria_selected(on)
                        .min_w_0()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .map(|card| match on {
                            true => card.picked_face(cx),
                            false => card.bg(hover),
                        })
                        .map(|card| match group.on {
                            false => card.opacity(0.5),
                            true => card.cursor_pointer().on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.set(&own, |one| one.pick = pick as u32);
                                    cx.notify();
                                },
                            )),
                        })
                        .child(head)
                        .child(choice_body((at, pick), one, cx))
                });
                let cards: Vec<_> = cards.collect();
                div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(8.))
                    .mt(px(4.))
                    .ml(px(inset))
                    .children(cards)
            }
        };
        let places = alone.then(|| {
            let list = group.ways.iter().cloned();
            let list = list.map(|way| (way.stay, way.title, way.note));
            let own = group.clone();
            let pick = move |this: &mut Self, stay| this.set(&own, |one| one.stay = stay);
            ways("mcp-place", list, &group.stay, pick, cx).mt(px(12.))
        });
        let why = (group.on && !group.why.is_empty()).then(|| {
            div()
                .id(("mcp-why", at))
                .test_support()
                .aria_label(group.why.clone())
                .ml(px(inset))
                .mt(px(6.))
                .child(small(&group.why))
        });
        v_flex()
            .children(head)
            .child(body)
            .children(places)
            .children(why)
    }
}

/// 一种内容：命令或网址，变量的名称；悬停看在哪几个文件里。
fn choice_body((at, pick): (usize, usize), one: &McpChoice, cx: &App) -> Div {
    let look = Look::of(cx);
    let paths = SharedString::from(one.paths.clone());
    let text = |text: &str| {
        div()
            .whitespace_normal()
            .font_family(fr_ui::fonts::mono())
            .text_size(ui::text_px(12.))
            .line_height(px(18.))
            .text_color(look.muted)
            .child(text.to_string())
    };
    div().min_w_0().child(
        v_flex()
            .id(SharedString::from(format!("mcp-choice-at-{at}-{pick}")))
            .min_w_0()
            .child(text(&one.at))
            .when(!one.vars.is_empty(), |body| {
                body.child(text(&one.vars).mt(px(2.)))
            })
            .when(!paths.is_empty(), |body| {
                body.tooltip(move |window, cx| ui::tip(paths.clone(), window, cx))
            }),
    )
}

impl Render for AdoptDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let base = v_flex().gap(px(12.)).text_size(ui::text_px(13.));
        if let Some(done) = &self.done {
            return base
                .child(self.render_done(done, cx))
                .children(bad_line(self.bad.clone(), cx));
        }
        let view = self.view(cx);
        let groups: Vec<Div> = (view.groups.iter().enumerate())
            .map(|(at, group)| self.render_group(at, group, cx))
            .collect();
        let lines: Vec<_> = (view.drops.iter().chain(&view.keeps).enumerate())
            .map(|(at, line)| {
                div()
                    .id(("mcp-adopt-line", at))
                    .test_support()
                    .aria_label(line.clone())
                    .whitespace_normal()
                    .child(line.clone())
            })
            .collect();
        let hover = cx.theme().list_hover;
        base.children(groups)
            .when(!lines.is_empty(), |body| {
                body.child(
                    v_flex()
                        .gap(px(3.))
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .bg(hover)
                        .text_size(ui::text_px(12.5))
                        .line_height(px(19.))
                        .text_color(muted)
                        .children(lines),
                )
            })
            .children(bad_line(self.bad.clone(), cx))
    }
}

// ---------- 确认会话里加的 ----------

struct AllowDialog {
    page: Entity<McpPage>,
    view: McpAllow,
    waiting: bool,
}

impl AllowDialog {
    fn answer(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        self.waiting = true;
        cx.notify();
        let id = self.view.id.clone();
        let more = !self.view.renew.is_empty() && !self.view.vars.is_empty();
        let (method, ask) = match allow {
            true => mcp::allowed(&self.view),
            false => (method::REMOVE, json!({ "id": id })),
        };
        self.page.update(cx, |page, cx| {
            page.change(method, ask, window, cx, move |page, done, window, cx| {
                window.close_dialog(cx);
                match done && allow {
                    // 新版多出来的变量接着填
                    true if more => page.edit(&id, window, cx),
                    true => page.check(vec![id], window, cx),
                    false => {}
                }
            })
        });
    }
}

impl Render for AllowDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let view = &self.view;
        let sheet = ui::tones(cx).sheet;
        let what = v_flex()
            .gap(px(4.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(12.))
            .bg(sheet)
            .child(
                div()
                    .text_size(ui::text_px(12.5))
                    .text_color(look.muted)
                    .child(view.lead.clone()),
            )
            .child(
                code_text("mcp-allow-at", &view.at, look.fg)
                    .test_support()
                    .max_w_full()
                    .text_size(ui::text_px(12.)),
            )
            .children(var_lines(&view.vars, look));
        let facts = [
            (tr("使用范围"), &view.range),
            (tr("不使用的程序"), &view.off),
        ];
        let facts = facts
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| {
                h_flex()
                    .items_start()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex_none()
                            .w(px(96.))
                            .text_color(look.muted)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(value.clone()),
                    )
            });
        v_flex()
            .gap(px(12.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .whitespace_normal()
                    .text_color(look.muted)
                    .child(view.from.clone()),
            )
            .child(what)
            .child(v_flex().gap(px(4.)).children(facts.collect::<Vec<_>>()))
    }
}
