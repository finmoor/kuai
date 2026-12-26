//! 为会话新建的工作树（新建会话页选「新工作树」开的）：会话结束后，仓库设置是「询问」的问一句要不要删。
//! 「无改动时删除」由主机上的 kuaid 自己删，「保留」不动；归档的留着（恢复时接着用）。

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::protocol::CAP_WORKTREE;
use fr_core::store::{AfterEnd, Op};
use fr_core::tf;
use fr_core::worktree::{Made, Status};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::TermOverview;

impl TermOverview {
    /// 会话 `term` 结束了：为它新建的工作树，仓库设置是「询问」、没有别的会话开在里面、没有未提交的
    /// 改动时问要不要删。有未提交的改动的不问（git 不让删，改动也不能丢）。
    pub(super) fn after_session(
        &mut self,
        machine: &str,
        term: &str,
        made: Made,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(conn) = self.board.read(cx).conn(machine) else {
            return;
        };
        let ask = (self.app.read(cx).machine(machine)).is_some_and(|loaded| {
            loaded.store.worktree_of(&made.repo, loaded.windows).after == AfterEnd::Ask
        });
        // 刚结束的这个列表里可能还有
        let busy = self.board.read(cx).sessions_in(machine, &made.path, term) > 0;
        if !conn.can(CAP_WORKTREE) || !ask || busy {
            return;
        }
        let status = conn.worktree_status(&made);
        let machine = machine.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let status = match status.await {
                Ok(status) => status,
                Err(err) => {
                    log::warn!("读取工作树 {} 的状态失败：{err:#}", made.path);
                    return;
                }
            };
            // 有没提交的、删了就找不到的提交：留着，不问
            if !status.exists || status.changed > 0 || status.loose > 0 {
                return;
            }
            this.update_in(cx, |this, window, cx| {
                ask_remove(this.app.clone(), machine, made, status, conn, window, cx)
            })
            .ok();
        })
        .detach();
    }
}

/// 「删除工作树？」：删、留着，勾上「以后自动处理」的把仓库设置改成「无改动时删除」。
fn ask_remove(
    app: Entity<AppState>,
    machine: String,
    made: Made,
    status: Status,
    conn: Arc<Connection>,
    window: &mut Window,
    cx: &mut App,
) {
    let text = tf!(
        "将删除工作树 {path}，保留分支 {branch}。",
        path = made.path.as_str(),
        branch = made.branch.as_str()
    );
    let commits = match (status.commits, status.pushed) {
        (0, _) => tr("无新提交").to_string(),
        (n, true) => tf!("{n} 个提交 · 已推送", n = n.to_string()),
        (n, false) => tf!("{n} 个提交 · 未推送", n = n.to_string()),
    };
    let auto = Rc::new(Cell::new(false));
    // 点了删除、保留：勾了「以后自动处理」的改仓库设置
    let settle = {
        let (auto, app, machine, repo) = (auto.clone(), app, machine, made.repo.clone());
        Rc::new(move |cx: &mut App| {
            if !auto.get() {
                return;
            }
            app.update(cx, |app, cx| {
                let Some(loaded) = app.machine(&machine) else {
                    return;
                };
                let mut setup = loaded.store.worktree_of(&repo, loaded.windows);
                setup.after = AfterEnd::Clean;
                let path = repo.clone();
                app.apply(&machine, vec![Op::SetWorktree { path, setup }], cx);
            });
        })
    };
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let card = v_flex()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .text_sm()
            .child(commits.clone())
            .child(div().text_color(muted).child(tr("无未提交的改动")));
        let body = v_flex()
            .gap(px(12.))
            .child(div().text_sm().child(text.clone()))
            .child(card)
            .child(
                Checkbox::new("wt-auto")
                    .label(tr("以后无改动时自动删除"))
                    .checked(auto.get())
                    .on_click({
                        let auto = auto.clone();
                        move |checked, window, _| {
                            auto.set(*checked);
                            window.refresh();
                        }
                    }),
            );
        let keep = {
            let settle = settle.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                settle(cx);
            }
        };
        let remove = {
            let (settle, conn, made) = (settle.clone(), conn.clone(), made.clone());
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                window.close_dialog(cx);
                settle(cx);
                let removing = conn.worktree_remove(&made.repo, &made.path);
                let path = made.path.clone();
                window
                    .spawn(cx, async move |cx| {
                        let Err(err) = removing.await else {
                            log::info!("已删除工作树 {path}");
                            return;
                        };
                        let text = tf!("删除工作树失败：{err}", err = format!("{err:#}"));
                        cx.update(|window, cx| {
                            window.push_notification(fr_ui::failure::from_text(&text), cx)
                        })
                        .ok();
                    })
                    .detach();
            }
        };
        dialog
            .title(tr("删除工作树？"))
            .w(px(480.))
            .child(body)
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("wt-keep")
                            .secondary()
                            .label(trc("工作树", "保留"))
                            .on_click(keep),
                    )
                    .child(
                        Button::new("wt-remove")
                            .primary()
                            .label(tr("删除"))
                            .on_click(remove),
                    ),
            )
    });
}
