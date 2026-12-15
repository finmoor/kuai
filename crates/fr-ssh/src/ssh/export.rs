//! 「导出」对话框：范围（全部、所在分组、已选）、格式（Kuai 文件、OpenSSH 配置、CSV）、带哪些。含密码、
//! 密钥只能导出为 Kuai 文件，须设口令。由窗口那台的 kuaid 写好（`ssh.export`），在这台电脑上选存到哪。

use std::collections::BTreeSet;
use std::path::PathBuf;

use fr_core::protocol::{ExportFormat, SshExportAsk};
use fr_core::store::Store;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;

use super::table;
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Scope {
    All,
    /// 主机页选着的分组（含下级）
    Group(String),
    /// 主机页选中的几台
    Picked,
}

/// 带哪几样。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Groups,
    Snippets,
    Forwards,
    Passwords,
    Keys,
}

const PARTS: [Part; 5] = [
    Part::Groups,
    Part::Snippets,
    Part::Forwards,
    Part::Passwords,
    Part::Keys,
];

pub(super) struct ExportDialog {
    app: Entity<AppState>,
    home: String,
    scope: Scope,
    /// 主机页选着的分组
    group: Option<String>,
    picks: Vec<String>,
    format: ExportFormat,
    /// 勾着的（格式不认的照样记着，换回来还在）
    on: Vec<Part>,
    /// 窗口那台存着密码的主机；还没读到是空的
    saved: Vec<String>,
    passphrase: Entity<InputState>,
    exporting: bool,
    error: Option<SharedString>,
    _watch: Subscription,
}

impl SshPage {
    /// 「导出…」
    pub(super) fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let group = match &self.filter {
            hosts::Filter::Group(id) => Some(id.clone()),
            _ => None,
        };
        let picks = match (self.picks.is_empty(), &self.picked) {
            (false, _) => self.picks.clone(),
            (true, Some(id)) => vec![id.clone()],
            (true, None) => Vec::new(),
        };
        let (app, home) = (self.app.clone(), self.home.clone());
        let view = cx.new(|cx| ExportDialog::new(app, home, group, picks, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            // 回车由口令框处理，不关对话框
            (dialog.title(tr("导出")).w(px(620.)))
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

/// 「下载」文件夹，没有用主目录。
fn downloads() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let downloads = home.join("Downloads");
    match downloads.is_dir() {
        true => downloads,
        false => home,
    }
}

impl ExportDialog {
    fn new(
        app: Entity<AppState>,
        home: String,
        group: Option<String>,
        picks: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("导入时需输入此口令"))
                .masked(true)
        });
        let watch = cx.subscribe_in(&passphrase, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.ready(cx) {
                this.export(window, cx);
            }
            cx.notify();
        });
        let scope = match (&group, picks.len()) {
            (_, 2..) => Scope::Picked,
            (Some(id), _) => Scope::Group(id.clone()),
            _ => Scope::All,
        };
        // 哪几台存着密码：数一数，能带的才勾得上
        if let Some(conn) = app.read(cx).ssh_conn(&home) {
            cx.spawn(async move |this, cx| {
                let saved = conn.ssh_secrets().await.unwrap_or_default();
                this.update(cx, |this, cx| {
                    this.saved = saved;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        ExportDialog {
            app,
            home,
            scope,
            group,
            picks,
            format: ExportFormat::Kuai,
            on: PARTS.to_vec(),
            saved: Vec::new(),
            passphrase,
            exporting: false,
            error: None,
            _watch: watch,
        }
    }

    fn store<'a>(&self, cx: &'a App) -> &'a Store {
        self.app.read(cx).ssh_store(&self.home)
    }

    /// 范围里的主机。
    fn hosts(&self, scope: &Scope, cx: &App) -> Vec<String> {
        let store = self.store(cx);
        match scope {
            Scope::All => store.hosts.iter().map(|host| host.id.clone()).collect(),
            Scope::Group(id) => {
                let tree = store.group_tree();
                let under = tree.subtree(id);
                (store.hosts.iter())
                    .filter(|host| host.group.as_deref().is_some_and(|id| under.contains(&id)))
                    .map(|host| host.id.clone())
                    .collect()
            }
            Scope::Picked => self.picks.clone(),
        }
    }

    /// 这种格式能带的。
    fn allowed(&self, part: Part) -> bool {
        match self.format {
            ExportFormat::Kuai => true,
            ExportFormat::Openssh => matches!(part, Part::Forwards | Part::Keys),
            ExportFormat::Csv => part == Part::Groups,
        }
    }

    /// 范围里各样有几个。
    fn count(&self, part: Part, hosts: &[String], cx: &App) -> usize {
        let store = self.store(cx);
        let ids: BTreeSet<&str> = hosts.iter().map(String::as_str).collect();
        let mine = || {
            store
                .hosts
                .iter()
                .filter(|host| ids.contains(host.id.as_str()))
        };
        match part {
            Part::Groups => {
                let tree = store.group_tree();
                let groups: BTreeSet<&str> = (mine().filter_map(|host| host.group.as_deref()))
                    .flat_map(|id| tree.chain(id))
                    .map(|group| group.id.as_str())
                    .collect();
                groups.len()
            }
            Part::Snippets => store.snippets.len(),
            Part::Forwards => (store.forwards.iter())
                .filter(|forward| ids.contains(forward.host.as_str()))
                .count(),
            Part::Passwords => self
                .saved
                .iter()
                .filter(|id| ids.contains(id.as_str()))
                .count(),
            Part::Keys => {
                let keys: BTreeSet<String> = (mine())
                    .filter_map(|host| store.resolved(&host.id).and_then(|host| host.key))
                    .collect();
                keys.len()
            }
        }
    }

    /// 勾着、这种格式能带、范围里有的。
    fn included(&self, part: Part, hosts: &[String], cx: &App) -> bool {
        self.on.contains(&part) && self.allowed(part) && self.count(part, hosts, cx) > 0
    }

    /// 要设口令：Kuai 文件带了密码、密钥。
    fn secret(&self, hosts: &[String], cx: &App) -> bool {
        self.format == ExportFormat::Kuai
            && (self.included(Part::Passwords, hosts, cx) || self.included(Part::Keys, hosts, cx))
    }

    /// 「导出…」：窗口那台写好，在这台选存到哪。
    /// 能点「导出…」：有主机，要口令的填了，不在导出中。
    fn ready(&self, cx: &App) -> bool {
        let hosts = self.hosts(&self.scope, cx);
        let typed = !self.passphrase.read(cx).value().is_empty();
        !hosts.is_empty() && (!self.secret(&hosts, cx) || typed) && !self.exporting
    }

    fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = self.hosts(&self.scope, cx);
        let has = |part| self.included(part, &hosts, cx);
        let ask = SshExportAsk {
            format: self.format,
            groups: has(Part::Groups),
            snippets: has(Part::Snippets),
            forwards: has(Part::Forwards),
            passwords: has(Part::Passwords),
            keys: has(Part::Keys),
            passphrase: match self.secret(&hosts, cx) {
                true => self.passphrase.read(cx).value().to_string(),
                false => String::new(),
            },
            hosts,
        };
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            self.error = Some(tr("主机未连接").into());
            cx.notify();
            return;
        };
        self.exporting = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let done = conn.ssh_export(&ask).await;
            let failed = |this: WeakEntity<Self>, text: String, cx: &mut AsyncWindowContext| {
                this.update(cx, |this, cx| {
                    this.exporting = false;
                    this.error = Some(text.into());
                    cx.notify();
                })
                .ok();
            };
            let done = match done {
                Ok(done) => done,
                Err(err) => return failed(this, format!("{err:#}"), cx),
            };
            let dir = cx.background_spawn(async { downloads() }).await;
            let picked = cx.update(|_, cx| cx.prompt_for_new_path(&dir, Some(&done.name)));
            let path = match picked {
                Ok(picked) => picked.await.ok().and_then(Result::ok).flatten(),
                Err(_) => None,
            };
            let Some(path) = path else {
                this.update(cx, |this, cx| {
                    this.exporting = false;
                    cx.notify();
                })
                .ok();
                return;
            };
            let data = fr_core::b64::decode(&done.data).unwrap_or_default();
            let shown = path.display().to_string();
            let written = cx
                .background_spawn(async move { std::fs::write(&path, data) })
                .await;
            if let Err(err) = written {
                let text = tf!("无法写入 {path}：{err}", path = shown, err = err);
                return failed(this, text, cx);
            }
            this.update_in(cx, |_, window, cx| window.close_dialog(cx))
                .ok();
        })
        .detach();
    }
}

impl Render for ExportDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let store = self.store(cx);
        let tree = store.group_tree();
        let hosts = self.hosts(&self.scope, cx);
        let label = |text: &'static str| {
            div()
                .w(px(72.))
                .flex_none()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(text)
        };
        let row = |name: &'static str, body: AnyElement| {
            h_flex()
                .min_h(px(30.))
                .gap(px(14.))
                .child(label(name))
                .child(body)
        };
        let counted =
            |text: SharedString, n: usize| -> SharedString { format!("{text}  {n}").into() };
        // 范围：全部、所在分组（选着分组时）、已选（选着主机时）
        let mut scopes = vec![(
            Scope::All,
            counted(tr("全部").into(), self.hosts(&Scope::All, cx).len()),
        )];
        if let Some(id) = &self.group {
            let scope = Scope::Group(id.clone());
            let name: SharedString = tree.path(id, " / ").into();
            scopes.push((scope.clone(), counted(name, self.hosts(&scope, cx).len())));
        }
        if !self.picks.is_empty() {
            scopes.push((Scope::Picked, counted(tr("已选").into(), self.picks.len())));
        }
        let mut scope_row = table::segments(cx);
        for (at, (scope, text)) in scopes.into_iter().enumerate() {
            let on = scope == self.scope;
            scope_row = scope_row.child(
                table::segment(
                    ["ssh-export-all", "ssh-export-group", "ssh-export-picked"][at],
                    text,
                    on,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.scope = scope.clone();
                    cx.notify();
                })),
            );
        }
        let formats = [
            ("ssh-export-kuai", ExportFormat::Kuai, tr("Kuai 文件")),
            (
                "ssh-export-openssh",
                ExportFormat::Openssh,
                tr("OpenSSH 配置"),
            ),
            ("ssh-export-csv", ExportFormat::Csv, "CSV"),
        ];
        let mut format_row = table::segments(cx);
        for (id, format, text) in formats {
            format_row = format_row.child(
                table::segment(id, text, self.format == format, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.format = format;
                        cx.notify();
                    },
                )),
            );
        }
        let names = [
            tr("分组"),
            tr("快捷命令"),
            tr("端口转发"),
            tr("密码"),
            tr("密钥"),
        ];
        let mut parts = h_flex().flex_wrap().gap_x(px(24.)).gap_y(px(8.));
        for (at, part) in PARTS.into_iter().enumerate() {
            let n = self.count(part, &hosts, cx);
            let usable = self.allowed(part) && n > 0;
            let on = self.included(part, &hosts, cx);
            let item = h_flex()
                .id(("ssh-export-part", at))
                .gap(px(9.))
                .text_size(ui::text_px(13.5))
                .when(!usable, |el| el.opacity(0.45))
                .when(usable, |el| el.cursor_pointer())
                .child(super::import::check_box(Some(on), cx))
                .child(names[at])
                .child(div().text_color(muted).child(n.to_string()))
                .when(usable, |el| {
                    el.on_click(cx.listener(move |this, _, _, cx| {
                        match this.on.iter().position(|have| *have == part) {
                            Some(at) => drop(this.on.remove(at)),
                            None => this.on.push(part),
                        }
                        cx.notify();
                    }))
                });
            parts = parts.child(item);
        }
        let secret = self.secret(&hosts, cx);
        let ready = self.ready(cx);
        v_flex()
            .gap(px(16.))
            .pt(px(8.))
            .child(row(tr("范围"), scope_row.into_any_element()))
            .child(row(tr("格式"), format_row.into_any_element()))
            .child(row(tr("包含"), parts.into_any_element()))
            .when(secret, |el| {
                el.child(row(
                    tr("加密口令"),
                    div()
                        .w(px(280.))
                        .child(Input::new(&self.passphrase))
                        .into_any_element(),
                ))
            })
            .children(self.error.clone().map(|error| {
                div()
                    .text_size(ui::text_px(13.))
                    .text_color(danger)
                    .child(error)
            }))
            .child(
                h_flex()
                    .pt(px(8.))
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("ssh-export-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("ssh-export-go")
                            .primary()
                            .loading(self.exporting)
                            .label(tr("导出…"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
                    ),
            )
    }
}
