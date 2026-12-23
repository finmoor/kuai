//! 模型一栏：输入框、直接点的几个、全部模型的列表（从主机上读，见 `task_state::Models`）。

use fr_core::i18n::tr;
use fr_core::program::{Models as ModelSource, Program};
use fr_core::task;
use fr_core::tasks::{ModelInfo, ModelList};
use fr_core::tf;
use fr_ui::ui::{self, SEARCH_FROM};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Models, TaskEditor, claude_aliases, text};

/// 各程序常用的几个模型（程序表的 `common`），点了填进去（也可以自己输入）。主机没连着时只有这几个；
/// 连着的列主机上读到的，这几个在列表里有的排在前面。
fn models(program: Option<Program>) -> &'static [&'static str] {
    program.map_or(&[], Program::common_models)
}

/// 模型列表对齐用的点：放在模型输入框的左下角，列表从这里往下展开、和输入框一样宽。开、关由输入框右边
/// 的箭头和「全部 N 个」管，这个点本身点不到。
#[derive(IntoElement)]
struct ListAnchor;

impl Selectable for ListAnchor {
    fn selected(self, _: bool) -> Self {
        self
    }

    fn is_selected(&self) -> bool {
        false
    }
}

impl RenderOnce for ListAnchor {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div().size_0()
    }
}

/// 模型能从哪儿列（[`TaskEditor::list_state`]）。
enum ListState<'a> {
    /// Claude Code：内置的别名
    Aliases,
    /// 认不出程序、主机没连着：只有几个常用的
    Common,
    Loading,
    Failed(&'a str),
    Ready(&'a ModelList),
}

impl TaskEditor {
    /// 模型能从哪儿列。
    fn list_state<'a>(&self, cx: &'a App) -> ListState<'a> {
        let Some(program) = self.program() else {
            return ListState::Common;
        };
        if !program.lists_models() {
            return ListState::Aliases;
        }
        let machine = self.machine.as_str();
        if !self.host_live(cx) {
            return ListState::Common;
        }
        match self
            .app
            .read(cx)
            .task_models(machine, program, &self.preset.command)
        {
            None | Some(Models::Loading) => ListState::Loading,
            Some(Models::Failed(err)) => ListState::Failed(err),
            Some(Models::Ready(list) | Models::Refreshing(list)) => ListState::Ready(list),
        }
    }

    /// 点了「重新读取」、还在读（列表照旧显示上次读到的）。
    fn refreshing(&self, cx: &App) -> bool {
        let (machine, Some(program)) = (self.machine.as_str(), self.program()) else {
            return false;
        };
        matches!(
            self.app
                .read(cx)
                .task_models(machine, program, &self.preset.command),
            Some(Models::Refreshing(_))
        )
    }

    /// 列表里的模型，按搜索框里的筛过，分好组：（组名, 模型）。
    fn model_groups(&self, cx: &App) -> Vec<(String, Vec<ModelInfo>)> {
        let query = self.model_query.read(cx).value().to_string();
        let hit = |model: &ModelInfo| fr_ui::ui::model_hit(&query, &model.id, &model.name, "");
        let mut groups: Vec<(String, Vec<ModelInfo>)> = Vec::new();
        let mut add = |group: String, model: ModelInfo| match groups.last_mut() {
            Some((name, models)) if *name == group => models.push(model),
            _ => groups.push((group, vec![model])),
        };
        match self.list_state(cx) {
            ListState::Aliases => {
                for (id, name, group) in claude_aliases() {
                    let model = ModelInfo {
                        id: id.to_string(),
                        name: name.to_string(),
                    };
                    if hit(&model) {
                        add(group.to_string(), model);
                    }
                }
            }
            ListState::Ready(list) => {
                // OpenCode 的按提供方分组（`openai/…`），别的不分
                let by_provider = self.by_provider();
                for model in list.models.iter().filter(|model| hit(model)) {
                    let group = match by_provider {
                        true => model.id.split('/').next().unwrap_or_default().to_string(),
                        false => String::new(),
                    };
                    add(group, model.clone());
                }
            }
            _ => {}
        }
        groups
    }

    /// 筛过的模型，从上到下（搜索框里回车选第一个）。
    pub(super) fn listed_models(&self, cx: &App) -> Vec<ModelInfo> {
        self.model_groups(cx)
            .into_iter()
            .flat_map(|(_, models)| models)
            .collect()
    }

    /// 列表一共几个（不筛）。
    fn models_total(&self, cx: &App) -> usize {
        match self.list_state(cx) {
            ListState::Aliases => claude_aliases().len(),
            ListState::Ready(list) => list.models.len(),
            _ => 0,
        }
    }

    /// 模型下面直接点的几个：这台主机上别的任务用这个程序时填过的，加上常用的（主机上有的），
    /// Codex、Antigravity CLI 不够三个时补上列表里排在前面的（OpenCode 的列表按名字排，不补）。
    fn model_chips(&self, cx: &App) -> Vec<String> {
        let program = self.program();
        let mut chips: Vec<String> = Vec::new();
        let push = |chips: &mut Vec<String>, id: &str| {
            if !id.is_empty() && !chips.iter().any(|c| c == id) && chips.len() < 4 {
                chips.push(id.to_string());
            }
        };
        match self.list_state(cx) {
            ListState::Aliases | ListState::Common => {
                for id in models(program) {
                    push(&mut chips, id);
                }
            }
            ListState::Ready(list) => {
                let listed = |id: &str| list.models.iter().any(|model| model.id == id);
                let used: Vec<String> = self
                    .book(cx)
                    .map(|book| {
                        book.file
                            .tasks
                            .iter()
                            .filter(|task| task.program() == program && !task.custom)
                            .map(|task| task.model.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                for id in used
                    .iter()
                    .map(String::as_str)
                    .chain(models(program).iter().copied())
                {
                    if listed(id) && chips.len() < 3 {
                        push(&mut chips, id);
                    }
                }
                if !self.by_provider() {
                    for model in &list.models {
                        if chips.len() >= 3 {
                            break;
                        }
                        push(&mut chips, &model.id);
                    }
                }
            }
            _ => {}
        }
        chips
    }

    /// 选了列表里的一个：填进模型，关上列表。
    pub(super) fn pick_model(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.model
            .update(cx, |state, cx| state.set_value(id, window, cx));
        self.set_models_open(false, window, cx);
    }

    /// 开、关模型的列表：开的时候有搜索框的焦点放进去，关的时候清掉搜索。
    fn set_models_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.models_open = open;
        match open {
            true if self.models_total(cx) > SEARCH_FROM => self
                .model_query
                .update(cx, |state, cx| state.focus(window, cx)),
            true => {}
            false => self
                .model_query
                .update(cx, |state, cx| state.set_value("", window, cx)),
        }
        cx.notify();
    }

    pub(super) fn render_model(&self, cx: &mut Context<Self>) -> AnyElement {
        let program = self.program();
        let muted = cx.theme().muted_foreground;
        let current = self.model_text(cx);
        let mut chips: Vec<AnyElement> = vec![
            Self::chip(
                "task-model-default",
                tr("默认").into(),
                current.is_empty(),
                false,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.model
                    .update(cx, |state, cx| state.set_value("", window, cx));
                cx.notify();
            }))
            .into_any_element(),
        ];
        // 读主机上的模型列表时：读着、读不到的写一句，读到了的列常用的几个和「全部 N 个」
        let host = self.app.read(cx).machine_name(&self.machine).to_string();
        let status: Option<AnyElement> = match self.list_state(cx) {
            ListState::Loading => Some(
                h_flex()
                    .gap(px(5.))
                    .text_xs()
                    .text_color(muted)
                    .child(
                        Spinner::new()
                            .icon(Icon::new(IconName::LoaderCircle))
                            .with_size(px(12.)),
                    )
                    .child(text::fit_host(
                        tf!("正在读取 {host} 上的模型…", host = host.as_str()),
                        &host,
                    ))
                    .into_any_element(),
            ),
            ListState::Failed(_) => Some(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("模型列表读取失败，请手动输入。"))
                    .into_any_element(),
            ),
            _ => None,
        };
        for (ix, value) in self.model_chips(cx).into_iter().enumerate() {
            let on = current == value;
            chips.push(
                Self::chip(("task-model", ix), value.clone(), on, true, cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let value = value.clone();
                        this.model
                            .update(cx, |state, cx| state.set_value(value, window, cx));
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        let total = self.models_total(cx);
        let open = self.models_open;
        if total > 0 {
            chips.push(
                Self::chip(
                    "task-model-all",
                    tf!("全部 {n}", n = total),
                    false,
                    false,
                    cx,
                )
                .border_dashed()
                .on_mouse_down(MouseButton::Left, Self::toggle_models(open, cx))
                .into_any_element(),
            );
        }
        chips.extend(status);
        let note: Option<SharedString> = match program {
            // 命令是自定义的：灰着，说明写在思考深度下面
            _ if self.custom => None,
            None => Some(tr("无法识别预设程序。请在预设命令中指定模型和思考深度。").into()),
            Some(program) if !program.term_model() && !current.is_empty() => Some(
                tf!(
                    "指定模型时使用 {command}，完成即退出，输出保留在终端。",
                    command = format!("{} run", program.bin())
                )
                .into(),
            ),
            _ => None,
        };
        // 填错了的模型名边填边说（保存时 `model::check` 也拦）
        let problem = task::model_problem(&current).filter(|_| program.is_some() && !self.custom);
        let danger = cx.theme().danger;
        let listed = total > 0 && !self.custom;
        let width = self.model_width.clone();
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("模型"), cx))
            // 自定义时只把输入框淡下去（里面可能还留着模型名），标签和思考深度那一栏一样不变。
            // 有列表可看的，输入框右边是打开列表的小箭头，列表从输入框左下角展开、和它一样宽
            .child(
                div()
                    .relative()
                    .when(self.custom, |d| d.opacity(0.5))
                    .child(
                        Input::new(&self.model)
                            .small()
                            .disabled(program.is_none() || self.custom)
                            .when(listed, |input| {
                                input.suffix(
                                    div()
                                        .id("task-models-toggle")
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            Self::toggle_models(open, cx),
                                        )
                                        .child(
                                            Button::new("task-models-arrow")
                                                .ghost()
                                                .xsmall()
                                                .icon(ui::icon(IconName::ChevronDown))
                                                .tooltip(tr("全部模型")),
                                        ),
                                )
                            }),
                    )
                    .child(
                        canvas(
                            move |bounds, window, _| {
                                let was = width.replace(bounds.size.width);
                                // 列表开着时宽变了（拉窗口）：下一帧按新的宽画列表
                                if open
                                    && (f32::from(was) - f32::from(bounds.size.width)).abs() >= 1.
                                {
                                    window.request_animation_frame();
                                }
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .when(listed, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .bottom_0()
                                .child(self.models_popover(cx)),
                        )
                    }),
            )
            .when(program.is_some() && !self.custom, |col| {
                col.child(h_flex().flex_wrap().gap(px(6.)).children(chips))
            })
            .children(problem.map(|problem| {
                div()
                    .text_xs()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .children(note.map(|note| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(note)
            }))
            .into_any_element()
    }

    /// 输入框右边的箭头、「全部 N 个」按下时开、关列表。`open` 是画的时候列表开没开：列表开着时按下，
    /// 列表先当作点在外面关上，这里再按画的时候的样子切换，还是关上（和 Popover 自己的触发一样）。
    fn toggle_models(
        open: bool,
        cx: &mut Context<Self>,
    ) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            this.set_models_open(!open, window, cx);
        })
    }

    /// 全部模型的列表（搜索框、分组、底下写列表从哪来），挂在模型输入框的左下角。
    fn models_popover(&self, cx: &mut Context<Self>) -> AnyElement {
        let editor = cx.entity();
        let toggle = editor.clone();
        let search = self.models_total(cx) > SEARCH_FROM;
        Popover::new("task-models")
            .anchor(Anchor::TopLeft)
            .p_0()
            .open(self.models_open)
            .on_open_change(move |open, window, cx| {
                toggle.update(cx, |this, cx| this.set_models_open(*open, window, cx));
            })
            .when(search, |popover| {
                popover.track_focus(&self.model_query.focus_handle(cx))
            })
            .trigger(ListAnchor)
            .content(move |_, _, cx| Self::model_list(&editor, cx))
            .into_any_element()
    }

    /// 全部模型的列表（[`Self::models_popover`] 里的）。
    fn model_list(editor: &Entity<Self>, cx: &mut App) -> AnyElement {
        let this = editor.read(cx);
        let theme = cx.theme();
        let (muted, primary, border) = (theme.muted_foreground, theme.primary, theme.border);
        let tint = ui::pick_tint(cx);
        let current = this.model_text(cx);
        let host = this.app.read(cx).machine_name(&this.machine).to_string();
        let program = task::program_word(&this.preset.command)
            .map(task::program_name)
            .unwrap_or_default();
        let total = this.models_total(cx);
        let query = this.model_query.read(cx).value().trim().to_string();
        let groups = this.model_groups(cx);
        let mut body = v_flex().px(px(4.)).pb(px(4.));
        let empty = |text: String| {
            div()
                .px(px(10.))
                .py(px(14.))
                .text_xs()
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let mut source: Option<String> = None;
        let mut reload = false;
        let at_host = |text: String| text::fit_host(text, &host);
        match this.list_state(cx) {
            ListState::Loading => {
                body = body.child(empty(at_host(match this.model_source() {
                    Some(ModelSource::CodexCache) => {
                        tf!("正在读取 {host} 的 Codex 模型记录…", host = host.as_str())
                    }
                    _ => tf!(
                        "{host} · {command} · 运行中…",
                        host = host.as_str(),
                        command = text::models_command(this.model_source(), &program)
                    ),
                })))
            }
            ListState::Failed(err) => {
                body = body.child(empty(at_host(tf!(
                    "无法读取 {host} 的模型列表：{err}。请手动输入模型名称。",
                    host = host.as_str(),
                    err
                ))));
                reload = true;
            }
            state => {
                match state {
                    ListState::Aliases => {
                        source =
                            Some(tr("Claude Code 内置别名，也可输入完整模型名称。").to_string())
                    }
                    ListState::Ready(list) => {
                        let ago = text::ago(list.fetched, crate::tasks::now_secs());
                        source = Some(at_host(match this.model_source() {
                            Some(ModelSource::CodexCache) => tf!(
                                "{host} · Codex 账号可用模型 · {ago}",
                                host = host.as_str(),
                                ago
                            ),
                            _ => tf!(
                                "{host} · {command} · {n} 个模型 · {ago}",
                                host = host.as_str(),
                                command = text::models_command(this.model_source(), &program),
                                n = list.models.len(),
                                ago
                            ),
                        }));
                        reload = true;
                    }
                    _ => {}
                }
                if groups.is_empty() {
                    body = body.child(empty(tf!(
                        "未找到匹配「{query}」的模型，可手动输入。",
                        query = query.as_str()
                    )));
                }
                for (group, models) in groups {
                    if !group.is_empty() {
                        body = body.child(
                            div()
                                .px(px(8.))
                                .pt(px(6.))
                                .pb(px(2.))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(muted)
                                .child(group),
                        );
                    }
                    for model in models {
                        let on = model.id == current;
                        let pick = editor.clone();
                        let id = model.id.clone();
                        // 选中的同新建会话页的模型弹层：主色淡底、行尾主色的勾
                        body = body.child(
                            h_flex()
                                .id(SharedString::from(format!("task-model-item-{}", model.id)))
                                .gap(px(10.))
                                .min_h(px(28.))
                                .px(px(8.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .when(on, |row| row.bg(tint.picked))
                                .hover(move |s| match on {
                                    true => s.bg(tint.picked_hover),
                                    false => s.bg(tint.hover),
                                })
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(fr_ui::fonts::mono())
                                        .text_xs()
                                        .child(model.id.clone()),
                                )
                                .child(div().flex_1())
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(model.name.clone()),
                                )
                                .when(on, |row| {
                                    row.child(
                                        Icon::new(IconName::Check)
                                            .size(px(13.))
                                            .flex_none()
                                            .text_color(tint.mark),
                                    )
                                })
                                .on_click(move |_, window, cx| {
                                    let id = id.clone();
                                    pick.update(cx, |this, cx| this.pick_model(id, window, cx));
                                }),
                        );
                    }
                }
            }
        }
        let refresh = editor.clone();
        // 和模型输入框一样宽；还没量到时（刚打开对话框的第一帧）先按 400
        let measured = this.model_width.get();
        let width = match measured > px(0.) {
            true => measured,
            false => px(400.),
        };
        let refreshing = this.refreshing(cx);
        v_flex()
            .w(width)
            .max_h(px(340.))
            .when(total > SEARCH_FROM, |col| {
                col.child(
                    div()
                        .p(px(6.))
                        .child(Input::new(&this.model_query).small().cleanable(true)),
                )
            })
            .child(
                div()
                    .id("task-model-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(total <= SEARCH_FROM, |list| list.pt(px(4.)))
                    .child(body),
            )
            .when(source.is_some() || reload, |col| {
                col.child(
                    h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(border)
                        .text_xs()
                        .text_color(muted)
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_normal()
                                .child(source.unwrap_or_default()),
                        )
                        .child(div().flex_1())
                        // 重新读取时照旧列着上次读到的，这里转圈
                        .when(reload && refreshing, |row| {
                            row.child(
                                h_flex()
                                    .flex_none()
                                    .gap(px(5.))
                                    .child(
                                        Spinner::new()
                                            .icon(Icon::new(IconName::LoaderCircle))
                                            .with_size(px(12.)),
                                    )
                                    .child(tr("正在读取…")),
                            )
                        })
                        .when(reload && !refreshing, |row| {
                            row.child(
                                div()
                                    .id("task-models-reload")
                                    .flex_none()
                                    .text_color(primary)
                                    .cursor_pointer()
                                    .hover(|s| s.underline())
                                    .child(tr("重新读取"))
                                    .on_click(move |_, _, cx| {
                                        refresh.update(cx, |this, cx| this.reload_models(cx));
                                    }),
                            )
                        }),
                )
            })
            .into_any_element()
    }

    /// 「重新读取」：去主机上重新读模型列表。
    fn reload_models(&mut self, cx: &mut Context<Self>) {
        let Some((machine, program, command)) = self.models_at() else {
            return;
        };
        self.app.update(cx, |app, cx| {
            app.load_task_models(&machine, program, &command, true, cx)
        });
        cx.notify();
    }
}
