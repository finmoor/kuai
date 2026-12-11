//! 克隆仓库：填地址、放在哪个目录下、文件夹叫什么，克隆到本机或者某台服务器上。放在对话框里。
//!
//! 克隆由目标那边的 kuaid 做（服务器上的克隆由服务器去连远程），进度实时显示；要密码时走统一的
//! 密码弹窗。克隆期间输入框锁住，对话框只能用「中止」关：中止要再点一次确认，kuaid 停下以后删掉
//! 下了一半的目录。

use fr_core::i18n::tr;
use fr_core::operation::OpItem;
use fr_core::tf;
use fr_core::write::CloneAsk;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use fr_channel::Channel;
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::browser::{BrowserEvent, RemoteBrowser};
use fr_ui::settings::RepoEntry;
use futures::StreamExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 克隆的结果是主机明确取消了（中止成了）：和真的出错分开
const CANCELLED: &str = "\u{0}cancelled";

pub enum CloneEvent {
    Done(RepoEntry),
}

/// 正在进行的一次克隆。
struct Running {
    /// 克隆到的完整路径
    target: String,
    /// kuaid 那边的操作（中止时取消它）；还没拿到编号时是空的
    op: Arc<Mutex<Option<(Channel, String)>>>,
    /// 点了中止：等 kuaid 停下、删掉没克隆完的目录
    aborting: bool,
    _task: Task<()>,
}

pub struct CloneView {
    app: Entity<AppState>,
    /// 克隆到哪台服务器；空表示本机
    server: Option<String>,
    url: Entity<InputState>,
    parent: Entity<InputState>,
    /// 文件夹名；跟着地址自动填，用户改过就不再跟
    name: Entity<InputState>,
    /// 上一次自动填进去的文件夹名
    auto_name: String,
    /// 进度或错误
    status: Option<(SharedString, bool)>,
    running: Option<Running>,
    /// 点了「中止」，等用户确认
    confirm_abort: bool,
    _connect: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<CloneEvent> for CloneView {}

impl CloneView {
    pub fn new(
        app: Entity<AppState>,
        server: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let url = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("例如 git@example.com:team/project.git"))
        });
        let parent = cx.new(|cx| InputState::new(window, cx).placeholder(tr("存放位置")));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(tr("根据地址自动填写")));
        // 默认目录：本机用已有仓库所在的目录，没有就用用户目录；服务器用它的初始目录，没设就是主目录
        let mut status = None;
        let mut connect = None;
        let start_dir = server
            .as_deref()
            .and_then(|id| app.read(cx).server(id))
            .and_then(|server| server.start_dir.clone());
        let default_parent = match &server {
            None => app
                .read(cx)
                .repos_on(fr_ui::machines::LOCAL)
                .unwrap_or_default()
                .iter()
                .rev()
                .find_map(|r| {
                    r.path
                        .rsplit_once(['\\', '/'])
                        .map(|(dir, _)| drive_root(dir))
                })
                .or_else(|| std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok()),
            Some(_) if start_dir.is_some() => start_dir,
            Some(id) => match app.read(cx).status(id) {
                ConnStatus::Ready(conn) => Some(conn.hello.home.clone()),
                _ => {
                    // 还没连上：这里就开始连，连上后把主目录填进去
                    let connecting = app.update(cx, |app, cx| app.connect(id, cx));
                    status = Some((tr("正在连接主机…").into(), false));
                    connect = Some(cx.spawn_in(window, async move |this, cx| {
                        let result = connecting.await;
                        this.update_in(cx, |this: &mut Self, window, cx| {
                            match result {
                                Ok(conn) => {
                                    this.status = None;
                                    if this.parent.read(cx).value().trim().is_empty() {
                                        let home = conn.hello.home.clone();
                                        this.parent.update(cx, |state, cx| {
                                            state.set_value(home, window, cx)
                                        });
                                    }
                                }
                                Err(err) => {
                                    this.status =
                                        Some((tf!("无法连接主机：{err}", err).into(), true))
                                }
                            }
                            cx.notify();
                        })
                        .ok();
                    }));
                    None
                }
            },
        };
        if let Some(dir) = default_parent {
            parent.update(cx, |state, cx| state.set_value(dir, window, cx));
        }
        // 地址变了，文件夹名跟着变；用户自己改过文件夹名就不动它
        let subscription = cx.subscribe_in(
            &url,
            window,
            |this: &mut Self, url, event: &InputEvent, window, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let current = this.name.read(cx).value().trim().to_string();
                if !current.is_empty() && current != this.auto_name {
                    return;
                }
                let derived = Self::repo_name(&url.read(cx).value()).unwrap_or_default();
                if derived != current {
                    this.name
                        .update(cx, |state, cx| state.set_value(derived.clone(), window, cx));
                }
                this.auto_name = derived;
                cx.notify();
            },
        );
        Self {
            app,
            server,
            url,
            parent,
            name,
            auto_name: String::new(),
            status,
            running: None,
            confirm_abort: false,
            _connect: connect,
            _subscription: subscription,
        }
    }

    /// 把键盘焦点放到地址输入框。对话框打开后调用：打开的那一刻焦点会被对话框拿走。
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.url.focus_handle(cx).focus(window, cx);
    }

    /// 正在克隆。这时对话框不能用 Esc、点外面关掉，只能点「中止」。
    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// 从地址里取仓库名：最后一段，去掉 `.git`。
    fn repo_name(url: &str) -> Option<String> {
        let trimmed = url.trim().trim_end_matches(['/', '\\']);
        let last = trimmed.rsplit(['/', '\\', ':']).next()?;
        let name = last.strip_suffix(".git").unwrap_or(last);
        (!name.is_empty()).then(|| name.to_string())
    }

    /// 存放位置，换成 git -C 认得的写法（[`drive_root`]、[`host_dir`]）。预览和执行都用它，克隆到的
    /// 就是预览里写的地方。
    fn parent_dir(&self, cx: &App) -> String {
        let parent = self.parent.read(cx).value().trim().to_string();
        match &self.server {
            None => drive_root(&parent),
            Some(id) => match self.app.read(cx).status(id) {
                ConnStatus::Ready(conn) => host_dir(&parent, &conn.hello),
                // 还没连上：原样（git 进不去会报存放位置不存在）
                _ => parent,
            },
        }
    }

    /// 现在填的内容会克隆到哪里；还没填全时为空。
    fn target(&self, cx: &App) -> Option<String> {
        let parent = self.parent_dir(cx);
        let name = self.name.read(cx).value().trim().to_string();
        (!parent.is_empty() && !name.is_empty())
            .then(|| join(&parent, &name, self.server.is_none()))
    }

    pub fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let url = self.url.read(cx).value().trim().to_string();
        let parent = self.parent_dir(cx);
        let name = self.name.read(cx).value().trim().to_string();
        let problem = if url.is_empty() {
            Some(tr("请填写仓库地址").to_string())
        } else if parent.is_empty() {
            Some(tr("请填写存放位置").to_string())
        } else {
            name_error(&name)
        };
        let local = self.server.is_none();
        let target = join(&parent, &name, local);
        // 本机可以先看一眼：目标已经有东西就不用等 kuaid 说了
        let problem = problem
            .or_else(|| (local && dir_not_empty(Path::new(&target))).then(|| exists_text(&target)));
        if let Some(problem) = problem {
            self.status = Some((problem.into(), true));
            cx.notify();
            return;
        }
        let channel = self
            .app
            .update(cx, |app, cx| app.channel_for(self.server.as_deref(), cx));
        let server = self.server.clone();
        let done_target = target.clone();
        self.status = Some((tr("正在连接…").into(), false));
        self.confirm_abort = false;
        let op: Arc<Mutex<Option<(Channel, String)>>> = Arc::default();
        let known = op.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let result: Result<RepoEntry, String> = async {
                let channel = channel.await.map_err(|err| err.to_string())?;
                let ask = CloneAsk { parent, url, name };
                let mut stream = channel.repo_clone(&ask);
                let (mut last, mut cancelled) = (None, false);
                while let Some(next) = stream.next().await {
                    let op = next.map_err(|err| format!("{err:#}"))?;
                    let id = op.id.clone();
                    *known.lock().unwrap_or_else(PoisonError::into_inner) =
                        Some((channel.clone(), id.clone()));
                    let done = op.done;
                    let Some(item) = op.items.into_iter().next() else {
                        continue;
                    };
                    let line = item.progress.clone().filter(|line| !line.is_empty());
                    let aborting = this
                        .update(cx, |this, cx| {
                            let aborting = (this.running.as_ref()).is_some_and(|it| it.aborting);
                            if let (Some(line), false) = (line, aborting) {
                                this.status = Some((line.into(), false));
                                cx.notify();
                            }
                            aborting
                        })
                        .map_err(|_| tr("已取消").to_string())?;
                    // 点中止时还没拿到编号：拿到了马上取消
                    if aborting && !cancelled && !done {
                        cancelled = true;
                        let cancel = channel.operation_cancel(&id);
                        cx.background_spawn(async move { cancel.await.ok() })
                            .detach();
                    }
                    last = Some(item);
                    if done {
                        break;
                    }
                }
                let item = last.filter(|item| item.state.finished());
                let item = item.ok_or_else(|| tr("连接中断").to_string())?;
                // 主机明确说取消了（中止成了）
                if item.outcome.as_deref() == Some("cancelled") {
                    return Err(CANCELLED.to_string());
                }
                if item.outcome.as_deref() != Some("done") {
                    return Err(failure_text(&item));
                }
                // 按 git 认的仓库根目录登记：存放位置写的是相对路径、带 `..`、大小写不同时，
                // 和自己拼出来的不一样，列表里会多出一个打不开的
                let found = fr_ui::open_dir::find(&channel, &done_target).await;
                Ok(match found {
                    Ok(fr_ui::open_dir::Found::Repo(root)) => {
                        fr_ui::open_dir::entry(server.clone(), &root)
                    }
                    _ => RepoEntry {
                        server: server.clone(),
                        path: done_target.clone(),
                    },
                })
            }
            .await;
            this.update_in(cx, |this, _, cx| {
                let aborted = this.running.take().is_some_and(|running| running.aborting);
                this.confirm_abort = false;
                match result {
                    Ok(entry) => cx.emit(CloneEvent::Done(entry)),
                    // 中止的：kuaid 停下了，没克隆完的目录它删掉了
                    Err(err) if err == CANCELLED => {
                        this.status = Some((tr("克隆已中止。").into(), false))
                    }
                    // 点了中止、没等到主机的回答（连接断了）：停没停下不知道
                    Err(err) if aborted => {
                        let text = tf!("无法确认克隆是否已中止：{err}", err = err.as_str());
                        this.status = Some((text.into(), true))
                    }
                    Err(err) => this.status = Some((explain(&err, &done_target).into(), true)),
                }
                cx.notify();
            })
            .ok();
        });
        self.running = Some(Running {
            target,
            op,
            aborting: false,
            _task: task,
        });
        cx.notify();
    }

    /// 中止正在进行的克隆：请 kuaid 停下，它停下以后删掉这次建的目录（原来就在的空目录只清里面的）。
    /// 停下之前对话框还关不了。
    fn abort(&mut self, cx: &mut Context<Self>) {
        self.confirm_abort = false;
        let Some(running) = self.running.as_mut() else {
            return;
        };
        if running.aborting {
            return;
        }
        running.aborting = true;
        let op = running
            .op
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some((channel, id)) = op {
            let cancel = channel.operation_cancel(&id);
            cx.background_spawn(async move { cancel.await.ok() })
                .detach();
        }
        self.status = Some((tr("克隆已中止，正在删除未完成的目录…").into(), false));
        cx.notify();
    }

    /// 选放在哪个目录下：本机用系统的选文件夹，服务器上用目录浏览器。
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.server.clone() {
            None => {
                let picked = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(tr("克隆到此目录").into()),
                });
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(Ok(Some(paths))) = picked.await else {
                        return;
                    };
                    let Some(dir) = paths.into_iter().next() else {
                        return;
                    };
                    let dir = dir.to_string_lossy().into_owned();
                    this.update_in(cx, |this, window, cx| {
                        this.parent
                            .update(cx, |state, cx| state.set_value(dir, window, cx));
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Some(server) => {
                let app = self.app.clone();
                let start = self.parent.read(cx).value().trim().to_string();
                let browser = cx.new(|cx| {
                    RemoteBrowser::new_dir_picker(app, server, start, window, cx)
                        .pick_label(tr("克隆到此目录"))
                });
                cx.subscribe_in(&browser, window, |this, _, event, window, cx| {
                    if let BrowserEvent::Dir(path) = event {
                        // 关掉的是叠在上面的目录浏览器，克隆对话框还在
                        window.close_dialog(cx);
                        let path = path.clone();
                        this.parent
                            .update(cx, |state, cx| state.set_value(path, window, cx));
                        cx.notify();
                    }
                })
                .detach();
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title(tr("选择存放位置"))
                        .w(px(640.))
                        // 回车是「前往」输入的路径，不是关掉对话框
                        .on_ok(|_, _, _| false)
                        .child(browser.clone())
                });
            }
        }
    }
}

/// 本机只写了盘符（`D:`）时补成盘的根目录：`git -C D:` 进的是那个盘的「当前目录」，
/// 和预览里拼出来的 `D:\名字` 不是一个地方。
pub fn drive_root(path: &str) -> String {
    match bare_drive(path) {
        true => format!("{path}\\"),
        false => path.to_string(),
    }
}

/// 只写了盘符（`D:`）。
fn bare_drive(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 主机上的位置换成 git -C 认得的写法：`~` 换成主目录，Windows 主机只写了盘符的补成盘的根目录
/// （和本机、主机的目录浏览器一样）。
pub fn host_dir(path: &str, hello: &fr_core::protocol::Hello) -> String {
    let path = expand_home(path, &hello.home);
    match hello.os == "windows" && bare_drive(&path) {
        true => format!("{path}/"),
        false => path,
    }
}

/// 服务器上的 `~`、`~/…` 换成主目录 `home`：git -C 不展开 `~`（目录浏览器里能用，这里也要能用）。
pub fn expand_home(path: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    if path == "~" {
        return home.to_string();
    }
    match path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        Some(rest) => format!("{home}/{rest}"),
        None => path.to_string(),
    }
}

/// 目录和文件夹名拼成完整路径。本机用反斜杠，服务器上用斜杠。
pub fn join(parent: &str, name: &str, local: bool) -> String {
    // Windows 本机用反斜杠，别的（服务器上的、Linux 本机）用正斜杠
    let separator = if local && cfg!(windows) { '\\' } else { '/' };
    // 反斜杠只在 Windows 的路径里是分隔符（本机是 Windows，或者写着盘符的 Windows 主机）；Linux 上
    // 它是名字里的一个字，裁掉的话拼出来的和交给 git 的不是同一个目录，中止时会清理错地方
    let windows = (local && cfg!(windows)) || parent.as_bytes().get(1) == Some(&b':');
    let trimmed = match windows {
        true => parent.trim_end_matches(['/', '\\']),
        false => parent.trim_end_matches('/'),
    };
    // 根目录（`/`、`C:\`）去掉尾巴后会变空或只剩盘符，补回分隔符
    format!("{trimmed}{separator}{name}")
}

/// 文件夹名不能用时的说明。
fn name_error(name: &str) -> Option<String> {
    if name.is_empty() {
        Some(tr("请填写文件夹名称").into())
    } else if name == "."
        || name == ".."
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        Some(tr("名称不能包含 / \\ : * ? \" < > |。路径请填在「存放位置」。").into())
    } else {
        None
    }
}

fn dir_not_empty(path: &Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_some())
}

fn exists_text(target: &str) -> String {
    tf!("{target} 不为空。请更换名称或删除该目录。", target)
}

/// 克隆失败的中文说明，后面附上 git 的原话。
fn explain(err: &str, target: &str) -> String {
    let lower = err.to_lowercase();
    let reason = if lower.contains("already exists and is not an empty directory") {
        Some(exists_text(target))
    } else if lower.contains("repository not found")
        || lower.contains("does not appear to be a git repository")
        || lower.contains("does not exist")
    {
        Some(tr("未找到仓库。请检查地址和访问权限。").to_string())
    } else if lower.contains("no such file or directory") || lower.contains("cannot find the path")
    {
        Some(tr("存放位置不存在。请在主机上创建目录，或用「浏览…」选择。").to_string())
    } else {
        crate::repo::explain(err).map(str::to_string)
    };
    match reason {
        Some(reason) => format!("{reason}\n\n{err}"),
        None => err.to_string(),
    }
}

/// 报错的最后几行，去掉被回车刷新掉的进度。
fn tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|line| {
            line.trim_end_matches('\r')
                .rsplit('\r')
                .next()
                .unwrap_or(line)
        })
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(6)..].join("\n")
}

impl Render for CloneView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let busy = self.running.is_some();
        let label = move |text: &'static str| div().text_xs().text_color(muted).child(text);
        // 私有仓库在哪一端认证要说清：克隆到主机时是主机去连，用的是主机上的密钥、凭据
        let hint = match &self.server {
            None => tr("目录不存在时自动创建。"),
            Some(_) => tr(
                "目录不存在时自动创建。私有仓库在主机上认证：SSH 使用主机上的密钥，HTTPS 提示输入用户名和访问令牌。",
            ),
        };
        // 实际会克隆到哪里：克隆期间显示的是开始时定下来的
        let target = match &self.running {
            Some(running) => Some(running.target.clone()),
            None => self.target(cx),
        };
        let buttons = if busy && self.confirm_abort {
            h_flex()
                .justify_end()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .child(tr("中止克隆？已下载的内容不会保留。")),
                )
                .child(
                    Button::new("keep")
                        .label(tr("继续克隆"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_abort = false;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("abort")
                        .label(tr("中止克隆"))
                        .with_variant(ButtonVariant::Danger)
                        .on_click(cx.listener(|this, _, _, cx| this.abort(cx))),
                )
        } else {
            h_flex()
                .justify_end()
                .gap_2()
                .child(if busy {
                    Button::new("cancel")
                        .label(tr("中止…"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_abort = true;
                            cx.notify();
                        }))
                } else {
                    Button::new("cancel")
                        .label(tr("取消"))
                        .on_click(|_, window, cx| window.close_dialog(cx))
                })
                .child(
                    Button::new("clone")
                        .primary()
                        .label(tr("克隆"))
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                )
        };
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(label(tr("地址")))
                            .child(label(tr("从仓库页的「Code」按钮复制 HTTPS 或 SSH 地址"))),
                    )
                    .child(Input::new(&self.url).disabled(busy)),
            )
            .child(
                v_flex().gap_1().child(label(tr("存放位置"))).child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.parent).disabled(busy)),
                        )
                        .child(
                            Button::new("browse")
                                .label(tr("浏览…"))
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.browse(window, cx)),
                                ),
                        ),
                ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(label(tr("文件夹名称")))
                    .child(Input::new(&self.name).disabled(busy)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(muted)
                    .when_some(target, |view, target| {
                        view.child(div().child(tf!("将克隆到：{target}", target)))
                    })
                    .child(hint),
            )
            .when_some(self.status.clone(), |view, (text, error)| {
                view.child(
                    div()
                        .text_sm()
                        .whitespace_normal()
                        .text_color(if error { danger } else { muted })
                        .child(text),
                )
            })
            .child(buttons)
    }
}

/// 没克隆成时给人看的：kuaid 说的原因，不然是 git 最后说的几行。
fn failure_text(item: &OpItem) -> String {
    if let Some(text) = item.message.as_deref().filter(|text| !text.is_empty()) {
        return text.to_string();
    }
    let step = item.steps.last();
    let said = step.and_then(|step| step.said.clone());
    tail(&said.unwrap_or_else(|| step.map(|step| step.stderr.clone()).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::{CloneView, drive_root, expand_home, explain, host_dir, join, name_error};

    #[test]
    fn 只写盘符的补成根目录_服务器上的波浪号换成主目录() {
        // Windows 主机上一样补：预览里的和交给 kuaid 的是同一个地方
        let hello = |os: &str| fr_core::protocol::Hello {
            os: os.into(),
            home: "/home/me".into(),
            ..Default::default()
        };
        assert_eq!(host_dir("D:", &hello("windows")), "D:/");
        assert_eq!(join(&host_dir("D:", &hello("windows")), "r", false), "D:/r");
        assert_eq!(host_dir("D:", &hello("linux")), "D:");
        assert_eq!(host_dir("~/src", &hello("linux")), "/home/me/src");
        assert_eq!(drive_root("D:"), r"D:\");
        assert_eq!(drive_root(r"D:\work"), r"D:\work");
        assert_eq!(drive_root("/home"), "/home");
        assert_eq!(expand_home("~", "/home/me"), "/home/me");
        assert_eq!(expand_home("~/src", "/home/me/"), "/home/me/src");
        assert_eq!(expand_home("/opt/~x", "/home/me"), "/opt/~x");
        assert_eq!(expand_home("~other/x", "/home/me"), "~other/x");
    }

    #[test]
    fn 从地址里取仓库名() {
        let name = |url: &str| CloneView::repo_name(url);
        assert_eq!(
            name("git@example.com:team/project.git").as_deref(),
            Some("project")
        );
        assert_eq!(name("https://example.com/a/b/").as_deref(), Some("b"));
        assert_eq!(name("git@example.com:solo.git").as_deref(), Some("solo"));
        assert_eq!(name(r"C:\repos\origin.git").as_deref(), Some("origin"));
        assert_eq!(name("  "), None);
    }

    #[test]
    fn 拼出克隆到的路径() {
        #[cfg(windows)]
        assert_eq!(join(r"C:\work\", "app", true), r"C:\work\app");
        #[cfg(not(windows))]
        assert_eq!(join("/home/me/", "app", true), "/home/me/app");
        assert_eq!(join("/home/me", "app", false), "/home/me/app");
        assert_eq!(join("/", "app", false), "/app");
        // Linux 上名字里的反斜杠不是分隔符；Windows 主机上的照样裁
        assert_eq!(join(r"/data/a\", "app", false), r"/data/a\/app");
        assert_eq!(join(r"D:\work\", "app", false), "D:\\work/app");
    }

    #[test]
    fn 文件夹名只能是一个名字() {
        assert!(name_error("my-app.v2").is_none());
        for bad in ["", "a/b", r"a\b", "..", "a:b", "what?"] {
            assert!(name_error(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn 目标已存在时说人话() {
        let text = explain(
            "fatal: destination path 'app' already exists and is not an empty directory.",
            "/home/me/app",
        );
        assert!(text.starts_with("/home/me/app 不为空"), "{text}");
        assert!(text.contains("destination path"), "{text}");
        // 认不出来的原样显示
        assert_eq!(explain("fatal: 奇怪的错误", "/x"), "fatal: 奇怪的错误");
    }
}
