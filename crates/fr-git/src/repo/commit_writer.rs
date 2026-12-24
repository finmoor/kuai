//! 提交框里自动写说明（同网页 `CommitWriter.tsx`）：按钮、选程序和模型的弹层、说明框下面那一行。写什么字、什么时候能
//! 点由 [`fr_front::message`] 算；用哪家程序存在主机上，各端共用。

use std::collections::HashMap;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::agent::{Caps, CapsAsk};
use fr_core::i18n::{Lang, lang, tr};
use fr_core::oneshot::{Choice, MessageAsk, Setting};
use fr_core::program::Program;
use fr_core::protocol::ApiError;
use fr_core::state::InProgress;
use fr_core::tf;
use fr_front::message::{
    WriterModel, WriterProgram, Writing, WritingAct, WritingLine, WritingLook, look, models,
    programs,
};
use fr_ui::ui::{SEARCH_FROM, model_hit};
use fr_ui::{fonts, hooks, pick, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Enter, InputState};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;

/// 弹层右边：选着的那家有哪些模型。
enum Models {
    Loading,
    Failed(String),
    Ready(Box<Caps>),
}

pub(super) struct Writer {
    /// 主机上用哪家。外层 None 是还没读到，里层 None 是主机不支持
    setting: Option<Option<Setting>>,
    /// 从哪条连接读的；0 是还没读、要重读
    from: usize,
    read: Option<Task<()>>,
    writing: Writing,
    /// 正在写；丢掉就是取消
    task: Option<Task<()>>,
    /// 弹层打开以后各家选过的模型：换过来换过去不丢
    picked: HashMap<String, String>,
    models: Models,
    models_task: Option<Task<()>>,
    query: Entity<InputState>,
}

impl Writer {
    pub(super) fn new(window: &mut Window, cx: &mut Context<RepoView>) -> Self {
        Self {
            setting: None,
            from: 0,
            read: None,
            writing: Writing::Idle,
            task: None,
            picked: HashMap::new(),
            models: Models::Loading,
            models_task: None,
            query: cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索模型"))),
        }
    }

    /// 正在写：说明不能改，也不能提交。
    pub(super) fn busy(&self) -> bool {
        self.writing == Writing::Busy
    }

    /// 再显示提交框时重读：别的端可能换了程序。
    pub(super) fn stale(&mut self) {
        self.from = 0;
    }

    /// 提交成了：下面那一行不留；正在写的说的是提交过的改动，也不要了。
    pub(super) fn stop(&mut self) {
        self.task = None;
        self.writing = Writing::Idle;
    }

    /// 下面那一行不留；正在写的不管。
    pub(super) fn clear(&mut self) {
        if !self.busy() {
            self.writing = Writing::Idle;
        }
    }

    pub(super) fn retranslate(&self, window: &mut Window, cx: &mut Context<RepoView>) {
        self.query.update(cx, |state, cx| {
            state.set_placeholder(tr("搜索模型"), window, cx)
        });
    }

    fn programs(&self) -> Vec<WriterProgram> {
        let setting = self.setting.as_ref().and_then(Option::as_ref);
        setting.map(programs).unwrap_or_default()
    }

    fn used(&self) -> Option<WriterProgram> {
        self.programs().into_iter().find(|one| one.on)
    }

    /// 弹层右边的各行；还没读到的是空的。
    fn rows(&self, used: &WriterProgram) -> Vec<WriterModel> {
        match &self.models {
            Models::Ready(caps) => models(caps, &used.model),
            _ => Vec::new(),
        }
    }

    /// 模型多到要搜索框。
    fn searches(&self) -> bool {
        (self.used()).is_some_and(|used| self.rows(&used).len() > SEARCH_FROM)
    }
}

impl RepoView {
    fn writer_conn(&self, cx: &App) -> Option<Arc<Connection>> {
        let key = fr_ui::machines::machine_of(&self.entry);
        self.app.read(cx).live_conn(key)
    }

    /// 按钮和下面那一行怎么画；`ready` 是有要提交的改动。合并进行中的不画按钮。
    pub(super) fn writing_look(&self, ready: bool, cx: &App) -> WritingLook {
        let text = self.draft(cx);
        let (setting, writing) = (&self.writer.setting, &self.writer.writing);
        let mut now = match setting {
            Some(None) => WritingLook::default(),
            Some(Some(setting)) => look(Some(setting), writing, &text, ready),
            None => look(None, writing, &text, ready),
        };
        now.shown &= self.in_progress != Some(InProgress::Merge);
        now.usable &= self.op.is_none();
        now
    }

    /// 画提交框时：这条连接上还没读过用哪家的，读一次。
    pub(super) fn sync_writer(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.writer_conn(cx) else {
            return;
        };
        let from = Arc::as_ptr(&conn) as usize;
        if self.writer.from == from {
            return;
        }
        self.writer.from = from;
        let read = conn.oneshot();
        self.writer.read = Some(cx.spawn(async move |this, cx| {
            let got = read.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(setting) => this.writer.setting = Some(Some(setting)),
                    // 主机不支持；断开了的不算，连上再读
                    Err(err) if ApiError::code_of(&err).is_some() => {
                        this.writer.setting = Some(None)
                    }
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// 照要提交的改动写说明，写好了换掉说明框里的。
    fn write_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let idle = !self.writer.busy() && self.op.is_none();
        let Some(conn) = self.writer_conn(cx).filter(|_| idle) else {
            return;
        };
        let was = self.draft(cx);
        let ask = MessageAsk {
            repo: self.entry.path.clone(),
            amend: self.changes.amending(),
            using: None,
        };
        let made = conn.repo_message(&ask);
        self.writer.writing = Writing::Busy;
        self.writer.task = Some(cx.spawn_in(window, async move |this, cx| {
            let got = made.await;
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(made) => {
                        let text = made.text.clone();
                        this.writer.writing = Writing::done(made, &was);
                        this.set_draft(text, window, cx);
                    }
                    Err(err) => this.writer.writing = Writing::failed(&ApiError::from_anyhow(&err)),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 说明框下面那一行后面的链接。
    fn writing_act(&mut self, act: WritingAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            WritingAct::None => {}
            WritingAct::Cancel => {
                self.writer.task = None;
                self.writer.writing = Writing::Idle;
            }
            WritingAct::Retry => self.write_message(window, cx),
            WritingAct::Undo => {
                if let Some(was) = self.writer.writing.undone().map(str::to_string) {
                    self.set_draft(was, window, cx);
                }
                self.writer.writing = Writing::Idle;
            }
            WritingAct::Programs => {
                self.writer.clear();
                cx.defer(|cx| hooks::host_page(hooks::HostPage::Programs, cx));
            }
        }
        cx.notify();
    }

    /// 换一家程序、换个模型，存在主机上。
    fn set_writer(
        &mut self,
        program: String,
        model: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.writer_conn(cx) else {
            let note = fr_ui::failure::from_text(tr("主机未连接"));
            return window.push_notification(note, cx);
        };
        (self.writer.picked).insert(program.clone(), model.clone());
        let before = self.writer.used().map(|used| used.id);
        let set = conn.oneshot_set(&Choice { program, model });
        self.writer.read = Some(cx.spawn_in(window, async move |this, cx| {
            let got = set.await;
            this.update_in(cx, |this, window, cx| match got {
                Ok(setting) => {
                    this.writer.setting = Some(Some(setting));
                    if this.writer.used().map(|used| used.id) != before {
                        this.load_models(false, window, cx);
                    }
                    cx.notify();
                }
                Err(err) => {
                    let note = fr_ui::failure::from_text(&format!("{err:#}"));
                    window.push_notification(note, cx);
                }
            })
            .ok();
        }));
    }

    /// 弹层打开了：从现在用的那家开始。
    fn open_writer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let used = self.writer.used();
        self.writer.picked = used.into_iter().map(|one| (one.id, one.model)).collect();
        self.load_models(false, window, cx);
    }

    /// 读选着的那家有哪些模型；`again` 是不用主机上存着的。
    fn load_models(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.writer.models = Models::Loading;
        self.writer.models_task = None;
        let query = self.writer.query.clone();
        query.update(cx, |state, cx| state.set_value("", window, cx));
        cx.notify();
        let Some(used) = self.writer.used() else {
            return;
        };
        let (Some(conn), Some(agent)) = (self.writer_conn(cx), Program::by_id(&used.id)) else {
            self.writer.models = Models::Failed(tr("主机未连接").into());
            return;
        };
        let read = conn.agent_caps(&CapsAsk {
            agent,
            command: used.command,
            refresh: again,
        });
        self.writer.models_task = Some(cx.spawn_in(window, async move |this, cx| {
            let got = read.await;
            this.update_in(cx, |this, window, cx| {
                this.writer.models = match got {
                    Ok(caps) => Models::Ready(Box::new(caps)),
                    Err(err) => Models::Failed(format!("{err:#}")),
                };
                // 有搜索框的：直接能打字
                if this.writer.searches() {
                    query.update(cx, |state, cx| state.focus(window, cx));
                }
                cx.notify();
            })
            .ok();
        }));
    }

    // ---- 画 ----

    /// 「最近使用」后面的一组：写说明的按钮、选程序和模型的小箭头。`tight`：这一行挤。
    pub(super) fn render_writer(
        &self,
        look: &WritingLook,
        tight: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !look.shown {
            return None;
        }
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let write = Button::new("commit-write")
            .ghost()
            .w(px(if tight { 24. } else { 28. }))
            .h(px(28.))
            .p_0()
            .rounded(px(7.))
            .disabled(!look.usable)
            .tooltip(look.tip.clone())
            .child(match look.busy {
                true => Spinner::new()
                    .with_size(px(14.))
                    .color(muted)
                    .into_any_element(),
                false => Icon::new(IconName::Sparkles)
                    .size(px(14.))
                    .text_color(muted)
                    .into_any_element(),
            })
            .on_click(cx.listener(|this, _, window, cx| this.write_message(window, cx)));
        let view = cx.entity().downgrade();
        let (opened, search) = (view.clone(), self.writer.searches());
        let query = self.writer.query.clone();
        let caret = Caret {
            width: if tight { 14. } else { 16. },
            off: look.busy || !matches!(self.writer.setting, Some(Some(_))),
            open: false,
        };
        let picker = Popover::new("commit-writer-pick")
            .anchor(Anchor::BottomLeft)
            .p_0()
            .when(search, |popover| {
                popover.track_focus(&query.focus_handle(cx))
            })
            .on_open_change(move |open, window, cx| {
                if *open {
                    opened
                        .update(cx, |this, cx| this.open_writer(window, cx))
                        .ok();
                }
            })
            .trigger(caret)
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                writer_pick(&view, &popover, cx)
            });
        Some(
            h_flex()
                .flex_none()
                .rounded(px(7.))
                .when(!look.busy, |group| group.hover(|s| s.bg(hover)))
                .child(write)
                .child(picker)
                .into_any_element(),
        )
    }

    /// 说明框下面那一行：写到哪了、没写成的原因，后面跟着能做的。
    pub(super) fn render_writing(&self, line: &WritingLine, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, danger, link) = (theme.muted_foreground, theme.danger, theme.link);
        let act = line.act;
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(8.))
            .child(
                ui::clipped("commit-writing", line.text.clone())
                    .flex_shrink(1.)
                    .text_color(if line.bad { danger } else { muted })
                    .aria_label(line.text.clone())
                    .test_support(),
            )
            .when(!line.button.is_empty(), |row| {
                row.child(
                    div()
                        .id("commit-writing-act")
                        .test_support()
                        .flex_none()
                        .cursor_pointer()
                        .whitespace_nowrap()
                        .text_color(link)
                        .hover(|s| s.underline())
                        .child(line.button.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.writing_act(act, window, cx)
                        })),
                )
            })
    }
}

/// 点开弹层的小箭头。
#[derive(IntoElement)]
struct Caret {
    width: f32,
    off: bool,
    open: bool,
}

impl Selectable for Caret {
    fn selected(mut self, selected: bool) -> Self {
        self.open = selected;
        self
    }

    fn is_selected(&self) -> bool {
        self.open
    }
}

impl RenderOnce for Caret {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (fg, muted) = (cx.theme().foreground, cx.theme().muted_foreground);
        let off = self.off;
        h_flex()
            .id("commit-writer")
            .aria_label(tr("选择程序和模型"))
            .w(px(self.width))
            .h(px(28.))
            .justify_center()
            .text_color(if self.open { fg } else { muted })
            .child(Icon::new(IconName::ChevronDown).size(px(11.)))
            // 开着时不提示：会压在弹层上
            .when(!self.open, |caret| {
                caret.tooltip(|window, cx| ui::tip(tr("选择程序和模型"), window, cx))
            })
            .map(|caret| match off {
                // 弹层照点击开：灰着的截住
                true => caret
                    .opacity(0.45)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                false => caret.cursor_pointer().hover(|s| s.text_color(fg)),
            })
            .test_support()
    }
}

/// 左边程序、右边它的模型。点程序就换成它，点了模型关上。
fn writer_pick(
    view: &WeakEntity<RepoView>,
    popover: &WeakEntity<PopoverState>,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let english = lang() == Lang::En;
    let (width, left) = if english { (480., 200.) } else { (452., 172.) };
    let writer = &entity.read(cx).writer;
    let (all, used) = (writer.programs(), writer.used());
    let (border, link) = (cx.theme().border, cx.theme().link);
    let programs = all.into_iter().enumerate().map(|(ix, one)| {
        let color = presets::color(&one.logo, None, cx);
        let (view, id) = (view.clone(), one.id.clone());
        pick::row(("commit-writer-program", ix), one.installed, one.on, cx)
            .aria_label(one.name.clone())
            .test_support()
            .child(
                presets::icon(&one.logo)
                    .size(px(13.))
                    .flex_none()
                    .text_color(color),
            )
            .child(div().min_w_0().truncate().child(one.name))
            .when(!one.installed, |row| {
                row.child(pick::sub(tr("未安装"), cx).flex_none())
            })
            .when(one.on, |row| row.child(pick::check(cx)))
            .when(one.installed && !one.on, |row| {
                row.on_click(move |_, window, cx| {
                    let id = id.clone();
                    view.update(cx, |this, cx| {
                        let model = this.writer.picked.get(&id).cloned();
                        this.set_writer(id, model.unwrap_or_default(), window, cx)
                    })
                    .ok();
                })
            })
    });
    let programs = v_flex()
        .id("commit-writer-programs")
        .p(px(6.))
        .children(programs.collect::<Vec<_>>());
    // 选了模型：存到主机上，关上弹层
    let choose = {
        let (view, popover) = (view.clone(), popover.clone());
        let program = used.as_ref().map(|used| used.id.clone());
        move |model: String, window: &mut Window, cx: &mut App| {
            let Some(program) = program.clone() else {
                return;
            };
            view.update(cx, |this, cx| this.set_writer(program, model, window, cx))
                .ok();
            popover
                .update(cx, |popover, cx| popover.dismiss(window, cx))
                .ok();
        }
    };
    let rows = (used.as_ref()).map_or(Vec::new(), |used| writer.rows(used));
    let search = rows.len() > SEARCH_FROM;
    let query = match search {
        true => writer.query.read(cx).value().trim().to_string(),
        false => String::new(),
    };
    let shown: Vec<(usize, &WriterModel)> = (rows.iter().enumerate())
        .filter(|(_, one)| model_hit(&query, &one.id, &one.name, &one.detail))
        .collect();
    let list = v_flex()
        .id("commit-writer-models")
        .p(px(6.))
        .max_h(px(330.))
        .overflow_y_scroll();
    let list = match (&used, &writer.models) {
        (None, _) => list.child(pick::empty(tr("没有可用的程序"), cx)),
        (_, Models::Loading) => list.child(pick::empty(tr("正在读取模型列表…"), cx)),
        (_, Models::Failed(why)) => {
            let view = view.clone();
            let text = tf!("模型列表读取失败：{err}", err = why.as_str());
            list.child(pick::empty(text, cx).whitespace_normal()).child(
                div()
                    .id("commit-writer-again")
                    .px(px(10.))
                    .cursor_pointer()
                    .text_size(fonts::chat_px(13.))
                    .text_color(link)
                    .child(tr("重试"))
                    .on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.load_models(true, window, cx))
                            .ok();
                    }),
            )
        }
        (Some(_), _) if shown.is_empty() => list.child(pick::empty(tr("没有匹配的模型"), cx)),
        (Some(used), _) => list.children(shown.iter().map(|(ix, one)| {
            let on = one.id == used.model;
            let (choose, id, detail) = (choose.clone(), one.id.clone(), one.detail.clone());
            pick::row(("commit-writer-model", *ix), true, on, cx)
                .aria_label(one.name.clone())
                .test_support()
                .child(div().flex_none().child(one.name.clone()))
                .when(!detail.is_empty(), |row| {
                    row.child(pick::sub(detail.clone(), cx))
                        .tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
                })
                .when(on, |row| row.child(pick::check(cx)))
                .on_click(move |_, window, cx| choose(id.clone(), window, cx))
        })),
    };
    // 搜索框里按 Enter：选第一个（输入框先处理按键动作，在捕获阶段截下）
    let first = shown.first().map(|(_, one)| one.id.clone());
    let box_ = search.then(|| pick::search_box(&writer.query, cx));
    h_flex()
        .w(px(width))
        .items_stretch()
        .capture_action(move |_: &Enter, window, cx| {
            if let Some(id) = &first {
                cx.stop_propagation();
                choose(id.clone(), window, cx);
            }
        })
        .child(
            v_flex()
                .flex_none()
                .w(px(left))
                .child(pick::column_head(tr("程序"), None, cx))
                .child(programs),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .border_l_1()
                .border_color(border)
                .child(pick::column_head(tr("模型"), None, cx))
                .children(box_)
                .child(list),
        )
        .into_any_element()
}
