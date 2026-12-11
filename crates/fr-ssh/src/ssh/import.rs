//! 主机页的「导入」：`~/.ssh/config`（窗口那台主机的，由它的 kuaid 读），electerm 导出的书签（在这台
//! 电脑上选文件）。读出来的列在右边的面板里，勾选后一批存进主机表（读法、改法见
//! `fr_core::ssh_import`）。密码本机窗口进系统的凭据管理器，别的主机的窗口存在那台主机上。

use std::path::Path;

use fr_core::ssh_import::{self, Candidate};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Selectable as _};

use super::*;

/// 从哪导入。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Config,
    /// electerm 的书签文件（文件名）
    Electerm(String),
}

/// 右边的导入面板。
pub(super) struct Import {
    source: Source,
    /// 读出来的；None 是还在读
    items: Option<Vec<Candidate>>,
    /// 跳过了几条不是 SSH 的书签
    skipped: usize,
    error: Option<SharedString>,
    _task: Task<()>,
}

/// 读选中的书签文件。出错时是给用户看的那句话。
fn read_electerm(path: &Path) -> Result<(Vec<Candidate>, usize), String> {
    let shown = path.display().to_string();
    let failed = |err: std::io::Error| tf!("无法读取 {path}：{err}", path = shown, err = err);
    let size = std::fs::metadata(path).map_err(failed)?.len();
    let text = match size <= ssh_import::FILE_MAX {
        true => std::fs::read_to_string(path).map_err(failed)?,
        false => String::new(),
    };
    ssh_import::parse_electerm(&text)
        .ok_or_else(|| tr("所选文件不是 electerm 导出的书签").to_string())
}

impl SshPage {
    /// 主机表里已经有的地址标出来，不勾。
    fn settle(&self, mut items: Vec<Candidate>, cx: &App) -> Vec<Candidate> {
        ssh_import::settle(&mut items, &self.app.read(cx).ssh_hosts(&self.home));
        items
    }

    fn open_import(&mut self, import: Import, cx: &mut Context<Self>) {
        self.import = Some(import);
        self.picked = None;
        self.picks.clear();
        self.armed = None;
        self.group_form = None;
        cx.notify();
    }

    /// 「导入 › ~/.ssh/config」：窗口的那台主机上的。
    fn import_config(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let read = conn.ssh_config().await;
            this.update(cx, |this, cx| {
                let items = (read.as_ref().ok())
                    .map(|hosts| {
                        (hosts.iter().cloned())
                            .map(ssh_import::from_config)
                            .collect()
                    })
                    .map(|items| this.settle(items, cx));
                let waiting = |import: &&mut Import| import.source == Source::Config;
                if let Some(import) = this.import.as_mut().filter(waiting) {
                    import.error = read.err().map(|err| format!("{err:#}").into());
                    import.items = items;
                }
                cx.notify();
            })
            .ok();
        });
        let import = Import {
            source: Source::Config,
            items: None,
            skipped: 0,
            error: None,
            _task: task,
        };
        self.open_import(import, cx);
    }

    /// 「导入 › electerm 书签…」：在这台电脑上选导出的文件。
    fn import_electerm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择 electerm 书签文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = (path.file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let read = cx
                .background_spawn(async move { read_electerm(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match read {
                Ok((items, skipped)) => {
                    let import = Import {
                        source: Source::Electerm(name),
                        items: Some(this.settle(items, cx)),
                        skipped,
                        error: None,
                        _task: Task::ready(()),
                    };
                    this.open_import(import, cx);
                }
                Err(text) => {
                    window.push_notification(Notification::error(text).autohide(false), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_import(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        let items = self
            .import
            .as_mut()
            .and_then(|import| import.items.as_mut());
        if let Some(item) = items.and_then(|items| items.get_mut(at)) {
            item.on = on && !item.exists;
        }
        cx.notify();
    }

    pub(super) fn close_import(&mut self, cx: &mut Context<Self>) {
        self.import = None;
        cx.notify();
    }

    /// 「导入 N 台」：勾着的一批存进主机表，分组按路径逐级对（没有的新建），密码另存。
    fn apply_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.import.as_mut().and_then(|import| import.items.take());
        let picked: Vec<Candidate> = (items.into_iter().flatten())
            .filter(|item| item.on && !item.exists)
            .collect();
        self.import = None;
        cx.notify();
        if picked.is_empty() {
            return;
        }
        let plan = self.app.read(cx).ssh_import_plan(&self.home, &picked);
        let home = self.home.clone();
        if !(self.app).update(cx, |app, cx| app.apply(&home, plan.ops, cx)) {
            return;
        }
        self.filter = hosts::Filter::All;
        self.keep_passwords(plan.secrets, window, cx);
    }

    /// 导入的密码：本机窗口存进系统的凭据管理器，别的主机的窗口存在那台主机上。
    fn keep_passwords(
        &self,
        secrets: Vec<(Host, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if secrets.is_empty() {
            return;
        }
        let conn = match self.is_local() {
            true => None,
            false => self.app.read(cx).ssh_conn(&self.home),
        };
        let local = self.is_local();
        // 钥匙圈里的对套上分组默认值以后的登录作数（同取的时候）
        let app = self.app.read(cx);
        let secrets: Vec<_> = (secrets.into_iter())
            .map(|(host, secret)| (app.ssh_bound(&self.home, &host), host.name, secret))
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            // 一台一台存：存不了的接着存别的，最后一起报（主机已经加上了，可以在主机设置里补存）
            let (failed, err): (Vec<String>, Option<String>) = match conn {
                Some(conn) => {
                    let (mut failed, mut last) = (Vec::new(), None);
                    for (server, name, secret) in &secrets {
                        let saved = conn.ssh_secret(&server.id, Some(secret.as_str())).await;
                        if let Err(err) = saved {
                            failed.push(name.clone());
                            last = Some(format!("{err:#}"));
                        }
                    }
                    (failed, last)
                }
                // 钥匙圈锁着时要等用户，不在界面线程上存
                None if local => {
                    let save = async move {
                        let (mut failed, mut last) = (Vec::new(), None);
                        for (server, name, secret) in &secrets {
                            if let Err(err) = fr_ui::secrets::set(server, secret) {
                                failed.push(name.clone());
                                last = Some(err);
                            }
                        }
                        (failed, last)
                    };
                    cx.background_spawn(save).await
                }
                None => {
                    let names = secrets.iter().map(|(_, name, _)| name.clone()).collect();
                    (names, Some(tr("主机未连接").to_string()))
                }
            };
            let Some(err) = err else {
                return;
            };
            this.update_in(cx, |_, window, cx| {
                let names = failed.join("、");
                let text = tf!("{names} 已导入，密码未保存：{err}", names, err);
                window.push_notification(Notification::error(text).autohide(false), cx);
            })
            .ok();
        })
        .detach();
    }

    /// 主机页顶上的「导入」。
    pub(super) fn render_import_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        Button::new("ssh-import")
            .label(tr("导入"))
            .dropdown_caret(true)
            .selected(self.import.is_some())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (config, electerm) = (this.clone(), this.clone());
                menu.item(
                    PopupMenuItem::new("~/.ssh/config").on_click(move |_, _, cx| {
                        config.update(cx, |this, cx| this.import_config(cx)).ok();
                    }),
                )
                .item(
                    PopupMenuItem::new(tr("electerm 书签…")).on_click(move |_, window, cx| {
                        (electerm.update(cx, |this, cx| this.import_electerm(window, cx))).ok();
                    }),
                )
            })
            .into_any_element()
    }

    /// 右边的导入面板。
    pub(super) fn render_import(&self, import: &Import, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let source: SharedString = match &import.source {
            Source::Config if self.is_local() => "~/.ssh/config".into(),
            Source::Config => tf!("{home} 的 ~/.ssh/config", home = self.home_name(cx)).into(),
            Source::Electerm(name) => name.clone().into(),
        };
        let head = h_flex()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("导入主机")),
            )
            .child(
                ui::head_button("ssh-import-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_import(cx))),
            );
        let note = |text: SharedString, color: Hsla| {
            div()
                .py(px(6.))
                .text_size(ui::text_px(13.))
                .text_color(color)
                .child(text)
        };
        let mut body = v_flex().child(
            ui::clipped("ssh-import-source", source)
                .text_size(ui::text_px(12.5))
                .text_color(muted),
        );
        let items = import.items.as_deref().unwrap_or_default();
        body = match (&import.error, &import.items) {
            (Some(error), _) => body.child(note(error.clone(), danger)),
            (None, None) => body.child(
                h_flex()
                    .py(px(6.))
                    .gap(px(8.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(Spinner::new().small())
                    .child(tr("正在读取…")),
            ),
            (None, Some(items)) if items.is_empty() => {
                body.child(note(tr("暂无可导入的主机").into(), muted))
            }
            (None, Some(_)) => body,
        };
        for (at, item) in items.iter().enumerate() {
            let mark = match item.exists {
                // 已经有的不能勾：占着勾选框的位置
                true => div().flex_none().size(px(16.)).into_any_element(),
                false => Checkbox::new(("ssh-import-check", at))
                    .checked(item.on)
                    .on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.toggle_import(at, *on, cx)),
                    )
                    .into_any_element(),
            };
            let path = item.groups.join(" / ");
            let second: Vec<&str> = [item.detail.as_str(), path.as_str()]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect();
            let text = v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    ui::clipped(("ssh-import-name", at), item.name.clone())
                        .text_size(ui::text_px(13.5))
                        .when(item.exists, |el| el.text_color(muted)),
                )
                .when(!second.is_empty(), |el| {
                    el.child(
                        ui::clipped(("ssh-import-detail", at), second.join(" · "))
                            .text_size(ui::text_px(12.))
                            .text_color(muted),
                    )
                });
            let row = h_flex()
                .min_h(px(30.))
                .gap(px(10.))
                .child(mark)
                .child(text)
                .when(item.exists, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .child(tr("已存在")),
                    )
                })
                // 原来经跳板机连接、跳板导入不了：勾上就是改走直连
                .when(item.jump_lost && !item.exists, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(danger)
                            .child(tr("跳板未导入，将直连")),
                    )
                });
            body = body.child(row);
        }
        let count = items.iter().filter(|item| item.on).count();
        let foot = v_flex()
            .child(
                Button::new("ssh-import-apply")
                    .primary()
                    .w_full()
                    .label(tf!("导入 {n} 台", n = count.to_string()))
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.apply_import(window, cx))),
            )
            .when(import.skipped > 0, |foot| {
                foot.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tf!(
                            "已跳过 {n} 条非 SSH 书签。",
                            n = import.skipped.to_string()
                        )),
                )
            });
        Self::panel(head, body, foot, cx)
    }
}
