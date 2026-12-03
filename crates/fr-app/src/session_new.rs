//! 新建会话页（会话页左边的「新建」；原型见 `docs/design/host-pages/design-demos/host-pages-v2.html`
//! 的第四个画面）。
//!
//! 右边的一页：写第一句话（可留空），下面选仓库、程序、模型、思考深度，回车开始。四样都记住上次选
//! 的（按主机记在 `HostView::form`）；模型和思考深度不选就是默认，用程序自己的设置。
//!
//! 命令照定时任务的拼法（`fr_core::task::compose`）：模型、思考深度是命令的参数；写了第一句话的
//! 交给主机上的 kuaid 输入（协议 23 的 `TermOpen::launch`，提示词经环境变量给程序，认不出的程序
//! 等它起来以后粘贴）。kuaid 旧于协议 23 时不显示输入框。

use fr_core::i18n::tr;
use fr_core::protocol::{TERM_LAUNCH_SINCE, TermLaunch};
use fr_core::task::{self, ArgStyle, Confirm, EFFORTS};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::presets::{self, Preset, Start};
use crate::settings::RepoEntry;
use crate::tasks::{Models, text};
use crate::ui;
use crate::workspace::scope;

/// 最近用过的仓库记几个。
const RECENT: usize = 4;

/// 记下的条目还认得：仓库得还在列表里；不是仓库的目录得是这台主机上开过会话的。
fn restore_entry(
    entry: &RepoEntry,
    known: &[RepoEntry],
    form: &crate::settings::SessionForm,
) -> Option<RepoEntry> {
    (known.contains(entry) || form.dirs.contains(&entry.path)).then(|| entry.clone())
}

/// 旧版只记了路径：仓库只在列表里恰好一个对得上时认（直连和转接的同路径分不清就不选）；别的照
/// 目录还原。
fn restore_path(
    path: &str,
    known: &[RepoEntry],
    form: &crate::settings::SessionForm,
    host: &str,
) -> Option<RepoEntry> {
    let mut found = known.iter().filter(|entry| entry.path == path);
    match (found.next(), found.next()) {
        (Some(entry), None) => return Some(entry.clone()),
        (Some(_), Some(_)) => return None,
        _ => {}
    }
    form.dirs.iter().any(|dir| dir == path).then(|| RepoEntry {
        server: (host != crate::machines::LOCAL).then(|| host.to_string()),
        path: path.to_string(),
    })
}

/// 要开的会话。
pub struct Begin {
    /// None 是不选仓库（开在主机的临时目录里）
    pub repo: Option<RepoEntry>,
    /// None 是只开终端
    pub start: Option<Start>,
    /// 写了第一句话：由 kuaid 输入命令和它
    pub first: Option<TermLaunch>,
}

pub enum NewSessionEvent {
    Begin(Box<Begin>),
    /// 要选仓库：请会话页弹选仓库的框
    PickRepo,
    /// Esc：回到会话
    Cancel,
}

pub struct NewSession {
    app: Entity<AppState>,
    host: String,
    input: Entity<TextareaState>,
    /// None 是不选仓库
    repo: Option<RepoEntry>,
    /// 预设的 id；None 是只开终端
    preset: Option<String>,
    model: String,
    effort: String,
    /// 上次去读模型列表时问的是哪个程序的（变了才再读）
    looked: Option<(ArgStyle, String)>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<NewSessionEvent> for NewSession {}

impl Focusable for NewSession {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NewSession {
    /// `repo`：从哪个仓库点的「新建」（仓库侧栏、会话页选中的仓库）；没有就用上次选的。
    pub fn new(
        app: Entity<AppState>,
        host: String,
        repo: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .submit_on_enter(true)
                .auto_grow(4, 12)
        });
        let form = app.read(cx).host_view(&host).form;
        let known = scope::candidates(app.read(cx), &host);
        // 上次选的：记了完整条目的照它还原；旧版只记路径的，只在唯一对得上时认
        let repo = repo.or_else(|| match &form.repo_entry {
            Some(entry) => restore_entry(entry, &known, &form),
            None => {
                let path = form.repo.as_ref().filter(|path| !path.is_empty())?;
                restore_path(path, &known, &form, &host)
            }
        });
        // 没选过程序：设置里「默认运行」的那个
        let preset = match &form.preset {
            Some(id) if id.is_empty() => None,
            Some(id) => presets::all(cx)
                .iter()
                .find(|p| p.id == *id)
                .map(|p| p.id.clone()),
            None => presets::default_preset(cx).map(|preset| preset.id),
        };
        let (model, effort) = preset
            .as_ref()
            .and_then(|id| form.models.get(id).cloned())
            .unwrap_or_default();
        let focus = cx.focus_handle();
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.begin(cx);
                }
            }),
            cx.observe(&app, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, |this, window, cx| {
                this.focus_input(window, cx)
            }),
        ];
        Self {
            app,
            host,
            input,
            repo,
            preset,
            model,
            effort,
            looked: None,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// 焦点放进输入框（没有输入框时留在这一页上，回车照样开始）。
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        if self.takes_prompt(cx) {
            self.input.focus_handle(cx).focus(window, cx);
        }
    }

    /// 选仓库的框里选好了（空路径是「不选仓库」）。
    pub fn set_repo(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        self.repo = (!entry.path.is_empty()).then_some(entry);
        cx.notify();
    }

    /// 把写好的第一句话放回输入框（启动失败后重开这一页时）。
    pub fn set_prompt(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }

    fn chosen(&self, cx: &App) -> Option<Preset> {
        let id = self.preset.as_ref()?;
        presets::all(cx).into_iter().find(|preset| preset.id == *id)
    }

    fn style(&self, cx: &App) -> Option<ArgStyle> {
        self.chosen(cx)
            .and_then(|preset| ArgStyle::detect(&preset.command))
    }

    /// 这个程序的模型、思考深度能不能在交互会话里指定：Claude Code、Codex、Antigravity CLI 有参数；
    /// OpenCode 的交互界面没有模型参数（指定模型只能用 `run`，运行完就退出，不是会话）。
    fn takes_model(&self, cx: &App) -> bool {
        matches!(
            self.style(cx),
            Some(ArgStyle::Claude | ArgStyle::Codex | ArgStyle::Antigravity)
        )
    }

    /// 会话实际开在哪台电脑上：选了仓库按仓库，没选是窗口的主机。
    fn target(&self) -> String {
        match &self.repo {
            Some(entry) => crate::machines::machine_of(entry).to_string(),
            None => self.host.clone(),
        }
    }

    /// 能不能写第一句话：选了程序，实际开会话的那台的 kuaid 认协议 23。还没连上（不知道版本）的
    /// 照样给输入框，写的字不丢。
    fn takes_prompt(&self, cx: &App) -> bool {
        self.preset.is_some()
            && self
                .app
                .read(cx)
                .task_protocol(&self.target())
                .is_none_or(|protocol| protocol >= TERM_LAUNCH_SINCE)
    }

    /// 按快捷键带来的 `start` 选程序（没有是只开终端）。
    pub fn pick_start(&mut self, start: Option<&Start>, cx: &mut Context<Self>) {
        let id = start.and_then(|start| {
            presets::all(cx)
                .into_iter()
                .find(|preset| preset.name == start.name && preset.command == start.command)
                .map(|preset| preset.id)
        });
        // 认不出是哪个预设（改过了）就保持页面上选的
        if id.is_some() || start.is_none() {
            self.pick_preset(id, cx);
        }
    }

    fn pick_preset(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.preset == id {
            return;
        }
        self.preset = id;
        // 换了程序再读一次模型列表（上次失败的也借此重试）
        self.looked = None;
        // 各个程序记各自上次选的模型、思考深度
        let form = self.app.read(cx).host_view(&self.host).form;
        (self.model, self.effort) = self
            .preset
            .as_ref()
            .and_then(|id| form.models.get(id).cloned())
            .unwrap_or_default();
        cx.notify();
    }

    /// 回车、点「开始」。
    fn begin(&mut self, cx: &mut Context<Self>) {
        let preset = self.chosen(cx);
        let prompt = match self.takes_prompt(cx) {
            true => self.input.read(cx).value().trim().to_string(),
            false => String::new(),
        };
        let (start, first) = match &preset {
            None => (None, None),
            Some(preset) => {
                let style = ArgStyle::detect(&preset.command);
                let (model, effort) = match self.takes_model(cx) {
                    true => (self.model.as_str(), self.effort_used(cx)),
                    false => ("", ""),
                };
                let launch =
                    task::compose(&preset.command, style, model, effort, Confirm::default());
                let start = Start {
                    command: launch.command.clone(),
                    ..Start::of(preset)
                };
                let first = (!prompt.is_empty()).then_some(TermLaunch { launch, prompt });
                (Some(start), first)
            }
        };
        // 记住这次选的
        let is_repo = self
            .repo
            .as_ref()
            .is_some_and(|entry| scope::candidates(self.app.read(cx), &self.host).contains(entry));
        let (repo, id) = (self.repo.clone(), self.preset.clone());
        let (model, effort) = (self.model.clone(), self.effort.clone());
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&self.host, cx, |view| {
                let form = &mut view.form;
                form.repo = Some(repo.as_ref().map(|r| r.path.clone()).unwrap_or_default());
                form.repo_entry = repo.clone();
                form.preset = Some(id.clone().unwrap_or_default());
                if let Some(id) = id {
                    match model.is_empty() && effort.is_empty() {
                        true => drop(form.models.remove(&id)),
                        false => drop(form.models.insert(id, (model, effort))),
                    }
                }
                if let Some(repo) = &repo {
                    // 不是仓库的目录另记一份（「最近」里按路径还原它）
                    if !is_repo && !form.dirs.contains(&repo.path) {
                        form.dirs.push(repo.path.clone());
                    }
                    form.recent.retain(|path| *path != repo.path);
                    form.recent.insert(0, repo.path.clone());
                    form.recent.truncate(RECENT + 1);
                    form.recent_repos.retain(|entry| entry != repo);
                    form.recent_repos.insert(0, repo.clone());
                    form.recent_repos.truncate(RECENT + 1);
                }
            })
        });
        cx.emit(NewSessionEvent::Begin(Box::new(Begin {
            repo: self.repo.clone(),
            start,
            first,
        })));
    }

    /// 命令里带的思考深度：模型名里已经带了档位的（Antigravity CLI）不另加。
    fn effort_used(&self, cx: &App) -> &str {
        let in_model = self
            .style(cx)
            .and_then(|style| style.effort_in_model(&self.model));
        match in_model {
            Some(_) => "",
            None => &self.effort,
        }
    }

    /// 能选的模型：(填进命令的名字, 显示的名字)。Claude Code 是内置的别名，别的读主机上的。
    fn model_choices(&self, cx: &App) -> (Vec<(String, String)>, Option<SharedString>) {
        let Some(preset) = self.chosen(cx) else {
            return (Vec::new(), None);
        };
        match ArgStyle::detect(&preset.command) {
            Some(ArgStyle::Claude) => (
                crate::tasks::editor::claude_aliases()
                    .iter()
                    .map(|(id, name, _)| (id.to_string(), name.to_string()))
                    .collect(),
                None,
            ),
            Some(style) => {
                match self
                    .app
                    .read(cx)
                    .task_models(&self.target(), style, &preset.command)
                {
                    Some(Models::Ready(list) | Models::Refreshing(list)) => (
                        list.models
                            .iter()
                            .map(|m| (m.id.clone(), m.name.clone()))
                            .collect(),
                        None,
                    ),
                    Some(Models::Loading) => (Vec::new(), Some(tr("正在读取模型列表…").into())),
                    Some(Models::Failed(err)) => (
                        Vec::new(),
                        Some(tf!("模型列表读取失败：{err}", err = err.as_str()).into()),
                    ),
                    None => (Vec::new(), None),
                }
            }
            None => (Vec::new(), None),
        }
    }

    /// 去主机上读模型列表：选的程序变了才读。画的时候看，推到这一轮之后去做。
    fn sync_models(&mut self, cx: &mut Context<Self>) {
        let now = self.chosen(cx).and_then(|preset| {
            let style = ArgStyle::detect(&preset.command).filter(|style| style.lists_models())?;
            Some((style, preset.command))
        });
        if self.looked == now || !self.takes_model(cx) {
            return;
        }
        let (app, host) = (self.app.clone(), self.target());
        // 连接还没就绪时读不了：不记成「读过」，连上后重画再来
        if !app.read(cx).task_dir_usable(&host) {
            return;
        }
        self.looked = now.clone();
        cx.defer(move |cx| {
            if let Some((style, command)) = now {
                app.update(cx, |app, cx| {
                    let failed = matches!(
                        app.task_models(&host, style, &command),
                        Some(Models::Failed(_))
                    );
                    app.load_task_models(&host, style, &command, failed, cx)
                });
            }
        });
    }

    fn render_repo_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let (icon, label): (IconName, SharedString) = match &self.repo {
            Some(entry) if known.contains(entry) => (IconName::FolderGit2, app.repo_name(entry)),
            // 不是仓库的目录
            Some(entry) => (IconName::Folder, app.repo_name(entry)),
            None => (IconName::MessageSquare, tr("不选仓库").into()),
        };
        Button::new("new-repo")
            .outline()
            .icon(ui::icon(icon))
            .label(label)
            .dropdown_caret(true)
            .tooltip(tr("仓库或目录"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewSessionEvent::PickRepo)))
            .into_any_element()
    }

    fn render_preset_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.chosen(cx);
        let this = cx.entity().downgrade();
        let list: Vec<Preset> = presets::all(cx)
            .into_iter()
            .filter(|preset| preset.shown || Some(&preset.id) == self.preset.as_ref())
            .collect();
        let now = self.preset.clone();
        let button = match &chosen {
            Some(preset) => {
                let color = presets::color(&preset.icon, preset.hue, cx);
                Button::new("new-preset")
                    .icon(presets::icon(&preset.icon).text_color(color))
                    .label(preset.name.clone())
            }
            None => Button::new("new-preset")
                .icon(ui::icon(IconName::SquareTerminal))
                .label(tr("终端")),
        };
        button
            .outline()
            .dropdown_caret(true)
            .tooltip(tr("运行的程序"))
            .dropdown_menu(move |mut menu, _, cx| {
                let pick = |id: Option<String>| {
                    let this = this.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let id = id.clone();
                        this.update(cx, |this, cx| this.pick_preset(id, cx)).ok();
                    }
                };
                // 图标画在一行里面：菜单项自己的图标和勾占同一个位置，带了图标就看不到选的是哪个
                menu = menu.min_w(px(220.)).item(
                    PopupMenuItem::element(|_, _| {
                        h_flex()
                            .gap(px(8.))
                            .child(ui::icon(IconName::SquareTerminal))
                            .child(tr("终端"))
                    })
                    .checked(now.is_none())
                    .on_click(pick(None)),
                );
                for preset in &list {
                    let color = presets::color(&preset.icon, preset.hue, cx);
                    let (icon, name) = (preset.icon.clone(), preset.name.clone());
                    menu = menu.item(
                        PopupMenuItem::element(move |_, _| {
                            h_flex()
                                .gap(px(8.))
                                .child(presets::icon(&icon).text_color(color))
                                .child(name.clone())
                        })
                        .checked(now.as_ref() == Some(&preset.id))
                        .on_click(pick(Some(preset.id.clone()))),
                    );
                }
                menu.separator()
                    .item(PopupMenuItem::new(tr("管理预设…")).on_click(|_, _, cx| {
                        crate::windows::with_front(cx, |ws, window, cx| {
                            ws.open_terminal_settings(window, cx)
                        });
                    }))
            })
            .into_any_element()
    }

    fn render_model_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let (choices, note) = self.model_choices(cx);
        let now = self.model.clone();
        let shown: SharedString = match now.is_empty() {
            true => tr("默认").into(),
            false => now.clone().into(),
        };
        let this = cx.entity().downgrade();
        let muted = cx.theme().muted_foreground;
        Button::new("new-model")
            .outline()
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(div().text_color(muted).child(tr("模型")))
                    .child(shown),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                let pick = |model: String| {
                    let this = this.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        let model = model.clone();
                        this.update(cx, |this, cx| {
                            this.model = model;
                            cx.notify();
                        })
                        .ok();
                    }
                };
                menu = menu.min_w(px(260.)).max_h(px(380.)).scrollable(true).item(
                    PopupMenuItem::new(tr("默认"))
                        .checked(now.is_empty())
                        .on_click(pick(String::new())),
                );
                // 上次选的不在列表里（列表还没读到、主机上没有了）：照样列出来，看得出选的是它
                let mut rows = choices.clone();
                if !now.is_empty() && !rows.iter().any(|(id, _)| *id == now) {
                    rows.insert(0, (now.clone(), String::new()));
                }
                if !rows.is_empty() {
                    menu = menu.separator();
                }
                for (id, name) in rows {
                    let (label, tail) = (id.clone(), name.clone());
                    let row = PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .w_full()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(crate::fonts::mono())
                                    .text_sm()
                                    .child(label.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(tail.clone()),
                            )
                    })
                    .checked(id == now)
                    .on_click(pick(id));
                    menu = menu.item(row);
                }
                if let Some(note) = &note {
                    menu = menu.separator().label(note.clone());
                }
                menu
            })
            .into_any_element()
    }

    fn render_effort_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let in_model = self
            .style(cx)
            .and_then(|style| style.effort_in_model(&self.model));
        let now = match in_model {
            Some(effort) => effort.to_string(),
            None => self.effort.clone(),
        };
        let this = cx.entity().downgrade();
        let muted = cx.theme().muted_foreground;
        let fixed = in_model.is_some();
        Button::new("new-effort")
            .outline()
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(div().text_color(muted).child(tr("思考深度")))
                    .child(text::effort(&now)),
            )
            .dropdown_caret(true)
            .when(fixed, |button| button.tooltip(tr("模型名称已含思考深度。")))
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.min_w(px(180.));
                if fixed {
                    return menu.label(tr("模型名称已含思考深度。"));
                }
                for effort in std::iter::once("").chain(EFFORTS) {
                    let (this, value) = (this.clone(), effort.to_string());
                    menu = menu.item(
                        PopupMenuItem::new(text::effort(effort))
                            .checked(now == effort)
                            .on_click(move |_, _, cx| {
                                let value = value.clone();
                                this.update(cx, |this, cx| {
                                    this.effort = value;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// 最近用过的仓库（现在选着的不列），加一个「不选仓库」。
    fn render_recent(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let form = app.host_view(&self.host).form;
        let host = self.host.clone();
        let recent: Vec<RepoEntry> = form
            .recent_repos
            .iter()
            .filter_map(|entry| restore_entry(entry, &known, &form))
            .chain(
                // 旧版只记路径的，新记录里没有的才补
                form.recent
                    .iter()
                    .filter_map(|path| restore_path(path, &known, &form, &host)),
            )
            .fold(Vec::<RepoEntry>::new(), |mut all, entry| {
                if !all.contains(&entry) {
                    all.push(entry);
                }
                all
            })
            .into_iter()
            .filter(|entry| self.repo.as_ref() != Some(entry))
            .take(RECENT)
            .collect();
        if recent.is_empty() {
            return None;
        }
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let chip = |id: usize, icon: IconName, label: SharedString| {
            h_flex()
                .id(("new-recent", id))
                .h(px(26.))
                .px(px(10.))
                .gap(px(6.))
                .rounded_full()
                .border_1()
                .border_color(border)
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().secondary))
                .child(ui::icon_small(icon).text_color(muted))
                .child(label)
        };
        let mut row = h_flex()
            .flex_wrap()
            .gap(px(6.))
            .child(div().text_sm().text_color(muted).child(tr("最近")));
        for (ix, entry) in recent.into_iter().enumerate() {
            let name = app.repo_name(&entry);
            let icon = match known.contains(&entry) {
                true => IconName::FolderGit2,
                false => IconName::Folder,
            };
            row = row.child(chip(ix, icon, name).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.repo = Some(entry.clone());
                    this.focus_input(window, cx);
                    cx.notify();
                },
            )));
        }
        if self.repo.is_some() {
            row = row.child(
                chip(RECENT, IconName::MessageSquare, tr("不选仓库").into()).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.repo = None;
                        this.focus_input(window, cx);
                        cx.notify();
                    },
                )),
            );
        }
        Some(row.into_any_element())
    }
}

impl Render for NewSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_models(cx);
        let theme = cx.theme();
        let (muted, border, bg, primary) = (
            theme.muted_foreground,
            theme.border,
            theme.background,
            theme.primary,
        );
        let chosen = self.chosen(cx);
        let takes_prompt = self.takes_prompt(cx);
        let app = self.app.read(cx);
        let repo_name = self.repo.as_ref().map(|entry| app.repo_name(entry));
        let top: AnyElement = match (&chosen, takes_prompt) {
            (Some(_), true) => {
                let hint = tr("首条消息可留空，Enter 开始，Shift+Enter 换行");
                v_flex()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(primary.opacity(0.6))
                    .bg(bg)
                    .child(
                        Textarea::new(&self.input)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .px(px(12.))
                            .py(px(10.)),
                    )
                    .child(
                        div()
                            .px(px(14.))
                            .pb(px(8.))
                            .text_xs()
                            .text_color(muted)
                            .child(hint),
                    )
                    .into_any_element()
            }
            (Some(preset), false) => div()
                .rounded(px(10.))
                .border_1()
                .border_color(border)
                .p(px(18.))
                .text_sm()
                .text_color(muted)
                .child(tf!(
                    "将运行 {name}。主机上的 kuaid 版本过旧，不支持首条消息。",
                    name = preset.name.as_str()
                ))
                .into_any_element(),
            (None, _) => div()
                .rounded(px(10.))
                .border_1()
                .border_color(border)
                .p(px(18.))
                .text_sm()
                .text_color(muted)
                .child(match repo_name {
                    Some(repo) => tf!("在 {repo} 中打开终端。", repo),
                    None => tr("在临时目录中打开终端。").to_string(),
                })
                .into_any_element(),
        };
        let takes_model = self.takes_model(cx);
        let picks = h_flex()
            .flex_wrap()
            .gap(px(8.))
            .child(self.render_repo_pick(cx))
            .child(self.render_preset_pick(cx))
            .when(takes_model, |row| {
                row.child(self.render_model_pick(cx))
                    .child(self.render_effort_pick(cx))
            })
            .child(div().flex_1())
            .child(
                Button::new("new-begin")
                    .primary()
                    .label(tr("开始"))
                    .on_click(cx.listener(|this, _, _, cx| this.begin(cx))),
            );
        div()
            .id("new-session")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .bg(bg)
            // 没有输入框时（只开终端）回车也开始；Esc 回到会话
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(NewSessionEvent::Cancel),
                    "enter" if !this.takes_prompt(cx) => this.begin(cx),
                    _ => {}
                }
            }))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(720.))
                    .mx_auto()
                    .px(px(24.))
                    .pt(px(96.))
                    .pb(px(40.))
                    .gap(px(12.))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_center()
                            .pb(px(6.))
                            .child(tr("新建会话")),
                    )
                    .child(top)
                    .child(picks)
                    .children(
                        self.render_recent(cx)
                            .map(|row| div().pt(px(12.)).child(row)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{restore_entry, restore_path};
    use crate::settings::{RepoEntry, SessionForm};

    fn entry(server: Option<&str>, path: &str) -> RepoEntry {
        RepoEntry {
            server: server.map(str::to_string),
            path: path.to_string(),
        }
    }

    #[test]
    fn 旧记录同路径对上两个时不选() {
        let direct = entry(Some("a"), "/work/app");
        let relayed = entry(Some("a>b"), "/work/app");
        let form = SessionForm::default();
        let both = [direct.clone(), relayed.clone()];
        assert_eq!(restore_path("/work/app", &both, &form, "a"), None);
        // 唯一对得上才认
        assert_eq!(
            restore_path("/work/app", std::slice::from_ref(&relayed), &form, "a"),
            Some(relayed)
        );
    }

    #[test]
    fn 完整条目按所在主机还原() {
        let direct = entry(Some("a"), "/work/app");
        let relayed = entry(Some("a>b"), "/work/app");
        let form = SessionForm::default();
        let both = [direct.clone(), relayed.clone()];
        assert_eq!(restore_entry(&relayed, &both, &form), Some(relayed.clone()));
        // 不在列表里、也不是开过会话的目录：不认
        assert_eq!(restore_entry(&entry(Some("c"), "/x"), &both, &form), None);
        let form = SessionForm {
            dirs: vec!["/x".into()],
            ..SessionForm::default()
        };
        assert_eq!(
            restore_entry(&entry(Some("c"), "/x"), &both, &form),
            Some(entry(Some("c"), "/x"))
        );
    }
}
