//! 设置 → 手机（原型 `docs/design/android/design-demos/android-v3.html`「添加主机」的电脑一侧）：已添加的
//! 手机、跳板机、「添加手机…」。
//!
//! 手机的公钥只记在各主机的 `authorized_keys` 里（`phone.list` 读出来按公钥合并），不另存；跳板机记在
//! 设置里（[`PhoneJump`]），是名单里的主机或 SSH 页的主机（[`Jumper`]）。添加的做法见
//! [`fr_core::pair`]：检查各台、生成二维码、手机交上公钥后核对确认码、点「允许」。

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::i18n::tr;
use fr_core::pair::{Phase, Qr, QrHost, Start, TTL};
use fr_core::protocol::{CAP_PAIR, CAP_SSH_PAIR};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::settings::PhoneJump;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

// ---------- 地址 ----------

/// 一台主机的地址（手机连它用的）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Address {
    host: String,
    port: u16,
}

impl Address {
    /// 给人看的：端口是 22 不写。
    fn shown(&self) -> String {
        match self.port {
            22 => self.host.clone(),
            port => format!("{}:{port}", self.bracketed()),
        }
    }

    /// `主机:端口`（跳板机试连、`permitopen` 用）
    fn with_port(&self) -> String {
        format!("{}:{}", self.bracketed(), self.port)
    }

    fn bracketed(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        }
    }

    /// 读用户填的 `地址[:端口]`。
    fn parse(text: &str) -> Option<Address> {
        let target = fr_core::ssh::Target::parse(text.trim());
        if target.host.is_empty() || !fr_core::ssh::Target::well_formed(text.trim()) {
            return None;
        }
        Some(Address {
            host: target.host,
            port: target.port.parse().unwrap_or(22),
        })
    }
}

/// 主机的 ssh 目标换成地址：`ssh -G` 解析（`~/.ssh/config` 里的别名也认），不行就按写的拆。会阻塞。
fn resolve(destination: &str) -> Option<Address> {
    let mut cmd = std::process::Command::new(fr_core::ssh::program());
    cmd.args(["-G", "--", destination]);
    fr_core::ssh::no_window(&mut cmd);
    if let Ok(out) = cmd.output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let field = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
                .map(str::trim)
                .map(str::to_string)
        };
        if let Some(host) = field("hostname") {
            return Some(Address {
                host,
                port: field("port")
                    .and_then(|port| port.parse().ok())
                    .unwrap_or(22),
            });
        }
    }
    let target = fr_core::ssh::Target::parse(destination);
    (!target.host.is_empty()).then(|| Address {
        host: target.host,
        port: target.port.parse().unwrap_or(22),
    })
}

/// 本机的 `ssh-keygen`（和 ssh 在同一个目录）。
fn keygen_program() -> std::path::PathBuf {
    let ssh = fr_core::ssh::program();
    let name = if cfg!(windows) {
        "ssh-keygen.exe"
    } else {
        "ssh-keygen"
    };
    match ssh.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(name),
        _ => std::path::PathBuf::from(name),
    }
}

/// 生成一把一次性的临时密钥（ed25519），返回私钥（OpenSSH 格式）、公钥（一行）。文件马上删掉。
fn temp_key() -> anyhow::Result<(String, String)> {
    let dir = std::env::temp_dir().join(format!(
        "kuai-pair-{}",
        &fr_core::askpass::random_token()[..12]
    ));
    std::fs::create_dir_all(&dir)?;
    let path = dir.join("key");
    let made = (|| {
        let mut cmd = std::process::Command::new(keygen_program());
        cmd.args(["-q", "-t", "ed25519", "-N", "", "-C", "kuai-pair", "-f"])
            .arg(&path);
        fr_core::ssh::no_window(&mut cmd);
        let out = cmd
            .output()
            .map_err(|err| anyhow::anyhow!("{}", tf!("无法运行 ssh-keygen：{err}", err = err)))?;
        if !out.status.success() {
            anyhow::bail!(
                "{}",
                tf!(
                    "ssh-keygen 失败：{why}",
                    why = String::from_utf8_lossy(&out.stderr).trim()
                )
            );
        }
        let private = std::fs::read_to_string(&path)?;
        let public = std::fs::read_to_string(path.with_extension("pub"))?;
        Ok((private, public.trim().to_string()))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    made
}

/// 主机的连接：连着、kuaid 新到认得添加手机。
fn pair_conn(app: &AppState, id: &str) -> Result<Arc<Connection>, String> {
    let conn = app.live_conn(id).ok_or_else(|| tr("未连接").to_string())?;
    match conn.can(CAP_PAIR) {
        true => Ok(conn),
        false => Err(tr("此主机的常驻进程版本过旧，请更新").to_string()),
    }
}

/// Windows 主机上要以管理员身份写 `administrators_authorized_keys`（本机的常驻进程没提权）：弹 UAC
/// 照办，等它办完。在 UAC 里取消了是错误。
async fn run_elevated(
    conn: &Connection,
    elevate: fr_core::protocol::Elevate,
) -> anyhow::Result<()> {
    let token = elevate.token.clone();
    let (tx, rx) = futures::channel::oneshot::channel();
    // UAC 等人点：在自己的线程上
    let spawned = std::thread::Builder::new()
        .name("kuai-uac".into())
        .spawn(move || {
            let _ = tx.send(fr_ui::elevate::run(&elevate.program, &elevate.args));
        });
    let ran = match spawned {
        Ok(_) => rx.await.unwrap_or(Ok(false)),
        Err(err) => Err(err.into()),
    };
    match ran {
        Ok(true) => conn.pair_wait(&token, false).await,
        other => {
            let _ = conn.pair_wait(&token, true).await;
            other?;
            anyhow::bail!("{}", tr("已取消"))
        }
    }
}

/// 在 `conn` 那台登记临时密钥（`pair.start`），要以管理员身份写的弹 UAC。
fn start_pair(
    conn: &Arc<Connection>,
    start: &Start,
) -> BoxFuture<'static, anyhow::Result<fr_core::pair::Ticket>> {
    let conn = conn.clone();
    let call = conn.pair_start(start);
    async move {
        let mut ticket = call.await?;
        if let Some(elevate) = ticket.elevate.take()
            && let Err(err) = run_elevated(&conn, elevate).await
        {
            let _ = conn.pair_cancel(&ticket.id).await;
            return Err(err);
        }
        Ok(ticket)
    }
    .boxed()
}

/// 跳板机：名单里的主机（装着常驻进程，配对那一套它自己做），或者 SSH 页的主机（不装常驻进程，存着
/// 它的那台登录上去改它的 `authorized_keys`，见 [`fr_core::pair::SshJump`]）。
#[derive(Clone)]
struct Jumper {
    conn: Arc<Connection>,
    /// SSH 页的主机的 id；None 是 `conn` 那台自己
    ssh: Option<String>,
}

impl Jumper {
    fn of(app: &AppState, jump: &PhoneJump) -> Result<Jumper, String> {
        let Some(id) = &jump.ssh else {
            let conn = pair_conn(app, &jump.server)?;
            return Ok(Jumper { conn, ssh: None });
        };
        let conn = app
            .ssh_conn(&jump.server)
            .ok_or_else(|| tr("未连接").to_string())?;
        match conn.can(CAP_SSH_PAIR) {
            true => Ok(Jumper {
                conn,
                ssh: Some(id.clone()),
            }),
            false => Err(tr("此主机的常驻进程版本过旧，请更新").to_string()),
        }
    }

    fn check(&self) -> BoxFuture<'static, anyhow::Result<fr_core::pair::Check>> {
        match &self.ssh {
            None => self.conn.pair_check(),
            Some(host) => self.conn.ssh_pair_check(host),
        }
    }

    /// 经它试连 `主机:端口` 的 SSH。
    fn probe(&self, address: &str) -> BoxFuture<'static, anyhow::Result<()>> {
        match &self.ssh {
            None => self.conn.pair_probe(address),
            Some(host) => self.conn.ssh_pair_probe(host, address),
        }
    }

    fn start(&self, start: &Start) -> BoxFuture<'static, anyhow::Result<fr_core::pair::Ticket>> {
        match &self.ssh {
            None => start_pair(&self.conn, start),
            Some(host) => self.conn.ssh_pair_start(host, start),
        }
    }

    fn cancel(&self, id: &str) -> BoxFuture<'static, anyhow::Result<()>> {
        match &self.ssh {
            None => self.conn.pair_cancel(id),
            Some(host) => self.conn.ssh_pair_cancel(host, id),
        }
    }

    fn phones(&self) -> BoxFuture<'static, anyhow::Result<Vec<fr_core::pair::Phone>>> {
        match &self.ssh {
            None => self.conn.phone_list(),
            Some(host) => self.conn.ssh_phone_list(host),
        }
    }

    fn remove_phone(&self, key: &str) -> BoxFuture<'static, anyhow::Result<()>> {
        match &self.ssh {
            None => {
                let conn = self.conn.clone();
                let call = conn.phone_remove(key);
                async move {
                    if let Some(elevate) = call.await?.elevate {
                        run_elevated(&conn, elevate).await?;
                    }
                    Ok(())
                }
                .boxed()
            }
            Some(host) => self.conn.ssh_phone_remove(host, key),
        }
    }
}

/// 跳板机的名字、ssh 目标；名单里、SSH 页里删掉了的是 None。
fn jump_info(app: &AppState, jump: &PhoneJump) -> Option<(String, String)> {
    match &jump.ssh {
        None => (app.settings.server(&jump.server))
            .map(|server| (server.name.clone(), server.destination.clone())),
        Some(id) => {
            let host = app.ssh_host(&jump.server, id)?;
            let destination = app.ssh_destination(&jump.server, &host);
            Some((host.name, destination))
        }
    }
}

fn muted_text(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .whitespace_normal()
        .child(text.into())
}

fn danger_text(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().danger)
        .whitespace_normal()
        .child(text.into())
}

fn card() -> Div {
    v_flex().w_full().rounded_md().border_1().overflow_hidden()
}

// ---------- 设置里的那一页 ----------

/// 已添加的一台手机：各主机上同一把公钥合在一起。
#[derive(Clone, Debug)]
struct PhoneRow {
    name: String,
    key: String,
    /// 登记着它的（名单里主机的 id，SSH 页的主机当跳板机的是 None；名字）
    hosts: Vec<(Option<String>, String)>,
}

pub struct PhonesPage {
    app: Entity<AppState>,
    phones: Vec<PhoneRow>,
    /// 读的时候用的连接：有新连上、重连的再读
    read_from: Vec<(String, Weak<Connection>)>,
    reading: bool,
    removing: HashSet<String>,
    _observe: Subscription,
}

impl PhonesPage {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&app, |this, _, cx| {
            this.refresh(false, cx);
            cx.notify();
        });
        let mut this = Self {
            app,
            phones: Vec::new(),
            read_from: Vec::new(),
            reading: false,
            removing: HashSet::new(),
            _observe: observe,
        };
        this.refresh(true, cx);
        this
    }

    /// 能添加手机的各台（连着、kuaid 认得）。
    fn conns(&self, cx: &App) -> Vec<(String, String, Arc<Connection>)> {
        let app = self.app.read(cx);
        app.settings
            .servers()
            .iter()
            .filter_map(|server| {
                let conn = pair_conn(app, &server.id).ok()?;
                Some((server.id.clone(), server.name.clone(), conn))
            })
            .collect()
    }

    /// 跳板机是 SSH 页的主机：它和名字（名单里的主机已经在 [`Self::conns`] 里）。
    fn ssh_jump(&self, cx: &App) -> Option<(Jumper, String)> {
        let app = self.app.read(cx);
        let jump = app
            .settings
            .phone_jump
            .as_ref()
            .filter(|jump| jump.ssh.is_some())?;
        let (name, _) = jump_info(app, jump)?;
        Some((Jumper::of(app, jump).ok()?, name))
    }

    /// 读各台登记的手机；`force` 以外只在连接变了时读。
    fn refresh(&mut self, force: bool, cx: &mut Context<Self>) {
        let mut reads: Vec<(Option<String>, String, Jumper)> = self
            .conns(cx)
            .into_iter()
            .map(|(id, name, conn)| (Some(id), name, Jumper { conn, ssh: None }))
            .collect();
        reads.extend(self.ssh_jump(cx).map(|(jumper, name)| (None, name, jumper)));
        let marks: Vec<(String, Weak<Connection>)> = reads
            .iter()
            .map(|(id, _, jumper)| {
                let mark = id
                    .clone()
                    .or_else(|| jumper.ssh.clone())
                    .unwrap_or_default();
                (mark, Arc::downgrade(&jumper.conn))
            })
            .collect();
        let same = marks.len() == self.read_from.len()
            && marks
                .iter()
                .zip(&self.read_from)
                .all(|((id, conn), (read, weak))| {
                    id == read && weak.upgrade().is_some() && Weak::ptr_eq(conn, weak)
                });
        if self.reading || (same && !force) {
            return;
        }
        self.reading = true;
        self.read_from = marks;
        let asks: Vec<_> = reads
            .into_iter()
            .map(|(id, name, jumper)| (id, name, jumper.phones()))
            .collect();
        cx.spawn(async move |this, cx| {
            let mut rows: BTreeMap<String, PhoneRow> = BTreeMap::new();
            for (id, name, ask) in asks {
                match ask.await {
                    Ok(phones) => {
                        for phone in phones {
                            let row = rows.entry(phone.key.clone()).or_insert_with(|| PhoneRow {
                                name: phone.name.clone(),
                                key: phone.key.clone(),
                                hosts: Vec::new(),
                            });
                            row.hosts.push((id.clone(), name.clone()));
                        }
                    }
                    Err(err) => log::warn!("读不到 {name} 上的手机：{err:#}"),
                }
            }
            this.update(cx, |this, cx| {
                this.reading = false;
                this.phones = rows.into_values().collect();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add_phone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let add = cx.new(|cx| AddPhone::new(self.app.clone(), page, cx));
        open(add, window, cx);
    }

    fn pick_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.new(|cx| JumpPicker::new(self.app.clone(), window, cx));
        open(picker, window, cx);
    }

    fn confirm_remove(&mut self, phone: PhoneRow, window: &mut Window, cx: &mut Context<Self>) {
        let names: Vec<&str> = phone.hosts.iter().map(|(_, name)| name.as_str()).collect();
        let text = tf!(
            "将从 {hosts} 删除此手机的公钥，它之后无法再连接这些主机。",
            hosts = names.join(tr("、"))
        );
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, phone) = (page.clone(), phone.clone());
            dialog
                .title(tf!("移除 {name}？", name = phone.name))
                .w(px(440.))
                .child(div().text_sm().whitespace_normal().child(text.clone()))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("remove")
                                .with_variant(ButtonVariant::Danger)
                                .label(tr("移除"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let phone = phone.clone();
                                    page.update(cx, |page, cx| page.remove(phone, window, cx))
                                        .ok();
                                }),
                        ),
                )
        });
    }

    fn remove(&mut self, phone: PhoneRow, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let calls: Vec<_> = phone
            .hosts
            .iter()
            .map(|(id, name)| {
                let jumper = match id {
                    Some(id) => pair_conn(app, id).map(|conn| Jumper { conn, ssh: None }),
                    None => match &app.settings.phone_jump {
                        Some(jump) => Jumper::of(app, jump),
                        None => Err(tr("未设置").to_string()),
                    },
                };
                (
                    name.clone(),
                    jumper.map(|jumper| jumper.remove_phone(&phone.key)),
                )
            })
            .collect();
        self.removing.insert(phone.key.clone());
        cx.notify();
        let key = phone.key.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut failed = Vec::new();
            for (name, call) in calls {
                let result = match call {
                    Ok(call) => call.await.map_err(|err| format!("{err:#}")),
                    Err(why) => Err(why),
                };
                if let Err(why) = result {
                    failed.push(format!("{name}：{why}"));
                }
            }
            this.update_in(cx, |this, window, cx| {
                this.removing.remove(&key);
                if !failed.is_empty() {
                    let text = tf!("移除未完成：{why}", why = failed.join("；"));
                    window.push_notification(Notification::error(text).autohide(false), cx);
                }
                this.refresh(true, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn jump_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let jump =
            (app.settings.phone_jump.as_ref()).and_then(|jump| Some((jump, jump_info(app, jump)?)));
        let (title, hint, button) = match jump {
            Some((jump, (name, destination))) => {
                let address = match jump.address.is_empty() {
                    true => destination,
                    false => jump.address.clone(),
                };
                (name, address, tr("更改…"))
            }
            None => (
                tr("未设置").to_string(),
                tr("内网主机仅在手机可直连时可用").to_string(),
                tr("设置…"),
            ),
        };
        h_flex()
            .w_full()
            .gap_3()
            .px_3()
            .py_2()
            .child(Icon::new(IconName::Server).text_color(cx.theme().muted_foreground))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(title))
                    .child(muted_text(hint, cx)),
            )
            .child(
                Button::new("phone-jump")
                    .small()
                    .outline()
                    .label(button)
                    .on_click(cx.listener(|this, _, window, cx| this.pick_jump(window, cx))),
            )
            .into_any_element()
    }
}

/// 打开一个对话框，内容（标题、按钮）由 `view` 自己画；关掉时交给它收尾。
fn open<V: Render + Closing>(view: Entity<V>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, _| {
        let closing = view.clone();
        dialog
            .w(px(560.))
            .overlay_closable(false)
            .on_close(move |_, _, cx| closing.update(cx, |view, cx| view.closing(cx)))
            .child(view.clone())
    });
}

/// 对话框关掉时要收尾的（作废临时密钥）。
trait Closing {
    fn closing(&mut self, cx: &mut Context<Self>)
    where
        Self: Sized;
}

impl Render for PhonesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let phones: Vec<AnyElement> = match self.phones.is_empty() {
            true => vec![
                div()
                    .px_3()
                    .py_3()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(match self.reading {
                        true => tr("正在读取…"),
                        false => tr("暂无手机"),
                    })
                    .into_any_element(),
            ],
            false => self
                .phones
                .clone()
                .into_iter()
                .enumerate()
                .map(|(ix, phone)| {
                    let hosts: Vec<&str> =
                        phone.hosts.iter().map(|(_, name)| name.as_str()).collect();
                    let busy = self.removing.contains(&phone.key);
                    let row = phone.clone();
                    h_flex()
                        .w_full()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .when(ix > 0, |row| row.border_t_1().border_color(border))
                        .child(
                            Icon::new(IconName::Smartphone).text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_sm().child(phone.name.clone()))
                                .child(muted_text(hosts.join(tr("、")), cx)),
                        )
                        .child(
                            Button::new(("phone-remove", ix))
                                .small()
                                .outline()
                                .label(tr("移除…"))
                                .loading(busy)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.confirm_remove(row.clone(), window, cx)
                                })),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        let section = |text: &'static str| {
            div()
                .mt_3()
                .mb_1()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr(text))
        };
        v_flex()
            .w_full()
            .gap_1()
            .child(
                h_flex().w_full().child(div().flex_1()).child(
                    Button::new("phone-add")
                        .primary()
                        .icon(IconName::Plus)
                        .label(tr("添加手机…"))
                        .on_click(cx.listener(|this, _, window, cx| this.add_phone(window, cx))),
                ),
            )
            .child(section("已添加的手机"))
            .child(card().border_color(border).children(phones))
            .child(section("跳板机"))
            .child(card().border_color(border).child(self.jump_row(cx)))
    }
}

// ---------- 设置跳板机 ----------

/// 一台候选的跳板机。
struct JumpChoice {
    /// 是哪一台（`address` 不用）
    jump: PhoneJump,
    name: String,
    destination: String,
    /// 「SSH 主机」「主机」
    kind: String,
    /// 解析出来的地址；还在解析是 None
    address: Option<Address>,
    /// 内网地址：手机在外面连不到，要填端口转发后的地址
    private: bool,
}

struct JumpPicker {
    app: Entity<AppState>,
    choices: Vec<JumpChoice>,
    picked: Option<PhoneJump>,
    /// 手机连接的地址
    input: Entity<InputState>,
    /// 检查结果：None 正在检查；Some(Ok) 能用；Some(Err) 原因
    check: Option<Result<String, String>>,
    /// 输入框一改就重画（提示、「保存」跟着地址变）
    _typing: Subscription,
}

impl Closing for JumpPicker {
    fn closing(&mut self, _: &mut Context<Self>) {}
}

/// 候选的跳板机：SSH 页的主机（各台存着的）在前，名单里的主机在后。
fn jump_choices(app: &AppState) -> Vec<JumpChoice> {
    let servers = app.settings.servers();
    let homes = std::iter::once(LOCAL.to_string()).chain(servers.iter().map(|s| s.id.clone()));
    let mut choices = Vec::new();
    for home in homes {
        let kind = match home == LOCAL {
            true => tr("SSH 主机").to_string(),
            false => tf!("SSH 主机 · {host}", host = app.machine_name(&home)),
        };
        for host in app.ssh_hosts(&home) {
            choices.push(JumpChoice {
                jump: PhoneJump {
                    server: home.clone(),
                    ssh: Some(host.id.clone()),
                    address: String::new(),
                },
                name: host.name.clone(),
                destination: app.ssh_destination(&home, &host),
                kind: kind.clone(),
                address: None,
                private: false,
            });
        }
    }
    choices.extend(servers.iter().map(|server| JumpChoice {
        jump: PhoneJump {
            server: server.id.clone(),
            ..PhoneJump::default()
        },
        name: server.name.clone(),
        destination: server.destination.clone(),
        kind: tr("主机").to_string(),
        address: None,
        private: false,
    }));
    choices
}

/// 跳板机是哪一台（不看地址）。
fn same_jump(a: &PhoneJump, b: &PhoneJump) -> bool {
    a.server == b.server && a.ssh == b.ssh
}

impl JumpPicker {
    fn new(app: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let current = app.read(cx).settings.phone_jump.clone();
        let choices = jump_choices(app.read(cx));
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("公网地址:端口")));
        if let Some(jump) = &current
            && !jump.address.is_empty()
        {
            let address = jump.address.clone();
            input.update(cx, |state, cx| state.set_value(address, window, cx));
        }
        // 各台的地址：在后台解析
        let destinations: Vec<(PhoneJump, String)> = choices
            .iter()
            .map(|choice| (choice.jump.clone(), choice.destination.clone()))
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let resolved = cx
                .background_spawn(async move {
                    destinations
                        .into_iter()
                        .map(|(jump, destination)| {
                            let address = resolve(&destination);
                            let private = address.as_ref().is_some_and(|address| {
                                fr_core::pair::private_host(&address.host, address.port)
                            });
                            (jump, address, private)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (jump, address, private) in resolved {
                    if let Some(choice) =
                        (this.choices.iter_mut()).find(|choice| same_jump(&choice.jump, &jump))
                    {
                        choice.address = address;
                        choice.private = private;
                    }
                }
                // 公网的排前面：一般选它
                this.choices.sort_by_key(|choice| choice.private);
                if let Some(jump) = this.picked.clone() {
                    // 存的是「同主机地址」（空）：填上解析出来的，看得出现在用哪个
                    let fill = this.input.read(cx).value().trim().is_empty();
                    this.pick(jump, fill, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let typing = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let mut this = Self {
            app,
            choices,
            picked: None,
            input,
            check: None,
            _typing: typing,
        };
        if let Some(jump) = current {
            this.picked = Some(jump);
            this.check = Some(Ok(String::new()));
        }
        this
    }

    /// 选一台：填上它的地址（`fill`；内网地址不填，等人填端口转发后的），登录上去检查。
    fn pick(&mut self, jump: PhoneJump, fill: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.picked = Some(jump.clone());
        let choice = (self.choices.iter()).find(|choice| same_jump(&choice.jump, &jump));
        if fill && let Some(choice) = choice {
            let shown = match (&choice.address, choice.private) {
                (Some(address), false) => address.shown(),
                _ => String::new(),
            };
            self.input
                .update(cx, |state, cx| state.set_value(shown, window, cx));
        }
        let jumper = match Jumper::of(self.app.read(cx), &jump) {
            Ok(jumper) => jumper,
            Err(why) => {
                self.check = Some(Err(why));
                cx.notify();
                return;
            }
        };
        self.check = None;
        let ask = jumper.check();
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                if !this
                    .picked
                    .as_ref()
                    .is_some_and(|picked| same_jump(picked, &jump))
                {
                    return;
                }
                this.check = Some(match result {
                    Ok(check) => match check.problem {
                        Some(problem) => Err(problem),
                        None => Ok(check.user),
                    },
                    Err(err) => Err(format!("{err:#}")),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(jump) = self.picked.clone() else {
            return;
        };
        let typed = self.input.read(cx).value().trim().to_string();
        let default = self
            .choices
            .iter()
            .find(|choice| same_jump(&choice.jump, &jump))
            .and_then(|choice| choice.address.as_ref())
            .map(Address::shown);
        let address = match default.as_deref() == Some(typed.as_str()) {
            true => String::new(),
            false => typed,
        };
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.phone_jump = Some(PhoneJump { address, ..jump }))
        });
        window.close_dialog(cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.phone_jump = None)
        });
        window.close_dialog(cx);
    }

    /// 「添加 SSH 主机…」：到 SSH 页的添加表单，加好了再回来选。
    fn add_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        // 在这个窗口里发（App 的 dispatch_action 会再去借正在用的窗口，报 window not found）
        window.defer(cx, |window, cx| {
            window.dispatch_action(Box::new(fr_ui::AddSshHost), cx)
        });
    }
}

impl Render for JumpPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = cx.theme().border;
        let had = self.app.read(cx).settings.phone_jump.is_some();
        let (muted, fg) = (cx.theme().muted_foreground, cx.theme().foreground);
        let mut rows: Vec<AnyElement> = self
            .choices
            .iter()
            .enumerate()
            .map(|(ix, choice)| {
                let on =
                    (self.picked.as_ref()).is_some_and(|picked| same_jump(picked, &choice.jump));
                let jump = choice.jump.clone();
                let tag = match (&choice.address, choice.private) {
                    (None, _) => choice.kind.clone(),
                    (Some(_), true) => format!("{} · {}", choice.kind, tr("内网")),
                    (Some(_), false) => format!("{} · {}", choice.kind, tr("公网")),
                };
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .when(ix > 0, |row| row.border_t_1().border_color(border))
                    .child(
                        Radio::new(("jump-pick", ix))
                            .label(choice.name.clone())
                            .checked(on)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.pick(jump.clone(), true, window, cx)
                            })),
                    )
                    .child(
                        fr_ui::ui::clipped(("jump-dest", ix), choice.destination.clone())
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted),
                    )
                    .child(div().flex_none().text_xs().text_color(muted).child(tag))
                    .into_any_element()
            })
            .collect();
        rows.push(
            h_flex()
                .id("jump-add-host")
                .px_3()
                .py_2()
                .gap_2()
                .when(!self.choices.is_empty(), |row| {
                    row.border_t_1().border_color(border)
                })
                .text_sm()
                .text_color(muted)
                .cursor_pointer()
                .hover(|row| row.text_color(fg))
                .child(Icon::new(IconName::Plus).small())
                .child(tr("添加 SSH 主机…"))
                .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx)))
                .into_any_element(),
        );
        let picked = (self.choices.iter()).find(|choice| {
            (self.picked.as_ref()).is_some_and(|picked| same_jump(picked, &choice.jump))
        });
        let picked_private = picked.is_some_and(|choice| choice.private);
        let typed = self.input.read(cx).value().trim().to_string();
        // 填的是内网 IP：手机在外面连不到（经 VPN 的可以，只提醒）
        let typed_private = Address::parse(&typed).is_some_and(|address| {
            address
                .host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(fr_core::pair::private_ip)
        });
        let typed_ok = typed.is_empty() || Address::parse(&typed).is_some();
        let address_hint = match (typed_ok, typed_private, picked_private && typed.is_empty()) {
            (false, ..) => Some(danger_text(tr("地址须为 主机:端口"), cx)),
            (true, true, _) => Some(danger_text(tr("手机在外网无法连接此地址"), cx)),
            (true, false, true) => Some(muted_text(tr("内网主机：请填写端口转发后的公网地址"), cx)),
            (true, false, false) => None,
        };
        let check = match &self.check {
            None => h_flex()
                .gap_2()
                .child(Spinner::new().small())
                .child(muted_text(tr("正在检查…"), cx)),
            Some(Ok(user)) if user.is_empty() => div(),
            Some(Ok(user)) => h_flex()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().success)
                .child(Icon::new(IconName::Check).small())
                .child(tf!("检查通过 · 账户 {user}", user = user)),
            Some(Err(why)) => danger_text(why.clone(), cx),
        };
        let root = matches!(&self.check, Some(Ok(user)) if user == "root");
        let ok = picked.is_some()
            && typed_ok
            && matches!(self.check, Some(Ok(_)))
            && !(picked_private && typed.is_empty());
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(match had {
                        true => tr("更改跳板机"),
                        false => tr("设置跳板机"),
                    }),
            )
            .child(muted_text(tr("手机在外网时经此主机连接内网主机。"), cx))
            .child(
                div()
                    .id("jump-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .child(card().border_color(border).children(rows)),
            )
            .when(picked.is_some(), |this| {
                this.child(div().mt_2().text_sm().child(tr("手机连接的地址")))
                    .child(Input::new(&self.input))
                    .children(address_hint)
                    .child(check)
                    .when(root, |this| {
                        this.child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .text_color(cx.theme().warning)
                                .child(Icon::new(IconName::TriangleAlert).small())
                                .child(tr("手机公钥仅可转发。建议使用专用账户，不用 root。")),
                        )
                    })
            })
            .child(
                h_flex()
                    .mt_2()
                    .gap_2()
                    .when(had, |row| {
                        row.child(
                            Button::new("jump-clear")
                                .with_variant(ButtonVariant::Danger)
                                .label(tr("移除跳板机"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.clear(window, cx)),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("jump-cancel")
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("jump-save")
                            .primary()
                            .label(tr("保存"))
                            .disabled(!ok)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

// ---------- 添加手机 ----------

/// 一台候选主机检查得怎样。
#[derive(Clone, Debug)]
enum Check {
    Running,
    Ok,
    Bad(String),
}

struct HostPick {
    id: String,
    name: String,
    address: Option<Address>,
    user: String,
    private: bool,
    check: Check,
    on: bool,
}

/// 跳板机（设置里的）检查得怎样。
struct JumpState {
    setting: PhoneJump,
    name: String,
    /// 手机连它用的地址
    address: Option<Address>,
    check: Check,
}

/// 发在 SSH 页的主机（跳板机）上的临时密钥：它不装常驻进程，进度这边记。`Allowed` 是正在写手机的公钥。
struct SshIssued {
    jumper: Jumper,
    name: String,
    id: String,
    /// 手机只许转发到这些地址
    forward: Vec<String>,
    phase: Phase,
}

/// 发出去的一张临时密钥（一台主机或跳板机上的）。
struct Issued {
    server: String,
    name: String,
    conn: Arc<Connection>,
    id: String,
    jump: bool,
    phase: Phase,
}

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Select,
    Making,
    Qr,
    Expired,
    /// 手机交上了公钥：核对确认码
    Confirm {
        name: String,
        key: String,
        code: String,
    },
    /// 允许了，等各台登记
    Finish,
    Done,
}

struct AddPhone {
    app: Entity<AppState>,
    page: WeakEntity<PhonesPage>,
    hosts: Vec<HostPick>,
    jump: Option<JumpState>,
    stage: Stage,
    error: Option<String>,
    issued: Vec<Issued>,
    ssh: Option<SshIssued>,
    qr: Option<(qrcode::QrCode, Vec<String>)>,
    expires: Instant,
    /// 允许了的手机公钥：之后别的主机报上来同一把的直接允许
    allowed: Option<String>,
    phone: String,
    polling: Option<Task<()>>,
}

impl Closing for AddPhone {
    fn closing(&mut self, cx: &mut Context<Self>) {
        self.polling = None;
        // 还没登记好的临时密钥作废
        for issued in &self.issued {
            if !matches!(issued.phase, Phase::Done) {
                let cancel = issued.conn.pair_cancel(&issued.id);
                cx.background_spawn(async move {
                    let _ = cancel.await;
                })
                .detach();
            }
        }
        self.issued.clear();
        // 正在写手机的公钥的不删：两边同时改 authorized_keys，后写的会盖掉先写的（写的时候顺手删）
        if let Some(ssh) = self.ssh.take()
            && matches!(ssh.phase, Phase::Waiting | Phase::Failed { .. })
        {
            let cancel = ssh.jumper.cancel(&ssh.id);
            cx.background_spawn(async move {
                let _ = cancel.await;
            })
            .detach();
        }
        if let Some(page) = self.page.upgrade() {
            page.update(cx, |page, cx| page.refresh(true, cx));
        }
    }
}

impl AddPhone {
    fn new(app: Entity<AppState>, page: WeakEntity<PhonesPage>, cx: &mut Context<Self>) -> Self {
        let state = app.read(cx);
        let settings = &state.settings;
        let hosts: Vec<HostPick> = settings
            .servers()
            .iter()
            .map(|server| HostPick {
                id: server.id.clone(),
                name: server.name.clone(),
                address: None,
                user: String::new(),
                private: false,
                check: Check::Running,
                on: false,
            })
            .collect();
        let jump = settings.phone_jump.as_ref().and_then(|jump| {
            let (name, _) = jump_info(state, jump)?;
            Some(JumpState {
                setting: jump.clone(),
                name,
                address: None,
                check: Check::Running,
            })
        });
        let mut this = Self {
            app,
            page,
            hosts,
            jump,
            stage: Stage::Select,
            error: None,
            issued: Vec::new(),
            ssh: None,
            qr: None,
            expires: Instant::now(),
            allowed: None,
            phone: String::new(),
            polling: None,
        };
        this.check_all(cx);
        this
    }

    /// 逐台检查：连着、能写 authorized_keys；内网的经跳板机试连 SSH 端口。
    fn check_all(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let settings = &app.settings;
        let jobs: Vec<(String, String, Result<Arc<Connection>, String>)> = self
            .hosts
            .iter()
            .map(|host| {
                let destination = settings
                    .server(&host.id)
                    .map(|server| server.destination.clone())
                    .unwrap_or_default();
                (host.id.clone(), destination, pair_conn(app, &host.id))
            })
            .collect();
        let jump = self.jump.as_ref().map(|jump| {
            let destination = jump_info(app, &jump.setting)
                .map(|(_, destination)| destination)
                .unwrap_or_default();
            let jumper = Jumper::of(app, &jump.setting);
            (jump.setting.address.clone(), destination, jumper)
        });
        cx.spawn(async move |this, cx| {
            // 跳板机先查：内网主机要经它试连
            let jump_conn = match jump {
                None => None,
                Some((configured, destination, jumper)) => {
                    let address = match configured.is_empty() {
                        true => {
                            cx.background_spawn(async move { resolve(&destination) })
                                .await
                        }
                        false => Address::parse(&configured),
                    };
                    let check = match &jumper {
                        Err(why) => Check::Bad(why.clone()),
                        Ok(jumper) => match jumper.check().await {
                            Ok(check) => match check.problem {
                                Some(problem) => Check::Bad(problem),
                                None => Check::Ok,
                            },
                            Err(err) => Check::Bad(format!("{err:#}")),
                        },
                    };
                    let ok = matches!(check, Check::Ok);
                    this.update(cx, |this, cx| {
                        if let Some(jump) = &mut this.jump {
                            jump.address = address;
                            jump.check = check;
                        }
                        cx.notify();
                    })
                    .ok();
                    jumper.ok().filter(|_| ok)
                }
            };
            for (id, destination, conn) in jobs {
                let address = cx
                    .background_spawn(async move { resolve(&destination) })
                    .await;
                let private = match &address {
                    Some(address) => {
                        let (host, port) = (address.host.clone(), address.port);
                        cx.background_spawn(async move { fr_core::pair::private_host(&host, port) })
                            .await
                    }
                    None => false,
                };
                let (check, user) = match (&conn, &address) {
                    (Err(why), _) => (Check::Bad(why.clone()), String::new()),
                    (_, None) => (
                        Check::Bad(tr("无法解析主机地址").to_string()),
                        String::new(),
                    ),
                    (Ok(conn), Some(address)) => match conn.pair_check().await {
                        Err(err) => (Check::Bad(format!("{err:#}")), String::new()),
                        Ok(check) => match (check.problem, private, &jump_conn) {
                            (Some(problem), ..) => (Check::Bad(problem), check.user),
                            (None, true, Some(jump)) => {
                                match jump.probe(&address.with_port()).await {
                                    Ok(()) => (Check::Ok, check.user),
                                    Err(err) => (
                                        Check::Bad(tf!(
                                            "跳板机无法连接 {address}：{err}",
                                            address = address.with_port(),
                                            err = format!("{err:#}")
                                        )),
                                        check.user,
                                    ),
                                }
                            }
                            (None, ..) => (Check::Ok, check.user),
                        },
                    },
                };
                this.update(cx, |this, cx| {
                    if let Some(host) = this.hosts.iter_mut().find(|host| host.id == id) {
                        host.on = matches!(check, Check::Ok);
                        host.check = check;
                        host.address = address;
                        host.private = private;
                        host.user = user;
                    }
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn jump_ready(&self) -> Option<(&JumpState, &Address)> {
        match &self.jump {
            Some(
                jump @ JumpState {
                    address: Some(address),
                    check: Check::Ok,
                    ..
                },
            ) => Some((jump, address)),
            _ => None,
        }
    }

    /// 「生成二维码」：在各台（和跳板机）上登记临时密钥，拼出二维码。
    fn generate(&mut self, cx: &mut Context<Self>) {
        let picked: Vec<(String, String, Address, bool)> = self
            .hosts
            .iter()
            .filter(|host| host.on && matches!(host.check, Check::Ok))
            .filter_map(|host| {
                Some((
                    host.id.clone(),
                    host.name.clone(),
                    host.address.clone()?,
                    host.private,
                ))
            })
            .collect();
        if picked.is_empty() {
            return;
        }
        let jump = self
            .jump_ready()
            .map(|(jump, address)| (jump.setting.clone(), jump.name.clone(), address.clone()));
        // 经跳板机的：内网主机，而且设了跳板机
        let forward: Vec<String> = match &jump {
            Some(_) => picked
                .iter()
                .filter(|(.., private)| *private)
                .map(|(_, _, address, _)| address.with_port())
                .collect(),
            None => Vec::new(),
        };
        let jump = jump.filter(|_| !forward.is_empty());
        let app = self.app.read(cx);
        let conns: Result<Vec<_>, String> =
            picked.iter().map(|(id, ..)| pair_conn(app, id)).collect();
        let jump_conn = jump.as_ref().map(|(setting, ..)| Jumper::of(app, setting));
        let (conns, jump_conn) = match (conns, jump_conn.transpose()) {
            (Ok(conns), Ok(jump_conn)) => (conns, jump_conn),
            (Err(why), _) | (_, Err(why)) => {
                self.error = Some(why);
                cx.notify();
                return;
            }
        };
        self.stage = Stage::Making;
        self.error = None;
        cx.notify();
        let batch = fr_core::askpass::random_token()[..12].to_string();
        cx.spawn(async move |this, cx| {
            let made: anyhow::Result<(Vec<Issued>, Option<SshIssued>, Qr)> = async {
                let (private, public) = cx.background_spawn(async move { temp_key() }).await?;
                let mut issued = Vec::new();
                let mut ssh = None;
                let mut qr = Qr {
                    v: fr_core::pair::QR_VERSION,
                    b: batch.clone(),
                    k: fr_core::pair::compact_private_key(&private),
                    j: None,
                    h: Vec::new(),
                };
                // 跳板机同时是选中的主机（名单里的）：同一张临时密钥
                let jump_id = (jump.as_ref())
                    .filter(|(setting, ..)| setting.ssh.is_none())
                    .map(|(setting, ..)| setting.server.clone());
                let result: anyhow::Result<()> = async {
                    for ((id, name, address, _), conn) in picked.iter().zip(&conns) {
                        // 跳板机同时是选中的主机：临时密钥也许转发，手机的公钥照常（能登录）
                        let is_jump = jump_id.as_deref() == Some(id.as_str());
                        let start = Start {
                            batch: batch.clone(),
                            key: public.clone(),
                            forward: if is_jump { forward.clone() } else { Vec::new() },
                            jump_only: false,
                        };
                        let ticket = start_pair(conn, &start)
                            .await
                            .map_err(|err| anyhow::anyhow!("{name}：{err:#}"))?;
                        let host_key = ticket.host_keys.first().cloned().ok_or_else(|| {
                            anyhow::anyhow!("{}", tf!("无法读取 {name} 的主机公钥", name = name))
                        })?;
                        issued.push(Issued {
                            server: id.clone(),
                            name: name.clone(),
                            conn: conn.clone(),
                            id: ticket.id.clone(),
                            jump: false,
                            phase: Phase::Waiting,
                        });
                        let host = QrHost {
                            n: name.clone(),
                            a: address.host.clone(),
                            p: address.port,
                            u: ticket.user.clone(),
                            k: host_key,
                            t: ticket.id.clone(),
                        };
                        if let (true, Some((_, _, jump_address))) = (is_jump, &jump) {
                            // 手机连跳板机用设好的地址（端口转发后的），经它转发时用原地址
                            qr.j = Some(QrHost {
                                a: jump_address.host.clone(),
                                p: jump_address.port,
                                ..host.clone()
                            });
                        }
                        qr.h.push(host);
                    }
                    if let (Some((setting, name, address)), Some(jumper)) = (&jump, &jump_conn)
                        && qr.j.is_none()
                    {
                        let start = Start {
                            batch: batch.clone(),
                            key: public.clone(),
                            forward: forward.clone(),
                            jump_only: true,
                        };
                        let ticket = jumper.start(&start).await.map_err(|err| {
                            anyhow::anyhow!(
                                "{}",
                                tf!(
                                    "跳板机 {name}：{err}",
                                    name = name,
                                    err = format!("{err:#}")
                                )
                            )
                        })?;
                        let host_key = ticket.host_keys.first().cloned().ok_or_else(|| {
                            anyhow::anyhow!("{}", tf!("无法读取 {name} 的主机公钥", name = name))
                        })?;
                        // SSH 页的主机：手机不在它上面交公钥（编号留空），允许时由这边写进去
                        let ticket_id = match setting.ssh {
                            None => {
                                issued.push(Issued {
                                    server: setting.server.clone(),
                                    name: name.clone(),
                                    conn: jumper.conn.clone(),
                                    id: ticket.id.clone(),
                                    jump: true,
                                    phase: Phase::Waiting,
                                });
                                ticket.id.clone()
                            }
                            Some(_) => {
                                ssh = Some(SshIssued {
                                    jumper: jumper.clone(),
                                    name: name.clone(),
                                    id: ticket.id.clone(),
                                    forward: forward.clone(),
                                    phase: Phase::Waiting,
                                });
                                String::new()
                            }
                        };
                        qr.j = Some(QrHost {
                            n: name.clone(),
                            a: address.host.clone(),
                            p: address.port,
                            u: ticket.user.clone(),
                            k: host_key,
                            t: ticket_id,
                        });
                    }
                    Ok(())
                }
                .await;
                if let Err(err) = result {
                    for issued in &issued {
                        let _ = issued.conn.pair_cancel(&issued.id).await;
                    }
                    if let Some(ssh) = &ssh {
                        let _ = ssh.jumper.cancel(&ssh.id).await;
                    }
                    return Err(err);
                }
                Ok((issued, ssh, qr))
            }
            .await;
            this.update(cx, |this, cx| {
                match made {
                    Ok((issued, ssh, qr)) => {
                        let names = qr.h.iter().map(|host| host.n.clone()).collect();
                        match qrcode::QrCode::with_error_correction_level(
                            qr.encode(),
                            qrcode::EcLevel::L,
                        ) {
                            Ok(code) => {
                                this.issued = issued;
                                this.ssh = ssh;
                                this.qr = Some((code, names));
                                this.expires = Instant::now() + Duration::from_secs(TTL - 10);
                                this.stage = Stage::Qr;
                                this.allowed = None;
                                this.poll(cx);
                            }
                            Err(err) => {
                                this.issued = issued;
                                this.ssh = ssh;
                                this.closing(cx);
                                this.stage = Stage::Select;
                                this.error = Some(format!("{err}"));
                            }
                        }
                    }
                    Err(err) => {
                        this.stage = Stage::Select;
                        this.error = Some(format!("{err:#}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 每秒问一次各台配对到哪一步了。
    fn poll(&mut self, cx: &mut Context<Self>) {
        self.polling = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let asks = this
                    .update(cx, |this, _| {
                        let mut seen = HashSet::new();
                        this.issued
                            .iter()
                            .filter(|issued| seen.insert(issued.server.clone()))
                            .map(|issued| (issued.server.clone(), issued.conn.pair_list()))
                            .collect::<Vec<_>>()
                    })
                    .ok();
                let Some(asks) = asks else {
                    return;
                };
                let mut states = Vec::new();
                for (server, ask) in asks {
                    if let Ok(list) = ask.await {
                        states.push((server, list));
                    }
                }
                let go_on = this
                    .update(cx, |this, cx| {
                        let more = this.apply(states, cx);
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !go_on {
                    return;
                }
            }
        }));
    }

    /// 读到的进度：换上、该允许的允许。返回还要不要接着问。
    fn apply(
        &mut self,
        states: Vec<(String, Vec<fr_core::pair::State>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        for (server, list) in states {
            for issued in self
                .issued
                .iter_mut()
                .filter(|issued| issued.server == server)
            {
                if let Some(state) = list.iter().find(|state| state.id == issued.id) {
                    issued.phase = state.phase.clone();
                }
            }
        }
        // 手机交上了公钥
        let mut answers = Vec::new();
        for issued in &self.issued {
            if let Phase::Asked { name, key, code } = &issued.phase {
                match &self.allowed {
                    Some(allowed) => {
                        answers.push((issued.conn.clone(), issued.id.clone(), allowed == key))
                    }
                    None => {
                        if !matches!(self.stage, Stage::Confirm { .. }) {
                            self.phone = name.clone();
                            self.stage = Stage::Confirm {
                                name: name.clone(),
                                key: key.clone(),
                                code: code.clone(),
                            };
                        }
                    }
                }
            }
        }
        for (conn, id, allow) in answers {
            let answer = conn.pair_answer(&id, allow);
            cx.background_spawn(async move {
                let _ = answer.await;
            })
            .detach();
        }
        match &self.stage {
            Stage::Qr if Instant::now() > self.expires => {
                self.closing(cx);
                self.stage = Stage::Expired;
                false
            }
            Stage::Finish => {
                let phases = (self.issued.iter().map(|issued| &issued.phase))
                    .chain(self.ssh.iter().map(|ssh| &ssh.phase));
                let (mut done, mut over) = (true, true);
                for phase in phases {
                    done &= matches!(phase, Phase::Done);
                    over &= !matches!(phase, Phase::Waiting | Phase::Asked { .. } | Phase::Allowed);
                }
                if done {
                    self.stage = Stage::Done;
                    if let Some(page) = self.page.upgrade() {
                        page.update(cx, |page, cx| page.refresh(true, cx));
                    }
                }
                !over
            }
            _ => true,
        }
    }

    fn answer(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Stage::Confirm { key, .. } = self.stage.clone() else {
            return;
        };
        if !allow {
            for issued in &self.issued {
                if matches!(issued.phase, Phase::Asked { .. }) {
                    let answer = issued.conn.pair_answer(&issued.id, false);
                    cx.background_spawn(async move {
                        let _ = answer.await;
                    })
                    .detach();
                }
            }
            window.close_dialog(cx);
            self.closing(cx);
            return;
        }
        self.stage = Stage::Finish;
        cx.notify();
        let Some(ssh) = self.ssh.as_mut().filter(|ssh| ssh.phase == Phase::Waiting) else {
            self.allow(key, cx);
            return;
        };
        // 跳板机是 SSH 页的主机：先写进手机的公钥再允许各台（手机随后经它试连）。没写成的经它连不上，
        // 直连的照常
        ssh.phase = Phase::Allowed;
        let host = ssh.jumper.ssh.clone().unwrap_or_default();
        let write =
            (ssh.jumper.conn).ssh_pair_allow(&host, &ssh.id, (&key, &self.phone), &ssh.forward);
        cx.spawn(async move |this, cx| {
            let written = write.await;
            this.update(cx, |this, cx| {
                if let Some(ssh) = &mut this.ssh {
                    ssh.phase = match written {
                        Ok(()) => Phase::Done,
                        Err(err) => Phase::Failed {
                            reason: format!("{err:#}"),
                        },
                    };
                }
                this.allow(key, cx);
            })
            .ok();
        })
        .detach();
    }

    /// 允许各台：已经交上来的马上，后到的在 `apply` 里。
    fn allow(&mut self, key: String, cx: &mut Context<Self>) {
        self.allowed = Some(key);
        self.apply(Vec::new(), cx);
        cx.notify();
    }

    fn select_row(&self, ix: usize, host: &HostPick, cx: &mut Context<Self>) -> AnyElement {
        let border = cx.theme().border;
        let ok = matches!(host.check, Check::Ok);
        let route = match (host.private, self.jump_ready().is_some()) {
            (false, _) => tr("直连"),
            (true, true) => tr("直连或经跳板机"),
            (true, false) => tr("仅直连"),
        };
        let account = match &host.address {
            Some(address) if !host.user.is_empty() => format!("{}@{}", host.user, address.shown()),
            Some(address) => address.shown(),
            None => String::new(),
        };
        let toggle = cx.listener(move |this, checked: &bool, _, cx| {
            if let Some(host) = this.hosts.get_mut(ix) {
                host.on = *checked;
            }
            cx.notify();
        });
        v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .when(ix > 0, |row| row.border_t_1().border_color(border))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Checkbox::new(("phone-host", ix))
                            .checked(host.on && ok)
                            .disabled(!ok)
                            .on_click(toggle),
                    )
                    .child(div().text_sm().child(host.name.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(account),
                    )
                    .child(div().flex_1())
                    .when(ok, |row| {
                        row.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(route),
                        )
                    }),
            )
            .child(match &host.check {
                Check::Running => h_flex()
                    .pl_6()
                    .gap_2()
                    .child(Spinner::new().small())
                    .child(muted_text(tr("正在检查…"), cx)),
                Check::Bad(why) => danger_text(why.clone(), cx).pl_6(),
                Check::Ok => div(),
            })
            .into_any_element()
    }

    fn render_select(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let border = cx.theme().border;
        let jump = match &self.jump {
            None => muted_text(tr("未设置 · 内网主机仅在手机可直连时可用"), cx).into_any_element(),
            Some(jump) => {
                let line = format!(
                    "{}{}",
                    jump.name,
                    (jump.address.as_ref())
                        .map(|address| format!(" · {}", address.shown()))
                        .unwrap_or_default()
                );
                v_flex()
                    .child(div().text_sm().child(line))
                    .child(match &jump.check {
                        Check::Running => muted_text(tr("正在检查…"), cx),
                        Check::Bad(why) => danger_text(why.clone(), cx),
                        Check::Ok => div(),
                    })
                    .into_any_element()
            }
        };
        let rows: Vec<AnyElement> = (0..self.hosts.len())
            .map(|ix| {
                let host = &self.hosts[ix];
                let pick = HostPick {
                    id: host.id.clone(),
                    name: host.name.clone(),
                    address: host.address.clone(),
                    user: host.user.clone(),
                    private: host.private,
                    check: host.check.clone(),
                    on: host.on,
                };
                self.select_row(ix, &pick, cx)
            })
            .collect();
        vec![
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("跳板机"))
                .into_any_element(),
            card()
                .border_color(border)
                .px_3()
                .py_2()
                .child(jump)
                .into_any_element(),
            h_flex()
                .mt_2()
                .child(
                    div()
                        .flex_1()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("手机可访问的主机")),
                )
                .child(muted_text(tr("线路按地址自动选择"), cx))
                .into_any_element(),
            div()
                .id("phone-hosts")
                .max_h(px(300.))
                .overflow_y_scroll()
                .child(card().border_color(border).children(rows))
                .into_any_element(),
            h_flex()
                .mt_1()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().warning)
                .child(Icon::new(IconName::TriangleAlert).small())
                .child(tr(
                    "二维码含临时密钥，10 分钟内有效。请勿截图、分享或投屏。",
                ))
                .into_any_element(),
        ]
    }

    fn render_qr(&self, expired: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((code, names)) = &self.qr else {
            return Vec::new();
        };
        let left = self
            .expires
            .saturating_duration_since(Instant::now())
            .as_secs();
        let countdown = tf!(
            "{time} 后失效",
            time = format!("{}:{:02}", left / 60, left % 60)
        );
        let info = v_flex()
            .gap_2()
            .flex_1()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("用 Kuai 安卓版扫描")),
            )
            .child(muted_text(names.join(tr("、")), cx))
            .child(match expired {
                true => danger_text(tr("已过 10 分钟，临时密钥已删除。"), cx),
                false => v_flex()
                    .gap_2()
                    .child(div().text_sm().child(countdown))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Spinner::new().small())
                            .child(muted_text(tr("正在等待手机…"), cx)),
                    ),
            });
        vec![
            h_flex()
                .gap_5()
                .items_start()
                .child(qr_view(code, expired))
                .child(info)
                .into_any_element(),
        ]
    }

    fn render_confirm(&self, name: &str, code: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let digits = code.chars().map(|digit| {
            div()
                .w(px(44.))
                .h(px(54.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .bg(cx.theme().secondary)
                .text_size(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(digit.to_string())
        });
        let hosts: Vec<&str> = self
            .issued
            .iter()
            .filter(|issued| !issued.jump)
            .map(|issued| issued.name.as_str())
            .collect();
        vec![
            div()
                .text_sm()
                .child(tf!(
                    "{name} 请求访问：{hosts}",
                    name = name,
                    hosts = hosts.join(tr("、"))
                ))
                .into_any_element(),
            v_flex()
                .items_center()
                .gap_2()
                .py_3()
                .child(muted_text(tr("确认码"), cx))
                .child(h_flex().gap_2().children(digits))
                .child(muted_text(tr("手机上应显示相同的确认码。"), cx))
                .into_any_element(),
        ]
    }

    fn render_finish(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let steps = (self.issued.iter())
            .map(|issued| (issued.jump, &issued.name, &issued.phase))
            .chain(self.ssh.iter().map(|ssh| (true, &ssh.name, &ssh.phase)));
        steps
            .map(|(jump, name, phase)| {
                let what = match jump {
                    true => tf!("在跳板机 {name} 上允许转发", name = name),
                    false => tf!("在 {name} 上登记公钥", name = name),
                };
                let (icon, why): (AnyElement, Option<String>) = match phase {
                    Phase::Done => (
                        Icon::new(IconName::Check)
                            .small()
                            .text_color(cx.theme().success)
                            .into_any_element(),
                        None,
                    ),
                    Phase::Failed { reason } => (
                        Icon::new(IconName::X)
                            .small()
                            .text_color(cx.theme().danger)
                            .into_any_element(),
                        Some(reason.clone()),
                    ),
                    Phase::Denied | Phase::Expired => (
                        Icon::new(IconName::X)
                            .small()
                            .text_color(cx.theme().danger)
                            .into_any_element(),
                        Some(tr("手机未完成，或已过期").to_string()),
                    ),
                    _ => (Spinner::new().small().into_any_element(), None),
                };
                v_flex()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(icon)
                            .child(div().text_sm().child(what)),
                    )
                    .children(why.map(|why| danger_text(why, cx).pl_6()))
                    .into_any_element()
            })
            .collect()
    }
}

/// 画二维码：黑块、四格白边。过期的淡下去。
fn qr_view(code: &qrcode::QrCode, dim: bool) -> AnyElement {
    let width = code.width();
    let dark: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    // 内容多（临时密钥、各台的主机密钥），码很密：画大些，手机隔远一点也认得出
    let side = 300.;
    div()
        .size(px(side))
        .flex_none()
        .bg(gpui_kit::white())
        .when(dim, |el| el.opacity(0.25))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    // 每格取整到屏幕像素：格子大小不一，相机容易认错
                    let quiet = 4;
                    let total = (width + quiet * 2) as f32;
                    let scale = window.scale_factor();
                    let cell_dev = (f32::from(bounds.size.width) * scale / total)
                        .floor()
                        .max(1.);
                    let cell = px(cell_dev / scale);
                    let pad =
                        ((f32::from(bounds.size.width) * scale - cell_dev * total) / 2.).floor();
                    let left = px(((f32::from(bounds.origin.x) * scale).round() + pad) / scale);
                    let top = px(((f32::from(bounds.origin.y) * scale).round() + pad) / scale);
                    let black = gpui_kit::black();
                    for (index, on) in dark.iter().enumerate() {
                        if !*on {
                            continue;
                        }
                        let (x, y) = (
                            (index % width + quiet) as f32,
                            (index / width + quiet) as f32,
                        );
                        let origin = point(left + cell * x, top + cell * y);
                        window.paint_quad(fill(Bounds::new(origin, size(cell, cell)), black));
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

impl Render for AddPhone {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.stage.clone();
        let title = match &stage {
            Stage::Confirm { name, .. } => tf!("允许 {name} 访问？", name = name),
            Stage::Finish => tf!("正在添加 {name}…", name = self.phone),
            Stage::Done => tf!("已添加 {name}", name = self.phone),
            _ => tr("添加手机").to_string(),
        };
        let body: Vec<AnyElement> = match &stage {
            Stage::Select | Stage::Making => self.render_select(cx),
            Stage::Qr => self.render_qr(false, cx),
            Stage::Expired => self.render_qr(true, cx),
            Stage::Confirm { name, code, .. } => self.render_confirm(name, code, cx),
            Stage::Finish => self.render_finish(cx),
            Stage::Done => {
                let mut rows = self.render_finish(cx);
                rows.push(muted_text(tr("试连结果显示在手机上。"), cx).into_any_element());
                rows
            }
        };
        let any = self
            .hosts
            .iter()
            .any(|host| host.on && matches!(host.check, Check::Ok));
        // 自己的按钮关对话框不触发 `on_close`：先收尾（作废临时密钥）
        let close = |label: SharedString, cx: &mut Context<Self>| {
            Button::new("add-close")
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.closing(cx);
                    window.close_dialog(cx);
                }))
        };
        let footer = match &stage {
            Stage::Select | Stage::Making => {
                h_flex().gap_2().child(close(tr("取消").into(), cx)).child(
                    Button::new("add-qr")
                        .primary()
                        .label(tr("生成二维码"))
                        .loading(stage == Stage::Making)
                        .disabled(!any || stage == Stage::Making)
                        .on_click(cx.listener(|this, _, _, cx| this.generate(cx))),
                )
            }
            Stage::Qr => h_flex().gap_2().child(close(tr("作废").into(), cx)),
            Stage::Expired => h_flex().gap_2().child(close(tr("关闭").into(), cx)).child(
                Button::new("add-again")
                    .primary()
                    .label(tr("重新生成"))
                    .on_click(cx.listener(|this, _, _, cx| this.generate(cx))),
            ),
            Stage::Confirm { .. } => h_flex()
                .gap_2()
                .child(
                    Button::new("add-deny").label(tr("拒绝")).on_click(
                        cx.listener(|this, _, window, cx| this.answer(false, window, cx)),
                    ),
                )
                .child(
                    Button::new("add-allow")
                        .primary()
                        .label(tr("允许"))
                        .on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx))),
                ),
            Stage::Finish => h_flex().gap_2().child(close(tr("关闭").into(), cx)),
            Stage::Done => h_flex().gap_2().child(
                Button::new("add-done")
                    .primary()
                    .label(tr("完成"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.closing(cx);
                        window.close_dialog(cx);
                    })),
            ),
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .children(body)
            .children(self.error.clone().map(|why| danger_text(why, cx)))
            .child(h_flex().mt_3().child(div().flex_1()).child(footer))
            .into_any_element()
    }
}
