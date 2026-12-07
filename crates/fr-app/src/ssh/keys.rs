//! 密钥页（左栏「密钥」）：窗口的那台主机 `~/.ssh` 里的私钥。
//!
//! 打开这一页时向那台主机的 kuaid 读一遍（`ssh.key.list`），「生成…」「导入…」之后它回新的一份。
//! 「安装到主机」把公钥加进所选主机的 `authorized_keys`，登录照那台主机现在的设置，要密码照常问。
//! 主机表单的「私钥文件」能直接选这里的（表单自己读一遍，见 `host_form`）。

use std::path::Path;

use fr_core::protocol::method as m;
use fr_core::protocol::{SshKey, SshKeyAsk};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;

use super::table::{self, Col};
use super::*;

const NAME: Col = Col::Share(1., 140.);
const KIND: Col = Col::Fixed(84.);
const PRINT: Col = Col::Share(1.4, 0.);
const USED: Col = Col::Fixed(84.);
const ACTIONS: Col = Col::Fixed(176.);

/// 密钥页的状态。
#[derive(Default)]
pub(super) struct Keys {
    /// 读到的；还没读到是 None
    list: Option<Vec<SshKey>>,
    /// 没读到的原因
    error: Option<SharedString>,
    draft: Option<Draft>,
    /// 正在生成、导入
    saving: bool,
    /// 正在安装公钥的密钥
    installing: Vec<String>,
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

/// 私钥文件 `file` 写的是不是 `~/.ssh` 里的一把：是的话它的名字。`home_dir` 是那台电脑的主目录。
fn key_name(file: &str, home_dir: &str) -> Option<String> {
    let norm = |text: &str| {
        let text = text.trim().replace('\\', "/");
        text.trim_start_matches('/').to_string()
    };
    let file = norm(file);
    let dir = format!("{}/.ssh/", norm(home_dir));
    let rest = match file.strip_prefix("~/.ssh/") {
        Some(rest) => rest,
        None => {
            let head = file.get(..dir.len())?;
            head.eq_ignore_ascii_case(&dir)
                .then(|| &file[dir.len()..])?
        }
    };
    (!rest.is_empty() && !rest.contains('/')).then(|| rest.to_string())
}

/// 主机登录时用不用得上这把密钥：指定了它；没指定的用默认名字的那几把。密码登录的不算。
fn uses_key(server: &Host, key: &SshKey, home_dir: &str) -> bool {
    match (&server.identity_file, server.password_auth) {
        (_, true) => false,
        (Some(file), false) => key_name(file, home_dir).as_deref() == Some(key.name.as_str()),
        (None, false) => key.default,
    }
}

/// 读要导入的私钥和它旁边的 `.pub`。
fn read_key_file(path: &Path) -> Result<(SshKeyAsk, Vec<u8>), String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    if name.ends_with(".pub") {
        return Err(tr("请选择无 .pub 后缀的私钥文件").into());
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

impl SshPage {
    pub(super) fn show_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scene = Scene::Keys;
        self.focus.focus(window, cx);
        self.ask_keys(
            m::SSH_KEY_LIST,
            SshKeyAsk::default(),
            Vec::new(),
            window,
            cx,
        );
        cx.notify();
    }

    /// 向窗口的那台主机要一份密钥列表；`method` 不是 `ssh.key.list` 的先生成、导入。
    fn ask_keys(
        &mut self,
        method: &'static str,
        ask: SshKeyAsk,
        payload: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.keys.turn += 1;
        let (turn, home) = (self.keys.turn, self.home.clone());
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let listed = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let listed = conn.ssh_key(method, ask, payload).await;
                listed.map_err(|err| err.to_string())
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                if this.home == home {
                    this.keys_listed(turn, method, listed, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn keys_listed(
        &mut self,
        turn: u64,
        method: &'static str,
        listed: Result<Vec<SshKey>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let changing = method != m::SSH_KEY_LIST;
        self.keys.saving &= !changing;
        match listed {
            Ok(list) => {
                if turn == self.keys.turn {
                    self.keys.list = Some(list);
                    self.keys.error = None;
                }
                if method == m::SSH_KEY_CREATE {
                    self.close_key_draft(window, cx);
                }
            }
            // 生成、导入没成：说一声，表格照旧
            Err(err) if changing => {
                window.push_notification(Notification::error(err).autohide(false), cx);
            }
            Err(err) => {
                if turn == self.keys.turn && self.keys.list.is_none() {
                    self.keys.error = Some(err.into());
                }
            }
        }
        cx.notify();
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
        let (passphrase, passphrase_watch) = field(tr("口令，留空不设"), true);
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
        self.ask_keys(m::SSH_KEY_CREATE, ask, Vec::new(), window, cx);
        cx.notify();
    }

    /// 「导入…」：选这台电脑上的一个私钥文件，存进窗口的那台主机的 `~/.ssh`。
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
                    this.ask_keys(m::SSH_KEY_IMPORT, ask, private, window, cx);
                    cx.notify();
                }
                Err(text) => {
                    window.push_notification(Notification::error(text).autohide(false), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// 把密钥 `key` 的公钥装到主机 `host` 上。
    fn install_key(
        &mut self,
        key: &str,
        (host, host_name): (&str, &SharedString),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (home, key, host_name) = (self.home.clone(), key.to_string(), host_name.clone());
        let ask = SshKeyAsk {
            name: key.clone(),
            host: host.to_string(),
            secrets: self.app.read(cx).ssh_secrets(&home, host),
            ..Default::default()
        };
        self.keys.installing.push(key.clone());
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let installed = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let installed = conn.ssh_key(m::SSH_KEY_INSTALL, ask, Vec::new()).await;
                installed.map_err(|err| err.to_string())
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                let at = this.keys.installing.iter().position(|name| *name == key);
                if let (Some(at), true) = (at, this.home == home) {
                    this.keys.installing.remove(at);
                }
                // 结果不在界面上，成了也说一声
                let note = match installed {
                    Ok(_) => Notification::success(tf!(
                        "公钥 {key} 已安装到 {host}",
                        key = key,
                        host = host_name
                    )),
                    Err(err) => Notification::error(tf!(
                        "无法将公钥安装到 {host}：{err}",
                        host = host_name,
                        err = err
                    ))
                    .autohide(false),
                };
                window.push_notification(note, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 「安装到主机」点开的菜单：窗口的那台主机上保存的主机。
    fn install_menu(
        &self,
        key: &SshKey,
        hosts: &[(String, SharedString)],
        cx: &mut Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let (this, key, hosts) = (cx.entity().downgrade(), key.name.clone(), hosts.to_vec());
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

    fn render_key_row(
        &self,
        index: usize,
        key: &SshKey,
        used: usize,
        hosts: &[(String, SharedString)],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let name = table::name_cell(
            ("key-name", index),
            IconName::KeyRound,
            muted,
            key.name.clone(),
        )
        .children(key.default.then(|| table::tag(tr("默认"), cx)));
        let plain = |text: SharedString| div().text_color(muted).child(text);
        let print = match key.fingerprint.is_empty() {
            true => plain("—".into()).into_any_element(),
            false => {
                table::mono(("key-print", index), key.fingerprint.clone(), cx).into_any_element()
            }
        };
        let used = tf!("{n} 台主机", n = used.to_string());
        // 没有公钥的（设了口令、又没有 .pub）：复制不了，也装不了
        let (bare, installing) = (
            key.public.is_empty(),
            self.keys.installing.contains(&key.name),
        );
        let public = key.public.clone();
        let copy = Button::new(("key-copy", index))
            .ghost()
            .small()
            .icon(ui::icon(IconName::Copy))
            .disabled(bare)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(public.clone()));
            });
        let install = Button::new(("key-install", index))
            .small()
            .label(tr("安装到主机"))
            .dropdown_caret(true)
            .loading(installing)
            .disabled(bare || installing)
            .dropdown_menu_with_anchor(Anchor::TopRight, self.install_menu(key, hosts, cx));
        let copy_tip = match bare {
            true => tr("缺少公钥文件"),
            false => tr("复制公钥"),
        };
        let tools = h_flex()
            .justify_end()
            .gap(px(4.))
            .child(
                div()
                    .id(("key-copy-tip", index))
                    .flex_none()
                    .tooltip(move |window, cx| ui::tip(copy_tip, window, cx))
                    .child(copy),
            )
            .child(install);
        table::row(("key-row", index), cx)
            .child(NAME.cell().child(name))
            .child(KIND.cell().child(plain(key.kind.clone().into())))
            .child(PRINT.cell().child(print))
            .child(USED.cell().child(plain(used.into())))
            .child(ACTIONS.cell().child(tools))
            .into_any_element()
    }

    pub(super) fn render_keys(&self, cx: &mut Context<Self>) -> AnyElement {
        let (bg, muted) = (cx.theme().background, cx.theme().muted_foreground);
        let keys = &self.keys;
        let count = keys.list.as_ref().map(|list| list.len().to_string());
        let place =
            (!self.is_local()).then(|| tf!("{home} 的 ~/.ssh", home = self.home_name(cx)).into());
        let title = trc("列表", "密钥");
        let head = table::head(title, count.unwrap_or_default().into(), place, cx)
            .child(
                Button::new("key-import")
                    .label(tr("导入…"))
                    .disabled(keys.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.import_key(window, cx))),
            )
            .child(
                Button::new("key-new")
                    .primary()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("生成…"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_key_draft(window, cx))),
            );
        let draft = (keys.draft.as_ref()).map(|draft| self.render_key_draft(draft, cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .children(draft);
        let centered = || {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(10.))
        };
        let list = match (&keys.list, &keys.error) {
            (Some(list), _) => list,
            (None, Some(error)) => {
                let retry = Button::new("key-retry")
                    .small()
                    .label(tr("重试"))
                    .on_click(cx.listener(|this, _, window, cx| this.show_keys(window, cx)));
                let text = div()
                    .max_w(px(420.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(error.clone());
                return page
                    .child(centered().child(text).child(retry))
                    .into_any_element();
            }
            (None, None) => {
                return page
                    .child(centered().child(Spinner::new().color(muted)))
                    .into_any_element();
            }
        };
        if list.is_empty() {
            return page
                .child(table::empty(tr("暂无密钥"), cx))
                .into_any_element();
        }
        let hosts = self.app.read(cx).ssh_hosts(&self.home);
        let home_dir = (self.app.read(cx).ssh_conn(&self.home))
            .map(|conn| conn.hello.home.clone())
            .unwrap_or_default();
        let users = |key: &SshKey| {
            (hosts.iter())
                .filter(|server| uses_key(server, key, &home_dir))
                .count()
        };
        let choices: Vec<(String, SharedString)> = hosts
            .iter()
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let rows = (list.iter().enumerate())
            .map(|(index, key)| self.render_key_row(index, key, users(key), &choices, cx))
            .collect();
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
    use super::{Host, SshKey, key_name, uses_key};

    #[test]
    fn 私钥文件写的是哪一把() {
        let name = |file, home| key_name(file, home);
        assert_eq!(name("~/.ssh/id_ed25519", "").as_deref(), Some("id_ed25519"));
        assert_eq!(
            name("/home/me/.ssh/work", "/home/me").as_deref(),
            Some("work")
        );
        assert_eq!(
            name(r"C:\Users\Me\.ssh\work", "/c:/Users/Me").as_deref(),
            Some("work")
        );
        // 别处的、子目录里的不算
        assert_eq!(name("/home/me/keys/work", "/home/me"), None);
        assert_eq!(name("~/.ssh/sub/work", "/home/me"), None);
        assert_eq!(name("/home/you/.ssh/work", "/home/me"), None);
    }

    #[test]
    fn 主机用不用得上这把密钥() {
        let key = |name: &str, default| SshKey {
            name: name.into(),
            default,
            ..Default::default()
        };
        let host = |file: Option<&str>, password_auth| Host {
            identity_file: file.map(str::to_string),
            password_auth,
            ..Default::default()
        };
        let (plain, named) = (host(None, false), host(Some("~/.ssh/work"), false));
        // 没指定的用默认的那几把
        assert!(uses_key(&plain, &key("id_ed25519", true), ""));
        assert!(!uses_key(&plain, &key("work", false), ""));
        // 指定了的只用那一把
        assert!(uses_key(&named, &key("work", false), ""));
        assert!(!uses_key(&named, &key("id_ed25519", true), ""));
        // 密码登录的都不算
        assert!(!uses_key(&host(None, true), &key("id_ed25519", true), ""));
        assert!(!uses_key(
            &host(Some("~/.ssh/work"), true),
            &key("work", false),
            ""
        ));
    }
}
