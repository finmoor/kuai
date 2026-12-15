//! 密钥页（左栏「密钥」）：Kuai 保存的密钥（[`fr_core::store::Store::keys`]），和主机表一起在各台主机
//! 之间同步，连接时交给 ssh。下面「未导入」是窗口那台和它名单里各台 `~/.ssh` 里的私钥
//! （`ssh.key.scan`，打开这一页时读一遍），点「导入」存进 Kuai。
//!
//! 「生成…」「导入…」由窗口那台的 kuaid 存下。「安装到主机」把公钥加进所选主机的
//! `authorized_keys`，登录照那台主机现在的设置，要密码照常问。分组、主机表单里选密钥用
//! [`key_picker`]。

use std::path::Path;

use fr_core::protocol::method as m;
use fr_core::protocol::{ScannedMachine, SshKeyAsk};
use fr_core::store::{Key, Store};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;

use super::table::{self, Col};
use super::*;

const NAME: Col = Col::Share(1., 140.);
const KIND: Col = Col::Fixed(84.);
const PRINT: Col = Col::Share(1.4, 0.);
const USED: Col = Col::Fixed(72.);
const ACTIONS: Col = Col::Fixed(196.);

/// 密钥页的状态。
#[derive(Default)]
pub(super) struct Keys {
    /// 各台 `~/.ssh` 里的；还没读到是 None
    scan: Option<Vec<ScannedMachine>>,
    /// 没读到的原因
    error: Option<SharedString>,
    draft: Option<Draft>,
    renaming: Option<Renaming>,
    /// 正在生成、导入文件
    saving: bool,
    /// 正在安装公钥的密钥
    installing: Vec<String>,
    /// 正在导入的（名单里的哪台，文件名）
    adopting: Vec<(String, String)>,
    /// 第几次读：晚回来的旧结果不算
    turn: u64,
}

/// 「生成…」的那一行。
struct Draft {
    name: Entity<InputState>,
    passphrase: Entity<InputState>,
    rsa: bool,
    _watch: [Subscription; 2],
}

/// 正在改名的那一把。
struct Renaming {
    id: String,
    input: Entity<InputState>,
    _watch: Subscription,
}

/// 密钥 `id` 的名称；不在了写 id。
pub(crate) fn key_name(keys: &[Key], id: &str) -> String {
    (keys.iter().find(|key| key.id == id)).map_or_else(|| id.to_string(), |key| key.name.clone())
}

/// 主机、分组都没选密钥时用哪一把的说法。
pub(crate) fn fallback(keys: &[Key]) -> SharedString {
    match keys.iter().find(|key| key.default) {
        Some(key) => tf!("默认密钥：{name}", name = key.name).into(),
        None => tr("默认密钥和 ssh-agent").into(),
    }
}

/// 选密钥的下拉（分组面板、主机表单）：`none` 是不选时那一项的说法；选了调 `pick`（None 是不选）。
pub(crate) fn key_picker(
    id: &'static str,
    keys: &[Key],
    now: Option<&str>,
    none: SharedString,
    pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let chosen: SharedString = match now {
        Some(id) => key_name(keys, id).into(),
        None => none.clone(),
    };
    let (keys, now, pick) = (
        keys.to_vec(),
        now.map(str::to_string),
        std::rc::Rc::new(pick),
    );
    Button::new(id)
        .outline()
        .w_full()
        .child(h_flex().min_w_0().child(div().truncate().child(chosen)))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let item = |label: SharedString, to: Option<String>| {
                let pick = pick.clone();
                let checked = now == to;
                PopupMenuItem::new(label)
                    .checked(checked)
                    .on_click(move |_, window, cx| pick(to.clone(), window, cx))
            };
            let mut menu = (menu.min_w(px(260.)).max_h(px(360.)).scrollable(true))
                .item(item(none.clone(), None));
            if !keys.is_empty() {
                menu = menu.separator();
            }
            for key in &keys {
                menu = menu.item(item(key.name.clone().into(), Some(key.id.clone())));
            }
            menu
        })
}

/// 用这把密钥登录的主机有几台（套上分组、默认密钥以后的，密码登录的不算）。
fn users(store: &Store, key: &str) -> usize {
    (store.hosts.iter())
        .filter_map(|host| store.resolved(&host.id))
        .filter(|host| !host.password_auth && host.key.as_deref() == Some(key))
        .count()
}

/// 「未导入」：各台 `~/.ssh` 里指纹不在 Kuai 里的；一把都不剩的那台不列。
fn loose(scan: &[ScannedMachine], keys: &[Key]) -> Vec<ScannedMachine> {
    let kept = |print: &str| !print.is_empty() && keys.iter().any(|key| key.fingerprint == print);
    (scan.iter())
        .map(|machine| ScannedMachine {
            server: machine.server.clone(),
            keys: (machine.keys.iter())
                .filter(|key| !kept(&key.fingerprint))
                .cloned()
                .collect(),
        })
        .filter(|machine| !machine.keys.is_empty())
        .collect()
}

/// 读要导入的私钥和它旁边的 `.pub`。
fn read_key_file(path: &Path) -> Result<(SshKeyAsk, Vec<u8>), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(".pub") {
        return Err(tr("请选择私钥文件（非 .pub）").into());
    }
    let shown = path.display().to_string();
    let failed = |err: std::io::Error| tf!("无法读取 {path}：{err}", path = shown, err = err);
    // 私钥没有这么大的
    if std::fs::metadata(path).map_err(failed)?.len() > 64 << 10 {
        return Err(tr("所选文件不是私钥").into());
    }
    let private = std::fs::read(path).map_err(failed)?;
    let public = std::fs::read_to_string(format!("{shown}.pub")).unwrap_or_default();
    let ask = SshKeyAsk {
        name: name.into_owned(),
        public: public.lines().next().unwrap_or_default().trim().to_string(),
        ..Default::default()
    };
    Ok((ask, private))
}

/// 改完密钥以后要做的（[`SshPage::ask_key`]）。
type Done = Box<dyn FnOnce(&mut SshPage, Result<(), String>, &mut Window, &mut Context<SshPage>)>;

/// 没成：说一声，不自动消失。
fn complain(err: String, window: &mut Window, cx: &mut App) {
    window.push_notification(Notification::error(err).autohide(false), cx);
}

impl SshPage {
    pub(super) fn show_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scene = Scene::Keys;
        self.focus.focus(window, cx);
        self.scan_keys(window, cx);
        cx.notify();
    }

    /// 读一遍各台 `~/.ssh` 里的私钥。
    fn scan_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keys.turn += 1;
        self.keys.error = None;
        let (turn, home) = (self.keys.turn, self.home.clone());
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let scanned = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                conn.ssh_key_scan().await.map_err(|err| err.to_string())
            }
            .await;
            this.update(cx, |this, cx| {
                if this.home != home || turn != this.keys.turn {
                    return;
                }
                match scanned {
                    Ok(scan) => this.keys.scan = Some(scan.machines),
                    Err(err) => this.keys.error = Some(err.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 让窗口的那台主机的 kuaid 改密钥（`ssh.key.*`）；完了调 `done`。
    fn ask_key(
        &mut self,
        method: &'static str,
        ask: SshKeyAsk,
        payload: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: Done,
    ) {
        let home = self.home.clone();
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let reply = conn.ssh_key(method, ask, payload).await;
                reply.map(|_| ()).map_err(|err| err.to_string())
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                if this.home == home {
                    done(this, result, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_key_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |hint: &'static str, masked: bool| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(hint).masked(masked));
            let watch =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.generate_key(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                });
            (input, watch)
        };
        let (name, name_watch) = field(tr("名称"), false);
        let (passphrase, passphrase_watch) = field(tr("私钥口令（可选）"), true);
        name.focus_handle(cx).focus(window, cx);
        self.keys.draft = Some(Draft {
            name,
            passphrase,
            rsa: false,
            _watch: [name_watch, passphrase_watch],
        });
        cx.notify();
    }

    fn close_key_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.draft.take().is_some() && self.scene == Scene::Keys {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// 那一行里填的名称；空着就没有。
    fn key_typed(&self, cx: &App) -> Option<String> {
        let draft = self.keys.draft.as_ref()?;
        let name = draft.name.read(cx).value().trim().to_string();
        (!name.is_empty()).then_some(name)
    }

    fn generate_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(name), Some(draft), false) =
            (self.key_typed(cx), &self.keys.draft, self.keys.saving)
        else {
            return;
        };
        let kind = match draft.rsa {
            true => "rsa",
            false => "ed25519",
        };
        let ask = SshKeyAsk {
            name,
            kind: kind.into(),
            passphrase: draft.passphrase.read(cx).value().to_string(),
            ..Default::default()
        };
        self.keys.saving = true;
        let done: Done = Box::new(|this, made, window, cx| {
            this.keys.saving = false;
            match made {
                Ok(()) => this.close_key_draft(window, cx),
                Err(err) => complain(err, window, cx),
            }
        });
        self.ask_key(m::SSH_KEY_CREATE, ask, Vec::new(), window, cx, done);
        cx.notify();
    }

    /// 「导入…」：选这台电脑上的一个私钥文件，存进 Kuai。
    fn import_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择私钥文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_spawn(async move { read_key_file(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match read {
                Ok((ask, private)) => {
                    this.keys.saving = true;
                    let done: Done = Box::new(|this, done, window, cx| {
                        this.keys.saving = false;
                        if let Err(err) = done {
                            complain(err, window, cx);
                        }
                    });
                    this.ask_key(m::SSH_KEY_IMPORT, ask, private, window, cx, done);
                    cx.notify();
                }
                Err(text) => window.push_notification(fr_ui::failure::from_text(&text), cx),
            })
            .ok();
        })
        .detach();
    }

    /// 「未导入」里的「导入」：`server` 是名单里的哪台（空的是窗口那台），`name` 是 `~/.ssh` 里的
    /// 文件名。
    fn adopt_key(&mut self, server: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let at = (server.to_string(), name.to_string());
        if self.keys.adopting.contains(&at) {
            return;
        }
        self.keys.adopting.push(at.clone());
        let ask = SshKeyAsk {
            name: name.to_string(),
            server: server.to_string(),
            ..Default::default()
        };
        let done: Done = Box::new(move |this, done, window, cx| {
            this.keys.adopting.retain(|item| *item != at);
            if let Err(err) = done {
                complain(
                    tf!("无法导入 {name}：{err}", name = at.1, err = err),
                    window,
                    cx,
                );
            }
        });
        self.ask_key(m::SSH_KEY_ADOPT, ask, Vec::new(), window, cx, done);
        cx.notify();
    }

    /// 把密钥 `key` 的公钥装到主机 `host` 上。
    fn install_key(
        &mut self,
        key: &Key,
        (host, host_name): (&str, &SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, key_name, host_name) = (key.id.clone(), key.name.clone(), host_name.clone());
        let ask = SshKeyAsk {
            key: id.clone(),
            host: host.to_string(),
            ..Default::default()
        };
        self.keys.installing.push(id.clone());
        let done: Done = Box::new(move |this, done, window, cx| {
            if let Some(at) = this.keys.installing.iter().position(|now| *now == id) {
                this.keys.installing.remove(at);
            }
            // 结果不在界面上，成了也说一声
            match done {
                Ok(()) => window.push_notification(
                    Notification::success(tf!(
                        "公钥 {key} 已安装到 {host}",
                        key = key_name,
                        host = host_name
                    )),
                    cx,
                ),
                Err(err) => complain(
                    tf!(
                        "无法将公钥安装到 {host}：{err}",
                        host = host_name,
                        err = err
                    ),
                    window,
                    cx,
                ),
            }
        });
        self.ask_key(m::SSH_KEY_INSTALL, ask, Vec::new(), window, cx, done);
        cx.notify();
    }

    /// 设成默认密钥：主机、分组都没选密钥的用它。
    fn set_default_key(&mut self, key: &Key, cx: &mut Context<Self>) {
        let home = self.home.clone();
        let key = Key {
            default: true,
            ..key.clone()
        };
        self.app.update(cx, |app, cx| app.put_key(&home, key, cx));
        cx.notify();
    }

    fn start_key_rename(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("名称")));
        input.update(cx, |state, cx| {
            state.set_value(key.name.clone(), window, cx);
            state.select_all(window, cx);
        });
        let watch =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        this.finish_key_rename(true, window, cx)
                    }
                    _ => {}
                },
            );
        input.update(cx, |state, cx| state.focus(window, cx));
        self.keys.renaming = Some(Renaming {
            id: key.id.clone(),
            input,
            _watch: watch,
        });
        cx.notify();
    }

    /// 改完名：`keep` 是确认（Enter、点别处），不然是取消（Esc）。留空不改。
    fn finish_key_rename(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(renaming) = self.keys.renaming.take() else {
            return;
        };
        let name = renaming.input.read(cx).value().trim().to_string();
        let keys = self.app.read(cx).ssh_keys(&self.home);
        let key = keys.into_iter().find(|key| key.id == renaming.id);
        if let Some(key) = key.filter(|key| keep && !name.is_empty() && key.name != name) {
            let home = self.home.clone();
            let key = Key { name, ..key };
            self.app.update(cx, |app, cx| app.put_key(&home, key, cx));
        }
        if self.scene == Scene::Keys {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// 「删除…」：先问一句。各台主机上的私钥一起删。
    fn remove_key(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let used = (self.app.read(cx).machine(&self.home))
            .map_or(0, |machine| users(&machine.store, &key.id));
        let detail = match used {
            0 => tr("各台主机上的这把私钥一并删除。").to_string(),
            n => tf!(
                "各台主机上的这把私钥一并删除，用它登录的 {n} 台主机改用默认密钥。",
                n = n.to_string()
            ),
        };
        let (this, id) = (cx.entity().downgrade(), key.id.clone());
        fr_ui::ui::confirm_in(
            tf!("删除密钥 {name}？", name = key.name),
            detail,
            tr("删除"),
            true,
            window,
            cx,
            move |window, cx| {
                this.update(cx, |this, cx| {
                    let ask = SshKeyAsk {
                        key: id.clone(),
                        ..Default::default()
                    };
                    let done: Done = Box::new(|_, done, window, cx| {
                        if let Err(err) = done {
                            complain(err, window, cx);
                        }
                    });
                    this.ask_key(m::SSH_KEY_DELETE, ask, Vec::new(), window, cx, done);
                })
                .ok();
            },
        );
    }

    /// 「安装到主机」点开的菜单：SSH 页的主机。
    fn install_menu(
        &self,
        key: &Key,
        hosts: &[(String, SharedString)],
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, key, hosts) = (cx.entity().downgrade(), key.clone(), hosts.to_vec());
        move |mut menu, _, _| {
            if hosts.is_empty() {
                return menu.item(PopupMenuItem::new(tr("暂无主机")).disabled(true));
            }
            menu = menu.max_h(px(360.)).scrollable(true);
            for host in &hosts {
                let (this, key, host) = (this.clone(), key.clone(), host.clone());
                menu = menu.item(PopupMenuItem::new(host.1.clone()).on_click(
                    move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            this.install_key(&key, (&host.0, &host.1), window, cx)
                        })
                        .ok();
                    },
                ));
            }
            menu
        }
    }

    /// 一把的「⋯」和右键菜单：重命名、设为默认、删除。
    fn key_menu(
        &self,
        key: &Key,
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, key) = (cx.entity().downgrade(), key.clone());
        move |menu, _, _| {
            let at = || (this.clone(), key.clone());
            let ((rename, a), (main, b), (remove, c)) = (at(), at(), at());
            menu.item(
                PopupMenuItem::new(tr("重命名")).on_click(move |_, window, cx| {
                    rename
                        .update(cx, |this, cx| this.start_key_rename(&a, window, cx))
                        .ok();
                }),
            )
            .item(
                PopupMenuItem::new(tr("设为默认"))
                    .disabled(key.default)
                    .on_click(move |_, _, cx| {
                        main.update(cx, |this, cx| this.set_default_key(&b, cx))
                            .ok();
                    }),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr("删除…")).on_click(move |_, window, cx| {
                    remove
                        .update(cx, |this, cx| this.remove_key(&c, window, cx))
                        .ok();
                }),
            )
        }
    }

    fn render_key_draft(&self, draft: &Draft, cx: &mut Context<Self>) -> Div {
        let (ready, saving) = (self.key_typed(cx).is_some(), self.keys.saving);
        let kind = |id: &'static str, label: &'static str, rsa: bool| {
            table::segment(id, label, draft.rsa == rsa, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(draft) = &mut this.keys.draft {
                        draft.rsa = rsa;
                    }
                    cx.notify();
                },
            ))
        };
        table::add_row(cx)
            .child(div().flex_none().w(px(200.)).child(Input::new(&draft.name)))
            .child(
                table::segments(cx)
                    .child(kind("key-kind-ed25519", "ED25519", false))
                    .child(kind("key-kind-rsa", "RSA 4096", true)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&draft.passphrase)),
            )
            .child(
                Button::new("key-cancel")
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, window, cx| this.close_key_draft(window, cx))),
            )
            .child(
                Button::new("key-generate")
                    .primary()
                    .label(tr("生成"))
                    .loading(saving)
                    .disabled(!ready || saving)
                    .on_click(cx.listener(|this, _, window, cx| this.generate_key(window, cx))),
            )
    }

    /// 指纹那一格：没有（设了口令、又没有 .pub）写一道杠。
    fn print_cell(id: (&'static str, usize), print: &str, cx: &App) -> AnyElement {
        match print.is_empty() {
            true => div()
                .text_color(cx.theme().muted_foreground)
                .child("—")
                .into_any_element(),
            false => table::mono(id, print.to_string(), cx).into_any_element(),
        }
    }

    fn render_key_row(
        &self,
        index: usize,
        key: &Key,
        used: usize,
        hosts: &[(String, SharedString)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let name: AnyElement = match &self.keys.renaming {
            Some(renaming) if renaming.id == key.id => div()
                .id("key-rename")
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.finish_key_rename(false, window, cx);
                    }
                }))
                .child(Input::new(&renaming.input).small())
                .into_any_element(),
            _ => table::name_cell(
                ("key-name", index),
                IconName::KeyRound,
                muted,
                key.name.clone(),
            )
            .when(key.encrypted, |cell| {
                cell.child(
                    div()
                        .id(("key-lock", index))
                        .flex_none()
                        .tooltip(|window, cx| ui::tip(tr("有口令"), window, cx))
                        .child(Icon::new(IconName::Lock).size(px(13.)).text_color(muted)),
                )
            })
            .children(key.default.then(|| table::tag(tr("默认"), cx)))
            .into_any_element(),
        };
        let plain = |text: SharedString| div().text_color(muted).child(text);
        let installing = self.keys.installing.contains(&key.id);
        let public = key.public.clone();
        let copy = Button::new(("key-copy", index))
            .ghost()
            .small()
            .icon(ui::icon(IconName::Copy))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(public.clone()));
            });
        let install = Button::new(("key-install", index))
            .small()
            .label(tr("安装到主机"))
            .dropdown_caret(true)
            .loading(installing)
            .disabled(installing)
            .dropdown_menu_with_anchor(Anchor::TopRight, self.install_menu(key, hosts, cx));
        let tools = h_flex()
            .justify_end()
            .gap(px(4.))
            .child(
                div()
                    .id(("key-copy-tip", index))
                    .flex_none()
                    .tooltip(|window, cx| ui::tip(tr("复制公钥"), window, cx))
                    .child(copy),
            )
            .child(install)
            .child(
                Button::new(("key-more", index))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::Ellipsis))
                    .dropdown_menu_with_anchor(Anchor::TopRight, self.key_menu(key, cx)),
            );
        table::row(("key-row", index), cx)
            .child(NAME.cell().child(name))
            .child(KIND.cell().child(plain(key.kind.clone().into())))
            .child(
                PRINT
                    .cell()
                    .child(Self::print_cell(("key-print", index), &key.fingerprint, cx)),
            )
            .child(
                USED.cell()
                    .child(plain(tf!("{n} 台", n = used.to_string()).into())),
            )
            .child(ACTIONS.cell().child(tools))
            .context_menu(self.key_menu(key, cx))
            .into_any_element()
    }

    /// 「未导入」里的一把：`index` 在这一段里数。
    fn render_loose_row(
        &self,
        index: usize,
        server: &str,
        key: &fr_core::protocol::SshKey,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let adopting =
            (self.keys.adopting.iter()).any(|(at, name)| at == server && *name == key.name);
        let (at, name) = (server.to_string(), key.name.clone());
        let adopt = Button::new(("key-adopt", index))
            .small()
            .label(tr("导入"))
            .loading(adopting)
            .disabled(adopting)
            .on_click(
                cx.listener(move |this, _, window, cx| this.adopt_key(&at, &name, window, cx)),
            );
        table::row(("key-loose", index), cx)
            .text_color(muted)
            .child(NAME.cell().child(table::name_cell(
                ("key-loose-name", index),
                IconName::KeyRound,
                muted,
                key.name.clone(),
            )))
            .child(KIND.cell().child(key.kind.clone()))
            .child(PRINT.cell().child(Self::print_cell(
                ("key-loose-print", index),
                &key.fingerprint,
                cx,
            )))
            .child(USED.cell())
            .child(ACTIONS.cell().child(h_flex().justify_end().child(adopt)))
            .into_any_element()
    }

    /// 一段的小标题（「未导入」「本机的 ~/.ssh」）。
    fn key_section(text: SharedString, count: Option<usize>, cx: &App) -> AnyElement {
        h_flex()
            .h(px(32.))
            .mt(px(8.))
            .px(px(12.))
            .gap(px(8.))
            .text_size(ui::text_px(12.))
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .children(count.map(|n| div().child(n.to_string())))
            .into_any_element()
    }

    /// 名单里那台 `server`（空的是窗口那台）的 `~/.ssh` 叫什么。
    fn ssh_dir_name(&self, store: &Store, server: &str, cx: &App) -> SharedString {
        match (server.is_empty(), self.is_local()) {
            (true, true) => tr("本机的 ~/.ssh").into(),
            (true, false) => tf!("{m} 的 ~/.ssh", m = self.home_name(cx)).into(),
            (false, _) => {
                let name = store
                    .server(server)
                    .map_or(server, |server| server.name.as_str());
                tf!("{m} 的 ~/.ssh", m = name).into()
            }
        }
    }

    pub(super) fn render_keys(&self, cx: &mut Context<Self>) -> AnyElement {
        let (bg, muted) = (cx.theme().background, cx.theme().muted_foreground);
        let store = (self.app.read(cx).machine(&self.home))
            .map(|machine| machine.store.clone())
            .unwrap_or_default();
        let keys = &store.keys;
        let state = &self.keys;
        let head = table::head(trc("列表", "密钥"), keys.len().to_string().into(), None, cx)
            .children(self.render_sync(cx))
            .child(
                Button::new("key-import")
                    .label(tr("导入…"))
                    .disabled(state.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.import_key(window, cx))),
            )
            .child(
                Button::new("key-new")
                    .primary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("生成…"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_key_draft(window, cx))),
            );
        let draft = (state.draft.as_ref()).map(|draft| self.render_key_draft(draft, cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .children(draft);
        let loose = (state.scan.as_deref()).map(|scan| loose(scan, keys));
        let nothing = loose.as_ref().is_some_and(Vec::is_empty) && state.error.is_none();
        if keys.is_empty() && nothing {
            return page
                .child(table::empty(tr("暂无密钥"), cx))
                .into_any_element();
        }
        let hosts: Vec<(String, SharedString)> = (store.hosts.iter())
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let mut rows: Vec<AnyElement> = (keys.iter().enumerate())
            .map(|(index, key)| {
                let used = users(&store, &key.id);
                self.render_key_row(index, key, used, &hosts, cx)
            })
            .collect();
        match (&loose, &state.error) {
            (_, Some(error)) => {
                let retry = Button::new("key-retry")
                    .ghost()
                    .small()
                    .label(tr("重试"))
                    .on_click(cx.listener(|this, _, window, cx| this.scan_keys(window, cx)));
                rows.push(Self::key_section(tr("未导入").into(), None, cx));
                rows.push(
                    h_flex()
                        .px(px(12.))
                        .gap(px(8.))
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(div().min_w_0().truncate().child(error.clone()))
                        .child(retry)
                        .into_any_element(),
                );
            }
            (None, None) => rows.push(
                h_flex()
                    .h(px(40.))
                    .px(px(12.))
                    .child(Spinner::new().small().color(muted))
                    .into_any_element(),
            ),
            (Some(loose), None) if !loose.is_empty() => {
                let total = loose.iter().map(|machine| machine.keys.len()).sum();
                rows.push(Self::key_section(tr("未导入").into(), Some(total), cx));
                let mut index = 0;
                for machine in loose {
                    let dir = self.ssh_dir_name(&store, &machine.server, cx);
                    rows.push(Self::key_section(dir, None, cx));
                    for key in &machine.keys {
                        rows.push(self.render_loose_row(index, &machine.server, key, cx));
                        index += 1;
                    }
                }
            }
            _ => {}
        }
        page.child(table::header(
            &[
                (NAME, tr("名称")),
                (KIND, tr("类型")),
                (PRINT, tr("指纹")),
                (USED, tr("用于")),
                (ACTIONS, ""),
            ],
            cx,
        ))
        .child(table::body("key-rows", rows))
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use fr_core::protocol::{ScannedMachine, SshKey};
    use fr_core::store::{Group, Host, Key, Store};

    use super::{loose, users};

    fn key(id: &str, print: &str, default: bool) -> Key {
        Key {
            id: id.into(),
            name: id.into(),
            fingerprint: print.into(),
            default,
            ..Key::default()
        }
    }

    #[test]
    fn 用这把密钥登录的主机() {
        let host = |id: &str, key: Option<&str>, group: Option<&str>, password_auth| Host {
            id: id.into(),
            destination: format!("{id}.example"),
            key: key.map(str::to_string),
            group: group.map(str::to_string),
            password_auth,
            ..Host::default()
        };
        let store = Store {
            keys: vec![key("k1", "SHA256:a", true), key("k2", "SHA256:b", false)],
            groups: vec![Group {
                id: "g".into(),
                name: "g".into(),
                key: Some("k2".into()),
                ..Group::default()
            }],
            hosts: vec![
                // 没选的用默认的
                host("a", None, None, false),
                host("b", Some("k2"), None, false),
                // 分组给的
                host("c", None, Some("g"), false),
                // 密码登录的不算
                host("d", Some("k1"), None, true),
            ],
            ..Store::default()
        };
        assert_eq!(users(&store, "k1"), 1);
        assert_eq!(users(&store, "k2"), 2);
    }

    #[test]
    fn 未导入的_指纹已导入的不列() {
        let ssh = |name: &str, print: &str| SshKey {
            name: name.into(),
            fingerprint: print.into(),
            ..SshKey::default()
        };
        let scan = vec![
            ScannedMachine {
                server: String::new(),
                keys: vec![ssh("id_ed25519", "SHA256:a"), ssh("work", "SHA256:c")],
            },
            // 都导入过的那台不列
            ScannedMachine {
                server: "s1".into(),
                keys: vec![ssh("id_ed25519", "SHA256:a")],
            },
            // 读不出指纹的照列
            ScannedMachine {
                server: "s2".into(),
                keys: vec![ssh("locked", "")],
            },
        ];
        let left = loose(&scan, &[key("k1", "SHA256:a", true)]);
        let names: Vec<(&str, Vec<&str>)> = (left.iter())
            .map(|m| {
                let keys = m.keys.iter().map(|k| k.name.as_str()).collect();
                (m.server.as_str(), keys)
            })
            .collect();
        assert_eq!(names, vec![("", vec!["work"]), ("s2", vec!["locked"])]);
    }
}
