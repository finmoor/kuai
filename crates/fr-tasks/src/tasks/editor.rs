//! 新建、编辑定时任务的对话框（原型见 `docs/design/scheduled-tasks/design-demos/`，第二版的对话框）。
//!
//! 左边是做什么、在哪做：名称、提示词、主机和仓库、在新的工作树中运行；右边是用什么、什么时候：
//! 终端预设、模型、思考深度、时间（常用 / 高级的表达式）、触发器（`trigger.rs`），「更多选项」里是运行前检查（主机的常驻进程
//! 认得才有）、需要确认时、错过运行时间、上一次仍在运行、保留会话、停下时通知。底下一直显示「将运行」
//! 的命令，跟着选的变。
//!
//! 保存时按预设拼好命令（`fr_core::task::compose`）一起存进任务：预设存在各台电脑的设置里，主机上
//! 没有。认不出预设是哪个程序时模型、思考深度、需要确认时都灰着，提示词在程序启动后粘贴进去。
//!
//! 「将运行」右边是「自动 / 自定义」（第四版原型）：自定义时命令是一个输入框，起始内容是拼好的命令，
//! 存的就是写的（`fr_core::task::custom_launch`），模型、思考深度、需要确认时灰着不加；提示词仍由
//! Kuai 加在最后。切回自动按预设和选项重新拼，写过的不留；换预设不动写好的命令。

use std::cell::Cell;
use std::rc::Rc;

use fr_core::i18n::{tr, trc};
use fr_core::program::{Models as ModelSource, Program};
use fr_core::schedule::{Cron, CronError, Date, Schedule, Time};
use fr_core::task::{self, Confirm, EFFORTS, PromptVia};
use fr_core::tasks::{
    self as model, Missed, ModelInfo, ModelList, Overlap, PresetRef, TaskOp, WorktreeBase,
};
use fr_core::tf;
use fr_ui::app_state::AppState;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::trigger::{Edited, TriggerField};
use super::{Models, TrustKey, host_now, local_now, text};
// 模型多于这么多个时列表上面有搜索框（和对话页、新建会话页的模型栏一样）
use fr_ui::machines::LOCAL;
use fr_ui::mapping::Notice;
use fr_ui::presets::{self, Preset};
use fr_ui::settings::RepoEntry;
use fr_ui::ui;
use fr_ui::ui::SEARCH_FROM;

/// 平均每天超过这么多次时提醒一句额度
const BUSY_PER_DAY: f64 = 24.;

/// 对话框从哪开始。
pub enum Start {
    New {
        /// 放在哪台主机：从仓库、终端进来的是它们所在的那台；None 是不填，要自己选（任务页的「+」）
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

/// 保存好了：主机、任务的 id。
pub(crate) type OnSaved = Box<dyn Fn(String, String, &mut App)>;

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

/// 表达式那里给的几个例子：(说法, 表达式)。
fn examples() -> [(&'static str, &'static str); 3] {
    [
        (tr("每 30 分钟"), "*/30 * * * *"),
        (tr("工作日 09:00、18:00"), "0 9,18 * * 1-5"),
        (tr("每月 1 日 03:00"), "0 3 1 * *"),
    ]
}

/// 各程序常用的几个模型（程序表的 `common`），点了填进去（也可以自己输入）。主机没连着时只有这几个；
/// 连着的列主机上读到的，这几个在列表里有的排在前面。
fn models(program: Option<Program>) -> &'static [&'static str] {
    program.map_or(&[], Program::common_models)
}

/// Claude Code 内置的别名：和手机版共用。
pub use fr_core::task_text::claude_aliases;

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
    /// 还没选主机
    NoHost,
    Loading,
    Failed(&'a str),
    Ready(&'a ModelList),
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
    if let Start::New { machine, .. } = &start {
        let hosts = app.read(cx).task_hosts();
        if !machine.as_ref().is_some_and(|m| hosts.contains(m)) {
            let text = tr("主机未连接，无法新建定时任务。");
            let note = gpui_kit::component::notification::Notification::warning(text);
            window.push_notification(note, cx);
            return;
        }
    }
    let title: SharedString = match &start {
        Start::Edit { .. } => tr("编辑定时任务").into(),
        _ => tr("新建定时任务").into(),
    };
    let editor = cx.new(|cx| TaskEditor::new(app, start, on_saved, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let focus = editor.read(cx).name.focus_handle(cx);
            focus.focus(window, cx);
        }
        let (save, try_run) = (editor.clone(), editor.clone());
        let saving = editor.read(cx).saving;
        let problem = editor.read(cx).problem.clone();
        let danger = cx.theme().danger;
        dialog
            .title(title.clone())
            .w(px(920.))
            // 回车在提示词里是换行，不是保存
            .on_ok(|_, _, _| false)
            .child(editor.clone())
            .footer(
                DialogFooter::new()
                    .items_center()
                    // 写在按钮左边：表单比窗口高，写在表单里会落在看不见的地方
                    .children(problem.map(|problem| {
                        div()
                            .id("task-problem")
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_sm()
                            .text_color(danger)
                            .child(problem)
                    }))
                    .child(
                        Button::new("task-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("task-save-run")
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
    on_saved: OnSaved,
    /// 编辑的是哪个任务（新建、复制的是 None）
    editing: Option<model::Task>,
    /// 放在哪台主机（本机是 [`LOCAL`]）；None 是还没选
    machine: Option<String>,
    repo: Option<String>,
    name: Entity<InputState>,
    prompt: Entity<TextareaState>,
    worktree: bool,
    base: WorktreeBase,
    /// 选的预设（编辑时预设已经删了的，是任务里存的那一份）
    preset: PresetRef,
    model: Entity<InputState>,
    /// 「将运行」切到了「自定义」：运行 `command` 里写的，模型、思考深度、需要确认时不加进命令
    custom: bool,
    command: Entity<InputState>,
    effort: String,
    advanced: bool,
    kind: Kind,
    time: Entity<InputState>,
    date: Entity<InputState>,
    days: Vec<u32>,
    cron: Entity<InputState>,
    more: bool,
    /// 运行前检查的命令（[`model::Task::check`]）
    check: Entity<InputState>,
    confirm: Confirm,
    missed: Missed,
    overlap: Overlap,
    keep: u32,
    /// 完成时通知（[`model::Task::notify_done`]）
    notify_done: bool,
    problem: Option<SharedString>,
    saving: bool,
    /// 没选仓库时运行的目录：编辑的任务本来就没选仓库的是它原来的（改了名称也不换），别的按名称起
    /// （`model::task_dir_name`）
    kept_dir: Option<String>,
    /// 程序还没信任所选的仓库时，「保存时信任此目录」勾没勾
    trust_on_save: bool,
    /// 编辑、复制的那个任务原来的：任务种类、步骤照它留着（这里还没有这几栏）
    kept: model::Task,
    /// 新任务的目录名后面的几位随机字符：删了再建同名任务、两台电脑同时建同名任务，目录不重
    dir_tag: String,
    /// 模型的列表开着
    models_open: bool,
    /// 模型列表里的搜索框
    model_query: Entity<InputState>,
    /// 模型输入框的宽（画的时候量的）：列表和输入框一样宽
    model_width: Rc<Cell<Pixels>>,
    /// 上次去问的信任、读的模型列表：变了再问
    looked: Option<(Option<TrustKey>, Option<ModelsAt>)>,
    /// 「触发器」一栏
    trigger: Entity<TriggerField>,
    _subscriptions: Vec<Subscription>,
}

/// 新任务目录名后面的四位随机字符（小写字母和数字）。
fn new_dir_tag() -> String {
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
        ^ u128::from(std::process::id()) << 64;
    (0..4)
        .map(|_| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            char::from_digit(((seed >> 33) % 36) as u32, 36).unwrap_or('x')
        })
        .collect()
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

/// 主机 `machine` 上能选的预设（还没选主机时按本机的）：命令不空的。
fn choices(machine: Option<&str>, cx: &App) -> Vec<Preset> {
    presets::all(machine.unwrap_or(fr_ui::machines::LOCAL), cx)
        .into_iter()
        .filter(|preset| !preset.command.trim().is_empty())
        .collect()
}

impl TaskEditor {
    fn new(
        app: Entity<AppState>,
        start: Start,
        on_saved: OnSaved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |value: &str,
                     placeholder: &'static str,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            if !value.is_empty() {
                let value = value.to_string();
                state.update(cx, |state, cx| state.set_value(value, window, cx));
            }
            state
        };
        let hosts = app.read(cx).task_hosts();
        let mut picked = (String::new(), String::new());
        let (machine, existing, copy, repo, preset_id, prompt_text) = match start {
            // 不替人选位置：没带主机（任务页的「+」）、带的那台现在连不上的，主机和仓库都空着
            Start::New {
                machine,
                repo,
                preset,
                model,
                effort,
                prompt,
            } => {
                picked = (model, effort);
                (
                    machine.filter(|m| hosts.contains(m)),
                    None,
                    false,
                    repo,
                    preset,
                    prompt,
                )
            }
            // 没选仓库的任务：仓库空着
            Start::Edit { machine, task } => {
                let repo = (!task.repo.is_empty()).then(|| task.repo.clone());
                let prompt = task.prompt.clone();
                (Some(machine), Some(task), false, repo, None, prompt)
            }
            Start::Copy { machine, task } => {
                let repo = (!task.repo.is_empty()).then(|| task.repo.clone());
                let prompt = task.prompt.clone();
                (Some(machine), Some(task), true, repo, None, prompt)
            }
        };
        let all = choices(machine.as_deref(), cx);
        let preset = match (&existing, &preset_id) {
            // 编辑：默认用任务里存的。自定义预设的 id 是各台电脑自己起的 `custom-N`，别的电脑上
            // 同 id 的可能是另一个程序，只有内置的、或 id 连名称、命令都一致的才换成现在的
            (Some(task), _) => all
                .iter()
                .find(|preset| {
                    preset.id == task.preset.id
                        && (presets::builtins().iter().any(|b| b.id == preset.id)
                            || (preset.name == task.preset.name
                                && preset.run() == task.preset.command))
                })
                .map(preset_ref)
                .unwrap_or_else(|| task.preset.clone()),
            (None, Some(id)) => all
                .iter()
                .find(|preset| preset.id == *id)
                .map(preset_ref)
                .unwrap_or_default(),
            (None, None) => {
                presets::default_preset(machine.as_deref().unwrap_or(fr_ui::machines::LOCAL), cx)
                    .filter(|preset| !preset.command.trim().is_empty())
                    .or_else(|| all.first().cloned())
                    .map(|preset| preset_ref(&preset))
                    .unwrap_or_default()
            }
        };
        let name_text = match (&existing, copy) {
            (Some(task), true) => tf!("{name} 副本", name = task.name.as_str()),
            (Some(task), false) => task.name.clone(),
            (None, _) => String::new(),
        };
        let name = input(&name_text, tr("例如 每日提交评审"), window, cx);
        let prompt =
            cx.new(|cx| TextareaState::new(window, cx).placeholder(tr("每次运行的首条消息")));
        if !prompt_text.is_empty() {
            prompt.update(cx, |state, cx| state.set_value(prompt_text, window, cx));
        }
        let (picked_model, picked_effort) = picked;
        let task_model = existing
            .as_ref()
            .map(|t| t.model.clone())
            .unwrap_or(picked_model);
        let model = input(&task_model, tr("留空使用程序设置"), window, cx);
        // 命令是自定义的任务：编辑、复制时接着是自定义，输入框里是存的命令
        let custom = existing.as_ref().is_some_and(|task| task.custom);
        let command_text = existing
            .as_ref()
            .filter(|_| custom)
            .map(|task| task.launch.command.clone())
            .unwrap_or_default();
        let command = input(&command_text, tr("要运行的命令"), window, cx);
        let check_text = (existing.as_ref())
            .map(|task| task.check.clone())
            .unwrap_or_default();
        let check = input(&check_text, tr("留空不检查"), window, cx);
        // 时间：编辑时按任务的来，新建默认每天 09:00
        let schedule = existing
            .as_ref()
            .map(|task| task.schedule.clone())
            .unwrap_or(Schedule::Daily {
                time: Time::new(9, 0),
            });
        let (kind, time_text, date_text, days, cron_text, advanced) = match &schedule {
            Schedule::Once { date, time } => (
                Kind::Once,
                time.to_string(),
                date.to_string(),
                vec![1],
                String::new(),
                false,
            ),
            Schedule::Hourly => (
                Kind::Hourly,
                "09:00".into(),
                String::new(),
                vec![1],
                String::new(),
                false,
            ),
            Schedule::Daily { time } => (
                Kind::Daily,
                time.to_string(),
                String::new(),
                vec![1],
                String::new(),
                false,
            ),
            Schedule::Weekdays { time } => (
                Kind::Weekdays,
                time.to_string(),
                String::new(),
                vec![1],
                String::new(),
                false,
            ),
            Schedule::Weekly { days, time } => (
                Kind::Weekly,
                time.to_string(),
                String::new(),
                days.clone(),
                String::new(),
                false,
            ),
            Schedule::Cron { expr } => (
                Kind::Daily,
                "09:00".into(),
                String::new(),
                vec![1],
                expr.clone(),
                true,
            ),
            Schedule::Manual => (
                Kind::Manual,
                "09:00".into(),
                String::new(),
                vec![1],
                String::new(),
                false,
            ),
        };
        // 「仅一次」默认明天
        let date_text = match date_text.is_empty() {
            false => date_text,
            true => {
                let clock = machine
                    .as_deref()
                    .and_then(|machine| app.read(cx).task_book(machine))
                    .and_then(|book| book.file.clock.clone());
                let today = clock.as_ref().map_or_else(|| local_now().0, host_now);
                let tomorrow = today.plus_minutes(1440);
                Date::new(tomorrow.year, tomorrow.month, tomorrow.day).to_string()
            }
        };
        let time = input(&time_text, "HH:MM", window, cx);
        let date = input(&date_text, "YYYY-MM-DD", window, cx);
        let cron = input(&cron_text, tr("例如 */30 * * * *"), window, cx);
        let mut subscriptions = Vec::new();
        for state in [&name, &model, &time, &date, &cron, &command, &check] {
            subscriptions.push(cx.subscribe_in(
                state,
                window,
                |this: &mut Self, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.problem = None;
                        cx.notify();
                    }
                },
            ));
        }
        subscriptions.push(cx.subscribe_in(
            &prompt,
            window,
            |this: &mut Self, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.problem = None;
                    cx.notify();
                }
            },
        ));
        // 模型列表里的搜索：边打边筛，回车选第一个
        let model_query = input("", tr("搜索模型"), window, cx);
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
        let kept_dir = existing
            .as_ref()
            .filter(|task| !copy && task.repo.is_empty() && !task.dir.is_empty())
            .map(|task| task.dir.clone());
        // 编辑时沿用任务原来的授权，取消过信任的不因为改了时间又被默认勾上
        let trust_on_save = existing
            .as_ref()
            .filter(|_| !copy)
            .is_none_or(|task| task.trust);
        let defaults = model::Task {
            id: String::new(),
            name: String::new(),
            prompt: String::new(),
            repo: String::new(),
            dir: String::new(),
            worktree: None,
            trust: false,
            preset: PresetRef::default(),
            model: String::new(),
            effort: picked_effort,
            confirm: Confirm::Default,
            launch: task::compose("", None, "", "", Confirm::Default),
            custom: false,
            shell: Vec::new(),
            schedule: Schedule::Manual,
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
        };
        let base = existing.clone().unwrap_or(defaults);
        let trigger = cx.new(|_| TriggerField::new(app.clone(), base.on.clone()));
        subscriptions.push(
            cx.subscribe(&trigger, |this: &mut Self, _, _: &Edited, cx| {
                this.problem = None;
                cx.notify();
            }),
        );
        let mut this = Self {
            app,
            on_saved,
            editing: existing.filter(|_| !copy),
            machine,
            repo,
            name,
            prompt,
            worktree: base.worktree.is_some(),
            base: base.worktree.unwrap_or_default(),
            preset,
            model,
            custom,
            command,
            effort: base.effort.clone(),
            advanced,
            kind,
            time,
            date,
            days,
            cron,
            // 设了运行前检查的展开着：一眼看得见
            more: !base.check.is_empty(),
            check,
            confirm: base.confirm,
            missed: base.missed,
            overlap: base.overlap,
            keep: base.keep,
            notify_done: base.notify_done,
            problem: None,
            saving: false,
            kept_dir,
            trust_on_save,
            kept: base.clone(),
            dir_tag: new_dir_tag(),
            models_open: false,
            model_query,
            model_width: Rc::new(Cell::new(px(0.))),
            looked: None,
            trigger,
            _subscriptions: subscriptions,
        };
        this.fix_repo(cx);
        this
    }

    /// 选的仓库不在这台的列表里（没选主机、带进来的仓库已从列表移除）：清掉，要自己选，不替人挑一个。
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

    /// 选的主机的仓库列表；没选主机是空的。
    fn repos(&self, cx: &App) -> Vec<RepoEntry> {
        self.machine
            .as_deref()
            .and_then(|machine| self.app.read(cx).repos_on(machine))
            .unwrap_or_default()
    }

    /// 选的主机上的任务（时钟、是不是 root）；没选主机是 None。
    fn book<'a>(&self, cx: &'a App) -> Option<&'a super::Book> {
        self.app.read(cx).task_book(self.machine.as_deref()?)
    }

    fn program(&self) -> Option<Program> {
        Program::with_args(&self.preset.command)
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
        self.machine
            .as_deref()
            .is_some_and(|machine| self.app.read(cx).live_conn(machine).is_some())
    }

    /// 没选仓库时运行的目录名：编辑的任务原来就没选仓库的用原来的，别的按名称起、后面加随机字符
    /// （已删的任务留下的目录、同时新建的同名任务都不会被接管），和这台主机上别的任务的不重。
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
        let base = model::task_dir_name(&self.name.read(cx).value(), &[]);
        model::task_dir_name(&format!("{base}-{}", self.dir_tag), &taken)
    }

    /// 实际运行的程序和它的命令：自定义的看写的命令，不然看预设。
    fn run_program(&self, cx: &App) -> (Option<Program>, String) {
        match self.custom {
            true => {
                let command = self.command.read(cx).value().to_string();
                (Program::with_args(&command), command)
            }
            false => (self.program(), self.preset.command.clone()),
        }
    }

    /// 要问程序信任了没有的：选了仓库、程序会问信任（没选仓库的任务目录是 Kuai 建的，直接信任）。
    fn trust_key(&self, cx: &App) -> Option<TrustKey> {
        let machine = self.machine.as_deref()?;
        let repo = self.repo.as_deref()?;
        let (program, command) = self.run_program(cx);
        TrustKey::new(machine, program?, &command, repo, "")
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

    /// 模型列表在哪读：选了主机、认得出程序、不是 Claude Code（它的是内置的别名）。
    fn models_at(&self) -> Option<ModelsAt> {
        let program = self.program().filter(|program| program.lists_models())?;
        Some((self.machine.clone()?, program, self.preset.command.clone()))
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

    /// 模型能从哪儿列。
    fn list_state<'a>(&self, cx: &'a App) -> ListState<'a> {
        let Some(program) = self.program() else {
            return ListState::Common;
        };
        if !program.lists_models() {
            return ListState::Aliases;
        }
        let Some(machine) = self.machine.as_deref() else {
            return ListState::NoHost;
        };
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
        let (Some(machine), Some(program)) = (self.machine.as_deref(), self.program()) else {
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
    fn listed_models(&self, cx: &App) -> Vec<ModelInfo> {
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
    fn pick_model(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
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

    /// 所选主机的常驻进程以 root 运行（不知道的、没选主机的算不是）。
    /// 选的主机认得运行前检查（常驻进程有 `task_check`）。
    fn can_check(&self, cx: &App) -> bool {
        let Some(machine) = &self.machine else {
            return false;
        };
        (self.app.read(cx).links.get(machine))
            .is_some_and(|conn| conn.can(fr_core::protocol::CAP_TASK_CHECK))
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
            true => Program::with_args(&launch.command),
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

    /// 现在填的时间；写错了的是 Err（说明）。
    fn schedule(&self, cx: &App) -> Result<Schedule, String> {
        if self.advanced {
            let expr = self.cron.read(cx).value().trim().to_string();
            return match Cron::parse(&expr) {
                Ok(_) => Ok(Schedule::Cron { expr }),
                Err(err) => Err(cron_problem(&err)),
            };
        }
        let time = || {
            Time::parse(&self.time.read(cx).value())
                .ok_or_else(|| tr("时间格式：时:分（如 09:30）").to_string())
        };
        Ok(match self.kind {
            Kind::Once => {
                let date = Date::parse(&self.date.read(cx).value())
                    .ok_or_else(|| tr("日期格式：年-月-日（如 2026-11-28）").to_string())?;
                Schedule::Once {
                    date,
                    time: time()?,
                }
            }
            Kind::Hourly => Schedule::Hourly,
            Kind::Daily => Schedule::Daily { time: time()? },
            Kind::Weekdays => Schedule::Weekdays { time: time()? },
            Kind::Weekly => {
                if self.days.is_empty() {
                    return Err(tr("请至少选一天").to_string());
                }
                Schedule::Weekly {
                    days: text::sorted_days(&self.days),
                    time: time()?,
                }
            }
            Kind::Manual => Schedule::Manual,
        })
    }

    /// 「将运行」在「自动」和「自定义」之间切。切到自定义时输入框里先放拼好的命令（每次都重新放：
    /// 切回自动时写过的不留），焦点进去。
    fn set_custom(&mut self, custom: bool, window: &mut Window, cx: &mut Context<Self>) {
        if custom == self.custom {
            return;
        }
        if custom {
            let command = self.composed(cx).command;
            self.command.update(cx, |state, cx| {
                state.set_value(command, window, cx);
                state.focus(window, cx);
            });
        }
        self.custom = custom;
        self.problem = None;
        cx.notify();
    }

    /// 在「常用」和「高级」之间切。切到高级时把常用里选的换成表达式带过去。
    fn set_advanced(&mut self, advanced: bool, window: &mut Window, cx: &mut Context<Self>) {
        if advanced == self.advanced {
            return;
        }
        if advanced
            && let Ok(schedule) = self.schedule(cx)
            && let Some(expr) = schedule.cron_text()
        {
            self.cron
                .update(cx, |state, cx| state.set_value(expr, window, cx));
        }
        self.advanced = advanced;
        self.problem = None;
        cx.notify();
    }

    fn host_clock(&self, cx: &App) -> Option<fr_core::tasks::Clock> {
        self.book(cx).and_then(|book| book.file.clock.clone())
    }

    /// 收拢成一个任务和它放在哪台主机；缺了、写错了的是 Err（说明）。
    fn build(&self, cx: &App) -> Result<(String, model::Task), String> {
        let name = self.name.read(cx).value().trim().to_string();
        let prompt = self.prompt.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(tr("请填写名称").into());
        }
        if prompt.is_empty() {
            return Err(tr("请填写提示词").into());
        }
        let Some(machine) = self.machine.clone() else {
            return Err(tr("请选择主机").into());
        };
        // 仓库可以不选：在任务目录里运行
        let (repo, dir) = match &self.repo {
            Some(repo) => (repo.clone(), String::new()),
            None => (String::new(), self.dir_name(cx)),
        };
        if self.preset.command.trim().is_empty() {
            return Err(tr("请选择终端预设").into());
        }
        let launch = self.launch(cx);
        if self.custom && launch.command.is_empty() {
            return Err(tr("请填写命令").into());
        }
        let schedule = self.schedule(cx)?;
        let model = match self.program() {
            Some(_) => self.model_text(cx),
            None => String::new(),
        };
        let effort = match self.effort_usable(cx) {
            true => self.effort.clone(),
            false => String::new(),
        };
        let confirm = self.confirm_used(cx);
        // 本机是 Windows：用设置里给终端选的 shell（和手动开的终端一样）
        // 编辑沿用任务已有的 shell：换了电脑设置里的 shell、或在另一台电脑上改名，都不该让原来
        // 的命令换了解释器
        let shell = match (&self.editing, machine == LOCAL && cfg!(windows)) {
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
        let asks = self
            .run_program(cx)
            .0
            .is_some_and(|program| program.asks_trust());
        let trust = asks
            && match &self.editing {
                // 编辑：没提示「尚未信任」时保持原来的，提示了按勾的来
                Some(old) if !repo.is_empty() && !self.untrusted(cx) => old.trust,
                _ => repo.is_empty() || !self.untrusted(cx) || self.trust_on_save,
            };
        let worktree = self
            .worktree
            .then_some(self.base)
            .filter(|_| !repo.is_empty());
        let mut task = model::Task {
            id,
            name,
            prompt,
            repo,
            dir,
            worktree,
            job: self.kept.job.clone(),
            before: self.kept.before.clone(),
            after: self.kept.after.clone(),
            rules: self.kept.rules.clone(),
            runner: self.kept.runner.clone(),
            trust,
            preset: self.preset.clone(),
            model,
            effort,
            confirm,
            launch,
            custom: self.custom,
            shell,
            schedule,
            // 主机的常驻进程不认得的不出这一栏：编辑时原样留着（那样的主机上也不会有）
            check: match self.can_check(cx) {
                true => self.check.read(cx).value().trim().to_string(),
                false => (self.editing.as_ref())
                    .map(|old| old.check.clone())
                    .unwrap_or_default(),
            },
            enabled,
            missed: self.missed,
            overlap: self.overlap,
            keep: self.keep,
            notify_done: self.notify_done,
            rev: self.editing.as_ref().map_or(0, |old| old.rev),
            on: self.trigger.read(cx).build(cx)?,
        };
        task.follow_cells();
        model::check(&task).map_err(|err| format!("{err:#}"))?;
        Ok((machine, task))
    }

    fn save(&mut self, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let (machine, task) = match self.build(cx) {
            Ok(built) => built,
            Err(problem) => {
                self.problem = Some(problem.into());
                cx.notify();
                return;
            }
        };
        self.saving = true;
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
        let done = self
            .app
            .update(cx, |app, cx| app.apply_tasks(&machine, ops, cx));
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            let saved = done.await.is_some();
            if saved && let Some(key) = grant {
                let granting = this
                    .update(cx, |this, cx| {
                        this.app.update(cx, |app, cx| app.grant_trust(&key, cx))
                    })
                    .ok();
                if let Some(granting) = granting
                    && let Err(err) = granting.await
                {
                    // 存好了、没信任成：说一声（运行前常驻进程还会再试）
                    let text = tf!("任务已保存，信任目录失败：{err}", err = format!("{err:#}"));
                    this.update(cx, |this, cx| {
                        this.app
                            .update(cx, |_, cx| cx.emit(Notice::Error(text.into())));
                    })
                    .ok();
                }
            }
            let updated = this.update(cx, |this, cx| {
                this.saving = false;
                cx.notify();
                if !saved {
                    return;
                }
                if run {
                    this.app
                        .update(cx, |app, cx| app.run_task(&machine, &id, cx));
                }
                (this.on_saved)(machine.clone(), id.clone(), cx);
            });
            if saved && updated.is_ok() {
                window_handle
                    .update(cx, |_, window, cx| window.close_dialog(cx))
                    .ok();
            }
        })
        .detach();
    }

    // ---- 画 ----

    fn label(text: &'static str, cx: &App) -> Div {
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(text)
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
        let pick = std::rc::Rc::new(pick);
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
                                this.problem = None;
                                cx.notify();
                            }))
                    })
                    .child(label)
            }))
    }

    /// 一个小牌子（模型的建议、表达式的例子）。
    fn chip(
        id: impl Into<ElementId>,
        label: String,
        on: bool,
        mono: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let theme = cx.theme();
        div()
            .id(id)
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
            .child(label)
    }

    fn render_location(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let app = self.app.read(cx);
        let host_label = |key: &str| -> String {
            let name = app.machine_name(key).to_string();
            match app.task_book(key).and_then(|book| book.file.clock.as_ref()) {
                Some(clock) => tf!("{name}（{zone}）", name, zone = clock.offset_text()),
                None => name,
            }
        };
        let current_host = match &self.machine {
            Some(key) => host_label(key),
            None => tr("选择主机").to_string(),
        };
        let repos = self.repos(cx);
        let app = self.app.read(cx);
        let repo_items: Vec<(String, String)> = repos
            .iter()
            .map(|entry| (entry.path.clone(), app.repo_name(entry).to_string()))
            .collect();
        let current_repo = self
            .repo
            .as_ref()
            .map(|path| {
                repo_items
                    .iter()
                    .find(|(p, _)| p == path)
                    .map_or_else(|| path.clone(), |(_, name)| name.clone())
            })
            .unwrap_or_else(|| tr("仓库（可选）").to_string());
        let repo_pick = this.clone();
        let repo_now = self.repo.clone();
        // 主机是窗口定的，这里只写出来，不选
        let host_glyph = match self.machine.as_deref() == Some(LOCAL) {
            true => IconName::Monitor,
            false => IconName::Server,
        };
        let host_shown = h_flex()
            .id("task-host")
            .flex_none()
            .gap(px(5.))
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(ui::icon_small(host_glyph).flex_none())
            .child(current_host)
            .tooltip(|window, cx| ui::tip(tr("任务由此主机保存和运行"), window, cx));
        let chosen = self.machine.is_some();
        let muted = cx.theme().muted_foreground;
        let none_pick = this.clone();
        let repo_button = Button::new("task-repo")
            .small()
            .label(current_repo)
            .dropdown_caret(true)
            .disabled(!chosen)
            .when(!chosen, |button| button.tooltip(tr("先选择主机")))
            .dropdown_menu(move |mut menu, _, _| {
                // 第一项「不选仓库」：在任务自己的目录里运行
                let pick = none_pick.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex().gap(px(10.)).child(tr("不选仓库")).child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("在任务目录中运行")),
                        )
                    })
                    .checked(repo_now.is_none())
                    .on_click(move |_, _, cx| {
                        pick.update(cx, |this, cx| {
                            this.repo = None;
                            this.worktree = false;
                            this.problem = None;
                            cx.notify();
                        })
                        .ok();
                    }),
                );
                if !repo_items.is_empty() {
                    menu = menu.separator();
                }
                for (path, label) in repo_items.clone() {
                    let pick = repo_pick.clone();
                    let checked = repo_now.as_deref() == Some(path.as_str());
                    menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                        move |_, _, cx| {
                            let path = path.clone();
                            pick.update(cx, |this, cx| {
                                this.repo = Some(path);
                                this.problem = None;
                                cx.notify();
                            })
                            .ok();
                        },
                    ));
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        let base_pick = this.clone();
        let base_now = self.base;
        let base_label = match self.base {
            WorktreeBase::Head => tr("仓库检出的提交"),
            WorktreeBase::Remote => tr("远程默认分支的最新提交（先获取）"),
        };
        let repo_name = self
            .repo
            .as_ref()
            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string())
            .unwrap_or_default();
        let worktree_note = tf!(
            "每次新建工作树 {repo}.worktrees/任务名-月日-时分 及同名分支，未提交改动不受影响。会话结束时仅删除无改动的工作树。",
            repo = repo_name
        );
        // 没选仓库就没有工作树
        let no_worktree = self.repo.is_none();
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("位置"), cx))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(host_shown)
                    .child(div().min_w_0().child(repo_button)),
            )
            .children(self.render_place_note(cx))
            .child(
                Checkbox::new("task-worktree")
                    .label(match no_worktree {
                        true => tr("在新工作树中运行（须选仓库）"),
                        false => tr("在新工作树中运行"),
                    })
                    .checked(self.worktree && !no_worktree)
                    .disabled(no_worktree)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.worktree = *on;
                        cx.notify();
                    })),
            )
            .when(self.worktree && !no_worktree, |col| {
                col.child(
                    h_flex()
                        .gap(px(8.))
                        .child(Self::label(tr("基于"), cx))
                        .child(
                            Button::new("task-base")
                                .small()
                                .label(base_label)
                                .dropdown_caret(true)
                                .dropdown_menu(move |menu, _, _| {
                                    let (a, b) = (base_pick.clone(), base_pick.clone());
                                    menu.item(
                                        PopupMenuItem::new(tr("仓库检出的提交"))
                                            .checked(base_now == WorktreeBase::Head)
                                            .on_click(move |_, _, cx| {
                                                a.update(cx, |this, cx| {
                                                    this.base = WorktreeBase::Head;
                                                    cx.notify();
                                                })
                                                .ok();
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(tr("远程默认分支的最新提交（先获取）"))
                                            .checked(base_now == WorktreeBase::Remote)
                                            .on_click(move |_, _, cx| {
                                                b.update(cx, |this, cx| {
                                                    this.base = WorktreeBase::Remote;
                                                    cx.notify();
                                                })
                                                .ok();
                                            }),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(worktree_note),
                )
            })
            .into_any_element()
    }

    /// 位置下面：没选仓库时说在哪运行；选了仓库、程序还没信任它时提示，「保存时信任此目录」。
    fn render_place_note(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let machine = self.machine.as_deref()?;
        if !self.host_live(cx) {
            return None;
        }
        let theme = cx.theme();
        let (muted, warning, fg) = (theme.muted_foreground, theme.warning, theme.foreground);
        let app = self.app.read(cx);
        let host = app.machine_name(machine).to_string();
        let Some(repo) = self.repo.as_deref() else {
            let text = text::fit_host(
                tf!(
                    "任务目录：{host} · {dir}（首次运行时新建）",
                    host = host.as_str(),
                    dir = text::task_dir(&self.dir_name(cx))
                ),
                &host,
            );
            return Some(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(text)
                    .into_any_element(),
            );
        };
        if !self.untrusted(cx) {
            return None;
        }
        let program = self.run_program(cx).0?;
        let windows = app.machine(machine).is_some_and(|m| m.windows);
        let name = app
            .repo_name(&fr_ui::machines::own_entry(machine, windows, repo))
            .to_string();
        let program = program.name;
        let mut after = tr("信任后将启用项目设置（钩子、MCP 服务器等）。").to_string();
        if self.worktree {
            after.push_str(tr("新工作树也将自动信任。"));
        }
        Some(
            v_flex()
                .gap(px(6.))
                .mt(px(2.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(ui::RADIUS))
                .border_1()
                .border_color(warning.opacity(0.45))
                .bg(warning.opacity(0.07))
                .text_xs()
                .child(
                    h_flex()
                        .items_start()
                        .gap(px(7.))
                        .text_color(fg)
                        .child(
                            ui::icon(IconName::ShieldAlert)
                                .size(px(14.))
                                .flex_none()
                                .text_color(warning),
                        )
                        .child(div().min_w_0().whitespace_normal().child(tf!(
                            "{program} 尚未信任 {repo}，无人确认时任务将暂停。",
                            program,
                            repo = name
                        ))),
                )
                .child(
                    div().pl(px(21.)).child(
                        Checkbox::new("task-trust")
                            .label(tr("保存时信任此目录"))
                            .checked(self.trust_on_save)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.trust_on_save = *on;
                                cx.notify();
                            })),
                    ),
                )
                .child(
                    div()
                        .pl(px(45.))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(after),
                )
                .into_any_element(),
        )
    }

    fn render_presets(&self, cx: &mut Context<Self>) -> AnyElement {
        let all = choices(self.machine.as_deref(), cx);
        let mut chips: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(ix, preset)| {
                let on = preset.id == self.preset.id;
                let picked = preset_ref(preset);
                let icon = presets::icon(&preset.icon)
                    .size(px(14.))
                    .text_color(presets::color(&preset.icon, preset.hue, cx));
                Self::chip(("task-preset", ix), preset.name.clone(), on, false, cx)
                    .rounded(px(ui::RADIUS))
                    .h(px(28.))
                    .gap(px(6.))
                    .child(icon)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // 换到另一个程序：模型是各家自己的名字（Claude Code 的 sonnet 给 Antigravity CLI
                        // 不认），悄悄清掉，不另外提示；同一种写法的
                        // （Claude Code 和自己加的 Claude）留着
                        let changed = Program::with_args(&picked.command) != this.program();
                        if changed && !this.model_text(cx).is_empty() {
                            this.model
                                .update(cx, |state, cx| state.set_value("", window, cx));
                        }
                        this.preset = picked.clone();
                        this.problem = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        // 编辑时任务用的预设已经删了：照样列出来、选中
        if !self.preset.id.is_empty() && !all.iter().any(|p| p.id == self.preset.id) {
            chips.push(
                Self::chip(
                    "task-preset-gone",
                    self.preset.name.clone(),
                    true,
                    false,
                    cx,
                )
                .rounded(px(ui::RADIUS))
                .h(px(28.))
                .tooltip(|window, cx| ui::tip(tr("预设已删除，任务保留原命令"), window, cx))
                .into_any_element(),
            );
        }
        let accent = cx.theme().primary;
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .child(Self::label(tr("终端预设"), cx))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("task-manage-presets")
                            .text_xs()
                            .text_color(accent)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(tr("管理预设…"))
                            .on_click(|_, window, cx| {
                                window.close_dialog(cx);
                                fr_ui::hooks::host_page(fr_ui::hooks::HostPage::Presets, cx);
                            }),
                    ),
            )
            .child(h_flex().flex_wrap().gap(px(6.)).children(chips))
            .into_any_element()
    }

    fn render_model(&self, cx: &mut Context<Self>) -> AnyElement {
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
        // 读主机上的模型列表时：读着、读不到、没选主机的写一句，读到了的列常用的几个和「全部 N 个」
        let host = self
            .machine
            .as_deref()
            .map(|machine| self.app.read(cx).machine_name(machine).to_string())
            .unwrap_or_default();
        let status: Option<AnyElement> = match self.list_state(cx) {
            ListState::NoHost => Some(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("请选择主机以查看模型。"))
                    .into_any_element(),
            ),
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
        let host = this
            .machine
            .as_deref()
            .map(|machine| this.app.read(cx).machine_name(machine).to_string())
            .unwrap_or_default();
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
                        let ago = text::ago(list.fetched, super::now_secs());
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

    fn render_effort(&self, cx: &mut Context<Self>) -> AnyElement {
        let usable = self.effort_usable(cx) && !self.custom;
        let items: Vec<(String, String)> = std::iter::once(String::new())
            .chain(EFFORTS.iter().map(|e| e.to_string()))
            .map(|e| (e.clone(), text::effort(&e)))
            .collect();
        // 自定义时照样显示选的那一档（切回自动还是它），只是灰着；模型名里带了档位的，灰着显示那一档
        let in_model = self.effort_in_model(cx);
        let current = match (in_model, self.effort_usable(cx)) {
            (Some(effort), _) => effort.to_string(),
            (None, true) => self.effort.clone(),
            (None, false) => String::new(),
        };
        let tip: Option<SharedString> = match self.program() {
            _ if self.custom => Some(tr("模型、思考深度及确认方式以自定义命令为准。").into()),
            _ if in_model.is_some() => Some(tr("模型名称已含思考深度。").into()),
            Some(program) if program.term_model() && !program.term_effort() => {
                Some(tf!("{program} 不支持指定思考深度。", program = program.name).into())
            }
            Some(program) if program.effort_needs_model() && !usable => {
                Some(tf!("请先选择 {program} 模型。", program = program.name).into())
            }
            _ => None,
        };
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("思考深度"), cx))
            .child(h_flex().child(Self::segmented(
                "task-effort",
                items,
                &current,
                !usable,
                cx,
                |this, value, _, _| this.effort = value,
            )))
            .children(tip.map(|tip| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_normal()
                    .child(tip)
            }))
            .into_any_element()
    }

    fn render_time(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning, danger) = (theme.muted_foreground, theme.warning, theme.danger);
        let toggle = Self::segmented(
            "task-time-mode",
            vec![
                (false, tr("常用").to_string()),
                (true, tr("高级").to_string()),
            ],
            &self.advanced,
            false,
            cx,
            |this, advanced, window, cx| this.set_advanced(advanced, window, cx),
        );
        let clock = self.host_clock(cx);
        let host = self
            .machine
            .as_deref()
            .map(|machine| self.app.read(cx).machine_name(machine))
            .unwrap_or_default();
        let now = clock.as_ref().map(host_now);
        let schedule = self.schedule(cx);
        let mut body = v_flex().gap(px(8.));
        if self.advanced {
            let examples: Vec<AnyElement> = examples()
                .into_iter()
                .enumerate()
                .map(|(ix, (label, expr))| {
                    Self::chip(
                        ("task-cron-example", ix),
                        label.to_string(),
                        false,
                        false,
                        cx,
                    )
                    .tooltip(move |window, cx| ui::tip(expr, window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cron
                            .update(cx, |state, cx| state.set_value(expr, window, cx));
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect();
            body = body
                .child(
                    h_flex()
                        .gap(px(10.))
                        .child(div().w(px(220.)).child(Input::new(&self.cron).small()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .font_family(fr_ui::fonts::mono())
                                .child(tr("分 时 日 月 周")),
                        ),
                )
                .child(h_flex().flex_wrap().gap(px(6.)).children(examples));
            match (&schedule, &now) {
                (Ok(schedule), Some(now)) => {
                    let mut at = *now;
                    let mut next: Vec<String> = Vec::new();
                    for _ in 0..3 {
                        match schedule.next_after(&at) {
                            Some(t) => {
                                next.push(text::when(&t, now));
                                at = t;
                            }
                            None => break,
                        }
                    }
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tf!("接下来：{list}", list = next.join(tr("、")))),
                    );
                    let per_day = schedule.per_day(now);
                    if per_day > BUSY_PER_DAY {
                        body = body.child(div().text_xs().text_color(warning).child(tf!(
                            "每天约 {n} 次，每次运行均消耗额度。",
                            n = format!("{per_day:.0}")
                        )));
                    }
                }
                (Err(problem), _) => {
                    body = body.child(div().text_xs().text_color(danger).child(problem.clone()));
                }
                _ => {}
            }
        } else {
            let kinds: Vec<(Kind, String)> = Kind::ALL
                .iter()
                .map(|k| (*k, k.label().to_string()))
                .collect();
            body = body.child(h_flex().child(Self::segmented(
                "task-kind",
                kinds,
                &self.kind,
                false,
                cx,
                |this, kind, _, _| this.kind = kind,
            )));
            let needs_time = !matches!(self.kind, Kind::Hourly | Kind::Manual);
            let mut row = h_flex().gap(px(8.)).flex_wrap();
            if self.kind == Kind::Once {
                row = row.child(div().w(px(120.)).child(Input::new(&self.date).small()));
            }
            if needs_time {
                row = row.child(div().w(px(80.)).child(Input::new(&self.time).small()));
            }
            if self.kind == Kind::Weekly {
                for (ix, day) in [1u32, 2, 3, 4, 5, 6, 0].into_iter().enumerate() {
                    let on = self.days.contains(&day);
                    row = row.child(
                        Self::chip(
                            ("task-day", ix),
                            text::weekday(day).to_string(),
                            on,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.days.contains(&day) {
                                true => this.days.retain(|d| *d != day),
                                false => this.days.push(day),
                            }
                            this.problem = None;
                            cx.notify();
                        })),
                    );
                }
            }
            if matches!(self.kind, Kind::Hourly) {
                row = row.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("每小时整点运行")),
                )
            }
            body = body.child(row);
            if let Err(problem) = &schedule {
                body = body.child(div().text_xs().text_color(danger).child(problem.clone()));
            }
        }
        // 按哪台的时间；下次运行（和本机时区不同时另写本机时间）。还没选主机时不知道按哪台的钟
        let manual = self.kind == Kind::Manual && !self.advanced;
        if self.machine.is_none() && !manual {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(tr("选择主机后，按主机时间显示下次运行。")),
            );
        }
        if let (Some(clock), Some(now)) = (&clock, &now)
            && !manual
        {
            let (zone, hhmm) = (
                clock.offset_text(),
                format!("{:02}:{:02}", now.hour, now.minute),
            );
            let mut line = match self.machine.as_deref() == Some(LOCAL) {
                true => tf!("本机时间 {now}（{zone}）。", zone, now = hhmm),
                false => tf!(
                    "{host} 时间 {now}（{zone}）。",
                    host = host.to_string(),
                    zone,
                    now = hhmm
                ),
            };
            if let Ok(schedule) = &schedule {
                match schedule.next_after(now) {
                    Some(next) => {
                        line.push_str(&tf!(
                            "下次运行：{when}（{until}",
                            when = text::when(&next, now),
                            until = text::until(&next, now)
                        ));
                        let (local, _) = local_now();
                        let local_next = super::local_of(&next, clock);
                        if local_next != next {
                            line.push_str(&tf!(
                                "，本机时间 {when}",
                                when = text::when(&local_next, &local)
                            ));
                        }
                        line.push_str(tr("）"));
                    }
                    None => line.push_str(tr("计划时间已过，不再运行。")),
                }
            }
            body = body.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .whitespace_normal()
                    .child(line),
            );
        }
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .child(Self::label(tr("时间"), cx))
                    .child(div().flex_1())
                    .child(toggle),
            )
            .child(body)
            .into_any_element()
    }

    /// 触发器：和时间并存。主机的常驻进程不认得的不出这一栏（存的时候照原来的）。
    fn render_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let trigger = self.trigger.read(cx);
        if !trigger.usable(self.machine.as_deref(), cx) {
            return None;
        }
        let timed = self.advanced || self.kind != Kind::Manual;
        let both = trigger.picked() && timed;
        let muted = cx.theme().muted_foreground;
        Some(
            v_flex()
                .gap(px(6.))
                .child(Self::label(tr("触发器"), cx))
                .child(self.trigger.clone())
                .when(both, |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(tr("仅由触发器运行时，时间请选择「手动」。")),
                    )
                })
                .into_any_element(),
        )
    }

    fn render_more(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg) = (theme.muted_foreground, theme.foreground);
        let this = cx.entity().downgrade();
        let header = h_flex()
            .id("task-more")
            .gap(px(4.))
            .text_xs()
            .text_color(fg)
            .cursor_pointer()
            .child(
                Icon::new(if self.more {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12.)),
            )
            .child(tr("更多选项"))
            .when(!self.more, |h| {
                // 收着时把改过的写在后面，免得看不见
                let mut changed: Vec<String> = Vec::new();
                if self.can_check(cx) && !self.check.read(cx).value().trim().is_empty() {
                    changed.push(tr("运行前检查").to_string());
                }
                if self.custom {
                    changed.push(tr("确认方式：命令指定").to_string());
                } else if self.confirm != Confirm::Default {
                    changed.push(text::confirm(self.confirm).to_string());
                }
                if self.keep != 3 && !self.stays(cx) {
                    changed.push(tf!("保留会话：{n}", n = text::keep(self.keep)));
                }
                if self.notify_done {
                    changed.push(tr("完成时通知").to_string());
                }
                h.when(!changed.is_empty(), |h| {
                    h.child(
                        div()
                            .text_color(muted)
                            .child(format!("· {}", changed.join(tr("、")))),
                    )
                })
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.more = !this.more;
                cx.notify();
            }));
        if !self.more {
            return header.into_any_element();
        }
        let program = self.program();
        let stays = self.stays(cx);
        // 控件只占标签右边剩下的宽度：窗口窄、英文长时下拉按钮截断，勾选框的字换行，不伸出对话框
        let row = |label: &'static str, control: AnyElement, note: Option<SharedString>| {
            v_flex()
                .gap(px(4.))
                .child(
                    h_flex()
                        .gap(px(10.))
                        .child(
                            div()
                                .w(px(110.))
                                .flex_none()
                                .text_xs()
                                .text_color(muted)
                                .child(label),
                        )
                        .child(h_flex().flex_1().min_w_0().child(control)),
                )
                .children(note.map(|note| {
                    div()
                        .pl(px(120.))
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(note)
                }))
        };
        // 需要确认时：这个程序没有对应写法的、这台主机上用不了的（root 上 Claude Code 的全部跳过）灰着
        let confirm_pick = this.clone();
        let confirm_now = self.confirm;
        let root = self.host_root(cx);
        let confirm_button = Button::new("task-confirm")
            .small()
            .flex_shrink(1.)
            .min_w_0()
            .label(text::confirm(self.confirm))
            .dropdown_caret(true)
            .disabled(program.is_none() || self.custom)
            .dropdown_menu(move |mut menu, _, _| {
                for choice in std::iter::once(Confirm::Default).chain(Confirm::CHOICES) {
                    let usable = program.is_some_and(|s| s.confirm_usable(choice, root));
                    let pick = confirm_pick.clone();
                    menu = menu.item(
                        PopupMenuItem::new(text::confirm(choice))
                            .checked(choice == confirm_now)
                            .disabled(!usable)
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.confirm = choice;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element();
        let missed_pick = this.clone();
        let missed_now = self.missed;
        let missed_button = Button::new("task-missed")
            .small()
            .flex_shrink(1.)
            .min_w_0()
            .label(text::missed(self.missed))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for choice in [Missed::CatchUp, Missed::Skip] {
                    let pick = missed_pick.clone();
                    menu = menu.item(
                        PopupMenuItem::new(text::missed(choice))
                            .checked(choice == missed_now)
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.missed = choice;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element();
        let overlap_pick = this.clone();
        let overlap_now = self.overlap;
        let overlap_button = Button::new("task-overlap")
            .small()
            .flex_shrink(1.)
            .min_w_0()
            .label(text::overlap(self.overlap))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for choice in [Overlap::Skip, Overlap::Run] {
                    let pick = overlap_pick.clone();
                    menu = menu.item(
                        PopupMenuItem::new(text::overlap(choice))
                            .checked(choice == overlap_now)
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.overlap = choice;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element();
        let keep_pick = this.clone();
        let keep_now = self.keep;
        let keep_button = Button::new("task-keep")
            .small()
            .label(text::keep(self.keep))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for choice in [1u32, 3, 10, 0] {
                    let pick = keep_pick.clone();
                    menu = menu.item(
                        PopupMenuItem::new(text::keep(choice))
                            .checked(choice == keep_now)
                            .on_click(move |_, _, cx| {
                                pick.update(cx, |this, cx| {
                                    this.keep = choice;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element();
        let notify = Checkbox::new("task-notify")
            .flex_1()
            .min_w_0()
            .label(tr("完成时通知"))
            .checked(self.notify_done)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.notify_done = *on;
                cx.notify();
            }))
            .into_any_element();
        let check = self.can_check(cx).then(|| {
            row(
                tr("运行前检查"),
                Input::new(&self.check).small().into_any_element(),
                Some(tr("退出码非 0 时跳过本次运行。").into()),
            )
        });
        v_flex()
            .gap(px(8.))
            .child(header)
            .children(check)
            .child(row(
                tr("需要确认时"),
                confirm_button,
                (!self.custom).then(|| text::confirm_tip(program, self.confirm, root).into()),
            ))
            .child(row(tr("错过运行时间"), missed_button, None))
            .child(row(tr("上一次仍在运行"), overlap_button, None))
            // 交互的 AI 程序闲置久了由 kuaid 结束，不按「保留会话」结束
            .when(!stays, |list| {
                list.child(row(
                    tr("保留会话"),
                    keep_button,
                    Some(tr("较早的会话将结束，仅保留最终画面。").into()),
                ))
            })
            .child(row(
                trc("选项", "通知"),
                notify,
                Some(tr("等待确认、启动失败时总会通知。").into()),
            ))
            .when(stays, |list| {
                list.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr(
                            "回答完闲置 10 分钟后结束程序，仅保留最终画面，可在运行记录中继续对话。",
                        )),
                )
            })
            .into_any_element()
    }

    fn render_command(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, accent, border, secondary) = (
            theme.muted_foreground,
            theme.primary,
            theme.border,
            theme.secondary,
        );
        let launch = self.launch(cx);
        let note = match (launch.prompt, launch.exits) {
            (PromptVia::Paste, _) => tr("提示词粘贴为首条消息"),
            (PromptVia::Arg, true) => tr("提示词作为参数，运行结束即退出"),
            (PromptVia::Arg, false) => tr("提示词作为第一条消息"),
        };
        let toggle = Self::segmented(
            "task-command-mode",
            vec![
                (false, tr("自动").to_string()),
                (true, tr("自定义").to_string()),
            ],
            &self.custom,
            false,
            cx,
            |this, custom, window, cx| this.set_custom(custom, window, cx),
        );
        // 自定义的是输入框，占满中间；自动的是拼好的命令，放不下截断（悬停看全文）
        let command: AnyElement = match self.custom {
            true => div()
                .flex_1()
                .min_w_0()
                .font_family(fr_ui::fonts::mono())
                .child(Input::new(&self.command).small())
                .into_any_element(),
            false => ui::clipped("task-editor-command", task::shown_command(&launch.command))
                .flex_shrink(1.)
                .font_family(fr_ui::fonts::mono())
                .into_any_element(),
        };
        let line = h_flex()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(border)
            .bg(secondary.opacity(0.6))
            .text_xs()
            .child(div().flex_none().text_color(muted).child(tr("将运行")))
            .child(command)
            .when(launch.prompt == PromptVia::Arg, |row| {
                row.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(px(4.))
                        .bg(accent.opacity(0.12))
                        .text_color(accent)
                        .child(text::prompt_chip(&launch)),
                )
            })
            .when(!self.custom, |row| row.child(div().flex_1()))
            .child(div().flex_none().text_color(muted).child(note))
            .child(div().flex_none().child(toggle));
        v_flex()
            .gap(px(6.))
            .child(line)
            .when(self.custom, |col| {
                col.child(
                    div()
                        .px(px(2.))
                        .text_xs()
                        .text_color(muted)
                        .whitespace_normal()
                        .child(tr("提示词附加在命令后。切回「自动」将丢弃自定义改动。")),
                )
            })
            .into_any_element()
    }
}

/// 表达式写错了怎么说。
fn cron_problem(err: &CronError) -> String {
    match err {
        CronError::Fields(n) => tf!("表达式须有 5 段，实际为 {n} 段", n = *n),
        // 写明这一段能填多少：不是数字、超出范围、范围写反了，看了就知道怎么改
        CronError::Field { index, text } => {
            let (field, range) = match index {
                0 => (tr("分"), "0～59"),
                1 => (tr("时"), "0～23"),
                2 => (tr("日"), "1～31"),
                3 => (tr("月"), "1～12"),
                _ => (tr("周"), tr("0～7（0、7 均为周日）")),
            };
            tf!(
                "第 {n} 段（{field}）：「{text}」无效，范围 {range}",
                n = index + 1,
                field,
                text = text.as_str(),
                range
            )
        }
    }
}

impl Render for TaskEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_lookups(cx);
        let machine = self.machine.clone();
        self.trigger.update(cx, |trigger, cx| {
            trigger.sync(machine.as_deref(), window, cx)
        });
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let left = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(14.))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(Self::label(tr("名称"), cx))
                    .child(Input::new(&self.name).small()),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(Self::label(tr("提示词"), cx))
                    .child(Textarea::new(&self.prompt).h(px(132.)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(tr("任务无人值守。请写明范围和限制，例如「只读，不提交」。")),
                    ),
            )
            .child(self.render_location(cx));
        let right = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(14.))
            .child(self.render_presets(cx))
            .child(self.render_model(cx))
            .child(self.render_effort(cx))
            .child(self.render_time(cx))
            .children(self.render_trigger(cx))
            .child(self.render_more(cx));
        v_flex()
            .gap(px(14.))
            .child(h_flex().items_start().gap(px(24.)).child(left).child(right))
            .child(self.render_command(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::cron_problem;
    use fr_core::schedule::Cron;

    #[test]
    fn 表达式写错了说是哪一段() {
        let err = Cron::parse("*/30 * *").unwrap_err();
        assert_eq!(cron_problem(&err), "表达式须有 5 段，实际为 3 段");
        let err = Cron::parse("0 25 * * *").unwrap_err();
        assert_eq!(cron_problem(&err), "第 2 段（时）：「25」无效，范围 0～23");
        let err = Cron::parse("0 9 * * 8").unwrap_err();
        assert_eq!(
            cron_problem(&err),
            "第 5 段（周）：「8」无效，范围 0～7（0、7 均为周日）"
        );
    }
}
