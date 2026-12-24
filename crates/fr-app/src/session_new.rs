//! 新建会话页（会话页左边的「新建」；原型见 `docs/design/chat-view/design-demos/chat-view-v6.html`
//! 的新建页）。
//!
//! 主体是输入框，能贴图、拖文件；左下角选开成「对话」还是「终端」，右下角一个按钮选程序、模型、
//! 思考深度（三栏），下面选仓库。都记住上次选的（按主机记在 `HostView::form`），默认对话。
//!
//! - 对话：Claude、Codex、OpenCode 由主机上的 kuaid 直接驱动（见 [`fr_chat::chat`]）。模型、
//!   思考深度列主机上的程序报的（`chat.caps`），第一句话和附件一起交给程序。别的程序只能开终端。
//! - 终端：照预设开终端。命令照定时任务的拼法（`fr_core::task::compose`），模型、思考深度是命令的
//!   参数；写了第一句话的交给 kuaid 输入（`TermOpen::launch`），附件的路径接在后面。

use std::rc::Rc;

use fr_chat::chat::attach::{self, Draft, Drafts};
use fr_chat::chat::caps::{self as chat_caps, CapsState};
use fr_chat::chat::kept;
use fr_chat::chat::menu::{self, MenuHost, TokenMenu};
use fr_chat::chat::picker::{self, Trigger};
use fr_core::agent::{Caps, Model};
use fr_core::i18n::tr;
use fr_core::program::Program;
use fr_core::protocol::TermLaunch;
use fr_core::runners::Picked;
use fr_core::task::{self, Confirm, EFFORTS};
use fr_core::tf;
use fr_tasks::tasks::Models;
use fr_ui::app_state::AppState;
use fr_ui::plugin_form::Layout;
use fr_ui::presets::{self, Preset, Start};
use fr_ui::presets::{effort_levels, program_name};
use fr_ui::runner::{self, RunnerField};
use fr_ui::settings::RepoEntry;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    Enter as InputEnter, InputEvent, InputState, Textarea, TextareaState,
};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::workspace::scope;

#[path = "session_place.rs"]
mod place;
#[path = "session_runner.rs"]
mod session_runner;
pub use place::Place;
use place::Spot;

/// 最近用过的仓库记几个。
const RECENT: usize = 4;
/// 输入框这么宽（和对话页的一样）
const COLUMN: f32 = 736.;

/// 仓库现在在哪个分支（会话页知道的话）。
pub type BranchOf = Rc<dyn Fn(&RepoEntry, &App) -> Option<SharedString>>;

/// 对话会话交给程序的模型、思考深度（见 [`NewSession::chat_used`]）：记着的模型 `model` 不在主机报的
/// 列表里的发空的（程序的默认）；思考深度只发显示的模型（记着的，不然是默认的）有的一档。
fn chat_choice(caps: &Caps, model: &str, effort: &str) -> (String, String) {
    let shown = caps
        .model(model)
        .or_else(|| caps.models.iter().find(|model| model.default))
        .or_else(|| caps.models.first());
    let effort = match shown.is_some_and(|shown| effort_levels(shown).iter().any(|e| e == effort)) {
        true => effort.to_string(),
        false => String::new(),
    };
    let model = (caps.model(model)).map(|model| model.id.clone());
    (model.unwrap_or_default(), effort)
}

/// 对话会话交给程序的模式：记着的 `mode` 程序有才发，别的发空的，用程序没选时的那种。`caps` 还没读到的照
/// 记着的发：空着的主机当成没选，会变成「完全访问」。
fn mode_choice(caps: Option<&Caps>, mode: &str) -> String {
    match caps.is_none_or(|caps| caps.modes.iter().any(|one| one.id == mode)) {
        true => mode.to_string(),
        false => String::new(),
    }
}

/// 启动失败放回来的首条消息 `back` 和输入框里现在的 `now` 合在一起：空的那边不算，两边都有的原来写的
/// 接在后面。
fn merge_prompt(now: &str, back: &str) -> String {
    match (now.trim().is_empty(), back.trim().is_empty()) {
        (true, _) => back.to_string(),
        (false, true) => now.to_string(),
        (false, false) => format!("{}\n\n{back}", now.trim_end()),
    }
}

/// 记下的条目还认得：仓库得还在列表里；不是仓库的目录得是这台主机上开过会话的。
fn restore_entry(
    entry: &RepoEntry,
    known: &[RepoEntry],
    form: &fr_ui::settings::SessionForm,
) -> Option<RepoEntry> {
    // 原来是普通目录、后来初始化成了仓库的，写法可能不同
    let repo = known.iter().find(|repo| repo.same_repo(entry)).cloned();
    repo.or_else(|| form.dirs.contains(&entry.path).then(|| entry.clone()))
}

/// 旧版只记了路径：仓库只在列表里恰好一个对得上时认（直连和转接的同路径分不清就不选）；别的照
/// 目录还原。
fn restore_path(
    path: &str,
    known: &[RepoEntry],
    form: &fr_ui::settings::SessionForm,
    host: &str,
) -> Option<RepoEntry> {
    let mut found = known.iter().filter(|entry| entry.path == path);
    match (found.next(), found.next()) {
        (Some(entry), None) => return Some(entry.clone()),
        (Some(_), Some(_)) => return None,
        _ => {}
    }
    form.dirs.iter().any(|dir| dir == path).then(|| RepoEntry {
        server: (host != fr_ui::machines::LOCAL).then(|| host.to_string()),
        path: path.to_string(),
    })
}

/// 要开的会话。
#[derive(Clone)]
pub struct Begin {
    /// None 是不选仓库（开在主机的临时目录里）
    pub repo: Option<RepoEntry>,
    /// 终端：None 是只开 shell
    pub start: Option<Start>,
    /// 终端：写了第一句话，由 kuaid 输入命令和它
    pub first: Option<TermLaunch>,
    /// 附的图片、文件（终端的给路径，接在第一句话后面）
    pub drafts: Vec<Draft>,
    /// 开成对话会话（不是终端）
    pub chat: Option<ChatBegin>,
    /// 开在仓库的目录、新工作树还是已有的工作树
    pub place: Place,
}

/// 要开的对话会话。
#[derive(Clone)]
pub struct ChatBegin {
    pub agent: Program,
    /// 交给 kuaid 的命令（见 [`Preset::chat_command`]）
    pub command: String,
    /// 在哪种运行环境里（见 [`Preset::chat_runner`]）
    pub runner: Option<fr_core::runners::Picked>,
    /// 程序报的编号；空着是程序的默认
    pub model: String,
    pub effort: String,
    /// 速度档；空着是程序的默认
    pub tier: String,
    /// 权限模式；空着是程序没选模式时用的（[`fr_core::agent::open_mode`]）
    pub mode: String,
    pub text: String,
}

pub enum NewSessionEvent {
    Begin(Box<Begin>),
    /// 要选仓库：请会话页弹选仓库的框
    PickRepo,
    /// Esc：回到会话
    Cancel,
}

pub struct NewSession {
    me: EntityId,
    app: Entity<AppState>,
    host: String,
    input: Entity<TextareaState>,
    drafts: Entity<Drafts>,
    /// 正在看大图的那张附的图
    zoom: Option<ImageSource>,
    /// None 是不选仓库
    repo: Option<RepoEntry>,
    /// 预设的 id；None 是只开 shell
    preset: Option<String>,
    /// 想开成对话（左下角选的）：选的程序只能开终端时照样开终端
    chat: bool,
    /// 终端：命令里的模型、思考深度
    model: String,
    effort: String,
    /// 对话：程序报的模型、思考深度、速度档编号；空着是程序的默认
    chat_model: String,
    chat_effort: String,
    chat_tier: String,
    /// 对话：选的权限模式；空着是程序没选模式时用的
    chat_mode: String,
    /// 弹层里模型栏的搜索框（模型多时才有）
    model_query: Entity<InputState>,
    /// 弹层里换了程序、模型列表还没读到：读到后有搜索框就把焦点给它（弹层关了作罢）
    search_focus: bool,
    /// 这一页打开后重读过的读失败的模型列表（程序、命令），见 [`Self::sync_caps`]
    caps_retried: Vec<(Program, String)>,
    /// 上次去读模型列表时问的是哪个程序的（变了才再读）
    looked: Option<(Program, String)>,
    placeholder: Option<SharedString>,
    /// `/ $ @` 菜单（开成对话时）
    menu: TokenMenu,
    branch_of: Option<BranchOf>,
    /// 在哪里工作（见 `session_place.rs`）
    spot: Spot,
    /// 新工作树的分支名、没填时用的默认名、从哪个提交开
    branch: Entity<InputState>,
    branch_default: String,
    base: fr_core::tasks::WorktreeBase,
    /// 运行环境（见 `session_runner.rs`），它的弹层开着
    runner: Entity<RunnerField>,
    runner_open: bool,
    /// 读到的仓库的工作树（哪个仓库的）
    trees: Option<(RepoEntry, Vec<fr_core::worktree::Row>)>,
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
                .auto_grow(3, 12)
        });
        // 上次写了一半的（退出、关了窗口）接着写
        let (typed, files) = kept::saved_new(&host, cx).unwrap_or_default();
        if !typed.is_empty() {
            input.update(cx, |input, cx| {
                let end = typed.len();
                input.set_value(typed, window, cx);
                input.set_selected_range(end..end, cx);
            });
        }
        let drafts = cx.new(|_| Drafts(files));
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
        // 没选过程序：设置里「默认运行」的那个；它是只开 shell（没改过）时用第一个能开对话的，新建页默认对话
        // 预设是会话开在的那台主机的：选了仓库按仓库，没选是窗口的主机
        let machine = repo.as_ref().map_or_else(
            || host.clone(),
            |entry| fr_ui::machines::machine_of(entry).to_string(),
        );
        let on = presets::machine_id(&machine, cx);
        let preset = match &form.preset {
            Some(id) if id.is_empty() => None,
            Some(id) => presets::all(&machine, cx)
                .iter()
                .find(|p| p.id == *id)
                .map(|p| p.id.clone()),
            None => presets::default_preset(&machine, cx)
                .or_else(|| {
                    presets::all(&machine, cx)
                        .into_iter()
                        .find(|p| p.shown && p.chat_program(&on).is_some())
                })
                .map(|preset| preset.id),
        };
        let remembered = |map: &std::collections::BTreeMap<String, (String, String)>| {
            preset
                .as_ref()
                .and_then(|id| map.get(id).cloned())
                .unwrap_or_default()
        };
        let (model, effort) = remembered(&form.models);
        let (chat_model, chat_effort) = remembered(&form.chat_models);
        let chat_tier = preset
            .as_ref()
            .and_then(|id| form.chat_tiers.get(id).cloned())
            .unwrap_or_default();
        let chat_mode = preset
            .as_ref()
            .and_then(|id| form.chat_modes.get(id).cloned())
            .unwrap_or_default();
        let model_query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索模型")));
        let branch_default = place::default_branch();
        let branch = place::branch_input(&branch_default, window, cx);
        let focus = cx.focus_handle();
        let runner = {
            let (app, boxes) = (app.clone(), form.boxes.clone());
            cx.new(|cx| RunnerField::new(app, &machine, Layout::Above, None, cx).remembered(boxes))
        };
        let subscriptions =
            vec![
                cx.subscribe_in(&runner, window, Self::runner_event),
                cx.observe(&runner, |_, _, cx| cx.notify()),
                cx.observe(&input, |this, _, cx| this.keep(cx)),
                cx.observe(&drafts, |this, _, cx| this.keep(cx)),
                cx.on_release(|this, cx| {
                    kept::leave_new(&this.host, this.me, cx);
                }),
                cx.subscribe(&model_query, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
                // 分支名改了：弹层里的位置、仓库后面写的跟着变
                cx.subscribe(&branch, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { shift: false, .. } => this.begin(window, cx),
                        InputEvent::Change => {
                            menu::refresh(this, cx);
                            cx.notify();
                        }
                        _ => {}
                    }
                }),
                cx.observe(&app, |_, _, cx| cx.notify()),
                cx.on_focus(&focus, window, |this, window, cx| {
                    this.focus_input(window, cx)
                }),
            ];
        let mut this = Self {
            me: cx.entity_id(),
            app,
            host,
            input,
            drafts,
            zoom: None,
            repo,
            preset,
            chat: !form.terminal,
            model,
            effort,
            chat_model,
            chat_effort,
            chat_tier,
            chat_mode,
            model_query,
            search_focus: false,
            caps_retried: Vec::new(),
            looked: None,
            placeholder: None,
            menu: TokenMenu::default(),
            branch_of: None,
            spot: Spot::Here,
            branch,
            branch_default,
            base: fr_core::tasks::WorktreeBase::Head,
            runner,
            runner_open: false,
            trees: None,
            focus,
            _subscriptions: subscriptions,
        };
        this.keep(cx);
        this
    }

    /// 写着的存盘（[`kept`]）。
    fn keep(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().to_string();
        let drafts = self.drafts.read(cx).0.clone();
        kept::note_new(&self.host, self.me, &text, &drafts, cx);
    }

    /// 写着的交出去开会话了：盘上的去掉。
    pub fn handed_over(&self, cx: &mut App) {
        kept::note_new(&self.host, self.me, "", &[], cx);
    }

    /// 给哪台主机开的（窗口的主机）。
    pub fn host(&self) -> &str {
        &self.host
    }

    /// 写了的话（界面测试核对用）。
    #[cfg(test)]
    pub(crate) fn typed(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// 仓库的分支从哪里读（会话页给）。
    pub fn set_branch_of(&mut self, branch_of: BranchOf) {
        self.branch_of = Some(branch_of);
    }

    /// 焦点放进输入框（没有输入框时留在这一页上，回车照样开始）。
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        if self.takes_text(cx) {
            self.input.focus_handle(cx).focus(window, cx);
        }
    }

    /// 选着的仓库或目录；不选仓库是 None。
    pub fn repo(&self) -> Option<&RepoEntry> {
        self.repo.as_ref()
    }

    /// 选仓库的框里选好了（空路径是「不选仓库」）。
    pub fn set_repo(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        self.repo = (!entry.path.is_empty()).then_some(entry);
        self.menu.reset_files();
        self.reset_place();
        cx.notify();
    }

    /// 还没写字、没附文件。
    pub fn is_blank(&self, cx: &App) -> bool {
        self.input.read(cx).value().trim().is_empty() && self.drafts.read(cx).0.is_empty()
    }

    /// 启动失败：把写好的首条消息、附件放回来。输入框空着就填上；等的这一会儿已经写了新的，原来写的
    /// 接在后面、附件加在后面，两份都不丢。
    pub fn put_back(
        &mut self,
        text: String,
        drafts: Vec<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.input.read(cx).value().to_string();
        let merged = merge_prompt(&now, &text);
        if merged != now {
            self.input
                .update(cx, |input, cx| input.set_value(merged, window, cx));
        }
        if !drafts.is_empty() {
            self.drafts.update(cx, |list, cx| {
                list.0.extend(drafts);
                cx.notify();
            });
        }
        cx.notify();
    }

    fn chosen(&self, cx: &App) -> Option<Preset> {
        let id = self.preset.as_ref()?;
        presets::all(&self.target(), cx)
            .into_iter()
            .find(|preset| preset.id == *id)
    }

    /// 选的预设运行的、程序表里写了参数写法的程序。
    fn program(&self, cx: &App) -> Option<Program> {
        Program::with_args_on(&self.on(cx), &self.chosen(cx)?.run())
    }

    /// 开在哪台上：它的机器标识。
    fn on(&self, cx: &App) -> String {
        presets::machine_id(&self.target(), cx)
    }

    /// 选的程序能开对话会话的话，是哪家。
    fn agent(&self, cx: &App) -> Option<Program> {
        self.chosen(cx)?.chat_program(&self.on(cx))
    }

    /// 这次开成对话会话：想开对话、程序能开。
    fn chat_on(&self, cx: &App) -> bool {
        self.chat && self.no_chat(cx).is_none()
    }

    /// 终端：这个程序的模型、思考深度能不能在交互会话里指定（[`Program::term_model`]；OpenCode 指定
    /// 模型只能用 `run`，运行完就退出，不是会话）。
    fn takes_model(&self, cx: &App) -> bool {
        self.program(cx).is_some_and(Program::term_model)
    }

    /// 会话实际开在哪台电脑上：选了仓库按仓库，没选是窗口的主机。
    fn target(&self) -> String {
        match &self.repo {
            Some(entry) => fr_ui::machines::machine_of(entry).to_string(),
            None => self.host.clone(),
        }
    }

    /// 能写第一句话：对话会话都能；终端要选了程序。
    fn takes_text(&self, cx: &App) -> bool {
        self.chat_on(cx) || self.preset.is_some()
    }

    /// 按快捷键带来的 `start` 选程序（没有是只开 shell）。
    pub fn pick_start(&mut self, start: Option<&Start>, cx: &mut Context<Self>) {
        let id = start.and_then(|start| {
            presets::all(&self.target(), cx)
                .into_iter()
                .find(|preset| preset.name == start.name && preset.run() == start.command)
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
        let next = (id.as_ref()).and_then(|id| {
            let all = presets::all(&self.target(), cx);
            all.into_iter().find(|preset| preset.id == *id)
        });
        self.keep_runner(next.as_ref(), cx);
        self.preset = id;
        self.menu.hide();
        // 换了程序再读一次模型列表（上次失败的也借此重试）
        self.looked = None;
        // 各个程序记各自上次选的模型、思考深度
        let form = self.app.read(cx).host_view(&self.host).form;
        let remembered = |map: &std::collections::BTreeMap<String, (String, String)>| {
            self.preset
                .as_ref()
                .and_then(|id| map.get(id).cloned())
                .unwrap_or_default()
        };
        (self.model, self.effort) = remembered(&form.models);
        (self.chat_model, self.chat_effort) = remembered(&form.chat_models);
        self.chat_tier = self
            .preset
            .as_ref()
            .and_then(|id| form.chat_tiers.get(id).cloned())
            .unwrap_or_default();
        self.chat_mode = self
            .preset
            .as_ref()
            .and_then(|id| form.chat_modes.get(id).cloned())
            .unwrap_or_default();
        cx.notify();
    }

    fn set_chat(&mut self, chat: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.chat = chat;
        self.menu.hide();
        self.focus_input(window, cx);
        cx.notify();
    }

    // ---------- 对话会话的模型、思考深度 ----------

    /// 主机上这个程序的能力（模型、思考深度）；还没问过是 None。
    fn caps(&self, cx: &App) -> Option<CapsState> {
        let agent = self.agent(cx)?;
        let command = self.chosen(cx)?.chat_command();
        chat_caps::get(&self.target(), agent, &command, cx)
    }

    /// 开成对话时，主机上还没问过这个程序的能力就去问（连着才问，连上后重画再来）。读失败记在全局：
    /// 这一页打开后再重读一次，不然关了再开也一直是失败（只重读一次，不在每次重画时反复读）。
    fn sync_caps(&mut self, cx: &mut Context<Self>) {
        if !self.chat_on(cx) {
            return;
        }
        let failed = match self.caps(cx) {
            None => false,
            Some(CapsState::Failed(_)) => true,
            Some(_) => return,
        };
        let (Some(agent), Some(preset)) = (self.agent(cx), self.chosen(cx)) else {
            return;
        };
        let target = self.target();
        let Some(conn) = self.app.read(cx).live_conn(&target) else {
            return;
        };
        let command = preset.chat_command();
        if failed {
            let tried = (agent, command.clone());
            if self.caps_retried.contains(&tried) {
                return;
            }
            self.caps_retried.push(tried);
        }
        cx.defer(move |cx| chat_caps::load(conn, &target, agent, &command, false, cx));
    }

    /// 「重新读取」：模型列表读失败时再去主机上问一次。
    fn reload_caps(&mut self, cx: &mut Context<Self>) {
        let (Some(agent), Some(preset)) = (self.agent(cx), self.chosen(cx)) else {
            return;
        };
        let target = self.target();
        let Some(conn) = self.app.read(cx).live_conn(&target) else {
            return;
        };
        let command = preset.chat_command();
        chat_caps::load(conn, &target, agent, &command, true, cx);
    }

    /// 对话会话现在选的模型：选过的（还在列表里），不然是程序的默认。
    fn chat_model_in<'a>(&self, caps: &'a Caps) -> Option<&'a Model> {
        caps.model(&self.chat_model)
            .or_else(|| caps.models.iter().find(|model| model.default))
            .or_else(|| caps.models.first())
    }

    /// 对话会话现在选的思考深度：选过的（这个模型有这一档），不然是默认（空的）。
    fn chat_effort_in(&self, model: &Model) -> String {
        match effort_levels(model).contains(&self.chat_effort) {
            true => self.chat_effort.clone(),
            false => String::new(),
        }
    }

    fn pick_chat_model(&mut self, id: String, cx: &mut Context<Self>) {
        self.chat_model = id;
        cx.notify();
    }

    fn pick_chat_effort(&mut self, level: String, cx: &mut Context<Self>) {
        self.chat_effort = level;
        cx.notify();
    }

    /// 对话会话的速度档（模型有速度档时）：选过的（这个模型有这一档），不然是程序设置里的，都没有是标准。
    fn chat_tier_in(&self, model: &Model, caps: &Caps) -> String {
        picker::tier_in(model, &self.chat_tier, &caps.tier)
    }

    fn pick_chat_tier(&mut self, tier: String, cx: &mut Context<Self>) {
        self.chat_tier = tier;
        cx.notify();
    }

    /// 对话会话现在的模式：选过的（程序有这一种），不然是没选时用的；空的照预设的命令，说不出是哪种。
    fn chat_mode_in(&self, caps: &Caps) -> String {
        match caps.modes.iter().any(|mode| mode.id == self.chat_mode) {
            true => self.chat_mode.clone(),
            false => fr_core::agent::open_mode(&caps.modes).to_string(),
        }
    }

    /// 交给程序的模式，见 [`mode_choice`]。
    fn chat_mode_used(&self, cx: &App) -> String {
        match self.caps(cx) {
            Some(CapsState::Ready(caps)) => mode_choice(Some(&caps), &self.chat_mode),
            _ => mode_choice(None, &self.chat_mode),
        }
    }

    fn pick_chat_mode(&mut self, id: &str, cx: &mut Context<Self>) {
        self.chat_mode = id.to_string();
        cx.notify();
    }

    /// 交给程序的模型、思考深度，和弹层显示的一致：记着的模型已不在列表里的不发（用程序的默认），思考
    /// 深度只发显示的那个模型有的一档。模型列表还没读到时照记着的发。
    fn chat_used(&self, cx: &App) -> (String, String) {
        match self.caps(cx) {
            Some(CapsState::Ready(caps)) => chat_choice(&caps, &self.chat_model, &self.chat_effort),
            _ => (self.chat_model.clone(), self.chat_effort.clone()),
        }
    }

    /// 交给程序的速度档：选过、这个模型也有的；别的空着，用程序设置里的。
    fn chat_tier_used(&self, cx: &App) -> String {
        let Some(CapsState::Ready(caps)) = self.caps(cx) else {
            return self.chat_tier.clone();
        };
        let has = self.chat_model_in(&caps).is_some_and(|model| {
            picker::tier_choices(model)
                .iter()
                .any(|tier| tier.id == self.chat_tier)
        });
        match has {
            true => self.chat_tier.clone(),
            false => String::new(),
        }
    }

    // ---------- 开始 ----------

    /// 回车、点发送键。
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let preset = self.chosen(cx);
        let Ok(runner) = self.runner_picked(preset.as_ref(), window, cx) else {
            return;
        };
        let text = match self.takes_text(cx) {
            true => self.input.read(cx).value().trim().to_string(),
            false => String::new(),
        };
        let drafts = match self.takes_text(cx) {
            true => self.drafts.read(cx).0.clone(),
            false => Vec::new(),
        };
        let chat = match (self.chat_on(cx), self.agent(cx), &preset) {
            (true, Some(agent), Some(preset)) => {
                let (model, effort) = self.chat_used(cx);
                Some(ChatBegin {
                    agent,
                    command: preset.chat_command(),
                    // 总是写明：主机按命令找预设，两个预设的命令一样时会认错
                    runner: Some(runner.clone().unwrap_or_else(Picked::none)),
                    model,
                    effort,
                    tier: self.chat_tier_used(cx),
                    mode: self.chat_mode_used(cx),
                    text: text.clone(),
                })
            }
            _ => None,
        };
        let (start, first) = match (&chat, &preset) {
            (Some(_), _) | (None, None) => (None, None),
            (None, Some(preset)) => {
                let program = Program::with_args_on(&self.on(cx), &preset.run());
                let (model, effort) = match self.takes_model(cx) {
                    true => (self.model.as_str(), self.effort_used(cx)),
                    false => ("", ""),
                };
                let launch =
                    task::compose(&preset.run(), program, model, effort, Confirm::default());
                let start = Start {
                    command: launch.command.clone(),
                    runner,
                    ..Start::of(preset)
                };
                let repo_vars = presets::repo_vars_in(&launch.command);
                let first = (!text.is_empty() || !drafts.is_empty()).then_some(TermLaunch {
                    launch,
                    prompt: text.clone(),
                    repo_vars,
                });
                (Some(start), first)
            }
        };
        log::info!(
            "新建会话页：开始（{}，{} 个字，{} 个附件）",
            if chat.is_some() { "对话" } else { "终端" },
            text.chars().count(),
            drafts.len()
        );
        self.remember(cx);
        self.menu.hide();
        let place = self.place(cx);
        cx.emit(NewSessionEvent::Begin(Box::new(Begin {
            repo: self.repo.clone(),
            start,
            first,
            drafts,
            chat,
            place,
        })));
    }

    /// 记住这次选的：仓库、程序、对话还是终端、各程序的模型、思考深度、速度档和模式。
    fn remember(&mut self, cx: &mut Context<Self>) {
        let is_repo = self
            .repo
            .as_ref()
            .is_some_and(|entry| scope::candidates(self.app.read(cx), &self.host).contains(entry));
        let (repo, id, chat) = (self.repo.clone(), self.preset.clone(), self.chat);
        let models = (self.model.clone(), self.effort.clone());
        let chat_models = (self.chat_model.clone(), self.chat_effort.clone());
        let chat_tier = self.chat_tier.clone();
        let chat_mode = self.chat_mode.clone();
        let boxes = self.runner.read(cx).boxes();
        let remember = |map: &mut std::collections::BTreeMap<String, (String, String)>,
                        id: &str,
                        pair: (String, String)| {
            match pair.0.is_empty() && pair.1.is_empty() {
                true => drop(map.remove(id)),
                false => drop(map.insert(id.to_string(), pair)),
            }
        };
        self.app.update(cx, |app, cx| {
            app.edit_host_view(&self.host, cx, |view| {
                let form = &mut view.form;
                form.repo = Some(repo.as_ref().map(|r| r.path.clone()).unwrap_or_default());
                form.repo_entry = repo.clone();
                form.preset = Some(id.clone().unwrap_or_default());
                form.terminal = !chat;
                form.boxes = boxes;
                if let Some(id) = &id {
                    remember(&mut form.models, id, models);
                    remember(&mut form.chat_models, id, chat_models);
                    match chat_tier.is_empty() {
                        true => drop(form.chat_tiers.remove(id)),
                        false => drop(form.chat_tiers.insert(id.clone(), chat_tier)),
                    }
                    match chat_mode.is_empty() {
                        true => drop(form.chat_modes.remove(id)),
                        false => drop(form.chat_modes.insert(id.clone(), chat_mode)),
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
    }

    /// 终端：命令里带的思考深度。模型名里已经带了档位的（Antigravity CLI）不另加。
    fn effort_used(&self, cx: &App) -> &str {
        let in_model = self
            .program(cx)
            .and_then(|program| program.effort_in_model(&self.model));
        let flag = self.program(cx).is_none_or(Program::term_effort);
        match in_model {
            Some(_) => "",
            None if !flag => "",
            None => &self.effort,
        }
    }

    /// 终端能选的模型：(填进命令的名字, 显示的名字)，和列表上方的一句（读取中、失败）。Claude Code
    /// 是内置的别名，别的读主机上的。
    fn model_choices(&self, cx: &App) -> (Vec<(String, String)>, Option<SharedString>) {
        let Some(preset) = self.chosen(cx) else {
            return (Vec::new(), None);
        };
        match Program::with_args_on(&self.on(cx), &preset.run()) {
            Some(program) if !program.lists_models() => (
                fr_tasks::tasks::editor::claude_aliases()
                    .iter()
                    .map(|(id, name, _)| (id.to_string(), name.to_string()))
                    .collect(),
                None,
            ),
            Some(program) => {
                match self
                    .app
                    .read(cx)
                    .task_models(&self.target(), program, &preset.run())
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

    /// 终端：去主机上读模型列表，选的程序变了才读。画的时候看，推到这一轮之后去做。
    fn sync_models(&mut self, cx: &mut Context<Self>) {
        if self.chat_on(cx) {
            return;
        }
        let now = self.chosen(cx).and_then(|preset| {
            let program = Program::with_args_on(&self.on(cx), &preset.run());
            let program = program.filter(|p| p.lists_models())?;
            Some((program, preset.command))
        });
        if self.looked == now || !self.takes_model(cx) {
            return;
        }
        let (app, host) = (self.app.clone(), self.target());
        // 连接还没就绪时读不了：不记成「读过」，连上后重画再来
        if app.read(cx).live_conn(&host).is_none() {
            return;
        }
        self.looked = now.clone();
        cx.defer(move |cx| {
            if let Some((program, command)) = now {
                app.update(cx, |app, cx| {
                    let failed = matches!(
                        app.task_models(&host, program, &command),
                        Some(Models::Failed(_))
                    );
                    app.load_task_models(&host, program, &command, failed, cx)
                });
            }
        });
    }

    // ---------- 附件 ----------

    fn add_attachments(
        &mut self,
        items: Vec<fr_term::terminal::Attachment>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() || !self.takes_text(cx) {
            return;
        }
        let added: Vec<Draft> = items.into_iter().map(Draft::new).collect();
        self.drafts.update(cx, |drafts, cx| {
            drafts.0.extend(added);
            cx.notify();
        });
        cx.notify();
    }

    fn add_files(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let items = paths
            .into_iter()
            .map(fr_term::terminal::Attachment::File)
            .collect();
        self.add_attachments(items, cx);
    }

    /// 点了回形针：选文件，附到输入框里。
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            this.update(cx, |this, cx| this.add_files(paths, cx)).ok();
        })
        .detach();
    }

    /// 在输入框里粘贴：剪贴板里有图片、文件就附上（有字的话字照样贴进输入框）。返回粘贴是不是已经
    /// 处理完了（没有字要贴）。
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let files = attach::from_clipboard(item);
        if files.is_empty() {
            return false;
        }
        self.add_attachments(files, cx);
        !attach::has_text(item)
    }

    fn remove_draft(&mut self, at: usize, cx: &mut Context<Self>) {
        self.drafts.update(cx, |drafts, cx| {
            if at < drafts.0.len() {
                drafts.0.remove(at);
                cx.notify();
            }
        });
        cx.notify();
    }

    // ---------- 画 ----------

    fn sync_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let skills = || match self.caps(cx) {
            Some(CapsState::Ready(caps)) => caps.commands.iter().any(|command| command.skill),
            _ => false,
        };
        let text: SharedString = match (self.chat_on(cx), skills()) {
            (true, true) => tr("首条消息 · @ 文件 · $ 技能 · / 命令").into(),
            (true, false) => tr("首条消息 · @ 文件 · / 命令").into(),
            (false, _) => tr("首条消息（可留空，启动后发送）").into(),
        };
        if self.placeholder.as_ref() != Some(&text) {
            self.placeholder = Some(text.clone());
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    /// 左下角的「对话」「终端」（第六版 `.seg2`）。程序只能开终端、主机的 kuaid 太旧时「对话」灰着。
    fn render_mode(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        let lift = ui::tones(cx).lift;
        let chat_on = self.chat_on(cx);
        let why_not = self.no_chat(cx);
        let item =
            |id: &'static str, icon: IconName, label: &'static str, on: bool, enabled: bool| {
                // `label` 已经翻译过
                h_flex()
                    .id(id)
                    .test_support()
                    .h(px(28.))
                    .px(px(10.))
                    .gap(px(6.))
                    .rounded(px(7.))
                    .text_size(fonts::chat_px(13.))
                    .text_color(if on { fg } else { muted })
                    .when(on, |el| el.bg(lift))
                    .when(enabled && !on, |el| {
                        el.cursor_pointer().hover(|s| s.text_color(fg))
                    })
                    .when(!enabled, |el| el.opacity(0.4))
                    .child(Icon::new(icon).size(px(14.)))
                    .child(label)
            };
        let chat = item(
            "new-mode-chat",
            IconName::MessageSquare,
            tr("对话"),
            chat_on,
            why_not.is_none(),
        )
        .when_some(why_not.clone(), |el, why| {
            el.tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
        })
        .when(why_not.is_none(), |el| {
            el.on_click(cx.listener(|this, _, window, cx| this.set_chat(true, window, cx)))
        });
        let terminal = item(
            "new-mode-term",
            IconName::SquareTerminal,
            tr("终端"),
            !chat_on,
            true,
        )
        .on_click(cx.listener(|this, _, window, cx| this.set_chat(false, window, cx)));
        h_flex()
            .flex_none()
            .p(px(2.))
            .gap(px(2.))
            .mr(px(4.))
            .rounded(px(9.))
            .bg(hover)
            .child(chat)
            .child(terminal)
            .into_any_element()
    }

    /// 右下角的按钮（第六版 `.ctlb`）：对话是「图标 模型 思考深度」（不是标准速度时加个闪电），终端是
    /// 「图标 程序 模型」。点开选程序、模型、思考深度、速度。
    fn render_pick(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let chosen = self.chosen(cx);
        let content = match (&chosen, self.chat_on(cx)) {
            (Some(preset), true) => {
                let agent = self.agent(cx).unwrap_or_default();
                let (name, effort, tier) = match self.caps(cx) {
                    Some(CapsState::Ready(caps)) => match self.chat_model_in(&caps) {
                        Some(model) => {
                            let tier = match model.tiers.is_empty() {
                                true => String::new(),
                                false => self.chat_tier_in(model, &caps),
                            };
                            (model.label().to_string(), self.chat_effort_in(model), tier)
                        }
                        None => (program_name(preset, true), String::new(), String::new()),
                    },
                    _ => (program_name(preset, true), String::new(), String::new()),
                };
                h_flex()
                    .min_w_0()
                    .gap(px(7.))
                    .child(picker::chat_icon(agent, &preset.icon, preset.hue, 13., cx))
                    .child(div().min_w_0().truncate().child(name))
                    .when(!effort.is_empty(), |el| {
                        let effort = picker::effort_label(&effort);
                        el.child(div().flex_none().text_color(muted).child(effort))
                    })
                    .children(picker::tier_mark(&tier, cx))
            }
            (Some(preset), false) => {
                let color = presets::color(&preset.icon, preset.hue, cx);
                h_flex()
                    .min_w_0()
                    .gap(px(7.))
                    .child(presets::icon(&preset.icon).size(px(13.)).text_color(color))
                    .child(div().min_w_0().truncate().child(preset.name.clone()))
                    .when(self.takes_model(cx) && !self.model.is_empty(), |el| {
                        let model = self.model.clone();
                        el.child(div().min_w_0().truncate().text_color(muted).child(model))
                    })
            }
            (None, _) => h_flex()
                .gap(px(7.))
                .child(Icon::new(IconName::SquareTerminal).size(px(13.)))
                .child(tr("终端")),
        };
        let view = cx.entity().downgrade();
        // 模型多时有搜索框：打开就能打字，关上时清空
        let search = self.model_rows(cx) > picker::SEARCH_FROM;
        let (query, closed) = (self.model_query.clone(), view.clone());
        Popover::new("new-pick")
            .anchor(Anchor::BottomRight)
            .p_0()
            .when(search, |popover| {
                popover.track_focus(&self.model_query.focus_handle(cx))
            })
            .on_open_change(move |open, window, cx| {
                if !*open {
                    query.update(cx, |state, cx| state.set_value("", window, cx));
                    closed.update(cx, |this, _| this.search_focus = false).ok();
                }
            })
            // 名字太长时省略，发送按钮不被挤出去
            .trigger_style(StyleRefinement::default().min_w_0())
            .trigger(Trigger::new("new-pick-button", content.into_any_element()))
            .content(move |state, window, cx| {
                let popover = cx.entity();
                // 弹层这时正在更新：焦点句柄从这里拿，不能再读它
                let focus = state.focus_handle(cx);
                pick3(&view, &popover, focus, window, cx)
            })
            .into_any_element()
    }

    /// 对话的模式按钮（程序能切两种以上时，同对话页输入框旁的）：点开选模式。
    fn render_mode_pick(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.chat_on(cx) {
            return None;
        }
        let agent = self.agent(cx)?;
        let Some(CapsState::Ready(caps)) = self.caps(cx) else {
            // 没读到有哪些：写记着的那种，点了没有可选的
            return (!self.chat_mode.is_empty()).then(|| {
                let shown = picker::mode_trigger("new-mode", &self.chat_mode, "");
                shown.off().into_any_element()
            });
        };
        if picker::modes_of(&caps.modes).len() < 2 {
            return None;
        }
        let mode = self.chat_mode_in(&caps);
        let view = cx.entity().downgrade();
        Some(
            Popover::new("new-mode-pick")
                .anchor(Anchor::BottomRight)
                .p_0()
                .trigger(picker::mode_trigger("new-mode", &mode, tr("按预设")))
                .content(move |_, _, cx| {
                    let Some(this) = view.upgrade() else {
                        return div().into_any_element();
                    };
                    let Some(CapsState::Ready(caps)) = this.read(cx).caps(cx) else {
                        return div().into_any_element();
                    };
                    let current = this.read(cx).chat_mode_in(&caps);
                    let modes = picker::modes_of(&caps.modes);
                    let view = view.clone();
                    let on_pick: picker::OnMode = Rc::new(move |id, cx| {
                        view.update(cx, |this, cx| this.pick_chat_mode(id, cx)).ok();
                    });
                    div()
                        .w(px(300.))
                        .px(px(12.))
                        .pt(px(10.))
                        .pb(px(12.))
                        .child(picker::modes_section(
                            "new", agent, &current, &modes, on_pick, cx,
                        ))
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    /// 模型栏现在列着几个模型（够多时有搜索框）。
    fn model_rows(&self, cx: &App) -> usize {
        match self.chat_on(cx) {
            true => match self.caps(cx) {
                Some(CapsState::Ready(caps)) => caps.models.len(),
                _ => 0,
            },
            false if self.takes_model(cx) => self.model_choices(cx).0.len(),
            false => 0,
        }
    }

    /// 模型栏的搜索框里写的（没有搜索框时是空的：不筛）。
    fn model_filter(&self, cx: &App) -> String {
        match self.model_rows(cx) > picker::SEARCH_FROM {
            true => self.model_query.read(cx).value().trim().to_string(),
            false => String::new(),
        }
    }

    /// 输入框下面一行（第六版 `.where`）：仓库（点了弹选仓库的框）和它的分支；临时会话写「临时目录」。
    fn render_where(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        let app = self.app.read(cx);
        let known = scope::candidates(app, &self.host);
        let (chip, label, tail): (Div, SharedString, Option<AnyElement>) = match &self.repo {
            Some(entry) => {
                let name = app.repo_name(entry);
                let chip = ui::repo_chip(&name, 15., cx);
                let branch = (self.branch_of.as_ref())
                    .and_then(|branch_of| branch_of(entry, cx))
                    .filter(|branch| !branch.is_empty());
                let tail = match known.contains(entry) {
                    // 仓库：写分支（会话页知道的话），主机能开工作树的点开选在哪里工作
                    true => self.render_place(branch.clone(), cx).or_else(|| {
                        branch.map(|branch| {
                            h_flex()
                                .h(px(28.))
                                .px(px(8.))
                                .gap(px(6.))
                                .child(Icon::new(IconName::GitBranch).size(px(13.)))
                                .child(branch)
                                .into_any_element()
                        })
                    }),
                    // 不是仓库的目录：写完整路径
                    false => Some(
                        div()
                            .h(px(28.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .child(entry.path.clone())
                            .into_any_element(),
                    ),
                };
                (chip, name, tail)
            }
            None => (
                ui::temp_chip(15., cx),
                tr("临时会话").into(),
                Some(
                    div()
                        .h(px(28.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .child(tr("主机临时目录"))
                        .into_any_element(),
                ),
            ),
        };
        let repo = h_flex()
            .id("new-repo")
            .h(px(28.))
            .px(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(muted)
            .hover(|s| s.bg(hover).text_color(fg))
            .child(chip)
            .child(label)
            .child(Icon::new(IconName::ChevronDown).size(px(13.)))
            .tooltip(|window, cx| ui::tip(tr("仓库或目录"), window, cx))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(NewSessionEvent::PickRepo)));
        h_flex()
            .mt(px(10.))
            .mx(px(4.))
            .gap(px(4.))
            .flex_wrap()
            .text_size(fonts::chat_px(13.))
            .child(repo)
            .children(tail.map(|tail| {
                // 高度、边距各自带着：「在哪里工作」那块悬停时铺底色，要和字对齐
                h_flex().min_w_0().text_color(muted).child(tail)
            }))
            .children(self.render_runner(cx))
            .into_any_element()
    }
}

impl MenuHost for NewSession {
    fn token_menu(&mut self) -> &mut TokenMenu {
        &mut self.menu
    }

    fn menu_input(&self) -> &Entity<TextareaState> {
        &self.input
    }

    fn menu_enabled(&self, cx: &App) -> bool {
        self.chat_on(cx)
    }

    fn menu_commands(&self, cx: &App) -> Vec<fr_core::agent::Command> {
        match self.caps(cx) {
            Some(CapsState::Ready(caps)) => caps.commands,
            _ => Vec::new(),
        }
    }

    fn menu_conn(&self, cx: &App) -> Option<std::sync::Arc<fr_channel::Connection>> {
        self.app.read(cx).live_conn(&self.target())
    }

    /// 选了仓库（目录）才找；临时会话的目录开始时才建。
    fn menu_files(&self, _: &App) -> Option<String> {
        let repo = self.repo.as_ref()?;
        Some(match &self.spot {
            Spot::Tree(path, _) => path.clone(),
            _ => repo.path.clone(),
        })
    }

    fn menu_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_input(window, cx);
    }
}

impl Render for NewSession {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_runner(window, cx);
        self.sync_models(cx);
        self.sync_caps(cx);
        self.sync_placeholder(window, cx);
        // 弹层里换的程序读到了模型列表、有了搜索框：焦点给它
        if self.search_focus && self.model_rows(cx) > picker::SEARCH_FROM {
            self.search_focus = false;
            cx.defer_in(window, |this, window, cx| {
                this.model_query
                    .update(cx, |state, cx| state.focus(window, cx))
            });
        }
        let theme = cx.theme();
        let (border, bg, muted, fg, hover) = (
            theme.border,
            theme.background,
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
        );
        let tones = ui::tones(cx);
        let takes_text = self.takes_text(cx);
        let focused = self.input.focus_handle(cx).is_focused(window);
        let view = cx.entity().downgrade();
        // 写不了第一句话时（只开 shell、kuaid 太旧）框里写一句会怎样
        let body: AnyElement = match takes_text {
            true => Textarea::new(&self.input)
                .appearance(false)
                .bordered(false)
                .w_full()
                .p_0()
                .text_size(fonts::chat_px(15.))
                .aria_label(self.placeholder.clone().unwrap_or_default())
                .on_paste({
                    let view = view.clone();
                    move |item, _, cx| {
                        view.update(cx, |this, cx| this.paste(item, cx))
                            .unwrap_or(false)
                    }
                })
                .into_any_element(),
            false => {
                let app = self.app.read(cx);
                let text = match &self.repo {
                    Some(entry) => tf!("在 {repo} 中打开终端。", repo = app.repo_name(entry)),
                    None => tr("在临时目录中打开终端。").to_string(),
                };
                div()
                    .min_h(px(66.))
                    .text_size(fonts::chat_px(15.))
                    .text_color(muted)
                    .child(text)
                    .into_any_element()
            }
        };
        let drafts = {
            let list = self.drafts.read(cx).0.clone();
            let view = view.clone();
            attach::strip(
                "new-draft",
                &list,
                {
                    let view = view.clone();
                    move |at, _, cx| {
                        view.update(cx, |this, cx| this.remove_draft(at, cx)).ok();
                    }
                },
                move |image, _, cx| {
                    view.update(cx, |this, cx| {
                        this.zoom = Some(image);
                        cx.notify();
                    })
                    .ok();
                },
                cx,
            )
        };
        let clip = takes_text.then(|| {
            div()
                .id("new-attach")
                .flex_none()
                .size(px(28.))
                .rounded(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .cursor_pointer()
                .hover(|s| s.bg(hover).text_color(fg))
                .child(Icon::new(IconName::Paperclip).size(px(16.)))
                .tooltip(|window, cx| ui::tip(tr("添加图片或文件"), window, cx))
                .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
        });
        let send = div()
            .id("new-begin")
            .test_support()
            .size(px(32.))
            .flex_none()
            .ml(px(4.))
            .rounded_full()
            .bg(tones.send)
            .text_color(fg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .child(Icon::new(IconName::ArrowUp).size(px(16.)))
            .tooltip(|window, cx| ui::tip(tr("开始（Enter）"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.begin(window, cx)));
        let menu = menu::render(self, menu::Side::Below, cx);
        let card = v_flex()
            .relative()
            .w_full()
            .pt(px(14.))
            .px(px(16.))
            .pb(px(10.))
            .rounded(px(18.))
            .border_1()
            .border_color(if focused { tones.line_strong } else { border })
            .bg(tones.card)
            .child(fr_ui::plugin_work::floor())
            .children(menu)
            .children(drafts)
            .child(body)
            .child(
                h_flex()
                    .gap(px(4.))
                    .mt(px(4.))
                    .children(clip)
                    .child(self.render_mode(cx))
                    .child(div().flex_1())
                    .children(self.render_mode_pick(cx))
                    .child(self.render_pick(cx))
                    .child(send),
            );
        let zoom = self.zoom.clone().map(|image| {
            let view = cx.weak_entity();
            attach::zoom("new-zoom", image, move |_, cx| {
                view.update(cx, |this, cx| {
                    this.zoom = None;
                    cx.notify();
                })
                .ok();
            })
        });
        let page = div()
            .id("new-session")
            .track_focus(&self.focus)
            .size_full()
            .overflow_y_scroll()
            .bg(bg)
            .flex()
            .flex_col()
            .justify_center()
            // 弹着 `/ $ @` 菜单时：上下、回车、Tab、Esc 归菜单
            .map(|el| menu::keys(el, cx))
            // 没有输入框时回车也开始；Esc 回到会话
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" if this.zoom.take().is_some() => cx.notify(),
                    "escape" => cx.emit(NewSessionEvent::Cancel),
                    "enter" if !this.takes_text(cx) => this.begin(window, cx),
                    _ => {}
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx);
            }))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(COLUMN + 48.))
                    .mx_auto()
                    .px(px(24.))
                    .pt(px(24.))
                    .pb(px(84.))
                    .child(
                        div()
                            .ml(px(6.))
                            .mb(px(18.))
                            .text_size(fonts::chat_px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr("新建会话")),
                    )
                    .child(card)
                    .child(self.render_where(cx)),
            );
        div().size_full().relative().child(page).children(zoom)
    }
}

/// 选程序、模型、思考深度的弹层（第六版 `.pick3`）：三栏。选程序、模型不关弹层，选了思考深度关。
/// `popover_focus` 是弹层自己的焦点。
fn pick3(
    view: &WeakEntity<NewSession>,
    popover: &Entity<PopoverState>,
    popover_focus: FocusHandle,
    _: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(entity) = view.upgrade() else {
        return div().into_any_element();
    };
    let this = entity.read(cx);
    let theme = cx.theme();
    let border = theme.border;
    let chat_on = this.chat_on(cx);
    let now = this.preset.clone();
    let host = this.on(cx);
    let list: Vec<Preset> = presets::all(&this.target(), cx)
        .into_iter()
        .filter(|preset| preset.shown || Some(&preset.id) == now.as_ref())
        .collect();
    let pick_preset = |id: Option<String>| {
        let (view, popover_focus) = (view.clone(), popover_focus.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let id = id.clone();
            view.update(cx, |this, cx| {
                if this.preset == id {
                    return;
                }
                // 换了程序，模型列表换了：搜索框清空。焦点可能在搜索框里，新程序的模型少、没有
                // 搜索框时焦点交给弹层（不然 Esc 关不掉）
                this.model_query
                    .update(cx, |state, cx| state.set_value("", window, cx));
                this.pick_preset(id, cx);
                let search = this.model_rows(cx) > picker::SEARCH_FROM;
                match search {
                    true => this
                        .model_query
                        .update(cx, |state, cx| state.focus(window, cx)),
                    false => popover_focus.focus(window, cx),
                }
                // 列表可能还在读：读到后再看要不要给搜索框（见 `render`）
                this.search_focus = !search;
            })
            .ok();
        }
    };
    // 程序：只能开终端的写个「终端」
    let terminal_tag = |cx: &App| {
        div()
            .ml_auto()
            .flex_none()
            .text_size(fonts::chat_px(11.5))
            .text_color(ui::tones(cx).dim)
            .child(tr("终端"))
    };
    let marks = runner::on_host(this.app.read(cx), &this.target()).runners;
    let mut programs = v_flex()
        .id("new-pick-programs")
        .p(px(6.))
        .max_h(px(360.))
        .overflow_y_scroll();
    for (index, preset) in list.iter().enumerate() {
        let color = presets::color(&preset.icon, preset.hue, cx);
        let chats = preset.chat_program(&host).is_some();
        let on = now.as_ref() == Some(&preset.id);
        // 选着运行环境：命令放不进去的不能选
        let bound = this.bound(preset, cx);
        let inside = marks.mark(preset.runner.as_ref());
        programs = programs.child(
            picker::row(("new-pick-program", index), bound.is_none(), on, cx)
                .test_support()
                .aria_label(program_name(preset, chat_on))
                .child(presets::icon(&preset.icon).size(px(13.)).text_color(color))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(program_name(preset, chat_on)),
                )
                .when_some(inside, |el, mark| {
                    el.child(div().ml_auto().child(runner::icon(
                        ("new-pick-runner", index),
                        &mark,
                        cx,
                    )))
                })
                .when(!chats, |el| {
                    el.child(terminal_tag(cx).when(preset.runner.is_some(), |tag| tag.ml(px(2.))))
                })
                // 有「终端」两个字时勾跟在它后面
                .when(on, |el| {
                    let after = !chats || preset.runner.is_some();
                    el.child(picker::check(cx).when(after, |check| check.ml(px(2.))))
                })
                .when_some(bound.clone(), |el, why| {
                    el.tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
                })
                .when(bound.is_none(), |el| {
                    el.on_click(pick_preset(Some(preset.id.clone())))
                }),
        );
    }
    // 只开 shell
    programs = programs.child(
        picker::row("new-pick-shell", true, now.is_none(), cx)
            .child(Icon::new(IconName::SquareTerminal).size(px(13.)))
            .child(tr("终端"))
            .when(now.is_none(), |el| el.child(picker::check(cx)))
            .on_click(pick_preset(None)),
    );
    let (models, efforts, first) = match chat_on {
        true => chat_columns(view, popover, this, cx),
        false => terminal_columns(view, popover, this, cx),
    };
    let search = this.model_rows(cx) > picker::SEARCH_FROM;
    let models = v_flex()
        .when(search, |el| {
            el.child(picker::search_box(&this.model_query, cx))
        })
        .child(models);
    // 搜索框里按 Enter：选第一个（输入框先处理按键动作，在捕获阶段截下）
    let enter = {
        let view = view.clone();
        move |_: &InputEnter, _: &mut Window, cx: &mut App| {
            let Some(id) = first.clone() else {
                return;
            };
            cx.stop_propagation();
            view.update(cx, |this, cx| match chat_on {
                true => this.pick_chat_model(id, cx),
                false => {
                    this.model = id;
                    cx.notify();
                }
            })
            .ok();
        }
    };
    v_flex()
        .w(px(640.))
        .when(search, |el| el.capture_action(enter))
        .child(
            h_flex()
                // 三栏一样高：中间两条分隔线画到底
                .items_stretch()
                .child(
                    v_flex()
                        .w(px(170.))
                        .flex_none()
                        .child(picker::column_head(tr("程序"), None, cx))
                        .child(programs),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .border_l_1()
                        .border_color(border)
                        .child(picker::column_head(tr("模型"), None, cx))
                        .child(models),
                )
                .child(
                    v_flex()
                        .w(px(150.))
                        .flex_none()
                        .border_l_1()
                        .border_color(border)
                        .child(picker::column_head(tr("思考深度"), None, cx))
                        .child(efforts),
                ),
        )
        .into_any_element()
}

/// 模型栏、思考深度栏，和搜索框里按 Enter 时选的那个模型（筛出来的第一个）。
type Columns = (AnyElement, AnyElement, Option<String>);

/// 对话会话的模型、思考深度（和速度）两栏：主机上的程序报的。
fn chat_columns(
    view: &WeakEntity<NewSession>,
    popover: &Entity<PopoverState>,
    this: &NewSession,
    cx: &App,
) -> Columns {
    let agent = this.agent(cx).unwrap_or_default();
    let (icon, hue) = (this.chosen(cx))
        .map(|preset| (preset.icon, preset.hue))
        .unwrap_or_default();
    let mut models = v_flex()
        .id("new-pick-models")
        .p(px(6.))
        .max_h(picker::list_high(this.model_rows(cx) > picker::SEARCH_FROM))
        .overflow_y_scroll();
    let mut efforts = v_flex().p(px(6.));
    let caps = match this.caps(cx) {
        Some(CapsState::Ready(caps)) => caps,
        Some(CapsState::Failed(err)) => {
            let text = tf!("模型列表读取失败：{err}", err);
            let view = view.clone();
            let reload = div()
                .id("new-caps-reload")
                .px(px(10.))
                .pb(px(7.))
                .text_size(fonts::chat_px(13.))
                .text_color(cx.theme().primary)
                .cursor_pointer()
                .hover(|s| s.underline())
                .child(tr("重新读取"))
                .on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.reload_caps(cx)).ok();
                });
            return (
                models
                    .child(picker::empty(text, cx))
                    .child(reload)
                    .into_any_element(),
                efforts.child(picker::empty("—", cx)).into_any_element(),
                None,
            );
        }
        // 正在问，或者还没连上主机
        _ => {
            return (
                models
                    .child(picker::empty(tr("正在读取模型列表…"), cx))
                    .into_any_element(),
                efforts.child(picker::empty("—", cx)).into_any_element(),
                None,
            );
        }
    };
    let current = this.chat_model_in(&caps).cloned();
    let query = this.model_filter(cx);
    let shown: Vec<(usize, &Model)> = caps
        .models
        .iter()
        .enumerate()
        .filter(|(_, model)| picker::model_hit(&query, &model.id, &model.name, &model.detail))
        .collect();
    if caps.models.is_empty() {
        models = models.child(picker::empty(tr("无模型可选"), cx));
    } else if shown.is_empty() {
        models = models.child(picker::empty(tr("没有匹配的模型"), cx));
    }
    let first = shown.first().map(|(_, model)| model.id.clone());
    for &(index, model) in &shown {
        let on = current.as_ref().is_some_and(|now| now.id == model.id);
        let id = model.id.clone();
        let view = view.clone();
        models = models.child(
            picker::row(("new-pick-model", index), true, on, cx)
                .child(picker::chat_icon(agent, &icon, hue, 13., cx))
                .child(div().flex_none().child(model.label().to_string()))
                .when(!model.detail.is_empty(), |el| {
                    el.child(picker::sub(model.detail.clone(), cx))
                })
                .when(on, |el| el.child(picker::check(cx)))
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    view.update(cx, |this, cx| this.pick_chat_model(id, cx))
                        .ok();
                }),
        );
    }
    let levels = current.as_ref().map(effort_levels).unwrap_or_default();
    if levels.is_empty() {
        efforts = efforts.child(picker::empty("—", cx));
    }
    let effort = current
        .as_ref()
        .map(|model| this.chat_effort_in(model))
        .unwrap_or_default();
    for level in levels {
        let on = level == effort;
        let (view, popover) = (view.clone(), popover.downgrade());
        let value = level.clone();
        efforts = efforts.child(
            picker::row(
                SharedString::from(format!("new-effort-{level}")),
                true,
                on,
                cx,
            )
            .child(picker::effort_label(&level))
            .when(on, |el| el.child(picker::check(cx)))
            .on_click(move |_, window, cx| {
                let value = value.clone();
                view.update(cx, |this, cx| this.pick_chat_effort(value, cx))
                    .ok();
                popover
                    .update(cx, |popover, cx| popover.dismiss(window, cx))
                    .ok();
            }),
        );
    }
    // 速度：选了不关弹层（和选模型一样，常和思考深度一起选）
    let tiers = picker::tier_rows(&caps.models, current.as_ref());
    if !tiers.is_empty() {
        let now = current
            .as_ref()
            .map(|model| this.chat_tier_in(model, &caps))
            .unwrap_or_default();
        let view = view.clone();
        let on_pick = Rc::new(move |id: String, _: &mut Window, cx: &mut App| {
            view.update(cx, |this, cx| this.pick_chat_tier(id, cx)).ok();
        });
        efforts = efforts.child(picker::tier_section("new", &tiers, &now, on_pick, cx));
    }
    (models.into_any_element(), efforts.into_any_element(), first)
}

/// 终端的模型、思考深度两栏：命令的参数（Claude Code 是别名，别的读主机上的）。
fn terminal_columns(
    view: &WeakEntity<NewSession>,
    popover: &Entity<PopoverState>,
    this: &NewSession,
    cx: &App,
) -> Columns {
    let mut models = v_flex()
        .id("new-pick-models")
        .p(px(6.))
        .max_h(picker::list_high(this.model_rows(cx) > picker::SEARCH_FROM))
        .overflow_y_scroll();
    let mut efforts = v_flex().p(px(6.));
    if !this.takes_model(cx) {
        return (
            models
                .child(picker::empty(tr("无模型可选"), cx))
                .into_any_element(),
            efforts.child(picker::empty("—", cx)).into_any_element(),
            None,
        );
    }
    let (choices, note) = this.model_choices(cx);
    let query = this.model_filter(cx);
    let all = choices.len();
    let choices: Vec<(String, String)> = choices
        .into_iter()
        .filter(|(id, name)| picker::model_hit(&query, id, name, ""))
        .collect();
    let first = choices.first().map(|(id, _)| id.clone());
    let now = this.model.clone();
    let pick_model = |model: String| {
        let view = view.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            let model = model.clone();
            view.update(cx, |this, cx| {
                this.model = model;
                cx.notify();
            })
            .ok();
        }
    };
    // 搜索时只列对得上的
    let filtering = !query.is_empty();
    if !filtering {
        models = models.child(
            picker::row("new-pick-model-default", true, now.is_empty(), cx)
                .child(tr("默认"))
                .when(now.is_empty(), |el| el.child(picker::check(cx)))
                .on_click(pick_model(String::new())),
        );
    } else if choices.is_empty() && all > 0 {
        models = models.child(picker::empty(tr("没有匹配的模型"), cx));
    }
    // 上次选的不在列表里（列表还没读到、主机上没有了）：照样列出来，看得出选的是它
    let mut rows = choices;
    if !filtering && !now.is_empty() && !rows.iter().any(|(id, _)| *id == now) {
        rows.insert(0, (now.clone(), String::new()));
    }
    for (index, (id, name)) in rows.into_iter().enumerate() {
        let on = id == now;
        models = models.child(
            picker::row(("new-pick-model", index), true, on, cx)
                .child(
                    div()
                        .flex_none()
                        .font_family(fonts::mono())
                        .text_size(fonts::chat_px(13.))
                        .child(id.clone()),
                )
                .when(!name.is_empty() && name != id, |el| {
                    el.child(picker::sub(name, cx))
                })
                .when(on, |el| el.child(picker::check(cx)))
                .on_click(pick_model(id)),
        );
    }
    if let Some(note) = note {
        models = models.child(picker::empty(note, cx));
    }
    let in_model = this
        .program(cx)
        .and_then(|program| program.effort_in_model(&this.model));
    if in_model.is_some() {
        efforts = efforts.child(picker::empty(tr("模型名称已含思考深度。"), cx));
        return (models.into_any_element(), efforts.into_any_element(), first);
    }
    if let Some(program) = this.program(cx).filter(|program| !program.term_effort()) {
        let note = tf!("{program} 不支持指定思考深度。", program = program.name);
        efforts = efforts.child(picker::empty(note, cx));
        return (models.into_any_element(), efforts.into_any_element(), first);
    }
    for effort in std::iter::once("").chain(EFFORTS) {
        let on = this.effort == effort;
        let (view, popover) = (view.clone(), popover.downgrade());
        let value = effort.to_string();
        efforts = efforts.child(
            picker::row(
                SharedString::from(format!("new-effort-{effort}")),
                true,
                on,
                cx,
            )
            .child(picker::effort_label(effort))
            .when(on, |el| el.child(picker::check(cx)))
            .on_click(move |_, window, cx| {
                let value = value.clone();
                view.update(cx, |this, cx| {
                    this.effort = value;
                    cx.notify();
                })
                .ok();
                popover
                    .update(cx, |popover, cx| popover.dismiss(window, cx))
                    .ok();
            }),
        );
    }
    (models.into_any_element(), efforts.into_any_element(), first)
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::{RepoEntry, SessionForm};

    use super::{chat_choice, merge_prompt, mode_choice, restore_entry, restore_path};

    #[test]
    fn 对话会话发的模型和思考深度跟显示的一致() {
        use fr_core::agent::{Caps, Model};
        let model = |id: &str, efforts: &[&str], default: bool| Model {
            id: id.into(),
            efforts: efforts.iter().map(|e| e.to_string()).collect(),
            default,
            ..Default::default()
        };
        let caps = Caps {
            models: vec![
                model("a", &["low", "high"], true),
                model("b", &["low"], false),
            ],
            ..Default::default()
        };
        let pair = |model: &str, effort: &str| chat_choice(&caps, model, effort);
        assert_eq!(pair("b", "low"), ("b".into(), "low".into()));
        // 记着的模型下架了：显示默认的 a，不发旧名字；思考深度照 a 的
        assert_eq!(pair("gone", "high"), (String::new(), "high".into()));
        // 这个模型没有这一档：不发
        assert_eq!(pair("b", "high"), ("b".into(), String::new()));
    }

    #[test]
    fn 没读到程序有哪些模式时照记着的发() {
        use fr_core::agent::{Caps, Mode};
        let caps = Caps {
            modes: vec![Mode {
                id: "plan".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(mode_choice(Some(&caps), "plan"), "plan");
        assert_eq!(mode_choice(Some(&caps), "gone"), "");
        assert_eq!(mode_choice(None, "plan"), "plan");
    }

    #[test]
    fn 启动失败放回首条消息时不盖掉新写的() {
        assert_eq!(merge_prompt("", "原来的"), "原来的");
        assert_eq!(merge_prompt("  ", "原来的"), "原来的");
        assert_eq!(merge_prompt("新写的", ""), "新写的");
        assert_eq!(merge_prompt("新写的\n", "原来的"), "新写的\n\n原来的");
    }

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
