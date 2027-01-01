//! 新建会话页（会话页左边的「新建」；原型见 `docs/design/shared-settings/` 的新建页）。
//!
//! 从上到下：K 提着选中的仓库（转台，`session_belt.rs`）、名称和开在哪、位置、运行环境，最下面是首条消息，
//! 能贴图、拖文件，预设（最后一个是只开终端）、模型、思考深度在输入框底下的弹层里（[`AiPick`]），旁边是模式。
//! 工作区一排在顶栏正中间，和转台、选仓库的弹层联动。都记住上次选的（按主机记在 `HostView::form`）。顶栏右边
//! 选开成「对话」还是「终端」：打开时照设置「AI 会话默认显示」，换了只管这一次。
//!
//! - 首条消息空着时 ← → 换仓库，写了字的照常移动光标。
//! - 窗口矮：先缩上面的留白，再收起 K 和筷子；首条消息总看得见（见 [`Fit`]）。
//! - 对话：Claude、Codex、OpenCode 由主机上的 kuaid 直接驱动（见 [`fr_chat::chat`]）。模型、
//!   思考深度列主机上的程序报的（`chat.caps`），首条消息和附件一起交给程序。别的程序只能开终端。
//! - 终端：照预设开终端。命令照定时任务的拼法（`fr_core::task::compose`），模型、思考深度是命令的
//!   参数；写了首条消息的交给 kuaid 输入（`TermOpen::launch`），附件的路径接在后面。

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use fr_chat::chat::attach::{self, Draft, Drafts};
use fr_chat::chat::kept;
use fr_chat::chat::menu::{self, MenuHost, TokenMenu};
use fr_chat::chat::picker::{self, Trigger};
use fr_core::agent::Caps;
use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::protocol::TermLaunch;
use fr_core::runners::Picked;
use fr_core::task::{self, Confirm};
use fr_core::tf;
use fr_front::pick::{AiKept, AiNow, AiRule, AiSource, seats};
use fr_tasks::tasks::Models;
use fr_ui::ai_pick::{AiEvent, AiGive, AiPick, AiRead};
use fr_ui::app_state::AppState;
use fr_ui::caps::{self as chat_caps, CapsState};
use fr_ui::enlarge::Enlarge;
use fr_ui::images::KeptImage;
use fr_ui::plugin_form::Layout;
use fr_ui::presets::{self, Preset, Start};
use fr_ui::repo_pick::RepoPick;
use fr_ui::runner::{self, RunnerField};
use fr_ui::settings::{RepoEntry, SessionForm, SessionShow};
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{
    InputEvent, InputState, MoveLeft, MoveRight, Textarea, TextareaState,
};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::workspace::scope;

#[path = "session_belt.rs"]
mod belt;
#[path = "session_parts.rs"]
mod parts;
#[path = "session_place.rs"]
mod place;
#[path = "session_runner.rs"]
mod session_runner;
pub use parts::{LookOf, RepoLook};
pub use place::Place;
use place::Spot;

/// 最近用过的仓库记几个。
const RECENT: usize = 40;
/// 内容最宽
const COLUMN: f32 = 720.;
/// 顶栏的高度，同会话页的
const HEAD_HEIGHT: f32 = 48.;
/// 上面的留白：最多、最少；页面底下留多少
const ABOVE: (f32, f32) = (76., 8.);
const BELOW: f32 = 26.;

/// 照窗口高矮怎么摆：上面空多少，K 和筷子收不收。
#[derive(Clone, Copy, PartialEq)]
struct Fit {
    above: f32,
    compact: bool,
}

/// 页面高 `page`，除了上面的留白、转台以外的内容高 `rest`：先缩留白，还放不下收起 K 和筷子。
fn fit(page: f32, rest: f32) -> Fit {
    let room = page - rest - belt::HIGH - BELOW;
    match room < ABOVE.1 {
        true => Fit {
            above: ABOVE.1,
            compact: true,
        },
        false => Fit {
            above: room.min(ABOVE.0),
            compact: false,
        },
    }
}

/// 页面里的一节：滚过去让它露出来时用（[`NewSession::show_part`]）。
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Runner,
    Message,
}

/// 一个预设上次选的：开成终端的、开成对话的模型，对话的模式。
#[derive(Clone, Default)]
struct Kept {
    term: AiNow,
    talk: AiNow,
    mode: String,
}

impl Kept {
    fn of(form: &SessionForm, preset: &str) -> Self {
        let own = |map: &std::collections::BTreeMap<String, (String, String)>| {
            map.get(preset).cloned().unwrap_or_default()
        };
        let one = |(model, effort): (String, String), tier: String| AiNow {
            seat: preset.to_string(),
            model,
            effort,
            tier,
        };
        let tier = form.chat_tiers.get(preset).cloned().unwrap_or_default();
        Self {
            term: one(own(&form.models), String::new()),
            talk: one(own(&form.chat_models), tier),
            mode: form.chat_modes.get(preset).cloned().unwrap_or_default(),
        }
    }
}

/// 开对话会话各预设上次选的：转交时照它填。
pub fn kept_talks(form: &SessionForm) -> AiKept {
    let ids = form.chat_models.keys().chain(form.chat_tiers.keys());
    AiKept(
        ids.map(|id| (id.clone(), Kept::of(form, id).talk))
            .collect(),
    )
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
    /// 要选一个目录（不必是仓库）：请会话页弹选目录的框
    PickDir,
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
    zoom: Option<KeptImage>,
    /// None 是不选仓库
    repo: Option<RepoEntry>,
    /// 预设的 id；None 是只开 shell
    preset: Option<String>,
    /// 想开成对话（左下角选的）：选的程序只能开终端时照样开终端
    chat: bool,
    /// 终端：命令里的模型、思考深度
    term: AiNow,
    /// 对话：程序报的模型、思考深度、速度档编号；空着是程序的默认
    talk: AiNow,
    /// 对话：选的权限模式；空着是程序没选模式时用的
    chat_mode: String,
    /// 在这一页换来换去的各预设选过什么；没在这里的照上次开会话时选的
    kept: HashMap<String, Kept>,
    /// 选预设、模型的弹层
    ai: Entity<AiPick>,
    /// 这一页打开后问过能力的（主机、程序、命令），见 [`Self::sync_caps`]
    caps_asked: Vec<(String, Program, String)>,
    /// 上次去读模型列表时问的是哪个程序的（变了才再读）
    looked: Option<(String, Program, String)>,
    placeholder: Option<SharedString>,
    /// `/ $ @` 菜单（开成对话时）
    menu: TokenMenu,
    look_of: Option<LookOf>,
    /// 在「其他…」里选的仓库、目录：换选别的以后卡片还摆着
    picked: Option<RepoEntry>,
    /// 选仓库的弹层
    repos: Entity<RepoPick>,
    /// 在哪里工作（见 `session_place.rs`）
    spot: Spot,
    /// 顶栏选的工作区（空的是全部，见 [`fr_front::pick::groups`]），和它那一排在窗口里的位置
    space: String,
    chips: Rc<Cell<Bounds<Pixels>>>,
    /// 转台
    belt: Entity<belt::BeltView>,
    /// 照上一帧量的高矮怎么摆
    fit: Rc<Cell<Fit>>,
    /// 新工作树的分支名、没填时用的默认名、从哪个提交开
    branch: Entity<InputState>,
    branch_default: String,
    base: fr_core::tasks::WorktreeBase,
    /// 运行环境（见 `session_runner.rs`）
    runner: Entity<RunnerField>,
    scroll: ScrollHandle,
    /// 下次画完滚到这一节
    show_part: Option<Part>,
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
        let usual = || {
            presets::default_preset(&machine, cx)
                .or_else(|| {
                    presets::all(&machine, cx)
                        .into_iter()
                        .find(|p| p.shown && p.chat_program(&on).is_some())
                })
                .map(|preset| preset.id)
        };
        let preset = match &form.preset {
            Some(id) if id.is_empty() => None,
            // 删了的、不再用在这台上的：照没选过的来
            Some(id) => presets::all(&machine, cx)
                .into_iter()
                .find(|p| p.id == *id && p.shown)
                .map(|p| p.id)
                .or_else(usual),
            None => usual(),
        };
        let own = Kept::of(&form, preset.as_deref().unwrap_or_default());
        let ai = cx.new(|cx| AiPick::new("new-pick", window, cx));
        let repos = cx.new(|cx| RepoPick::new("new-repo-pick", window, cx));
        let branch_default = place::default_branch();
        let branch = place::branch_input(&branch_default, window, cx);
        let focus = cx.focus_handle();
        let turntable = cx.new(belt::BeltView::new);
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
                cx.subscribe(&ai, Self::ai_event),
                cx.subscribe_in(&repos, window, Self::repo_event),
                cx.subscribe_in(&turntable, window, Self::belt_event),
                // 分支名改了：下面写的位置跟着变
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
                    this.show_part = Some(Part::Message);
                    this.focus_input(window, cx)
                }),
            ];
        let chat = app.read(cx).settings.session_show == SessionShow::Chat;
        let mut this = Self {
            me: cx.entity_id(),
            app,
            host,
            input,
            drafts,
            zoom: None,
            repo,
            preset,
            chat,
            term: own.term,
            talk: own.talk,
            chat_mode: own.mode,
            kept: HashMap::new(),
            ai,
            caps_asked: Vec::new(),
            looked: None,
            placeholder: None,
            menu: TokenMenu::default(),
            look_of: None,
            picked: None,
            repos,
            spot: Spot::Here,
            space: String::new(),
            chips: Rc::default(),
            belt: turntable,
            fit: Rc::new(Cell::new(Fit {
                above: ABOVE.0,
                compact: false,
            })),
            branch,
            branch_default,
            base: fr_core::tasks::WorktreeBase::Head,
            runner,
            scroll: ScrollHandle::new(),
            show_part: Some(Part::Message),
            focus,
            _subscriptions: subscriptions,
        };
        this.space = this.first_space(cx);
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

    /// 仓库的分支、改动从哪里读（会话页给）。
    pub fn set_look_of(&mut self, look_of: LookOf) {
        self.look_of = Some(look_of);
    }

    /// 焦点放进输入框（没有输入框时留在这一页上，回车照样开始）。
    pub fn focus_input(&self, window: &mut Window, cx: &mut App) {
        match self.takes_text(cx) {
            true => self.input.focus_handle(cx).focus(window, cx),
            false => self.focus.focus(window, cx),
        }
    }

    /// 选着的仓库或目录；不选仓库是 None。
    pub fn repo(&self) -> Option<&RepoEntry> {
        self.repo.as_ref()
    }

    /// 选仓库的框里选好了（空路径是「不选仓库」）。
    pub fn set_repo(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        self.picked = (!entry.path.is_empty()).then(|| entry.clone());
        self.choose_repo(entry, cx);
    }

    /// 换成这个仓库、目录；空路径是临时会话。
    fn choose_repo(&mut self, entry: RepoEntry, cx: &mut Context<Self>) {
        let entry = (!entry.path.is_empty()).then_some(entry);
        if self.repo == entry {
            return;
        }
        self.repo = entry;
        self.menu.reset_files();
        self.reset_place();
        self.follow_space(cx);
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
        if let Some(was) = self.preset.take() {
            let was_picked = Kept {
                term: self.term.clone(),
                talk: self.talk.clone(),
                mode: self.chat_mode.clone(),
            };
            self.kept.insert(was, was_picked);
        }
        self.preset = id;
        self.menu.hide();
        // 换了程序再读一次模型列表（上次失败的也借此重试）
        self.looked = None;
        // 各个预设记各自上次选的模型、思考深度、模式
        let id = self.preset.clone().unwrap_or_default();
        let own = (self.kept.get(&id).cloned()).unwrap_or_else(|| {
            let form = self.app.read(cx).host_view(&self.host).form;
            Kept::of(&form, &id)
        });
        (self.term, self.talk, self.chat_mode) = (own.term, own.talk, own.mode);
        cx.notify();
    }

    // ---------- 预设、模型 ----------

    /// 弹层里点了什么。
    fn ai_event(&mut self, _: Entity<AiPick>, event: &AiEvent, cx: &mut Context<Self>) {
        match event {
            AiEvent::Set(next) => {
                let seat = (!next.seat.is_empty()).then(|| next.seat.clone());
                if seat != self.preset {
                    // 上次选的由这一页记着：终端、对话各一份
                    self.pick_preset(seat, cx);
                } else if self.chat_on(cx) {
                    self.talk = next.clone();
                } else {
                    self.term = next.clone();
                }
            }
            AiEvent::Reload(_) if self.chat_on(cx) => self.reload_caps(cx),
            AiEvent::Reload(_) => self.read_models(true, cx),
            AiEvent::Open(_) | AiEvent::HandOff(_) | AiEvent::Follow => {}
        }
        cx.notify();
    }

    /// 画之前交给弹层：列哪几个预设、选着的、模型读到哪了。
    fn give_ai(&mut self, cx: &mut Context<Self>) {
        let target = self.target();
        let chat = self.chat_on(cx);
        let now = self.chosen(cx).map(|preset| preset.id);
        let list: Vec<Preset> = (presets::all(&target, cx).into_iter())
            .filter(|preset| preset.shown || Some(&preset.id) == now.as_ref())
            .collect();
        let used = |preset: &Preset| fr_ui::quota_state::weekly_used(&target, &preset.name, cx);
        let mut seats = seats(&list, used, chat, true);
        let marks = runner::on_host(self.app.read(cx), &target).runners;
        for (seat, preset) in seats.iter_mut().zip(&list) {
            // 选着运行环境时，命令放不进去的不能选
            if let Some(why) = self.bound(preset, cx) {
                seat.why = why.to_string();
            }
            if let Some(mark) = marks.mark(preset.runner.as_ref()) {
                seat.tip = format!("{} · {}", seat.tip, mark.tip);
            }
        }
        let give = AiGive {
            seats,
            now: AiNow {
                seat: now.unwrap_or_default(),
                ..if chat { &self.talk } else { &self.term }.clone()
            },
            rule: AiRule {
                usual: true,
                ..AiRule::default()
            },
            reload: Some(tr("重新读取，不使用缓存").into()),
            ..AiGive::default()
        };
        let read = match chat {
            true => match self.caps(cx) {
                Some(CapsState::Ready(caps)) => AiRead::Ready(AiSource::Caps {
                    caps: Box::new(caps),
                    live: false,
                }),
                Some(CapsState::Failed(why)) => AiRead::Failed(why),
                _ => AiRead::Loading,
            },
            false => self.term_models(cx),
        };
        self.ai.update(cx, |ai, _| ai.give(give, |_| read.clone()));
    }

    /// 开成终端时的模型：命令的参数。Claude Code 是内置的别名，别的读主机上的。
    fn term_models(&self, cx: &App) -> AiRead {
        let none = AiRead::Ready(AiSource::None);
        let Some(preset) = self.chosen(cx).filter(|_| self.takes_model(cx)) else {
            return none;
        };
        let Some(program) = Program::with_args_on(&self.on(cx), &preset.run()) else {
            return none;
        };
        let id = program.id.to_string();
        let known = AiRead::Ready(AiSource::Known {
            program: id.clone(),
        });
        if !program.lists_models() {
            return known;
        }
        let app = self.app.read(cx);
        match app.task_models(&self.target(), program, &preset.run()) {
            Some(Models::Ready(list) | Models::Refreshing(list)) => AiRead::Ready(AiSource::List {
                program: id,
                list: list.clone(),
            }),
            Some(Models::Loading) => AiRead::Loading,
            Some(Models::Failed(why)) => AiRead::Failed(why.clone()),
            None => known,
        }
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

    /// 开成对话时，去主机上问这个程序的能力（连着才问，连上后重画再来）。读到过的、读失败的记在全局：这一页打开后
    /// 再问一次，不在每次重画时反复问。
    fn sync_caps(&mut self, cx: &mut Context<Self>) {
        if !self.chat_on(cx) {
            return;
        }
        let (Some(agent), Some(preset)) = (self.agent(cx), self.chosen(cx)) else {
            return;
        };
        let target = self.target();
        let Some(conn) = self.app.read(cx).live_conn(&target) else {
            return;
        };
        let command = preset.chat_command();
        let asked = (target.clone(), agent, command.clone());
        if self.caps_asked.contains(&asked) {
            if self.caps(cx).is_some() {
                return;
            }
        } else {
            self.caps_asked.push(asked);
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

    // ---------- 开始 ----------

    /// 回车、点发送键。
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 交给程序的和按钮上写的一致
        self.give_ai(cx);
        let now = self.ai.read(cx).now().clone();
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
            (true, Some(agent), Some(preset)) => Some(ChatBegin {
                agent,
                command: preset.chat_command(),
                // 总是写明：主机按命令找预设，两个预设的命令一样时会认错
                runner: Some(runner.clone().unwrap_or_else(Picked::none)),
                model: now.model.clone(),
                effort: now.effort.clone(),
                tier: now.tier.clone(),
                mode: self.chat_mode_used(cx),
                text: text.clone(),
            }),
            _ => None,
        };
        let (start, first) = match (&chat, &preset) {
            (Some(_), _) | (None, None) => (None, None),
            (None, Some(preset)) => {
                let program = Program::with_args_on(&self.on(cx), &preset.run());
                let (model, effort) = match self.takes_model(cx) {
                    true => (now.model.as_str(), self.effort_used(&now, cx)),
                    false => ("", ""),
                };
                let launch =
                    task::compose(&preset.run(), program, model, effort, Confirm::default());
                let start = Start {
                    command: launch.command.clone(),
                    runner,
                    term: true,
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
            "Starting new session ({}, {} characters, {} attachments)",
            if chat.is_some() { "chat" } else { "terminal" },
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

    /// 记住这次选的：仓库、程序、各程序的模型、思考深度、速度档和模式。
    fn remember(&mut self, cx: &mut Context<Self>) {
        let is_repo = self
            .repo
            .as_ref()
            .is_some_and(|entry| scope::candidates(self.app.read(cx), &self.host).contains(entry));
        let (repo, id) = (self.repo.clone(), self.preset.clone());
        let models = (self.term.model.clone(), self.term.effort.clone());
        let chat_models = (self.talk.model.clone(), self.talk.effort.clone());
        let chat_tier = self.talk.tier.clone();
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
    fn effort_used<'a>(&self, now: &'a AiNow, cx: &App) -> &'a str {
        let in_model = self
            .program(cx)
            .and_then(|program| program.effort_in_model(&now.model));
        let flag = self.program(cx).is_none_or(Program::term_effort);
        match in_model {
            Some(_) => "",
            None if !flag => "",
            None => &now.effort,
        }
    }

    /// 终端：去主机上读模型列表，选的程序变了才读。画的时候看，推到这一轮之后去做。
    fn sync_models(&mut self, cx: &mut Context<Self>) {
        if !self.chat_on(cx) {
            self.read_models(false, cx);
        }
    }

    /// `again`：读过了也再读一次，不用主机上存着的。
    fn read_models(&mut self, again: bool, cx: &mut Context<Self>) {
        let now = self.chosen(cx).and_then(|preset| {
            let program = Program::with_args_on(&self.on(cx), &preset.run());
            let program = program.filter(|p| p.lists_models())?;
            // 带上配置目录：不同账号的模型不一样，和取的时候（[`Self::term_models`]）同一个键。各台主机的也不一样
            Some((self.target(), program, preset.run()))
        });
        if (self.looked == now && !again) || !self.takes_model(cx) {
            return;
        }
        let (app, host) = (self.app.clone(), self.target());
        // 连接还没就绪时读不了：不记成「读过」，连上后重画再来
        if app.read(cx).live_conn(&host).is_none() {
            return;
        }
        self.looked = now.clone();
        cx.defer(move |cx| {
            if let Some((_, program, command)) = now {
                app.update(cx, |app, cx| {
                    let failed = matches!(
                        app.task_models(&host, program, &command),
                        Some(Models::Failed(_))
                    );
                    app.load_task_models(&host, program, &command, failed || again, cx)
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
        let added = items.into_iter().map(|item| Draft::new(item, cx));
        let added: Vec<Draft> = added.collect();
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

    /// 选文件，附到输入框里。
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
        let text = match (self.chat_on(cx), skills()) {
            (true, true) => tr("首条消息 · @ 文件 · $ 技能 · / 命令"),
            (true, false) => tr("首条消息 · @ 文件 · / 命令"),
            (false, _) => tr("首条消息（可留空，启动后发送）"),
        };
        let text: SharedString = match self.belt.read(cx).len() > 1 {
            true => tf!("{text} · ←→ 换仓库", text).into(),
            false => text.into(),
        };
        if self.placeholder.as_ref() != Some(&text) {
            self.placeholder = Some(text.clone());
            self.input
                .update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    /// 顶栏右边的「对话」「终端」。程序只能开终端、主机的 kuaid 太旧时「对话」灰着。
    fn render_mode(&self, cx: &mut Context<Self>) -> AnyElement {
        let chat_on = self.chat_on(cx);
        let why_not = self.no_chat(cx);
        let view = cx.entity().downgrade();
        let set = |chat: bool| {
            let view = view.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                view.update(cx, |this, cx| this.set_chat(chat, window, cx))
                    .ok();
            }
        };
        let chat = ui::seg("new-mode-chat", tr("对话"), chat_on, cx)
            .test_support()
            .when(why_not.is_none() && !chat_on, |el| el.on_click(set(true)))
            .when_some(why_not, |el, why| {
                el.opacity(0.42)
                    .tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
            });
        let terminal = ui::seg("new-mode-term", tr("终端"), !chat_on, cx)
            .test_support()
            .when(chat_on, |el| el.on_click(set(false)));
        ui::segs(cx).child(chat).child(terminal).into_any_element()
    }

    /// 输入框底下的按钮：标志、模型、思考深度，不是标准速度时加个闪电；只开终端的写「终端」。点开选预设、模型、
    /// 思考深度、速度。
    fn render_pick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.give_ai(cx);
        let ai = self.ai.read(cx);
        let (short, full) = ai.words();
        let tier = ai.look().tier;
        let mark = ai.seat().map(|seat| fr_ui::logo::seat(seat, 14.));
        let content = h_flex()
            .min_w_0()
            .gap(px(6.))
            .children(mark)
            .child(div().min_w_0().truncate().child(short))
            .children(picker::tier_mark(&tier, cx));
        // 名字太长时省略，发送按钮不被挤出去
        let trigger =
            Trigger::new("new-pick-button", content.into_any_element()).named(full.into());
        AiPick::popover(&self.ai, trigger, |drop| drop, window, cx).into_any_element()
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
                .anchor(Anchor::BottomLeft)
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
                        .p(px(5.))
                        .child(picker::modes_section(
                            "new", agent, &current, &modes, on_pick, cx,
                        ))
                        .into_any_element()
                })
                .into_any_element(),
        )
    }

    /// 首条消息空着时 ← → 换仓库；写了字的照常移动光标。
    fn arrow(&mut self, by: i32, window: &mut Window, cx: &mut Context<Self>) {
        if !self.input.focus_handle(cx).is_focused(window) {
            return;
        }
        let empty = self.input.read(cx).value().is_empty();
        if empty && self.belt.read(cx).len() > 1 {
            cx.stop_propagation();
            self.belt.update(cx, |belt, cx| belt.turn(by, false, cx));
        }
    }

    /// 首条消息：输入框和它底下的按钮。写不了首条消息时（只开 shell）写一句会怎样。
    fn render_message(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, primary, primary_hover, on_primary) = (
            theme.muted_foreground,
            theme.primary,
            theme.primary_hover,
            theme.primary_foreground,
        );
        let takes_text = self.takes_text(cx);
        let focused = self.input.focus_handle(cx).is_focused(window);
        let view = cx.entity().downgrade();
        let body: AnyElement = match takes_text {
            true => Textarea::new(&self.input)
                .appearance(false)
                .bordered(false)
                .w_full()
                .p_0()
                .text_size(fonts::chat_px(14.5))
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
                    .text_size(fonts::chat_px(14.5))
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
        let add = takes_text.then(|| menu::add_button("new-attach", self, Self::pick_files, cx));
        let send = div()
            .id("new-begin")
            .test_support()
            .size(px(30.))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(primary)
            .text_color(on_primary)
            .cursor_pointer()
            .hover(|s| s.bg(primary_hover))
            .child(Icon::new(IconName::ArrowUp).size(px(17.)))
            .tooltip(|window, cx| ui::tip(tr("开始（Enter）"), window, cx))
            .on_click(cx.listener(|this, _, window, cx| this.begin(window, cx)));
        let menu = menu::render(self, menu::Side::Above, cx);
        v_flex()
            .relative()
            .w_full()
            .rounded(px(18.))
            // 边画在里面
            .p(px(1.))
            .map(|el| match focused {
                true => el.field_face_on(cx),
                false => el.field_face(cx),
            })
            .child(fr_ui::plugin_work::floor())
            .children(menu)
            .child(
                v_flex()
                    .w_full()
                    .px(px(16.))
                    .pt(px(12.))
                    .pb(px(6.))
                    .children(drafts)
                    .child(body),
            )
            .child(
                h_flex()
                    .gap(px(1.))
                    .pl(px(if takes_text { 8. } else { 16. }))
                    .pr(px(8.))
                    .pt(px(2.))
                    .pb(px(8.))
                    .children(add)
                    .child(self.render_pick(window, cx))
                    .children(self.render_mode_pick(cx))
                    .child(div().flex_1())
                    .child(send),
            )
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
        Some(self.repo.as_ref()?.path.clone())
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
        // 工作区删了、空了的：回到全部
        let spaces = self.render_spaces(cx);
        if spaces.is_none() {
            self.space.clear();
        }
        let now = self.fit.get();
        self.give_belt(now.compact, cx);
        self.sync_placeholder(window, cx);
        let message = self.render_message(window, cx);
        let name = self.render_name(window, cx);
        let zoom = self.zoom.clone().map(|image| {
            let view = cx.weak_entity();
            Enlarge::new("new-zoom", image, move |_, cx| {
                view.update(cx, |this, cx| {
                    this.zoom = None;
                    cx.notify();
                })
                .ok();
            })
        });
        let head = h_flex()
            .relative()
            .h(px(HEAD_HEIGHT))
            .flex_none()
            .pl(px(24.))
            .pr(px(14.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(ui::text_px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("新建会话")),
            )
            .children(spaces.map(|spaces| {
                h_flex()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(128.))
                    .right(px(128.))
                    .child(spaces)
            }))
            .child(self.render_mode(cx));
        let column = |body: AnyElement| {
            v_flex()
                .flex_none()
                .w_full()
                .max_w(px(COLUMN + 48.))
                .px(px(24.))
                .child(body)
        };
        let turntable = div().flex_none().w_full().child(self.belt.clone());
        let mut list: Vec<(Option<Part>, AnyElement)> = vec![
            (None, div().flex_none().h(px(now.above)).into_any_element()),
            (None, turntable.into_any_element()),
            (None, name),
        ];
        if let Some(places) = self.render_places(cx) {
            list.push((None, places));
        }
        if let Some(row) = self.render_new_tree(cx) {
            let row = v_flex().pt(px(12.)).child(row);
            list.push((None, column(row.into_any_element()).into_any_element()));
        }
        if let Some(runners) = self.render_runner(cx) {
            let one = v_flex()
                .child(parts::head(trc("字段", "运行环境"), cx))
                .child(runners);
            let one = column(one.into_any_element()).into_any_element();
            list.push((Some(Part::Runner), one));
        }
        let message = v_flex().pt(px(16.)).child(message);
        list.push((
            Some(Part::Message),
            column(message.into_any_element()).into_any_element(),
        ));
        // 要露出来的那一节：滚过去
        if let Some(show) = self.show_part.take()
            && let Some(at) = list.iter().position(|(part, _)| *part == Some(show))
        {
            self.scroll.scroll_to_item(at);
        }
        // 画完量一遍高矮，变了下一帧照新的摆
        let measure = {
            let (scroll, fitted, last) = (self.scroll.clone(), self.fit.clone(), list.len() - 1);
            canvas(
                move |_, window, _| {
                    let (Some(first), Some(end)) =
                        (scroll.bounds_for_item(0), scroll.bounds_for_item(last))
                    else {
                        return;
                    };
                    let high = if now.compact {
                        belt::HIGH_COMPACT
                    } else {
                        belt::HIGH
                    };
                    let rest = f32::from(end.bottom() - first.top()) - now.above - high;
                    let next = fit(f32::from(scroll.bounds().size.height), rest);
                    if next != now {
                        fitted.set(next);
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
        };
        let page = v_flex()
            .size_full()
            .track_focus(&self.focus)
            // 弹着 `/ $ @` 菜单时：上下、回车、Tab、Esc 归菜单
            .map(|el| menu::keys(el, cx))
            .capture_action(
                cx.listener(|this, _: &MoveLeft, window, cx| this.arrow(-1, window, cx)),
            )
            .capture_action(
                cx.listener(|this, _: &MoveRight, window, cx| this.arrow(1, window, cx)),
            )
            // 没有输入框时回车也开始、← → 换仓库；Esc 回到会话
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let bare = !this.takes_text(cx);
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(NewSessionEvent::Cancel),
                    "enter" if bare => this.begin(window, cx),
                    "left" if bare => this.belt.update(cx, |belt, cx| belt.turn(-1, false, cx)),
                    "right" if bare => this.belt.update(cx, |belt, cx| belt.turn(1, false, cx)),
                    _ => {}
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx);
            }))
            .child(head)
            .child(
                div()
                    .id("new-session")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .items_center()
                    .pb(px(BELOW))
                    .children(list.into_iter().map(|(_, part)| part)),
            )
            .child(measure.absolute().size_0());
        div().size_full().relative().child(page).children(zoom)
    }
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::{RepoEntry, SessionForm};

    use super::{kept_talks, merge_prompt, mode_choice, restore_entry, restore_path};

    #[test]
    fn 转交照新建页各预设上次选的() {
        let mut form = SessionForm::default();
        let pair = ("opus".to_string(), "high".to_string());
        form.chat_models.insert("claude".into(), pair);
        form.chat_tiers.insert("codex".into(), "priority".into());
        let kept = kept_talks(&form).0;
        let claude = &kept["claude"];
        assert_eq!(
            (&*claude.seat, &*claude.model, &*claude.effort),
            ("claude", "opus", "high")
        );
        assert_eq!(kept["codex"].tier, "priority");
        assert_eq!(kept.len(), 2);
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
