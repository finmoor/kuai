//! 新建、编辑定时任务的对话框：左边四页（运行内容、运行时间、前后步骤、运行规则），页名下写着现在的
//! 设置，右边是那一页。行为、文字和网页的 `TaskEdit.tsx`、`TaskSteps.tsx` 一致，能选什么、怎么写由
//! `fr_front::task_edit` 算。
//!
//! 保存时按预设拼好命令（`fr_core::task::compose`）一起存进任务：预设存在各台电脑的设置里，主机上
//! 没有。认不出预设是哪个程序时模型、思考深度、需要确认时都灰着，提示词在程序启动后粘贴进去。
//!
//! 「将运行」右边是「自动 / 自定义」：自定义时命令是一个输入框，起始内容是拼好的命令，
//! 存的就是写的（`fr_core::task::custom_launch`），模型、思考深度、需要确认时灰着不加；提示词仍由
//! Kuai 加在最后。切回自动按预设和选项重新拼，写过的不留；换预设不动写好的命令。

mod content;
mod models;
mod rules;
mod steps;
mod timing;

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use fr_core::i18n::tr;
use fr_core::program::{Models as ModelSource, Program};
use fr_core::runners::Picked;
use fr_core::schedule::{Date, Schedule, Time};
use fr_core::steps::{COMMAND, WORKTREE, When};
use fr_core::task::{self, Confirm};
use fr_core::tasks::{self as model, Missed, Overlap, PresetRef, TaskOp};
use fr_core::tf;
use fr_front::runner::{RunnerLook, Runs, Spot, reach, untouched};
use fr_front::task_edit::{Filling, Kit, RulesDraft};
use fr_front::task_merge;
use fr_ui::app_state::AppState;
use fr_ui::kinds::Lacks;
use fr_ui::leave::{self, Leave};
use fr_ui::machines::LOCAL;
use fr_ui::mapping::Notice;
use fr_ui::plugin_form::Layout;
use fr_ui::presets::{self, Preset};
use fr_ui::runner::{self, RunnerEvent, RunnerField};
use fr_ui::settings::RepoEntry;
use fr_ui::{kinds, ui};
use futures::channel::oneshot;
use gpui_kit::assets::IconName;
use gpui_kit::base::ObservedElement;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use self::rules::RulesForm;
use self::steps::Fill;
use super::trigger::{Edited, TriggerField};
use super::{Models, TrustKey, host_now, local_now, text};

pub use fr_core::task_text::claude_aliases;

/// 对话框的宽和最高
const WIDTH: f32 = 920.;
const HEIGHT: f32 = 712.;
/// 窗口窄于这么多时四页排成顶上一行（同网页）
const NARROW: f32 = 760.;

/// 对话框从哪开始。
pub enum Start {
    New {
        /// 放在哪台主机：从仓库、终端进来的是它们所在的那台；None 是那台现在连不上
        machine: Option<String>,
        /// 仓库（那台主机上的路径）
        repo: Option<String>,
        /// 终端预设的 id
        preset: Option<String>,
        /// 模型、思考深度（「设为定时任务」带过来的；空的是按程序设置）
        model: String,
        effort: String,
        prompt: String,
    },
    Edit {
        machine: String,
        task: model::Task,
    },
    /// 复制为新任务
    Copy {
        machine: String,
        task: model::Task,
    },
}

impl Start {
    /// 同一个入口再点一次是同一个：填到一半的接着填。
    fn key(&self) -> String {
        match self {
            Start::New {
                machine,
                repo,
                preset,
                prompt,
                ..
            } => format!("new {machine:?} {repo:?} {preset:?} {prompt:?}"),
            Start::Edit { machine, task } => format!("edit {machine} {}", task.id),
            Start::Copy { machine, task } => format!("copy {machine} {}", task.id),
        }
    }
}

/// 保存好了：主机、任务的 id。
pub(crate) type OnSaved = Box<dyn Fn(String, String, &mut App)>;

/// 从编辑框里去了别的页（管理预设、安装插件）：填到一半的按窗口留着，见 [`resume`]。后离开的在后面，
/// 一个入口只有一份。
#[derive(Default)]
struct Parked(HashMap<WindowId, Vec<Left>>);

struct Left {
    editor: Entity<TaskEditor>,
    /// 刚离开，还没人问过（[`left`]）
    fresh: bool,
}

impl Global for Parked {}

impl Parked {
    fn here<'a>(window: &Window, cx: &'a mut App) -> &'a mut Vec<Left> {
        let id = window.window_handle().window_id();
        cx.default_global::<Parked>().0.entry(id).or_default()
    }
}

/// 取走入口 `key` 的那一份。
fn parked(key: &str, window: &Window, cx: &mut App) -> Option<Entity<TaskEditor>> {
    let all = Parked::here(window, cx).iter();
    let all: Vec<_> = all.map(|left| left.editor.clone()).collect();
    let at = all.iter().position(|one| one.read(cx).key == key)?;
    Some(Parked::here(window, cx).remove(at).editor)
}

/// 这个窗口是不是刚从编辑框里去了别的页：是的话记下离开的是哪一页，回到那一页时叫 [`resume`]。
/// 离开一次只答一次。
pub fn left(window: &Window, cx: &mut App) -> bool {
    let left = Parked::here(window, cx).last_mut();
    left.is_some_and(|left| std::mem::take(&mut left.fresh))
}

/// 退回来了：接着填。
pub fn resume(window: &mut Window, cx: &mut App) {
    if let Some(left) = Parked::here(window, cx).pop() {
        show(left.editor, window, cx);
    }
}

/// 左边的四页。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Content,
    Time,
    Steps,
    Rules,
}

impl Page {
    const ALL: [Page; 4] = [Page::Content, Page::Time, Page::Steps, Page::Rules];

    fn label(self) -> &'static str {
        match self {
            Page::Content => tr("运行内容"),
            Page::Time => tr("运行时间"),
            Page::Steps => tr("前后步骤"),
            Page::Rules => tr("运行规则"),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Page::Content => IconName::Zap,
            Page::Time => IconName::Clock,
            Page::Steps => IconName::Route,
            Page::Rules => IconName::SlidersHorizontal,
        }
    }

    fn miss(self, error: impl Into<SharedString>) -> Miss {
        Miss {
            page: self,
            here: true,
            error: error.into(),
            step: None,
        }
    }
}

/// 点「保存」时头一处没填对的。
struct Miss {
    page: Page,
    /// 是这一页没填对；主机没存成的不是，不标哪一页
    here: bool,
    error: SharedString,
    /// 哪一段的第几步
    step: Option<(When, usize)>,
}

/// 时间那一栏的「常用」里选的哪一种。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Once,
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Manual,
}

impl Kind {
    const ALL: [Kind; 6] = [
        Kind::Once,
        Kind::Hourly,
        Kind::Daily,
        Kind::Weekdays,
        Kind::Weekly,
        Kind::Manual,
    ];

    fn label(self) -> &'static str {
        match self {
            Kind::Once => tr("仅一次"),
            Kind::Hourly => tr("每小时"),
            Kind::Daily => tr("每天"),
            Kind::Weekdays => tr("工作日"),
            Kind::Weekly => tr("每周"),
            Kind::Manual => tr("手动"),
        }
    }
}

/// 打开对话框。
pub fn open(
    app: Entity<AppState>,
    start: Start,
    on_saved: OnSaved,
    window: &mut Window,
    cx: &mut App,
) {
    ui::cancel_pending_tip(window, cx);
    // 主机不在这里选（窗口定了）：新建时那台没连着就说一声，不开对话框
    let hosts = app.read(cx).task_hosts();
    let machine = match &start {
        Start::New { machine, .. } => machine.clone().filter(|one| hosts.contains(one)),
        Start::Edit { machine, .. } | Start::Copy { machine, .. } => Some(machine.clone()),
    };
    let Some(machine) = machine else {
        let text = tr("主机未连接，无法新建定时任务。");
        let note = gpui_kit::component::notification::Notification::warning(text);
        window.push_notification(note, cx);
        return;
    };
    let key = start.key();
    let editor = match parked(&key, window, cx) {
        Some(kept) => {
            kept.update(cx, |editor, _| editor.on_saved = on_saved);
            kept
        }
        None => cx.new(|cx| TaskEditor::new(app, machine, key, start, on_saved, window, cx)),
    };
    show(editor, window, cx);
}

fn show(editor: Entity<TaskEditor>, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| editor.renew_preset(cx));
    let title: SharedString = match editor.read(cx).editing.is_some() {
        true => tr("编辑定时任务").into(),
        false => tr("新建定时任务").into(),
    };
    let leave = {
        let editor = editor.clone();
        Leave::new(move |cx| editor.read(cx).filling(cx))
    };
    let first = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let focus = editor.read(cx).name.focus_handle(cx);
            focus.focus(window, cx);
        }
        let (save, try_run) = (editor.clone(), editor.clone());
        let saving = editor.read(cx).saving;
        let problem = (editor.read(cx).miss.as_ref()).map(|miss| miss.error.clone());
        let danger = cx.theme().danger;
        let tall = window.viewport_size().height;
        let height = (tall - (tall * 0.1).max(px(16.)) - px(16.)).min(px(HEIGHT));
        let body = editor.clone();
        leave
            .on(dialog, cx)
            .title(title.clone())
            .w(px(WIDTH))
            .h(height)
            // 回车在提示词里是换行，不是保存
            .on_ok(|_, _, _| false)
            .content(move |content, _, _| content.min_h_0().child(body.clone()))
            .footer(
                DialogFooter::new()
                    .items_center()
                    // 写在按钮左边：写在页里会落在看不见的地方
                    .children(problem.map(|problem| {
                        div()
                            .id("task-problem")
                            .test_support()
                            .aria_label(problem.clone())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(danger)
                            .child(problem)
                    }))
                    .child(leave.button("task-cancel", cx))
                    .child(
                        Button::new("task-save-run")
                            .secondary()
                            .icon(ui::icon(IconName::Play))
                            .label(tr("保存并试运行"))
                            .disabled(saving)
                            .on_click(move |_, window, cx| {
                                try_run.update(cx, |editor, cx| editor.save(true, window, cx))
                            }),
                    )
                    .child(
                        Button::new("task-save")
                            .primary()
                            .label(tr("保存"))
                            .loading(saving)
                            .disabled(saving)
                            .on_click(move |_, window, cx| {
                                save.update(cx, |editor, cx| editor.save(false, window, cx))
                            }),
                    ),
            )
    });
}

pub(crate) struct TaskEditor {
    app: Entity<AppState>,
    /// 从哪个入口打开的，见 [`Start::key`]
    key: String,
    on_saved: OnSaved,
    /// 编辑的是哪个任务（新建、复制的是 None）
    editing: Option<model::Task>,
    /// 放在哪台主机（本机是 [`LOCAL`]）
    machine: String,
    /// 它的机器标识：命令在它上面运行，程序照它报的
    on: String,
    page: Page,
    /// 各页滚到哪了
    scrolls: [ScrollHandle; 4],
    miss: Option<Miss>,
    /// 输入框以外的地方收起来时焦点落在这
    focus: FocusHandle,
    /// 插件不在了的那几样
    lacks: Entity<Lacks>,

    repo: Option<String>,
    name: Entity<InputState>,
    /// 运行的是哪一种（[`Filling::key`]）；空的是 AI 程序
    job: String,
    /// 选过的各种填着的
    jobs: BTreeMap<String, Fill>,
    /// 运行命令的那一种写的命令
    line: Entity<TextareaState>,
    prompt: Entity<TextareaState>,
    /// 选的预设（编辑时预设已经删了的，是任务里存的那一份）
    preset: PresetRef,
    /// 选着的预设就是这台主机上现有的：在「管理预设」里改了它，回来跟着换
    preset_known: bool,
    model: Entity<InputState>,
    /// 「将运行」切到了「自定义」：运行 `command` 里写的，模型、思考深度、需要确认时不加进命令
    custom: bool,
    command: Entity<InputState>,
    effort: String,
    confirm: Confirm,

    advanced: bool,
    kind: Kind,
    time: Entity<InputState>,
    date: Entity<InputState>,
    days: Vec<u32>,
    cron: Entity<InputState>,
    /// 「触发器」一栏
    trigger: Entity<TriggerField>,
    missed: Missed,
    overlap: Overlap,

    before: Vec<Fill>,
    after: Vec<Fill>,
    /// 发到第几个 [`Fill::uid`] 了
    uids: u64,
    /// 展开着、鼠标在上面、正拖着的是哪一步；0 是没有
    opened: u64,
    hovered: u64,
    dragged: u64,

    rules: RulesForm,
    keep: u32,
    /// 完成时通知（[`model::Task::notify_done`]）
    notify_done: bool,
    /// 运行环境：没动过的照选着的预设
    runner: Entity<RunnerField>,

    saving: bool,
    /// 打开时各样填着什么（[`Self::shape`]）
    start: Option<Shape>,
    /// 没选仓库时运行的目录：编辑的任务本来就没选仓库的是它原来的（改了名称也不换），别的按名称起
    /// （`model::task_dir_name`）
    kept_dir: Option<String>,
    /// 程序还没信任所选的仓库时，「保存时信任此目录」勾没勾
    trust_on_save: bool,
    /// 模型的列表开着
    models_open: bool,
    /// 模型列表里的搜索框
    model_query: Entity<InputState>,
    /// 模型输入框的宽（画的时候量的）：列表和输入框一样宽
    model_width: Rc<Cell<Pixels>>,
    /// 上次去问的信任、读的模型列表：变了再问
    looked: Option<(Option<TrustKey>, Option<ModelsAt>)>,
    _subscriptions: Vec<Subscription>,
}

/// 见 [`TaskEditor::shape`]。
#[derive(Clone, PartialEq)]
struct Shape {
    repo: Option<String>,
    texts: Vec<String>,
    prompt: String,
    line: String,
    command: Option<String>,
    job: String,
    jobs: Filling,
    preset: PresetRef,
    effort: String,
    confirm: Confirm,
    kind: Kind,
    days: Vec<u32>,
    trigger: (String, bool),
    missed: Missed,
    overlap: Overlap,
    before: Vec<Filling>,
    after: Vec<Filling>,
    rules: RulesDraft,
    keep: u32,
    notify_done: bool,
    runner: Option<Filling>,
}

/// 模型列表在哪：主机、程序、预设的命令。
type ModelsAt = (String, Program, String);

fn preset_ref(preset: &Preset) -> PresetRef {
    PresetRef {
        id: preset.id.clone(),
        name: preset.name.clone(),
        icon: preset.icon.clone(),
        hue: preset.hue,
        command: preset.run(),
    }
}

/// 主机 `machine` 上能选的预设：命令不空的。
fn choices(machine: &str, cx: &App) -> Vec<Preset> {
    presets::all(machine, cx)
        .into_iter()
        .filter(|preset| !preset.command.trim().is_empty())
        .collect()
}

fn default_preset(machine: &str, cx: &App) -> PresetRef {
    presets::default_preset(machine, cx)
        .filter(|preset| !preset.command.trim().is_empty())
        .or_else(|| choices(machine, cx).into_iter().next())
        .map(|preset| preset_ref(&preset))
        .unwrap_or_default()
}

/// 编辑时用哪个预设：默认用任务里存的。自定义预设的 id 是各台电脑自己起的 `custom-N`，别的电脑上
/// 同 id 的可能是另一个程序，只有内置的、或 id 连名称、命令都一致的才换成现在的。
fn preset_of(task: &model::Task, machine: &str, cx: &App) -> PresetRef {
    // 原来不是运行 AI 程序的没有预设：换成 AI 程序时用默认的
    if task.preset.command.trim().is_empty() {
        return default_preset(machine, cx);
    }
    let builtin = |id: &str| fr_core::preset::builtin_of(id).is_some();
    (choices(machine, cx).iter())
        .find(|one| {
            let same = one.name == task.preset.name && one.run() == task.preset.command;
            one.id == task.preset.id && (builtin(&one.id) || same)
        })
        .map_or_else(|| task.preset.clone(), preset_ref)
}

fn field(
    value: &str,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut Context<TaskEditor>,
) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    if !value.is_empty() {
        let value = value.to_string();
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    state
}

fn area(value: &str, window: &mut Window, cx: &mut Context<TaskEditor>) -> Entity<TextareaState> {
    let state = cx.new(|cx| TextareaState::new(window, cx));
    if !value.is_empty() {
        let value = value.to_string();
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    state
}

impl TaskEditor {
    fn new(
        app: Entity<AppState>,
        machine: String,
        key: String,
        start: Start,
        on_saved: OnSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut picked = (String::new(), String::new());
        let (existing, copy, repo, preset_id, prompt) = match start {
            Start::New {
                repo,
                preset,
                model,
                effort,
                prompt,
                ..
            } => {
                picked = (model, effort);
                (None, false, repo, preset, prompt)
            }
            Start::Edit { task, .. } => {
                let (repo, prompt) = (task.repo.clone(), task.prompt.clone());
                (Some(task), false, Some(repo), None, prompt)
            }
            Start::Copy { task, .. } => {
                let (repo, prompt) = (task.repo.clone(), task.prompt.clone());
                (Some(task), true, Some(repo), None, prompt)
            }
        };
        // 没选仓库的任务：仓库空着
        let repo = repo.filter(|repo| !repo.is_empty());
        let preset = match (&existing, &preset_id) {
            (Some(task), _) => preset_of(task, &machine, cx),
            (None, Some(id)) => (choices(&machine, cx).iter())
                .find(|preset| preset.id == *id)
                .map(preset_ref)
                .unwrap_or_default(),
            (None, None) => default_preset(&machine, cx),
        };
        let name_text = match (&existing, copy) {
            (Some(task), true) => tf!("{name} 副本", name = task.name.as_str()),
            (Some(task), false) => task.name.clone(),
            (None, _) => String::new(),
        };
        let base = existing.clone().unwrap_or(model::Task {
            id: String::new(),
            name: String::new(),
            prompt: String::new(),
            repo: String::new(),
            dir: String::new(),
            worktree: None,
            trust: false,
            preset: PresetRef::default(),
            model: picked.0,
            effort: picked.1,
            confirm: Confirm::Default,
            launch: task::compose("", None, "", "", Confirm::Default),
            custom: false,
            shell: Vec::new(),
            // 新建默认每天 09:00
            schedule: Schedule::Daily {
                time: Time::new(9, 0),
            },
            check: String::new(),
            job: None,
            before: Vec::new(),
            after: Vec::new(),
            rules: Default::default(),
            runner: None,
            enabled: true,
            missed: Missed::default(),
            overlap: Overlap::default(),
            keep: 3,
            notify_done: false,
            rev: 0,
            on: None,
        });
        let name = field(&name_text, tr("例如 每日提交评审"), window, cx);
        let prompt = area(&prompt, window, cx);
        let model = field(&base.model, tr("留空使用程序设置"), window, cx);
        // 命令是自定义的任务：编辑、复制时接着是自定义，输入框里是存的命令
        let command = match base.custom {
            true => base.launch.command.as_str(),
            false => "",
        };
        let command = field(command, tr("要运行的命令"), window, cx);
        let when = timing::Picked::of(&base.schedule);
        // 「仅一次」默认明天
        let date = when.date.clone().unwrap_or_else(|| {
            let book = app.read(cx).task_book(&machine);
            let clock = book.and_then(|book| book.file.clock.as_ref());
            let tomorrow = clock
                .map_or_else(|| local_now().0, host_now)
                .plus_minutes(1440);
            Date::new(tomorrow.year, tomorrow.month, tomorrow.day).to_string()
        });
        let time = field(&when.time, "HH:MM", window, cx);
        let date = field(&date, "YYYY-MM-DD", window, cx);
        let cron = field(&when.cron, tr("例如 */30 * * * *"), window, cx);
        let job = base.job.as_ref().map(Filling::from).unwrap_or_default();
        let line = match job.key.as_str() {
            COMMAND => base.job.as_ref().map_or("", |job| job.line()),
            _ => "",
        };
        let line = area(line, window, cx);
        let rules = RulesForm::new(RulesDraft::from(&base.rules), window, cx);
        let mut subscriptions = Vec::new();
        for state in [&name, &model, &time, &date, &cron, &command]
            .into_iter()
            .chain(rules.fields())
        {
            subscriptions.push(cx.subscribe(
                state,
                |this: &mut Self, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.edited(cx);
                    }
                },
            ));
        }
        subscriptions.push(
            cx.subscribe(&prompt, |this: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.edited(cx);
                }
            }),
        );
        subscriptions.push(
            cx.subscribe(&line, |this: &mut Self, line, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let text = line.read(cx).value().to_string();
                    if let Some(fill) = this.jobs.get_mut(COMMAND) {
                        fill.one.typed = Some(BTreeMap::from([("line".to_string(), text)]));
                    }
                    this.edited(cx);
                }
            }),
        );
        // 模型列表里的搜索：边打边筛，回车选第一个
        let model_query = field("", tr("搜索模型"), window, cx);
        subscriptions.push(cx.subscribe_in(
            &model_query,
            window,
            |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    if let Some(first) = this.listed_models(cx).into_iter().next() {
                        this.pick_model(first.id, window, cx);
                    }
                }
                _ => {}
            },
        ));
        let trigger = cx.new(|_| TriggerField::new(app.clone(), base.on.clone()));
        subscriptions.push(
            cx.subscribe(&trigger, |this: &mut Self, _, _: &Edited, cx| {
                this.edited(cx)
            }),
        );
        let lacks = cx.new(|_| Lacks::new(app.clone()));
        subscriptions.push(cx.observe(&lacks, |_, _, cx| cx.notify()));
        let runner = {
            let now = base.runner.as_ref().map(Filling::from);
            let app = app.clone();
            cx.new(|cx| RunnerField::new(app, &machine, Layout::Above, now, cx).paired())
        };
        subscriptions.push(cx.observe(&runner, |_, _, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(
            &runner,
            window,
            |this: &mut Self, _, event: &RunnerEvent, window, cx| match event {
                RunnerEvent::Edited => this.edited(cx),
                RunnerEvent::Entered => {}
                RunnerEvent::Install(plugin) => this.install(plugin.clone(), window, cx),
            },
        ));
        // 插件装上、停用了，能选的跟着变
        subscriptions.push(cx.observe(&app, |_, _, cx| cx.notify()));
        let kept_dir = (existing.as_ref())
            .filter(|task| !copy && task.repo.is_empty() && !task.dir.is_empty())
            .map(|task| task.dir.clone());
        // 编辑时沿用任务原来的授权，取消过信任的不因为改了时间又被默认勾上
        let trust_on_save = (existing.as_ref())
            .filter(|_| !copy)
            .is_none_or(|task| task.trust);
        let mut this = Self {
            app,
            key,
            on_saved,
            editing: existing.filter(|_| !copy),
            on: presets::machine_id(&machine, cx),
            machine,
            page: Page::Content,
            scrolls: Default::default(),
            miss: None,
            focus: cx.focus_handle(),
            lacks,
            repo,
            name,
            job: job.key.clone(),
            jobs: BTreeMap::new(),
            line,
            prompt,
            preset,
            preset_known: false,
            model,
            custom: base.custom,
            command,
            effort: base.effort,
            confirm: base.confirm,
            advanced: when.advanced,
            kind: when.kind,
            time,
            date,
            days: when.days,
            cron,
            trigger,
            missed: base.missed,
            overlap: base.overlap,
            before: Vec::new(),
            after: Vec::new(),
            uids: 0,
            opened: 0,
            hovered: 0,
            dragged: 0,
            rules,
            keep: base.keep,
            notify_done: base.notify_done,
            runner,
            saving: false,
            start: None,
            kept_dir,
            trust_on_save,
            models_open: false,
            model_query,
            model_width: Rc::new(Cell::new(px(0.))),
            looked: None,
            _subscriptions: subscriptions,
        };
        if !job.key.is_empty() {
            let fill = this.fill(job);
            this.jobs.insert(fill.one.key.clone(), fill);
        }
        this.before = (base.before.iter())
            .map(|one| this.fill(one.into()))
            .collect();
        this.after = (base.after.iter())
            .map(|one| this.fill(one.into()))
            .collect();
        this.fix_repo(cx);
        this.start = Some(this.shape(cx));
        this
    }

    fn edited(&mut self, cx: &mut Context<Self>) {
        self.miss = None;
        cx.notify();
    }

    /// 这台主机上有哪些步骤、任务种类。
    fn kit(&self, cx: &App) -> Kit {
        let machine = self.app.read(cx).ssh_machine(&self.machine);
        Kit::of(&machine.unwrap_or_default())
    }

    fn job_now(&self) -> Filling {
        (self.jobs.get(&self.job)).map_or_else(Filling::default, |fill| fill.one.clone())
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.miss.as_ref().is_some_and(|miss| miss.page != page) {
            self.miss = None;
        }
        self.page = page;
        cx.notify();
    }

    /// 去别的页：填到一半的留着，退回来接着填（[`resume`]）。
    fn leave(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        go: impl FnOnce(&mut Window, &mut App),
    ) {
        if self.saving {
            return;
        }
        let preset = &self.preset;
        self.preset_known =
            (choices(&self.machine, cx).iter()).any(|one| preset_ref(one) == *preset);
        self.models_open = false;
        let left = Left {
            editor: cx.entity(),
            fresh: true,
        };
        Parked::here(window, cx).push(left);
        window.close_dialog(cx);
        go(window, cx);
    }

    /// 从「管理预设」回来：选着的那个改过了，换成新的。
    fn renew_preset(&mut self, cx: &App) {
        if !std::mem::take(&mut self.preset_known) {
            return;
        }
        let id = self.preset.id.as_str();
        if let Some(now) = choices(&self.machine, cx).iter().find(|one| one.id == id) {
            self.preset = preset_ref(now);
        }
    }

    /// 选的仓库不在这台的列表里（带进来的仓库已从列表移除）：清掉，要自己选，不替人挑一个。
    /// 编辑时不动（任务存的仓库照样显示）。
    fn fix_repo(&mut self, cx: &App) {
        if self.editing.is_some() {
            return;
        }
        let repos = self.repos(cx);
        let known = self
            .repo
            .as_ref()
            .is_some_and(|repo| repos.iter().any(|entry| entry.path == *repo));
        if !known {
            self.repo = None;
        }
    }

    /// 选的主机的仓库列表。
    fn repos(&self, cx: &App) -> Vec<RepoEntry> {
        (self.app.read(cx).repos_on(&self.machine)).unwrap_or_default()
    }

    /// 选的主机上的任务（时钟、是不是 root）。
    fn book<'a>(&self, cx: &'a App) -> Option<&'a super::Book> {
        self.app.read(cx).task_book(&self.machine)
    }

    fn program(&self) -> Option<Program> {
        Program::with_args_on(&self.on, &self.preset.command)
    }

    /// 模型列表从哪来（[`Program::model_list`]）。
    fn model_source(&self) -> Option<ModelSource> {
        self.program().and_then(Program::model_list)
    }

    /// 列表按提供方分组（[`ModelSource::by_provider`]）。
    fn by_provider(&self) -> bool {
        self.model_source().is_some_and(ModelSource::by_provider)
    }

    fn model_text(&self, cx: &App) -> String {
        self.model.read(cx).value().trim().to_string()
    }

    /// 思考深度能不能选：认得出程序；OpenCode 要先选模型；Antigravity CLI 的模型名里带了档位的不能
    /// 再选（[`Program::effort_in_model`]）。
    fn effort_usable(&self, cx: &App) -> bool {
        let model = self.model_text(cx);
        match self.program() {
            None => false,
            Some(program) => {
                (!program.effort_needs_model() || !model.is_empty())
                    && program.effort_in_model(&model).is_none()
                    && program.term_effort()
            }
        }
    }

    /// 模型名里带着的思考深度（Antigravity CLI 的 `gemini-4-hydrogen-high` 这种）。
    fn effort_in_model(&self, cx: &App) -> Option<&'static str> {
        self.program()
            .and_then(|program| program.effort_in_model(&self.model_text(cx)))
    }

    /// 所选主机连着：问信任、列主机上的模型要它。
    fn host_live(&self, cx: &App) -> bool {
        self.app.read(cx).live_conn(&self.machine).is_some()
    }

    /// 没选仓库时运行的目录名：编辑的任务原来就没选仓库的用原来的，别的按名称起，和这台主机上别的
    /// 任务的不重。删了的任务留着文件的目录由 kuaid 避开（保存时再加序号）。
    fn dir_name(&self, cx: &App) -> String {
        if let Some(dir) = &self.kept_dir {
            return dir.clone();
        }
        let editing = self.editing.as_ref().map(|task| task.id.as_str());
        let taken: Vec<String> = self
            .book(cx)
            .map(|book| {
                book.file
                    .tasks
                    .iter()
                    .filter(|task| Some(task.id.as_str()) != editing && !task.dir.is_empty())
                    .map(|task| task.dir.clone())
                    .collect()
            })
            .unwrap_or_default();
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        model::task_dir_name(&self.name.read(cx).value(), &taken)
    }

    /// 实际运行的程序和它的命令：自定义的看写的命令，不然看预设。
    fn run_program(&self, cx: &App) -> (Option<Program>, String) {
        match self.custom {
            true => {
                let command = self.command.read(cx).value().to_string();
                (Program::with_args_on(&self.on, &command), command)
            }
            false => (self.program(), self.preset.command.clone()),
        }
    }

    /// 要问程序信任了没有的：选了仓库、程序会问信任（没选仓库的任务目录是 Kuai 建的，直接信任）。
    fn trust_key(&self, cx: &App) -> Option<TrustKey> {
        let repo = self.repo.as_deref().filter(|_| self.job.is_empty())?;
        let (program, command) = self.run_program(cx);
        TrustKey::new(&self.machine, program?, &command, repo, "")
    }

    /// 问到了：程序还没信任所选的仓库（位置下面提示，「保存时信任此目录」）。
    fn untrusted(&self, cx: &App) -> bool {
        self.trust_key(cx).is_some_and(|key| {
            self.app
                .read(cx)
                .task_trust(&key)
                .is_some_and(|look| look.trusted == Some(false))
        })
    }

    /// 模型列表在哪读：认得出程序、不是 Claude Code（它的是内置的别名）。
    fn models_at(&self) -> Option<ModelsAt> {
        let program = self.program().filter(|program| program.lists_models())?;
        Some((self.machine.clone(), program, self.preset.command.clone()))
    }

    /// 去问信任、读模型列表：要问的变了才问。画的时候看，推到这一轮之后去做。
    fn sync_lookups(&mut self, cx: &mut Context<Self>) {
        if !self.host_live(cx) {
            return;
        }
        let now = Some((self.trust_key(cx), self.models_at()));
        if self.looked == now {
            return;
        }
        self.looked = now.clone();
        let app = self.app.clone();
        cx.defer(move |cx| {
            let Some((trust, models)) = now else {
                return;
            };
            app.update(cx, |app, cx| {
                if let Some(key) = &trust {
                    app.look_trust(key, cx);
                }
                if let Some((machine, program, command)) = &models {
                    app.load_task_models(machine, *program, command, false, cx);
                }
            });
        });
    }

    fn host_root(&self, cx: &App) -> bool {
        self.book(cx).is_some_and(|book| book.file.root)
    }

    /// 实际用的「需要确认时」：这个程序没有对应写法、在这台主机上用不了的（root 上 Claude Code 的
    /// 全部跳过）按程序设置。
    fn confirm_used(&self, cx: &App) -> Confirm {
        let usable = self
            .program()
            .is_some_and(|program| program.confirm_usable(self.confirm, self.host_root(cx)));
        match usable {
            true => self.confirm,
            false => Confirm::Default,
        }
    }

    /// 现在选的是交互的 AI 程序（同 [`TaskDef::stays`]）：闲置久了由 kuaid 结束，没有「保留会话」。
    fn stays(&self, cx: &App) -> bool {
        let launch = self.launch(cx);
        let program = match self.custom {
            true => Program::with_args_on(&self.on, &launch.command),
            false => self.program(),
        };
        program.is_some() && !launch.exits
    }

    /// 现在要运行的命令：自定义的是写的那条（提示词怎么给看它运行的是哪个程序），不然按预设拼。
    fn launch(&self, cx: &App) -> task::Launch {
        match self.custom {
            true => task::custom_launch(&self.command.read(cx).value()),
            false => self.composed(cx),
        }
    }

    /// 选着的预设现在的样子；删了的没有。
    fn preset_now(&self, cx: &App) -> Option<Preset> {
        (presets::all(&self.machine, cx).into_iter()).find(|one| one.id == self.preset.id)
    }

    /// 「运行环境」照现在填的算一遍。插件带来的运行内容没有这一项。
    fn sync_runner(&self, window: &mut Window, cx: &mut Context<Self>) {
        let side = runner::on_host(self.app.read(cx), &self.machine);
        let (home, windows) = (side.home.as_str(), side.windows);
        let spot = match self.before.iter().any(|fill| fill.one.key == WORKTREE) {
            _ if self.repo.is_none() => Spot::Task,
            true => Spot::Tree,
            false => Spot::Repo,
        };
        let field = self.runner.read(cx);
        let look = match self.job.as_str() {
            "" => {
                let (preset, launch) = (self.preset_now(cx), self.launch(cx));
                let own = preset.as_ref().and_then(|preset| preset.runner.as_ref());
                let config = preset.as_ref().map_or("", |preset| preset.home.as_str());
                let runs = match launch.command.trim() {
                    // 还没写命令：先不说写得对不对
                    "" => Runs::Any,
                    line => Runs::Command { line, resume: "" },
                };
                let seen = reach(spot, self.run_program(cx).0, config, home, windows);
                (side.runners).look(field.now(), own, &runs, &seen, windows)
            }
            COMMAND => {
                let seen = reach(spot, None, "", home, windows);
                (side.runners).look(field.now(), None, &Runs::Any, &seen, windows)
            }
            _ => RunnerLook::default(),
        };
        self.runner
            .update(cx, |field, cx| field.sync(look, window, cx));
    }

    /// 要存的运行环境。编辑时没动过的原样留着。
    fn runner_picked(&self, cx: &App) -> Result<Option<Picked>, String> {
        // 插件的种类没有这一栏：不带
        if !self.job.is_empty() && self.job != COMMAND {
            return Ok(None);
        }
        let field = self.runner.read(cx);
        if !field.look().problem.is_empty() {
            return Err(field.look().problem.clone());
        }
        let old = self.editing.as_ref().and_then(|task| task.runner.as_ref());
        if let Some(old) = untouched(field.now(), old) {
            return Ok(Some(old.clone()));
        }
        let own = (self.preset_now(cx)).filter(|_| self.job.is_empty());
        let own = own.and_then(|preset| preset.runner);
        let side = runner::on_host(self.app.read(cx), &self.machine);
        side.runners.pick(field.now(), own.as_ref())
    }

    /// 按预设和选项拼出来的命令。
    fn composed(&self, cx: &App) -> task::Launch {
        let effort = match self.effort_usable(cx) {
            true => self.effort.as_str(),
            false => "",
        };
        let model = match self.program() {
            Some(_) => self.model_text(cx),
            None => String::new(),
        };
        task::compose(
            &self.preset.command,
            self.program(),
            &model,
            effort,
            self.confirm_used(cx),
        )
    }

    /// 一段步骤收成存的样子。
    fn build_steps(&self, kit: &Kit, when: When) -> Result<Vec<fr_core::steps::Step>, Miss> {
        (self.part(when).iter().enumerate())
            .map(|(at, fill)| {
                kit.step(&fill.one, when).map_err(|err| Miss {
                    step: Some((when, at)),
                    ..Page::Steps.miss(format!("{} · {err}", kit.step_name(&fill.one.key)))
                })
            })
            .collect()
    }

    /// 收拢成一个任务；缺了、写错了的是 Err，照页的先后说头一处。
    fn build(&self, cx: &App) -> Result<model::Task, Miss> {
        let kit = self.kit(cx);
        // 提示词、预设、模型这几样只有 AI 程序有
        let ai = self.job.is_empty();
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(Page::Content.miss(tr("请填写名称")));
        }
        let job = kit
            .job(&self.job_now())
            .map_err(|err| Page::Content.miss(err))?;
        let prompt = match ai {
            true => self.prompt.read(cx).value().trim().to_string(),
            false => String::new(),
        };
        if ai && prompt.is_empty() {
            return Err(Page::Content.miss(tr("请填写提示词")));
        }
        // 仓库可以不选：在任务目录里运行
        let (repo, dir) = match &self.repo {
            Some(repo) => (repo.clone(), String::new()),
            None => (String::new(), self.dir_name(cx)),
        };
        if ai && self.preset.command.trim().is_empty() {
            return Err(Page::Content.miss(tr("请选择终端预设")));
        }
        let launch = match ai {
            true => self.launch(cx),
            false => task::custom_launch(""),
        };
        if ai && self.custom && launch.command.is_empty() {
            return Err(Page::Content.miss(tr("请填写命令")));
        }
        let schedule = self.schedule(cx).map_err(|err| Page::Time.miss(err))?;
        let on = (self.trigger.read(cx).build(cx)).map_err(|err| Page::Time.miss(err))?;
        let before = self.build_steps(&kit, When::Before)?;
        let after = self.build_steps(&kit, When::After)?;
        let tree = before.iter().position(|one| one.step == WORKTREE);
        if let Some(at) = tree.filter(|_| repo.is_empty()) {
            return Err(Miss {
                step: Some((When::Before, at)),
                ..Page::Steps.miss(tr("无仓库的任务不能在新工作树中运行"))
            });
        }
        let rules = (self.rules.draft(cx).collect(ai)).map_err(|err| Page::Rules.miss(err))?;
        let runner = self
            .runner_picked(cx)
            .map_err(|err| Page::Content.miss(err))?;
        let model = match self.program() {
            Some(_) if ai => self.model_text(cx),
            _ => String::new(),
        };
        let effort = match ai && self.effort_usable(cx) {
            true => self.effort.clone(),
            false => String::new(),
        };
        let confirm = match ai {
            true => self.confirm_used(cx),
            false => Confirm::Default,
        };
        // 本机是 Windows：用设置里给终端选的 shell（和手动开的终端一样）
        // 编辑沿用任务已有的 shell：换了电脑设置里的 shell、或在另一台电脑上改名，都不该让原来
        // 的命令换了解释器
        let shell = match (&self.editing, self.machine == LOCAL && cfg!(windows)) {
            (Some(task), _) => task.shell.clone(),
            (None, true) => fr_ui::shell::local_shell_command(&self.app, cx),
            (None, false) => Vec::new(),
        };
        let id = match &self.editing {
            Some(task) => task.id.clone(),
            None => self
                .book(cx)
                .map(|book| super::new_task_id(&book.file))
                .unwrap_or_else(|| super::new_task_id(&Default::default())),
        };
        let enabled = (self.editing.as_ref()).is_none_or(|task| task.enabled_after(&schedule));
        // 替程序信任运行的目录：程序会问信任时都替它记着（新建的工作树也先信任），除非提示了「尚未
        // 信任」又把「保存时信任此目录」取消了。任务目录一律信任
        let asks = ai && (self.run_program(cx).0).is_some_and(|program| program.asks_trust());
        let trust = asks
            && match &self.editing {
                // 编辑：没提示「尚未信任」时保持原来的，提示了按勾的来
                Some(old) if !repo.is_empty() && !self.untrusted(cx) => old.trust,
                _ => repo.is_empty() || !self.untrusted(cx) || self.trust_on_save,
            };
        let mut task = model::Task {
            id,
            name,
            prompt,
            repo,
            dir,
            // 这两样跟着步骤走（`follow_steps`）
            worktree: None,
            check: String::new(),
            job,
            before,
            after,
            rules,
            runner,
            trust,
            preset: match ai {
                true => self.preset.clone(),
                false => PresetRef::default(),
            },
            model,
            effort,
            confirm,
            launch,
            custom: ai && self.custom,
            shell,
            schedule,
            enabled,
            missed: self.missed,
            overlap: self.overlap,
            keep: self.keep,
            notify_done: self.notify_done,
            rev: self.editing.as_ref().map_or(0, |old| old.rev),
            on,
        };
        task.follow_steps();
        model::check(&task).map_err(|err| Page::Content.miss(format!("{err:#}")))?;
        Ok(task)
    }

    fn save(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let machine = self.machine.clone();
        let task = match self.build(cx) {
            Ok(task) => task,
            Err(miss) => {
                self.page = miss.page;
                let bad = miss.step.and_then(|(when, at)| self.part(when).get(at));
                if let Some(uid) = bad.map(|fill| fill.uid) {
                    self.open_step(uid, window, cx);
                }
                self.miss = Some(miss);
                cx.notify();
                return;
            }
        };
        // 编辑的这会儿它在别处变了（到点跑过、别处暂停）：只把这次改过的套上去
        let task = match (&self.editing, self.book(cx)) {
            (Some(base), Some(book)) => match book.file.task(&base.id) {
                Some(now) => task_merge::merge(base, &task, now),
                None => Err(tr("任务已在别处删除，请关闭后重新打开").to_string()),
            },
            _ => Ok(task),
        };
        let task = match task {
            Ok(task) => task,
            Err(err) => return self.failed(err, cx),
        };
        self.saving = true;
        self.miss = None;
        cx.notify();
        let id = task.id.clone();
        // 提示了「尚未信任」、勾着「保存时信任此目录」：存好就信任，不等运行前
        let grant = (self.untrusted(cx) && self.trust_on_save)
            .then(|| self.trust_key(cx))
            .flatten();
        let ops = vec![TaskOp::Set {
            task: Box::new(task),
            new: self.editing.is_none(),
        }];
        let app = self.app.clone();
        let done = app.update(cx, |app, cx| app.apply_tasks_heard(&machine, ops, cx));
        let (told, heard) = oneshot::channel();
        // 存好以后的几件事不靠编辑框：等着的时候窗口关了照样做
        let on = machine.clone();
        let task = id.clone();
        cx.spawn(async move |_, cx| {
            if let Err(err) = done.await {
                return drop(told.send(Err(err)));
            }
            if let Some(key) = grant {
                let granting = app.update(cx, |app, cx| app.grant_trust(&key, cx));
                if let Err(err) = granting.await {
                    // 存好了、没信任成：说一声（运行前常驻进程还会再试）
                    let text = tf!("任务已保存，信任目录失败：{err}", err = format!("{err:#}"));
                    app.update(cx, |_, cx| cx.emit(Notice::Error(text.into())));
                }
            }
            if run {
                app.update(cx, |app, cx| app.run_task(&on, &task, cx));
            }
            told.send(Ok(())).ok();
        })
        .detach();
        let asking = (cx.background_executor()).spawn(async move { heard.await.unwrap_or(Ok(())) });
        leave::wait(asking, window, cx, move |this, got, window, cx| {
            this.saving = false;
            cx.notify();
            match got {
                Ok(()) => {
                    (this.on_saved)(machine, id, cx);
                    window.close_dialog(cx);
                }
                Err(err) => this.failed(err, cx),
            }
        });
    }

    /// 没存成的原因写在按钮左边。
    fn failed(&mut self, err: String, cx: &mut Context<Self>) {
        self.miss = Some(Miss {
            here: false,
            ..self.page.miss(err)
        });
        cx.notify();
    }

    /// 各样填着什么：和打开时比，改过没有。
    fn shape(&self, cx: &App) -> Shape {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let steps = |list: &[Fill]| list.iter().map(|fill| fill.one.clone()).collect();
        Shape {
            repo: self.repo.clone(),
            texts: [&self.name, &self.model, &self.time, &self.date, &self.cron]
                .map(text)
                .to_vec(),
            prompt: self.prompt.read(cx).value().to_string(),
            line: self.line.read(cx).value().to_string(),
            // 没切到「自定义」时框里写着什么不算
            command: self.custom.then(|| text(&self.command)),
            job: self.job.clone(),
            jobs: self.job_now(),
            preset: self.preset.clone(),
            effort: self.effort.clone(),
            confirm: self.confirm,
            kind: self.kind,
            days: self.days.clone(),
            trigger: self.trigger.read(cx).shape(cx),
            missed: self.missed,
            overlap: self.overlap,
            before: steps(&self.before),
            after: steps(&self.after),
            rules: self.rules.draft(cx),
            keep: self.keep,
            notify_done: self.notify_done,
            runner: self.runner.read(cx).now().cloned(),
        }
    }

    /// 填到哪了，见 [`Leave`]。
    fn filling(&self, cx: &App) -> leave::Filling {
        leave::Filling {
            changed: self.start.as_ref() != Some(&self.shape(cx)),
            saving: self.saving,
        }
    }

    // ---- 画 ----

    fn label(text: &'static str, cx: &App) -> Div {
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    }

    /// 控件下面的说明。
    fn note(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .whitespace_normal()
            .child(text.into())
    }

    /// 标签在左边的一行，说明写在控件下面。控件只占标签右边剩下的宽度：窗口窄、英文长时下拉按钮截断，
    /// 勾选框的字换行，不伸出对话框。
    fn line(
        label: &'static str,
        control: AnyElement,
        note: Option<String>,
        cx: &App,
    ) -> AnyElement {
        v_flex()
            .gap(px(4.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(Self::label(label, cx).w(px(110.)).flex_none())
                    .child(h_flex().flex_1().min_w_0().child(control)),
            )
            .children(note.map(|note| Self::note(note, cx).pl(px(120.))))
            .into_any_element()
    }

    /// 一排几个选一个的小按钮（思考深度、时间的几种）。
    fn segmented<T: Clone + PartialEq + 'static>(
        id: &'static str,
        items: Vec<(T, String)>,
        current: &T,
        disabled: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) -> Div {
        let theme = cx.theme();
        let (secondary, background, muted) =
            (theme.secondary, theme.background, theme.muted_foreground);
        let pick = Rc::new(pick);
        // 窄窗口、英文时一行放不下，折行
        h_flex()
            .min_w_0()
            .flex_wrap()
            .p(px(2.))
            .gap(px(2.))
            .rounded(px(ui::RADIUS))
            .bg(secondary)
            .when(disabled, |row| row.opacity(0.5))
            .children(items.into_iter().enumerate().map(|(ix, (value, label))| {
                let on = value == *current;
                let pick = pick.clone();
                div()
                    .id((id, ix))
                    .test_support()
                    .aria_selected(on)
                    .px(px(10.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_xs()
                    .when(on, |b| {
                        b.bg(background).shadow_xs().font_weight(FontWeight::MEDIUM)
                    })
                    .when(!on, |b| b.text_color(muted))
                    .when(!disabled, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                pick(this, value.clone(), window, cx);
                                this.edited(cx);
                            }))
                    })
                    .child(label)
            }))
    }

    /// 下拉选一个。`items` 是（值, 名字, 能不能选）。
    fn drop<T: Copy + PartialEq + 'static>(
        id: &'static str,
        items: Vec<(T, String, bool)>,
        current: T,
        off: bool,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, T) + 'static,
    ) -> AnyElement {
        let button = Button::new(id).secondary().min_w_0().disabled(off);
        Self::drop_in(button, items, current, cx, move |this, value, _, _| {
            pick(this, value)
        })
    }

    fn drop_in<T: Copy + PartialEq + 'static>(
        button: Button,
        items: Vec<(T, String, bool)>,
        current: T,
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let label = (items.iter())
            .find(|(value, ..)| *value == current)
            .map(|(_, name, _)| name.clone())
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let pick = Rc::new(pick);
        button
            .small()
            .flex_shrink(1.)
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for (value, name, usable) in items.clone() {
                    let (this, pick) = (this.clone(), pick.clone());
                    menu = menu.item(
                        PopupMenuItem::new(name)
                            .checked(value == current)
                            .disabled(!usable)
                            .on_click(move |_, window, cx| {
                                this.update(cx, |this, cx| {
                                    pick(this, value, window, cx);
                                    this.edited(cx);
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    /// 一个小牌子（模型的建议、表达式的例子）。
    fn chip(
        id: impl Into<ElementId>,
        label: String,
        on: bool,
        mono: bool,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        let theme = cx.theme();
        div()
            .id(id)
            .test_support()
            .aria_selected(on)
            .px(px(8.))
            .h(px(22.))
            .flex()
            .items_center()
            .rounded_full()
            .border_1()
            .border_color(if on { theme.primary } else { theme.border })
            .when(on, |c| {
                c.text_color(theme.primary).bg(theme.primary.opacity(0.08))
            })
            .text_xs()
            .when(mono, |c| c.font_family(fr_ui::fonts::mono()))
            .cursor_pointer()
            .when(!label.is_empty(), |chip| chip.child(label))
    }

    /// 选预设、选运行内容的大一号的小牌：图标在字前面。
    fn icon_chip(
        id: impl Into<ElementId>,
        icon: Option<AnyElement>,
        label: String,
        on: bool,
        cx: &App,
    ) -> ObservedElement<Stateful<Div>> {
        Self::chip(id, String::new(), on, false, cx)
            .rounded(px(ui::RADIUS))
            .h(px(28.))
            .gap(px(6.))
            .children(icon)
            .child(label)
    }

    /// 去插件库里 `plugin` 那一页；填到一半的留着。
    fn install(&mut self, plugin: String, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.machine.clone();
        self.leave(window, cx, move |window, cx| {
            fr_ui::hooks::plugin_intro(&host, &plugin, window, cx)
        });
    }

    /// 插件不在了的那一样：缺什么，和去处理的按钮。
    fn render_lack(
        &self,
        kind: &'static str,
        plugin: &str,
        id: &str,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (this, name) = (cx.weak_entity(), plugin.to_string());
        let install = Rc::new(move |window: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.install(name.clone(), window, cx))
                .ok();
        });
        let (lacks, host) = (&self.lacks, &self.machine);
        kinds::lack_row(lacks, host, kind, plugin, id, size, install, cx)
    }

    /// 左边的四页；窗口窄时排成顶上一行，只有名字。
    fn render_nav(&self, kit: &Kit, narrow: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let (fg, muted, danger, border) = (
            theme.foreground,
            theme.muted_foreground,
            theme.danger,
            theme.border,
        );
        let (hover, picked) = (theme.list_hover, theme.list_active);
        let side = theme.sidebar.opacity(0.6);
        let items = Page::ALL.into_iter().enumerate().map(|(ix, page)| {
            let on = page == self.page;
            let bad = self
                .miss
                .as_ref()
                .is_some_and(|miss| miss.here && miss.page == page);
            let brief = match page {
                Page::Content => self.content_brief(kit, cx),
                Page::Time => self.time_brief(cx),
                Page::Steps => self.steps_brief(),
                Page::Rules => self.rules.draft(cx).text(self.job.is_empty()),
            };
            let tip: SharedString = brief.clone().into();
            let name = div().text_color(fg).truncate().child(page.label());
            let dot = bad.then(|| {
                div()
                    .id(("task-page-bad", ix))
                    .test_support()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .bg(danger)
            });
            let item = h_flex()
                .id(("task-page", ix))
                .test_support()
                .aria_label(page.label())
                .aria_selected(on)
                .relative()
                .rounded(px(8.))
                .cursor_pointer()
                .when(on, |item| item.bg(picked))
                .when(!on, |item| item.hover(|s| s.bg(hover)))
                // 窄了不写现在的设置，悬停看
                .when(narrow, |item| {
                    item.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.show_page(page, cx)));
            match narrow {
                true => item
                    .flex_1()
                    .min_w_0()
                    .min_h(px(34.))
                    .p(px(4.))
                    .justify_center()
                    .child(name.min_w_0().text_size(ui::text_px(13.)))
                    .children(dot.map(|dot| dot.absolute().top(px(5.)).right(px(5.)))),
                false => item
                    .min_h(px(48.))
                    .px(px(10.))
                    .py(px(6.))
                    .gap(px(10.))
                    .child(
                        ui::icon(page.icon())
                            .size(px(16.))
                            .flex_none()
                            .text_color(if on { fg } else { muted }),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(name.text_size(ui::text_px(14.)))
                            .child(
                                ui::clipped(("task-page-brief", ix), brief)
                                    .text_size(ui::text_px(12.))
                                    .text_color(muted),
                            ),
                    )
                    .children(dot),
            }
        });
        let items: Vec<_> = items.collect();
        let nav = div().id("task-pages").flex().flex_none().gap(px(2.));
        match narrow {
            true => nav.px(px(8.)).py(px(6.)).border_b_1(),
            false => nav
                .flex_col()
                .w(px(214.))
                .px(px(10.))
                .py(px(12.))
                .border_r_1(),
        }
        .border_color(border)
        .bg(side)
        .children(items)
    }
}

impl Render for TaskEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_lookups(cx);
        self.sync_runner(window, cx);
        let machine = self.machine.clone();
        self.trigger
            .update(cx, |trigger, cx| trigger.sync(&machine, window, cx));
        if !cx.has_active_drag() {
            self.dragged = 0;
        }
        let kit = self.kit(cx);
        self.sync_forms(&kit, window, cx);
        let narrow = window.viewport_size().width < px(NARROW);
        let rows = match self.page {
            Page::Content => self.render_content(&kit, narrow, cx),
            Page::Time => self.render_timing(cx),
            Page::Steps => self.render_steps(&kit, cx),
            Page::Rules => self.render_rules(cx),
        };
        let at = (Page::ALL.iter().position(|one| *one == self.page)).unwrap_or_default();
        let scroll = &self.scrolls[at];
        let page = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .child(
                v_flex()
                    .id(("task-page-body", at))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(scroll)
                    .gap(px(14.))
                    .py(px(if narrow { 14. } else { 16. }))
                    .pl(px(if narrow { 18. } else { 22. }))
                    .pr(px(if narrow { 18. } else { 24. }))
                    .children(rows),
            )
            .vertical_scrollbar(scroll);
        let border = cx.theme().border;
        div()
            .track_focus(&self.focus)
            .flex()
            .when(narrow, |body| body.flex_col())
            .flex_1()
            .min_h_0()
            .mx(px(-16.))
            .border_y_1()
            .border_color(border)
            .child(self.render_nav(&kit, narrow, cx))
            .child(page)
    }
}

/// 一页里的一行：不跟着窗口的高矮收缩。
fn fixed(row: impl IntoElement) -> AnyElement {
    div().flex_none().child(row).into_any_element()
}
