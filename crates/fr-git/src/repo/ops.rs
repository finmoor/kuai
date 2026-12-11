//! 写操作：执行 git，出错时弹通知，做完刷新。还有获取、拉取、推送、切换分支、贮藏这些具体操作。
//!
//! 同一个仓库同一时间只做一个写操作，免得几个 git 进程争抢 index.lock。

use fr_core::i18n::tr;
use fr_core::tf;
use std::rc::Rc;

use fr_channel::{Channel, GitOutput};
use fr_core::state;
use fr_core::write::{self, Write, WriteAsk};
use futures::channel::oneshot;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::assets::IconName;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::RepoView;
use super::impact::{Impact, Row, Tone, list_commits};

/// 怎么拉取：照配置（合并或变基）、用变基、只快进。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PullMode {
    Default,
    Rebase,
    FfOnly,
}

impl PullMode {
    fn write(self) -> Option<write::PullMode> {
        match self {
            PullMode::Default => None,
            PullMode::Rebase => Some(write::PullMode::Rebase),
            PullMode::FfOnly => Some(write::PullMode::FfOnly),
        }
    }
}

/// 要丢弃、覆盖的几个文件在确认框打开时的内容指纹（kuaid 的 `repo.fingerprint`，见
/// [`RepoView::guard_content`]）。
#[derive(Clone)]
pub(super) struct ContentGuard {
    tracked: Vec<String>,
    untracked: Vec<String>,
    first: futures::future::Shared<Task<Result<String, String>>>,
}

/// 几个文件现在内容的指纹。连接出错才返回 Err。
fn fingerprint(
    channel: &Channel,
    repo: &str,
    tracked: &[String],
    untracked: &[String],
) -> futures::future::BoxFuture<'static, Result<String, String>> {
    let ask = fr_core::write::FingerprintAsk {
        repo: repo.to_string(),
        tracked: tracked.to_vec(),
        untracked: untracked.to_vec(),
    };
    let call = channel.repo_fingerprint(&ask);
    async move { call.await.map_err(|err| format!("{err:#}")) }.boxed()
}

impl RepoView {
    /// HEAD 现在的样子（按读到的状态），交给 kuaid 在写之前核对。
    pub(super) fn head_expect(&self) -> fr_core::write::Expect {
        let status = self.status.as_ref();
        let head = fr_core::write::Head {
            branch: (status.and_then(|status| status.branch.as_ref()))
                .map(|branch| format!("refs/heads/{branch}")),
            id: status.and_then(|status| status.head.clone()),
        };
        fr_core::write::Expect {
            head: Some(head),
            ..Default::default()
        }
    }

    /// 确认框打开时看到的 HEAD 和 `full`（分支、远程分支的完整引用名）指向的提交：确认时有一样
    /// 变了就不做（合并、变基到别的分支上）。`full` 是标签、提交时只核对 HEAD。
    pub(super) fn head_and_ref_expect(&self, full: &str) -> fr_core::write::Expect {
        let mut expect = self.head_expect();
        let (list, name) = match (
            full.strip_prefix("refs/heads/"),
            full.strip_prefix("refs/remotes/"),
        ) {
            (Some(name), _) => (&self.refs.branches, name),
            (_, Some(name)) => (&self.refs.remotes, name),
            _ => return expect,
        };
        if let Some(branch) = list.iter().find(|branch| branch.name == name) {
            expect.revs.push(fr_core::write::Rev {
                rev: full.to_string(),
                id: Some(branch.target.clone()),
            });
        }
        expect
    }

    /// 打开丢弃、覆盖的确认框时调用：开始读这几个文件现在内容的指纹。确认后交给
    /// [`Self::with_content`]（写的时候在 kuaid 的锁里核对）。
    /// `untracked` 是未跟踪的文件和目录。
    pub(super) fn guard_content(
        &self,
        tracked: Vec<String>,
        untracked: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Option<ContentGuard> {
        let channel = self.channel.clone()?;
        let read = fingerprint(&channel, &self.entry.path, &tracked, &untracked);
        let first = cx.spawn(async move |_, _| read.await).shared();
        Some(ContentGuard {
            tracked,
            untracked,
            first,
        })
    }

    /// 确认之后：拿到确认框打开时的指纹，放进写前核对交给 `then`。kuaid 在锁里、动手前再读一遍，
    /// 不一样说明确认框开着时文件又被改了（agent 还在写、在别处编辑），不做。读不到指纹不做。
    pub(super) fn with_content(
        &mut self,
        guard: ContentGuard,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, fr_core::write::Expect, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let first = guard.first.await;
            this.update_in(cx, |this, window, cx| match first {
                Ok(token) => {
                    let content = fr_core::write::Content {
                        tracked: guard.tracked,
                        untracked: guard.untracked,
                        token,
                    };
                    let expect = fr_core::write::Expect {
                        content: Some(content),
                        ..Default::default()
                    };
                    then(this, expect, window, cx)
                }
                Err(err) => {
                    let text = tf!("无法核对文件内容，未执行：{err}", err);
                    window.push_notification(Notification::error(text).autohide(false), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 操作失败的通知（见 [`failure_note`]）；联过网的在「复制全部」旁边带「查看输出」，底部能看
    /// 完整的输出。
    pub(super) fn failure(
        &self,
        label: &str,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hint = explain(&detail).unwrap_or(tr("git 返回的错误信息如下。"));
        let title = tf!("{label}失败", label);
        let note = Notification::error(hint)
            .title(title.clone())
            .autohide(false);
        let note = with_detail_and(note, &title, &detail, self.output_opener(cx));
        window.push_notification(note, cx);
    }

    /// 正在做的写操作的名字。
    pub(crate) fn busy(&self) -> Option<SharedString> {
        self.op.clone()
    }

    /// 写操作结束了（[`Self::run_write_with`]）：收起「正在做」，按结果提示。停在一半、推送结果
    /// 未知、按清单停下、写前核对没对上的不调 `on_done`，别的交给它。最后刷新。
    fn op_finished<T>(
        &mut self,
        end: OpEnd<T>,
        on_done: OnDone<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let OpEnd {
            result,
            stopped,
            mut paused,
            kept,
            cancelled,
            push_unknown,
            changed,
            was_in_progress,
            resuming,
            total,
            done,
            failed_step,
            partial,
        } = end;
        self.op = None;
        self.op_writing = None;
        self.op_progress = None;
        self.op_live = None;
        self.op_cancel = None;
        // 先收进「最近的操作」：下面的通知要带「查看输出」时认的是它
        self.output.finish();
        self.changes.mark_stale();
        match (stopped, result) {
            // 推送取消了可远程可能已经收到的：照样说结果未知（下面）
            _ if cancelled && !push_unknown => {}
            // 写前核对没对上（确认框开着时别处改了仓库）：什么都没做。kuaid 说了哪里变了的用它的
            (_, result) if changed => {
                let text = match result {
                    Err(text) if !text.is_empty() => SharedString::from(text),
                    _ => tr("仓库在确认期间有变化，未执行。").into(),
                };
                window.push_notification(Notification::warning(text), cx);
            }
            // 停下了：整理提交的界面收起来，看横幅
            (Some(state), Err(text)) if resuming => {
                self.in_progress = Some(state);
                self.curate = None;
                self.show_changes(cx);
                let paused = paused.as_ref().or(self.rebase.as_ref());
                let name = super::curate::op_name_of(state, paused);
                // 怎么接着做，横幅里写着
                let title = tf!("{name}已再次暂停", name);
                let note = Notification::warning(title.clone());
                let note = with_detail(note, &title, &text).id::<StoppedNote>();
                window.push_notification(note, cx);
            }
            (Some(state), Err(_)) => {
                self.in_progress = Some(state);
                self.curate = None;
                self.show_changes(cx);
                if state == fr_core::state::InProgress::Merge {
                    self.prefill_merge_message(window, cx);
                }
                // 怎么解决、继续，横幅里写着
                let name =
                    super::curate::op_name_of(state, paused.as_ref().or(self.rebase.as_ref()));
                let note = Notification::warning(tf!("{name}遇到冲突，已暂停。", name))
                    .id::<StoppedNote>();
                window.push_notification(note, cx);
            }
            // 推送时连接断了：远程可能已经收到了。不说「失败」（照着重推、强推可能出错），
            // 说结果未知，请重新连上以后获取、核对远程分支
            (_, Err(text)) if push_unknown => {
                let body = match cancelled {
                    true => tr("已取消，提交可能已推送。请先获取并核对远程分支。"),
                    false => tr("连接中断，提交可能已推送。重连后请先获取并核对远程分支。"),
                };
                let note = Notification::warning(body)
                    .title(tr("推送结果未知"))
                    .autohide(false);
                // 批量推送已经推完的几个远程不会撤回：写明
                let text = match done.is_empty() {
                    true => text,
                    false => tf!(
                        "已完成：{join}

{text}",
                        join = done.join(tr("；")),
                        text
                    ),
                };
                // 断开前远程说过的话（hook 的输出）在「查看输出」里
                let note = with_detail_and(note, tr("推送结果未知"), &text, self.output_opener(cx));
                window.push_notification(note, cx);
            }
            // 没出错，变基却还没完：按清单停下了（停下修改、拆分）。不算完成，不调 `on_done`
            (_, Ok(_)) if paused.is_some() => {
                window.remove_notification::<StoppedNote>(cx);
                if let Some(paused) = paused.take() {
                    self.rebase_paused(paused, window, cx);
                }
            }
            (_, result) => {
                // 停在一半时做的事（继续、跳过、中止、解决一个文件）有了结果：
                // 之前那条「停下了」的提示说的已经是过去的事，收掉
                if was_in_progress {
                    window.remove_notification::<StoppedNote>(cx);
                }
                // 多步操作：说清楚前面哪几步已经做完了，免得用户以为什么都没做
                let result = result.map_err(|text| {
                    if total > 1 && !done.is_empty() {
                        tf!(
                            "已完成前 {done} 步：{join}\n失败：{failed_step}\n\n{text}",
                            done = done.len(),
                            join = done.join(tr("；")),
                            failed_step,
                            text
                        )
                    } else {
                        text
                    }
                });
                // 做了一半没成：已改文件的撤销记录给 `on_done` 用（见 `write_with_undo`）
                self.partial = partial.filter(|_| result.is_err());
                on_done(self, result, window, cx);
                self.partial = None;
            }
        }
        if kept {
            self.show_changes(cx);
            let note = Notification::warning(tr(
                "改动仍在贮藏「autostash」中。请解决冲突并核对改动后再删除。",
            ))
            .title(tr("自动贮藏未完整恢复"))
            .autohide(false);
            window.push_notification(note, cx);
        }
        self.refresh(cx);
        cx.notify();
    }

    /// 写（[`fr_core::write`]）：交给 kuaid 做，成了调用 `on_success`（各操作自己的结果），没成弹出
    /// 报错；无论成败都刷新状态。
    pub(super) fn run_write(
        &mut self,
        label: impl Into<SharedString>,
        ask: WriteAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_success: impl FnOnce(&mut Self, Option<serde_json::Value>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        let label = label.into();
        let name = label.clone();
        self.run_write_with(
            label,
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| match result {
                Ok(data) => on_success(this, data, window, cx),
                // 合并、挑拣、还原、贮藏这些也要提交作者：没设时直接弹设置框
                Err(text) if identity_missing(&text) => {
                    this.changes.author = Some(None);
                    let note = tr("未设置提交作者。请填写名称和邮箱，保存后重试。");
                    this.author_dialog(Some(note), window, cx);
                }
                Err(text) => this.failure(&name, text, window, cx),
            }),
        );
    }

    /// 写的实现：发给 kuaid，kuaid 记的每一步同步到活动记录和底部的「输出」，联网的那步可以取消；
    /// 做完交给 [`Self::op_finished`]。
    pub(super) fn run_write_with(
        &mut self,
        label: impl Into<SharedString>,
        ask: WriteAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_done: OnWritten,
    ) {
        let label: SharedString = label.into();
        if let Some(running) = &self.op {
            window.push_notification(
                Notification::warning(tf!("请等待「{running}」完成", running)),
                cx,
            );
            return;
        }
        let Some(channel) = self.channel.clone() else {
            return;
        };
        // 同一个仓库在别的页面里正在写（子仓库页、另开的标签页、总览的批量操作）
        let key = writing_key(self.entry.server.as_deref(), &self.entry.path);
        let writing = match Writing::take(key, label.clone()) {
            Ok(writing) => writing,
            Err(running) => {
                let text = tf!("仓库正在另一页面执行「{running}」", running);
                window.push_notification(Notification::warning(text), cx);
                return;
            }
        };
        // 后台的自动获取让路：用户要做的事优先
        let stopping = self.stop_auto_fetch(cx);
        log::info!("{}：{}", self.entry.path, ask.write.method());
        let was_in_progress = self.in_progress.is_some();
        // 继续、跳过之后又停下，说明后面的提交也停住了，不算出错
        let resuming = was_in_progress
            && self.in_progress.is_some_and(|state| {
                label.as_ref() == tf!("继续{name}", name = self.op_name(state))
                    || label.as_ref() == tr("跳过")
            });
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        let (net_op, push_op) = (ask.write.live(), ask.write.push());
        self.output_start(label.clone(), net_op, push_op);
        self.op = Some(label.clone());
        self.op_writing = Some(writing);
        self.op_progress = None;
        self.op_cancel = Some(cancel_tx);
        self.op_task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Some(stopping) = stopping {
                // 最多等 10 秒：连接卡住、kuaid 不回话时照样往下做
                let limit = cx
                    .background_executor()
                    .timer(std::time::Duration::from_secs(10));
                futures::future::select(stopping, Box::pin(limit)).await;
            }
            let mut cancel_rx = cancel_rx.fuse();
            let mut stream = channel.repo_write(&ask).fuse();
            // 各步在活动记录里的编号，记完了没有
            let mut logged: Vec<(u64, bool)> = Vec::new();
            let mut last: Option<fr_core::operation::OpItem> = None;
            let mut broken: Option<anyhow::Error> = None;
            let mut cancelled = false;
            let mut op_id: Option<String> = None;
            loop {
                let next = futures::select_biased! {
                    stop = cancel_rx => Err(stop.is_ok()),
                    item = stream.next() => Ok(item),
                };
                let op = match next {
                    // 用户点了取消：请 kuaid 结束联网的那一步（改暂存区、工作区的做完才停）
                    Err(true) => {
                        cancelled = true;
                        if let Some(id) = &op_id {
                            let cancel = channel.operation_cancel(id);
                            cx.background_spawn(async move { cancel.await.ok() })
                                .detach();
                        }
                        continue;
                    }
                    Err(false) => continue,
                    Ok(Some(Ok(op))) => op,
                    Ok(Some(Err(err))) => {
                        broken = Some(err);
                        break;
                    }
                    Ok(None) => break,
                };
                // 点取消时还不知道编号：知道了再请 kuaid 取消
                if op_id.is_none() && cancelled {
                    let cancel = channel.operation_cancel(&op.id);
                    cx.background_spawn(async move { cancel.await.ok() })
                        .detach();
                }
                op_id = Some(op.id.clone());
                let Some(item) = op.items.into_iter().next() else {
                    continue;
                };
                let synced = this.update(cx, |this, cx| {
                    this.sync_steps(&label, &item, &mut logged, cancelled);
                    cx.notify();
                });
                if synced.is_err() {
                    return;
                }
                let done = op.done;
                last = Some(item);
                if done {
                    break;
                }
            }
            let end = write_end(last, broken, cancelled, push_op, was_in_progress, resuming);
            this.update_in(cx, |this, window, cx| {
                this.op_finished(end, on_done, window, cx)
            })
            .ok();
        }));
        cx.notify();
    }

    /// 把 kuaid 记的步骤同步到活动记录（`logged` 是各步在记录里的编号、记完了没有）和工具栏上的进度。
    fn sync_steps(
        &mut self,
        label: &SharedString,
        item: &fr_core::operation::OpItem,
        logged: &mut Vec<(u64, bool)>,
        cancelled: bool,
    ) {
        for (ix, step) in item.steps.iter().enumerate() {
            if ix >= logged.len() {
                let id = self.activity.begin(label.clone(), step.command.clone());
                self.output.step(id);
                logged.push((id, false));
            }
            let (id, ended) = logged[ix];
            if ended {
                continue;
            }
            if !step.done {
                let text = step.said.as_deref().unwrap_or(&step.stderr);
                self.activity.live(id, text);
                continue;
            }
            let out = step_output(step);
            let ok = out.success();
            let is_fetch = step.net && step.command.starts_with("git fetch");
            self.activity
                .end(id, &Ok(out), cancelled && step.code.is_none());
            if let Some(said) = &step.said {
                self.activity.arrival(id, said);
            }
            logged[ix].1 = true;
            // 刚联过网：自动获取从现在重新计时；获取的：工具栏上「上次获取」跟着变
            if step.net && ok {
                self.auto_fetch.last = std::time::Instant::now();
            }
            if is_fetch && !cancelled {
                match ok {
                    true => self.fetch_succeeded(),
                    false => self.fetch_failed(&step_text(step), false),
                }
            }
        }
        // 正在跑的那步：联网的显示进度和「取消」，别的只显示输出
        match item.steps.last().filter(|step| !step.done) {
            Some(step) if step.net => {
                self.op_progress = Some(item.progress.clone().unwrap_or_default().into());
                self.op_live = None;
            }
            Some(_) => {
                self.op_progress = None;
                self.op_live = item.progress.clone().map(Into::into);
            }
            None => {
                self.op_progress = None;
                self.op_live = None;
            }
        }
    }

    /// 取消正在进行的联网操作。只是发个信号：等那一步真的停下、状态重新读过，按钮才恢复。
    pub(crate) fn cancel_op(&mut self, cx: &mut Context<Self>) {
        if self.op_progress.is_none() {
            return;
        }
        if let Some(cancel) = self.op_cancel.take() {
            cancel.send(()).ok();
            self.op_progress = Some(tr("正在取消…").into());
            cx.notify();
        }
    }

    /// 弹出确认框，用户点了那个红色按钮才执行 `action`。用于丢弃改动、删除贮藏这类不能撤销的操作：
    /// 按回车不会执行，Esc 和「取消」都是取消。
    pub(super) fn confirm(
        &mut self,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
        ok: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.confirm_with(title, description, ok, true, window, cx, action);
    }

    /// 弹出确认框，用于能撤回、但值得先说清楚后果的操作（变基、弹出贮藏）：回车等于点确定。
    pub(super) fn confirm_plain(
        &mut self,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
        ok: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.confirm_with(title, description, ok, false, window, cx, action);
    }

    /// 弹出确认框；`danger` 是确定按钮标成危险（回车不等于点确定）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn confirm_with(
        &mut self,
        title: impl Into<SharedString>,
        description: impl Into<SharedString>,
        ok: &'static str,
        danger: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (title, description) = (title.into(), description.into());
        let view = cx.entity().downgrade();
        let action = Rc::new(action);
        fr_ui::ui::cancel_pending_tip(window, cx);
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, action) = (view.clone(), action.clone());
            let run = move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                view.update(cx, |this, cx| action(this, window, cx)).ok();
            };
            let on_enter = run.clone();
            let variant = if danger {
                ButtonVariant::Danger
            } else {
                ButtonVariant::Primary
            };
            alert
                .title(title.clone())
                .description(description.clone())
                .on_ok(move |event, window, cx| {
                    // 破坏性的操作按回车不执行，要明确点那个按钮
                    if !danger {
                        on_enter(event, window, cx);
                    }
                    false
                })
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .label(ok)
                                .with_variant(variant)
                                .on_click(run),
                        ),
                )
        });
    }

    pub(super) fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_fetch(write::Fetch::default(), window, cx);
    }

    /// 获取：全部远程或一个，可以顺带清掉远程上删了的分支。
    pub(super) fn run_fetch(
        &mut self,
        fetch: write::Fetch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = WriteAsk::new(&self.entry.path, Write::Fetch(fetch));
        self.run_write(tr("获取"), ask, window, cx, |_, _, _, _| {});
    }

    /// 拉取，`mode` 是合并、变基还是只快进（见 [`PullMode`]）。
    pub(super) fn pull(&mut self, mode: PullMode, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = &self.status else {
            return;
        };
        // 拉到的是现在这个分支：确认框、贮藏的询问开着时切了分支、HEAD 动了就不拉
        let expect = self.head_expect();
        if status.upstream.is_some() {
            self.run_pull(None, mode, expect, window, cx);
            return;
        }
        // 没有上游：远程上有同名分支就问要不要设成上游，没有就告诉用户该怎么办
        let Some(branch) = status.branch.clone() else {
            window.push_notification(
                Notification::warning(tr("处于分离的 HEAD 状态，请先切换到分支。")),
                cx,
            );
            return;
        };
        let candidate = format!("{}/{branch}", self.default_remote());
        if self.refs.remotes.iter().any(|b| b.name == candidate) {
            let description = tf!(
                "{branch} 未设置上游，将设为 {candidate} 后拉取。",
                branch,
                candidate
            );
            self.confirm_plain(
                tr("设置上游并拉取？"),
                description,
                tr("设置并拉取"),
                window,
                cx,
                move |this, window, cx| {
                    this.run_pull(Some(candidate.clone()), mode, expect.clone(), window, cx)
                },
            );
        } else {
            let text = tf!("{branch} 未设置上游，远程无同名分支。", branch);
            window.push_notification(Notification::warning(text), cx);
        }
    }

    /// 拉取（`upstream` 先设为上游）。工作区有改动时先问要不要贮藏（git 自己的 `--autostash`：拉完
    /// 自动放回来，合并遇到冲突停下时，等合并提交或中止以后再放回来）；拉取菜单里勾了「拉取前自动贮藏
    /// 本地修改」的不问，直接贮藏。
    fn run_pull(
        &mut self,
        upstream: Option<String>,
        mode: PullMode,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.app.read(cx).settings.pull_autostash && self.has_tracked_changes() {
            self.run_pull_now(upstream, mode, true, expect, window, cx);
            return;
        }
        self.with_local_changes_for_pull(window, cx, move |this, stash, window, cx| {
            this.run_pull_now(upstream.clone(), mode, stash, expect.clone(), window, cx)
        });
    }

    /// 拉取菜单里的「拉取前自动贮藏本地修改」：开、关。
    pub(super) fn toggle_pull_autostash(&mut self, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.pull_autostash = !s.pull_autostash)
        });
    }

    /// 拉取交给 kuaid：先获取（联网，可以取消），再照配置或所选的方式合并、变基（见
    /// [`fr_core::pull`]）。HEAD 真的动了才提示，带「撤销」。
    fn run_pull_now(
        &mut self,
        upstream: Option<String>,
        mode: PullMode,
        autostash: bool,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = self.undo_point();
        let pull = write::Pull {
            mode: mode.write(),
            autostash,
            upstream,
        };
        let ask = WriteAsk::new(&self.entry.path, Write::Pull(pull)).expect(expect);
        self.run_write(
            tr("拉取"),
            ask,
            window,
            cx,
            move |this, data, window, cx| {
                this.notify_written(tr("已拉取"), point, data.as_ref(), window, cx)
            },
        );
    }

    pub(super) fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(status) = &self.status else {
            return;
        };
        let Some(branch) = status.branch.clone() else {
            window.push_notification(
                Notification::warning(tr("处于分离的 HEAD 状态，请先切换到分支。")),
                cx,
            );
            return;
        };
        if status.upstream.is_some() {
            self.run_push(tr("推送"), write::Push::default(), window, cx);
            return;
        }
        // 还没有上游：先确认推到哪个远程
        self.push_new_branch(branch, window, cx);
    }

    /// 推送（交给 kuaid）。没成时看是不是 pre-push 钩子拦下的（见 `hooks.rs`）。
    pub(super) fn run_push(
        &mut self,
        label: &'static str,
        push: write::Push,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_push_expect(label, push, write::Expect::default(), window, cx);
    }

    /// 同 [`Self::run_push`]，带写前核对（强推核对本地分支还在预览时的位置）。
    pub(super) fn run_push_expect(
        &mut self,
        label: &'static str,
        push: write::Push,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = WriteAsk::new(&self.entry.path, Write::Push(push.clone())).expect(expect);
        self.run_write_with(
            label,
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| match result {
                Ok(_) => this.pushed(window, cx),
                Err(detail) => this.push_failed(detail, push, window, cx),
            }),
        );
    }

    /// 推送菜单的「推送并设置上游…」：选远程，推到那里的同名分支并设为上游（已经有上游的也能换）。
    pub(super) fn push_set_upstream(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branch) = self.status.as_ref().and_then(|s| s.branch.clone()) else {
            window.push_notification(
                Notification::warning(tr("处于分离的 HEAD 状态，请先切换到分支。")),
                cx,
            );
            return;
        };
        self.push_to_remote(branch, false, window, cx);
    }

    /// 第一次推送一个还没有上游的分支：先说清推到哪个远程（地址）的哪个分支，可以换远程、
    /// 选要不要设为上游，确认后才推。工具栏的「推送」、提交并推送、侧栏分支菜单的「推送」共用。
    /// 原来直接推到 origin（没有就第一个远程），推完才说推到了哪里；fork 的仓库里两个远程都在时容易推错。
    pub(super) fn push_new_branch(
        &mut self,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_to_remote(branch, true, window, cx);
    }

    /// 选远程推送 `branch`：`fresh` 是从没推送过的（[`Self::push_new_branch`]），否则是「推送并设置
    /// 上游…」，默认选现在的上游所在的远程。
    fn push_to_remote(
        &mut self,
        branch: String,
        fresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel.is_none() {
            return;
        }
        if self.remote_names.is_empty() {
            // 带上「添加远程…」直达；带按钮的通知默认不自己收起，这条 5 秒后收起（鼠标停在上面时不收），
            // 原来一直不消失，切到别的页还盖在右下角
            let view = cx.entity().downgrade();
            let note = fr_ui::ui::action_note(
                NotificationType::Warning,
                tr("未配置远程。"),
                move |_, _, cx| {
                    let (view, note) = (view.clone(), cx.entity().downgrade());
                    Button::new("no-remote-add")
                        .small()
                        .primary()
                        .label(tr("添加远程…"))
                        .on_click(move |_, window, cx| {
                            note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                            view.update(cx, |view, cx| view.add_remote_dialog(window, cx))
                                .ok();
                        })
                },
            )
            .autohide(true);
            window.push_notification(note, cx);
            return;
        }
        let remotes = self.remote_names.clone();
        let default = match fresh {
            true => self.default_remote(),
            false => self
                .upstream_remote()
                .unwrap_or_else(|| self.default_remote()),
        };
        // 推送用的地址：单独配了 pushurl 是它，没有就是获取的那个
        let options: Vec<(SharedString, SharedString)> = remotes
            .iter()
            .map(|remote| {
                let url = (self.remote_push_urls.iter())
                    .find(|(name, _)| name == remote)
                    .map_or("", |(_, url)| url.as_str());
                let shown = fr_core::git::redact_urls(url).into_owned();
                (remote.clone().into(), shown.into())
            })
            .collect();
        let selected = remotes.iter().position(|r| *r == default).unwrap_or(0);
        let (title, description) = match fresh {
            true => (
                tf!("推送新分支 {branch}？", branch = branch.as_str()),
                tf!(
                    "将在所选远程创建与 {branch} 同名的分支。",
                    branch = branch.as_str()
                ),
            ),
            false => (
                tf!("推送 {branch} 并设置上游", branch = branch.as_str()),
                tf!(
                    "将 {branch} 推送到所选远程的同名分支，并设为上游。",
                    branch = branch.as_str()
                ),
            ),
        };
        let choose = super::dialogs::Choose {
            title: title.into(),
            description: description.into(),
            options,
            selected,
            checks: vec![(tr("设为上游"), true)],
            ok: tr("推送"),
        };
        self.choose(choose, window, cx, move |this, ix, checks, window, cx| {
            let Some(remote) = remotes.get(ix).cloned() else {
                return;
            };
            let upstream = checks.first().copied().unwrap_or(true);
            let push = super::menus::push_branch_to(&branch, &remote, &branch, upstream, None);
            this.run_push(tr("推送"), push, window, cx);
        });
    }

    /// 当前分支的上游在哪个远程（远程的名字里可以有 `/`：取最长的那个前缀）。
    pub(super) fn upstream_remote(&self) -> Option<String> {
        let upstream = self.status.as_ref()?.upstream.as_deref()?;
        self.remote_names
            .iter()
            .filter(|remote| {
                upstream
                    .strip_prefix(remote.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
            })
            .max_by_key(|remote| remote.len())
            .cloned()
    }

    pub(super) fn checkout_branch(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.status.as_ref().and_then(|s| s.branch.as_deref()) == Some(name) {
            return;
        }
        // 已经在别的工作树里检出了：git 不让检出两处，改成问要不要进那个工作树
        if self.offer_tree_holding(name, window, cx) {
            return;
        }
        let target = name.to_string();
        self.leave_detached_then(target.clone(), window, cx, move |this, window, cx| {
            this.checkout_branch_now(target.clone(), window, cx)
        });
    }

    fn checkout_branch_now(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.with_local_changes(
            tf!("切换到 {name}", name = &name),
            tr("保留改动并切换"),
            window,
            cx,
            move |this, stash, window, cx| {
                let checkout = write::Checkout {
                    target: name.clone(),
                    stash,
                    ..Default::default()
                };
                let write = Write::Checkout(checkout);
                this.run_switch(tr("切换分支"), write, window, cx, |_, _, _| {});
            },
        );
    }

    /// 工作区里有没有已跟踪文件的改动（切换分支、拉取时会碍事的那种；未跟踪的文件一般不碍事）。
    pub(super) fn has_tracked_changes(&self) -> bool {
        self.status.as_ref().is_some_and(|status| {
            status.entries.iter().any(|entry| {
                entry.staged.is_some()
                    || entry
                        .unstaged
                        .is_some_and(|kind| kind != fr_core::status::Kind::Untracked)
            })
        })
    }

    /// 切换分支、检出、拉取之前：工作区有改动就先问怎么处理，再调用 `run(this, 要不要先贮藏, …)`；
    /// 没有改动直接调用。`what` 是要做的事（「切换到 main」「拉取」），`keep` 是「不贮藏」那一项的叫法。
    /// 选了哪样会记下来，下次默认选它。
    pub(super) fn with_local_changes(
        &mut self,
        what: impl Into<SharedString>,
        keep: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let details = [
            tr("改动与检出目标冲突时不执行，原改动保留。"),
            tr("贮藏改动（含未跟踪文件），完成后自动恢复；恢复有冲突时贮藏保留在侧栏中。"),
        ];
        self.ask_local_changes(what.into(), keep, details, window, cx, run);
    }

    /// 拉取前问怎么处理本地修改：拉取用 git 自己的 `--autostash`，只收已跟踪文件的改动。
    fn with_local_changes_for_pull(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let details = [
            tr("改动与拉取的内容冲突时不执行，原改动保留。"),
            tr(
                "贮藏已跟踪文件的改动（未跟踪文件不动），完成后自动恢复；恢复有冲突时贮藏保留在侧栏中。",
            ),
        ];
        let keep = tr("不贮藏，直接拉取");
        self.ask_local_changes(tr("拉取").into(), keep, details, window, cx, run);
    }

    fn ask_local_changes(
        &mut self,
        what: SharedString,
        keep: &'static str,
        [keep_detail, stash_detail]: [&'static str; 2],
        window: &mut Window,
        cx: &mut Context<Self>,
        run: impl Fn(&mut Self, bool, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.has_tracked_changes() {
            run(self, false, window, cx);
            return;
        }
        let count = self.status.as_ref().map_or(0, |s| s.entries.len());
        let choose = super::dialogs::Choose {
            title: tr("工作区有未提交的改动").into(),
            description: tf!(
                "执行「{what}」前，如何处理这 {count} 个文件的改动？",
                count,
                what
            )
            .into(),
            options: vec![
                (keep.into(), keep_detail.into()),
                (tr("先贮藏，完成后恢复").into(), stash_detail.into()),
            ],
            selected: usize::from(self.app.read(cx).settings.stash_before_switch),
            checks: Vec::new(),
            ok: tr("继续"),
        };
        self.choose(choose, window, cx, move |this, picked, _, window, cx| {
            let stash = picked == 1;
            this.app.update(cx, |app, cx| {
                if app.settings.stash_before_switch != stash {
                    app.update_settings(cx, |s| s.stash_before_switch = stash);
                }
            });
            run(this, stash, window, cx);
        });
    }

    /// 切换分支、检出、新建分支（[`Write::Checkout`]、[`Write::BranchCreate`]）：交给 kuaid，贮藏着
    /// 切的再说放回改动的结果。成了以后做 `then`。
    pub(super) fn run_switch(
        &mut self,
        label: &'static str,
        write: Write,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let ask = WriteAsk::new(&self.entry.path, write);
        self.run_write(label, ask, window, cx, move |this, data, window, cx| {
            this.after_stashed(label, data, window, cx);
            then(this, window, cx);
        });
    }

    /// 贮藏着切换做完了：放回改动有冲突、暂存的没放回暂存区、自动贮藏没删掉时说一声。
    fn after_stashed(
        &mut self,
        label: &str,
        data: Option<serde_json::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = data else {
            return;
        };
        match data["restore"].as_str() {
            Some("conflict") => {
                self.show_changes(cx);
                let title = tf!("{label}已完成，恢复改动遇到冲突", label);
                let note = Notification::warning(tr(
                    "请解决冲突并暂存；确认无遗漏后再删除侧栏中的自动贮藏。",
                ))
                .title(title.clone())
                .autohide(false);
                let said = data["error"].as_str().unwrap_or_default();
                window.push_notification(with_detail(note, &title, said), cx);
            }
            Some("unstaged") => {
                let text = tr("原暂存改动已恢复到工作区，未重新暂存。");
                window.push_notification(Notification::warning(text), cx);
            }
            _ => {}
        }
        if data["kept"].as_bool() == Some(true) {
            let text = tr("改动已恢复，自动贮藏删除失败。请在侧栏删除。");
            window.push_notification(Notification::warning(text), cx);
        }
    }

    /// 检出远程分支：有跟踪它的同名本地分支就切过去，没有就新建一个跟踪它的。
    /// 同名的本地分支跟踪的是别的远程分支时，问用户要一个新名字。
    pub(super) fn checkout_remote(
        &mut self,
        remote: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = remote.to_string();
        self.leave_detached_then(target.clone(), window, cx, move |this, window, cx| {
            this.checkout_remote_now(&target, window, cx)
        });
    }

    fn checkout_remote_now(&mut self, remote: &str, window: &mut Window, cx: &mut Context<Self>) {
        // 按配置的远程拆（远程名里可以有 `/`）
        let Some((remote_name, local)) = self.split_remote_ref(remote) else {
            return;
        };
        let (remote_name, local) = (remote_name.as_str(), local.as_str());
        match self.refs.branches.iter().find(|b| b.name == local) {
            None => self.track_remote(local.to_string(), remote.to_string(), window, cx),
            Some(branch) if branch.upstream.as_deref() == Some(remote) => {
                self.checkout_branch(local, window, cx);
            }
            Some(branch) => {
                let tracking = match &branch.upstream {
                    Some(upstream) => tf!("跟踪 {upstream}", upstream),
                    None => tr("未设置上游").into(),
                };
                let ask = super::dialogs::Ask {
                    title: tf!("本地分支 {local} 已存在", local).into(),
                    placeholder: tr("新本地分支名称").into(),
                    value: format!("{local}-{remote_name}"),
                    hint: tf!("{local} {tracking}，未跟踪 {remote}。请另填名称，或取消后在侧栏双击该分支。", local, tracking, remote)
                    .into(),
                    ok: tr("新建并切换"),
                    validate: Some(Box::new(|this, answer| {
                        super::dialogs::ref_name_error(&answer.text)
                            .or_else(|| this.branch_exists_error(&answer.text))
                    })),
                    ..Default::default()
                };
                let remote = remote.to_string();
                self.ask(ask, window, cx, move |this, answer, window, cx| {
                    this.track_remote(answer.text, remote.clone(), window, cx);
                });
            }
        }
    }

    fn track_remote(
        &mut self,
        local: String,
        remote: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_local_changes(
            tf!("切换到 {local}", local = &local),
            tr("保留改动并切换"),
            window,
            cx,
            move |this, stash, window, cx| {
                let checkout = write::Checkout {
                    target: local.clone(),
                    track: Some(remote.clone()),
                    stash,
                    ..Default::default()
                };
                let write = Write::Checkout(checkout);
                this.run_switch(tr("切换分支"), write, window, cx, |_, _, _| {});
            },
        );
    }

    /// 删除本地分支。先用 `-d`（只删已经合并的）；git 说还没合并时，再问一次要不要强制删。
    pub(super) fn delete_branch(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = tf!("删除本地分支 {name}，远程同名分支不受影响。", name);
        let tip = self.branch_tip(&name);
        self.confirm(
            tr("删除分支？"),
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| {
                this.run_delete_branch(name.clone(), tip.clone(), false, window, cx)
            },
        );
    }

    /// 本地分支 `name` 现在指着哪（缓存的引用里的）。
    fn branch_tip(&self, name: &str) -> Option<String> {
        (self.refs.branches.iter())
            .find(|branch| branch.name == name)
            .map(|branch| branch.target.clone())
    }

    /// 删一个本地分支。`tip` 是确认框打开时它指着的提交：kuaid 核对还是它才删（确认期间又提交了的
    /// 不删），删成了按它存进「找回提交」（git 连 reflog 一起删）。
    fn run_delete_branch(
        &mut self,
        name: String,
        tip: Option<String>,
        force: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delete = write::Names {
            names: vec![name.clone()],
            force,
        };
        let expect = write::Expect {
            revs: (tip.iter())
                .map(|id| write::Rev {
                    rev: format!("refs/heads/{name}"),
                    id: Some(id.clone()),
                })
                .collect(),
            ..Default::default()
        };
        let ask = WriteAsk::new(&self.entry.path, Write::BranchDelete(delete)).expect(expect);
        self.run_write_with(
            tr("删除分支"),
            ask,
            window,
            cx,
            Box::new(move |this, result, window, cx| match result {
                Ok(_) => {
                    if let Some(tip) = tip {
                        this.remember_deleted(vec![(name, tip)], cx);
                    }
                }
                // `-d` 不肯删，一般是分支还没合并。不去认 git 的报错文字（它跟着系统语言变）：
                // 数出只在这条分支上的提交，由用户决定要不要强制删
                Err(text) if !force => this.confirm_force_delete(name, text, window, cx),
                Err(text) => failure(window, cx, tr("删除分支"), text),
            }),
        );
    }

    /// `git branch -d` 没删掉：列出只在这条分支上的提交、远程上有没有同名分支，问要不要强制删。
    fn confirm_force_delete(
        &mut self,
        name: String,
        git_said: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(channel) = self.channel.clone() else {
            return;
        };
        let tip = self.branch_tip(&name);
        // 同名的远程分支：`origin/name` 这样的
        let remote_same: Vec<String> = self
            .refs
            .remotes
            .iter()
            .filter(|remote| {
                self.split_remote_ref(&remote.name)
                    .is_some_and(|(_, b)| b == name)
            })
            .map(|remote| remote.name.clone())
            .collect();
        let range = vec![
            format!("refs/heads/{name}"),
            "--not".into(),
            format!("--exclude={name}"),
            "--branches".into(),
            "--remotes".into(),
            "--tags".into(),
        ];
        let only = list_commits(channel, self.entry.path.clone(), range, false, false);
        cx.spawn_in(window, async move |this, cx| {
            let only = only.await;
            this.update_in(cx, |this, window, cx| {
                let description = match only.total {
                    0 => tf!(
                        "git 未删除 {name}：{text}",
                        name = &name,
                        text = git_said.trim()
                    ),
                    _ => tr("此分支有未合并到其他分支的提交。").to_string(),
                };
                let mut rows = vec![match only.total {
                    // 数不出来：不能写成「无」
                    _ if only.error.is_some() => Row::new(
                        Tone::Warn,
                        IconName::GitCommitHorizontal,
                        "只在此分支",
                        tr("无法读取，可能有未合并的提交。"),
                    ),
                    0 => Row::new(
                        Tone::Plain,
                        IconName::GitCommitHorizontal,
                        "只在此分支",
                        tr("无"),
                    ),
                    _ => Row::new(
                        Tone::Warn,
                        IconName::GitCommitHorizontal,
                        "只在此分支",
                        only.count_text(),
                    )
                    .listed(&only),
                }];
                rows.push(Row::new(
                    Tone::Plain,
                    IconName::Cloud,
                    "远程",
                    match remote_same.is_empty() {
                        true => tr("无同名分支。").to_string(),
                        false => tf!("{names} · 不受影响", names = remote_same.join(tr("、"))),
                    },
                ));
                if let (Some(tip), true) = (&tip, only.total > 0) {
                    rows.push(Row::new(
                        Tone::Good,
                        IconName::ArchiveRestore,
                        "怎么找回",
                        tf!(
                            "可在侧栏「找回提交」中从 {id} 按原名恢复分支。",
                            id = &tip[..tip.len().min(8)]
                        ),
                    ));
                }
                let impact = Impact {
                    description: description.into(),
                    rows,
                };
                this.confirm_impact(
                    tf!("强制删除分支 {name}？", name = &name),
                    impact,
                    tr("强制删除"),
                    true,
                    window,
                    cx,
                    move |this, window, cx| {
                        this.run_delete_branch(name.clone(), tip.clone(), true, window, cx)
                    },
                );
            })
            .ok();
        })
        .detach();
    }

    /// 工具栏上的「弹出贮藏」：先说清楚是哪一条、会从列表里删掉，确认了再做。
    pub(super) fn stash_pop_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(stash) = self.refs.stashes.first() else {
            return;
        };
        let description = tf!(
            "将应用并删除贮藏「{message}」（{selector}）。保留贮藏请用侧栏的「应用」。",
            message = stash.message,
            selector = stash.selector
        );
        let expect = self.stash_expect(&stash.selector);
        let selector = stash.selector.clone();
        self.confirm_plain(
            tr("弹出贮藏？"),
            description,
            tr("弹出"),
            window,
            cx,
            move |this, window, cx| {
                this.stash_pop_checked(selector.clone(), expect.clone(), window, cx)
            },
        );
    }

    /// 贮藏的编号（`stash@{n}`）是按位置排的，别处新建、删掉一条就指向别的了。记下它现在指向的那个
    /// 提交，kuaid 动手之前核对编号还是不是这一条。
    pub(super) fn stash_expect(&self, selector: &str) -> write::Expect {
        let id = (self.refs.stashes.iter())
            .find(|stash| stash.selector == selector)
            .map(|stash| stash.target.clone());
        write::Expect {
            revs: vec![write::Rev {
                rev: selector.to_string(),
                id,
            }],
            ..Default::default()
        }
    }

    /// 弹出贮藏：应用并从列表里删除。
    pub(super) fn stash_pop(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expect = self.stash_expect(&selector);
        self.stash_pop_checked(selector, expect, window, cx);
    }

    fn stash_pop_checked(
        &mut self,
        selector: String,
        expect: write::Expect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pop = Write::StashPop(write::StashTarget { stash: selector });
        let ask = WriteAsk::new(&self.entry.path, pop).expect(expect);
        self.run_write(tr("弹出贮藏"), ask, window, cx, |this, _, _, cx| {
            this.show_changes(cx)
        });
    }

    pub(super) fn stash_apply(
        &mut self,
        selector: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let expect = self.stash_expect(&selector);
        let apply = Write::StashApply(write::StashTarget { stash: selector });
        let ask = WriteAsk::new(&self.entry.path, apply).expect(expect);
        self.run_write(tr("应用贮藏"), ask, window, cx, |this, _, _, cx| {
            this.show_changes(cx)
        });
    }

    pub(super) fn stash_drop(
        &mut self,
        selector: String,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = tf!(
            "将删除 {selector}（{message}），无法撤销。",
            selector,
            message
        );
        // 确认框写的是这一条：确认时编号已经指向别的贮藏了就不删
        let expect = self.stash_expect(&selector);
        self.confirm(
            tr("删除贮藏？"),
            description,
            tr("删除"),
            window,
            cx,
            move |this, window, cx| {
                let drop = Write::StashDrop(write::StashTarget {
                    stash: selector.clone(),
                });
                let ask = WriteAsk::new(&this.entry.path, drop).expect(expect.clone());
                this.run_write(tr("删除贮藏"), ask, window, cx, |_, _, _, _| {});
            },
        );
    }
}

/// 报错通知里 git 原文最多放几行；完整的内容点「复制全部」拿。
const SHOWN_LINES: usize = 30;
/// git 原文那一块最高这么高，再多就在块里滚动：通知不能把提交按钮和改动区都盖住。
const DETAIL_HEIGHT: f32 = 96.;

/// 操作失败的通知：常见的情况先用中文说原因和下一步，下面一个小块放 git 的原文（太长只留末尾，
/// 块里可以滚动），「复制全部」把完整的报错放进剪贴板。通知不会自己消失。
pub(super) fn failure(window: &mut Window, cx: &mut App, label: &str, detail: String) {
    window.push_notification(failure_note(label, detail), cx);
}

/// 操作失败的通知：认得出的写中文说明，下面是 git 的原文。
pub(super) fn failure_note(label: &str, detail: String) -> Notification {
    let hint = explain(&detail).unwrap_or(tr("git 返回的错误信息如下。"));
    let title = tf!("{label}失败", label);
    let note = Notification::error(hint)
        .title(title.clone())
        .autohide(false);
    with_detail(note, &title, &detail)
}

/// 给通知加上 git 的原文：放在一个最高 `DETAIL_HEIGHT` 的小块里，下面是「复制全部」
/// （复制的是标题加完整的原文）。原文不直接当通知的正文：一长就把半个窗口盖住了。
/// 「停在一半」那条提示的标识：同一时间只留一条，状态往前走了就收掉。
struct StoppedNote;

pub(super) fn with_detail(note: Notification, title: &str, detail: &str) -> Notification {
    with_detail_and(note, title, detail, None)
}

/// 点了打开底部「输出」的按钮（见 `output.rs` 的 `output_opener`）。
pub(super) type OpenOutput = Rc<dyn Fn(&mut Window, &mut App)>;

/// 同 [`with_detail`]；给了 `open` 时「复制全部」旁边多一个「查看输出」，点了收起这条通知。
pub(super) fn with_detail_and(
    note: Notification,
    title: &str,
    detail: &str,
    open: Option<OpenOutput>,
) -> Notification {
    let shown = SharedString::from(tail(detail, SHOWN_LINES));
    let full = format!("{title}\n{detail}");
    note.content(move |_, _, cx| {
        let theme = cx.theme();
        let full = full.clone();
        let me = cx.entity().downgrade();
        let open = open.clone();
        v_flex()
            .mt_2()
            .gap_2()
            .child(
                div()
                    .id("error-detail")
                    .max_h(px(DETAIL_HEIGHT))
                    .overflow_y_scroll()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(shown.clone()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("copy-error")
                            .xsmall()
                            .label(tr("复制全部"))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(full.clone()));
                            }),
                    )
                    .when_some(open, |row, open| {
                        row.child(
                            Button::new("view-output")
                                .xsmall()
                                .label(tr("查看输出"))
                                .on_click(move |_, window, cx| {
                                    open(window, cx);
                                    me.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                                }),
                        )
                    }),
            )
            .into_any_element()
    })
}

/// 常见失败的中文说明和下一步。认的是 git 报错里不随语言变的那部分；认不出来就只显示原文。
/// git 说没有提交作者（名称、邮箱都没设，又猜不出来）。只认英文的说法：认不出来时照常报 git 的原话。
fn identity_missing(detail: &str) -> bool {
    let text = detail.to_lowercase();
    text.contains("please tell me who you are")
        || text.contains("committer identity unknown")
        || text.contains("author identity unknown")
}

pub(crate) fn explain(detail: &str) -> Option<&'static str> {
    let text = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "hook declined",
        "protected branch",
        "gh006",
        "[remote rejected]",
    ]) {
        Some(tr("远程拒绝推送。请查看输出中以 remote: 开头的行。"))
    } else if has(&["not possible to fast-forward", "can't be fast-forwarded"]) {
        Some(tr("双方都有新提交，无法快进。请选择其他合并方式。"))
    } else if has(&["non-fast-forward", "fetch first", "stale info"]) {
        Some(tr("推送被拒绝：本地缺少远程提交。请先拉取。"))
    } else if has(&["unable to read askpass response"]) {
        // 要用户名、密码的框没得到回答：用户点了取消，或者在后台、弹不出框。说「认证失败、检查密码」
        // 不对，根本没输
        Some(tr("未输入登录信息，操作未执行。"))
    } else if has(&[
        "authentication failed",
        "permission denied",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
    ]) {
        Some(tr("认证失败。请检查用户名、密码或密钥。"))
    } else if has(&[
        "could not resolve host",
        "connection timed out",
        "connection refused",
        "network is unreachable",
        "unable to access",
        "connection reset",
    ]) {
        Some(tr("无法连接远程仓库。请检查网络、代理和远程地址。"))
    } else if has(&[
        "would be overwritten",
        "please commit your changes or stash them",
    ]) {
        Some(tr("本地改动将被覆盖，操作未执行。请先提交或贮藏改动。"))
    } else if has(&["index.lock", "another git process"]) {
        Some(tr(
            "仓库已锁定。请稍后重试；若仍锁定，请确认无 git 进程使用此仓库后再删除 .git/index.lock。",
        ))
    } else if has(&["not fully merged"]) {
        Some(tr("此分支有未合并的提交。"))
    } else if has(&["no upstream", "has no upstream branch"]) {
        Some(tr("未设置上游，推送后将自动设置。"))
    } else if has(&["unmerged files", "unresolved conflict", "fix conflicts"]) {
        Some(tr("尚有冲突。请在「本地修改」中解决后重试。"))
    } else if has(&["not concluded your merge", "merge_head exists"]) {
        Some(tr("合并尚未提交。请点击上方的「提交合并」或「中止」。"))
    } else if has(&["nothing to commit", "no changes added to commit"]) {
        Some(tr("没有可提交的改动。"))
    } else if has(&["already exists"]) {
        Some(tr("名称已占用。"))
    } else if has(&[
        "not a valid",
        "invalid refspec",
        "is not a valid branch name",
    ]) {
        Some(tr(
            "名称无效：不能包含空格、~ ^ : ? * [ 或连续的两个点，也不能以 / 或 . 结尾。",
        ))
    } else {
        None
    }
}

/// 最后 `n` 行；前面有省略时在开头注明省了多少行。
fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= n {
        return lines.join("\n");
    }
    tf!(
        "…（省略前 {n} 行，请用「复制全部」）\n{n2}",
        n = lines.len() - n,
        n2 = lines[lines.len() - n..].join("\n")
    )
}

/// 给人看的命令行：带凭据的地址遮掉，太长就截断。
fn clip(text: String) -> String {
    let mut text = fr_core::git::redact_urls(&text).into_owned();
    if text.chars().count() > 80 {
        text = text.chars().take(80).collect::<String>() + "…";
    }
    text
}

/// 操作做完交给调用方的：成了是 `T`，没成是给人看的报错。
pub(super) type OnDone<T> =
    Box<dyn FnOnce(&mut RepoView, Result<T, String>, &mut Window, &mut Context<RepoView>)>;

/// 写的结果交给调用方：成了是各操作自己的结果（[`fr_core::operation::OpItem::data`]），没成是给人看的
/// 报错。
pub(super) type OnWritten = OnDone<Option<serde_json::Value>>;

/// 写操作结束时知道的（见 [`RepoView::op_finished`]）。
pub(super) struct OpEnd<T> {
    /// 成了是交给 `on_done` 的，没成是给人看的报错
    result: Result<T, String>,
    /// 失败后仓库停在一半的操作
    stopped: Option<state::InProgress>,
    /// 变基停在哪
    paused: Option<fr_core::rebase::Paused>,
    /// git 的自动贮藏没放回去
    kept: bool,
    cancelled: bool,
    /// 推送时连接断了：结果未知
    push_unknown: bool,
    /// 写前核对没对上：什么都没做
    changed: bool,
    was_in_progress: bool,
    resuming: bool,
    /// 共几步、做完了的几步、没成的那步
    total: usize,
    done: Vec<String>,
    failed_step: String,
    /// 没成时 kuaid 照样给的结果（做了一半时已改文件的撤销记录）
    partial: Option<serde_json::Value>,
}

/// kuaid 记的一步换成 [`GitOutput`]（活动记录用）。
fn step_output(step: &fr_core::operation::OpStep) -> GitOutput {
    GitOutput {
        code: step.code,
        stdout: step.stdout.clone().into_bytes(),
        stderr: step.stderr.clone(),
        elapsed: std::time::Duration::from_millis(step.ms),
    }
}

/// 没成的一步给人看的报错：两路都有输出的按到达先后，不然标准错误加标准输出。
fn step_text(step: &fr_core::operation::OpStep) -> String {
    step.said
        .as_deref()
        .map(|said| strip_progress(said.trim()))
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| output_text(&step_output(step)))
}

/// 夹在别的流程里的写（见 [`write_now`]）的结果。
pub(super) struct Quiet {
    /// 成了是 `data`，没成是给人看的原因
    pub(crate) result: Result<Option<serde_json::Value>, String>,
    /// 写前核对没对上：什么都没做
    pub(crate) changed: bool,
    /// 取消了（后台的获取给别的写让路、仓库正忙）
    pub(crate) cancelled: bool,
    /// 最后一步的输出（记活动用）
    pub(crate) output: Option<GitOutput>,
}

/// 夹在别的流程里的写（自动获取、强推前看一眼远程、外部合并工具写回结果）：不占「正在做」、不记
/// 活动，等 kuaid 做完。`on_op` 拿到操作编号时调（要取消时用）。
pub(super) async fn write_now(
    channel: &Channel,
    ask: &WriteAsk,
    mut on_op: impl FnMut(&str),
) -> Quiet {
    let mut stream = channel.repo_write(ask);
    let (mut last, mut broken) = (None, None);
    while let Some(next) = stream.next().await {
        let op = match next {
            Ok(op) => op,
            Err(err) => {
                broken = Some(err);
                break;
            }
        };
        on_op(&op.id);
        let done = op.done;
        if let Some(item) = op.items.into_iter().next() {
            last = Some(item);
        }
        if done {
            break;
        }
    }
    let output = (last.as_ref())
        .and_then(|item| item.steps.last())
        .map(step_output);
    let end = write_end(last, broken, false, false, false, false);
    Quiet {
        result: end.result,
        changed: end.changed,
        cancelled: end.cancelled,
        output,
    }
}

/// 写的结果（kuaid 记在操作那一项上的）换成 [`OpEnd`]。`cancelled` 是点过取消，`push` 是推送。
fn write_end(
    last: Option<fr_core::operation::OpItem>,
    broken: Option<anyhow::Error>,
    cancelled: bool,
    push: bool,
    was_in_progress: bool,
    resuming: bool,
) -> OpEnd<Option<serde_json::Value>> {
    let mut end = OpEnd {
        result: Ok(None),
        stopped: None,
        paused: None,
        kept: false,
        cancelled: false,
        push_unknown: false,
        changed: false,
        was_in_progress,
        resuming,
        total: 0,
        done: Vec::new(),
        failed_step: String::new(),
        partial: None,
    };
    let item = match last {
        Some(item) if item.state.finished() => item,
        // 和 kuaid 的连接断了：写可能还在做，也可能做完了（点了取消以后断的也一样）
        _ => {
            end.cancelled = cancelled;
            end.push_unknown = push;
            end.result = Err(match broken {
                Some(err) => format!("{err:#}"),
                None => tr("连接中断").into(),
            });
            return end;
        }
    };
    end.total = item.steps.len();
    end.kept = item.kept_autostash;
    end.paused = item.rebase;
    match item.outcome.as_deref() {
        Some("done") => end.result = Ok(item.data),
        Some("changed") => {
            end.changed = true;
            end.result = Err(item.message.clone().unwrap_or_default());
        }
        Some("cancelled") => {
            end.cancelled = true;
            // 推送取消时正在推的那一步远程可能已经收了，前面推完的不会撤回：结果未知
            end.push_unknown = push && item.steps.iter().any(|step| step.net);
            end.done = (item.steps.iter())
                .filter(|step| step.done && step.code == Some(0))
                .map(|step| clip(step.command.clone()))
                .collect();
            end.result = Err(tr("已取消").into());
        }
        _ => {
            end.partial = item.data.clone();
            let failed = (item.steps.last()).filter(|step| step.done && step.code != Some(0));
            end.result = Err(match (item.message.clone(), failed) {
                // kuaid 说了原因（参数不对，贮藏着切换没成时连放回的结果一起说）
                (Some(text), _) => text,
                (None, Some(step)) => {
                    end.failed_step = clip(step.command.clone());
                    let before = &item.steps[..item.steps.len() - 1];
                    end.done = (before.iter())
                        .map(|step| clip(step.command.clone()))
                        .collect();
                    step_text(step)
                }
                (None, None) => tr("失败").into(),
            });
            end.stopped = (item.in_progress).filter(|_| !was_in_progress || resuming);
        }
    }
    end
}

/// 每个仓库正在做的写操作（键见 [`writing_key`]）。同一个仓库开在几个页面里时（子仓库页、「在新
/// 标签页中打开」、子仓库总览的批量操作），各页的 `op` 互相看不见，写到一起会撞 index.lock、拉取和
/// 合并交错，所以另记一份全局的。
static WRITING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, SharedString>>,
> = std::sync::LazyLock::new(Default::default);

/// 仓库在 [`WRITING`] 里的键：哪台电脑和路径。Windows 本机不分大小写，两种斜杠都算。
pub(super) fn writing_key(server: Option<&str>, path: &str) -> String {
    match server {
        None if !cfg!(windows) => format!("\n{}", path.trim_end_matches('/')),
        None => {
            let path = path.replace('/', "\\");
            format!("\n{}", path.trim_end_matches('\\').to_lowercase())
        }
        Some(server) => format!("{server}\n{}", path.trim_end_matches('/')),
    }
}

/// 占着一个仓库的「正在写」，放掉就让出来。
pub(super) struct Writing(String);

impl Writing {
    /// 占上；这个仓库正在别处写时返回那个操作的名字。
    pub(super) fn take(key: String, label: SharedString) -> Result<Writing, SharedString> {
        let mut writing = WRITING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(running) = writing.get(&key) {
            return Err(running.clone());
        }
        writing.insert(key.clone(), label);
        Ok(Writing(key))
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        WRITING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// 去掉用回车刷新掉的进度：每行只留最后一个回车后面的内容。
fn strip_progress(text: &str) -> String {
    text.lines()
        .map(|line| {
            line.trim_end_matches('\r')
                .rsplit('\r')
                .next()
                .unwrap_or(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 出错时给用户看的内容：标准错误加标准输出（有些错误比如「没有可提交的」打在标准输出）。
fn output_text(out: &GitOutput) -> String {
    let mut text = strip_progress(out.stderr.trim());
    let stdout = String::from_utf8_lossy(&out.stdout);
    if !stdout.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(stdout.trim());
    }
    if text.is_empty() {
        let code = out
            .code
            .map_or_else(|| "?".to_string(), |code| code.to_string());
        text = tf!("git 退出码 {code}", code);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::{
        Writing, clip, explain, identity_missing, strip_progress, tail, write_end, writing_key,
    };
    use fr_core::stash::kept_autostash;

    #[test]
    fn 取消推送时远程结果未知() {
        use fr_core::operation::{ItemState, OpItem, OpStep};
        let step = |command: &str, code: Option<i32>| OpStep {
            command: command.into(),
            net: true,
            done: true,
            code,
            ..Default::default()
        };
        let item = OpItem {
            state: ItemState::Cancelled,
            outcome: Some("cancelled".into()),
            steps: vec![
                step("git push -- a main", Some(0)),
                step("git push -- b main", None),
            ],
            ..Default::default()
        };
        let end = write_end(Some(item.clone()), None, true, true, false, false);
        assert!(end.cancelled && end.push_unknown);
        assert_eq!(end.done.len(), 1);
        // 不是推送：取消就是取消
        let end = write_end(Some(item), None, true, false, false, false);
        assert!(end.cancelled && !end.push_unknown);
        // 点了取消以后断线：推送结果也未知
        let end = write_end(None, None, true, true, false, false);
        assert!(end.push_unknown);
    }

    #[test]
    fn 认出没有提交作者() {
        let merge = "Committer identity unknown\n\n*** Please tell me who you are.\n\nRun\n";
        assert!(identity_missing(merge));
        assert!(identity_missing("Author identity unknown"));
        assert!(!identity_missing(
            "CONFLICT (content): Merge conflict in README.md"
        ));
    }

    #[test]
    fn 同一个仓库同时只能有一处在写() {
        // Windows 本机不分大小写、两种斜杠都算；Linux 本机分大小写
        let (path, same) = match cfg!(windows) {
            true => (r"C:\Work\写互斥测试\", "C:/WORK/写互斥测试"),
            false => ("/work/写互斥测试/", "/work/写互斥测试"),
        };
        let key = writing_key(None, path);
        assert_eq!(key, writing_key(None, same));
        #[cfg(not(windows))]
        assert_ne!(key, writing_key(None, "/WORK/写互斥测试"));
        let first = Writing::take(key.clone(), "拉取".into()).unwrap();
        let second = Writing::take(writing_key(None, same), "推送".into());
        let Err(running) = second else {
            panic!("同一个仓库应该被挡住");
        };
        assert_eq!(running.as_ref(), "拉取");
        drop(first);
        assert!(Writing::take(key, "推送".into()).is_ok());
        // 服务器上的分大小写；不同电脑上的不算一个
        assert_ne!(
            writing_key(Some("a"), "/srv/x"),
            writing_key(Some("a"), "/srv/X")
        );
        assert_ne!(
            writing_key(Some("a"), "/srv/x"),
            writing_key(Some("b"), "/srv/x")
        );
    }

    #[test]
    fn 认出git放不回去时留下的自动贮藏() {
        let dir = std::env::temp_dir().join(format!("fr-autostash-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (origin, work) = (dir.join("origin"), dir.join("work"));
        std::fs::create_dir_all(&origin).unwrap();
        let git = |at: &std::path::Path, args: &[&str]| fr_core::git::run(at, args).unwrap();
        let ident = |at: &std::path::Path| {
            git(at, &["config", "user.name", "t"]);
            git(at, &["config", "user.email", "t@example.com"]);
            git(at, &["config", "core.autocrlf", "false"]);
        };
        git(&origin, &["init", "-q", "-b", "main"]);
        ident(&origin);
        std::fs::write(origin.join("a.txt"), "a\n").unwrap();
        git(&origin, &["add", "a.txt"]);
        git(&origin, &["commit", "-q", "-m", "c1"]);
        git(&dir, &["clone", "-q", "origin", "work"]);
        ident(&work);
        // 远程上改了这一行，本地也改了这一行（没提交）
        std::fs::write(origin.join("a.txt"), "remote\n").unwrap();
        git(&origin, &["commit", "-q", "-am", "c2"]);
        std::fs::write(work.join("a.txt"), "local\n").unwrap();
        let list_args = fr_core::refs::stash_args();
        let list_args: Vec<&str> = list_args.iter().map(String::as_str).collect();
        let targets = |list: &[u8]| -> Vec<String> {
            fr_core::refs::parse(&[], list)
                .stashes
                .into_iter()
                .map(|stash| stash.target)
                .collect()
        };
        let before = targets(&git(&work, &list_args));
        git(&work, &["fetch", "-q"]);
        // 合并本身成了，放回改动时有冲突：git 照样以 0 退出，改动留在贮藏列表里
        let finish = fr_core::pull::finish_args(fr_core::pull::Finish::Merge(None), true);
        let finish: Vec<&str> = finish.iter().map(String::as_str).collect();
        git(&work, &finish);
        let after = git(&work, &list_args);
        assert!(kept_autostash(&after, &before));
        // 操作前就有的不算
        assert!(!kept_autostash(&after, &targets(&after)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 报错里去掉刷新掉的进度() {
        let text = "Writing objects:  50% (1/2)\rWriting objects: 100% (2/2), done.\nfatal: 出错了";
        assert_eq!(
            strip_progress(text),
            "Writing objects: 100% (2/2), done.\nfatal: 出错了"
        );
    }

    #[test]
    fn 常见的失败有中文说明() {
        let rejected =
            " ! [rejected]        feat -> feat (non-fast-forward)\nerror: failed to push some refs";
        assert!(explain(rejected).unwrap().contains("先拉取"));
        assert!(
            explain("fatal: Authentication failed for 'https://example.com/a.git/'")
                .unwrap()
                .contains("认证")
        );
        // 要用户名的框被取消了：不说「认证失败」
        let cancelled = "error: unable to read askpass response from '/home/u/.kuai/x/kuaid'\nfatal: could not read Username for 'http://127.0.0.1:8899': terminal prompts disabled";
        assert!(explain(cancelled).unwrap().contains("未输入登录信息"));
        assert!(
            explain("fatal: unable to access 'https://example.com/': Could not resolve host")
                .unwrap()
                .contains("无法连接")
        );
        assert!(
            explain("error: You have not concluded your merge (MERGE_HEAD exists).")
                .unwrap()
                .contains("提交合并")
        );
        assert!(explain("error: 别的什么错").is_none());
    }

    #[test]
    fn 报错太长时只留末尾并注明() {
        let text = (1..=20)
            .map(|i| format!("第 {i} 行"))
            .collect::<Vec<_>>()
            .join("\n");
        let shown = tail(&text, 12);
        assert!(shown.starts_with("…（省略前 8 行"));
        assert!(shown.ends_with("第 20 行"));
        assert_eq!(tail("一行", 12), "一行");
    }

    #[test]
    fn 命令行太长会截断() {
        assert!(clip(format!("git push {}", "x".repeat(200))).ends_with('…'));
        assert_eq!(clip("git status".into()), "git status");
    }
}
