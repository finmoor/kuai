//! 设置 → 手机（原型 `docs/design/android/design-demos/android-v4.html` 的电脑一侧）：已添加的手机、手机
//! 连接本机的地址、跳板机、「添加手机…」。
//!
//! 手机只登录本机，名单里的其他主机经本机的常驻进程连接。手机的公钥只记在 `authorized_keys` 里
//! （`phone.list` 读出来按公钥合并），不另存；各台都读，认出逐台添加时留下的旧登记。手机连本机的地址
//! （空的是自动选择）、跳板机记在设置里（[`PhoneJump`]，名单里的主机或远程页的主机，见 [`Jumper`]）。
//! 添加的做法见 [`fr_core::pair`]：检查本机、生成二维码、手机交上公钥后核对确认码、点「允许」。

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::pair::{
    Address, Phase, Qr, QrHost, Start, TTL, host_key, local_addresses, reachable, resolve,
};
use fr_core::protocol::{CAP_PAIR, CAP_SSH_PAIR};
use fr_core::store::Op;
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::machines::LOCAL;
use fr_ui::prefs;
use fr_ui::settings::PhoneJump;
use fr_ui::ui;
use fr_ui::ui::Faces as _;
use fr_ui::ui::text_px;
use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::radio::Radio;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

// ---------- 地址 ----------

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
/// 手机能连的一台（[`homes`]）。
#[derive(Clone)]
struct Home {
    id: String,
    /// 界面上的名字：本机叫「本机」
    label: String,
    /// 手机上的名字
    name: String,
    /// 名单里配的 ssh 目标；本机没配的是空的，地址自己找（[`local_addresses`]）
    destination: Option<String>,
}

/// 名单里手机连得上的：手机只会用 SSH 连。
fn by_ssh(app: &AppState) -> impl Iterator<Item = &fr_ui::settings::Server> {
    (app.settings.servers().iter()).filter(|server| server.reach.is_none())
}

/// 本机（手机登录的那台）。名单里认出就是本机的那条用它的地址。
fn local_home(app: &AppState) -> Home {
    let mine = by_ssh(app).find(|server| app.is_this_machine(&server.id));
    Home {
        id: LOCAL.to_string(),
        label: tr("本机").to_string(),
        name: local_name(app),
        destination: mine.map(|server| server.destination.clone()),
    }
}

/// 本机叫什么：手机、网页、通知里的（常驻进程说的；还没连上是计算机名）。
fn local_name(app: &AppState) -> String {
    (app.machine(LOCAL).map(|loaded| loaded.store.called.clone()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(fr_core::pair::computer_name)
}

/// 可能登记着手机的各台：本机在前，名单里的主机在后（认出就是本机的那条并进本机，不重复列）。
fn homes(app: &AppState) -> Vec<Home> {
    std::iter::once(local_home(app))
        .chain(
            by_ssh(app)
                .filter(|server| !app.is_this_machine(&server.id))
                .map(|server| Home {
                    id: server.id.clone(),
                    label: server.name.clone(),
                    name: server.name.clone(),
                    destination: Some(server.destination.clone()),
                }),
        )
        .collect()
}

/// 本机用哪个地址（[`local_addresses`]）：设了跳板机的，经它同时试连各个，用先连上的（不在家时只有
/// 隧道的地址连得上；连不上的要等到超时，不等它们）；没设跳板机的用第一个（出网那块网卡的）。
/// 第二项是经跳板机试连的结果（试过才有），都没连上的用第一个、报试过哪些。
/// `probe` 是经跳板机试连 `主机:端口`（[`Jumper::probe`]）。
async fn pick_local(
    candidates: Vec<Address>,
    probe: Option<impl Fn(&str) -> BoxFuture<'static, anyhow::Result<()>>>,
) -> (Option<Address>, Option<Result<(), String>>) {
    let Some(probe) = probe.filter(|_| !candidates.is_empty()) else {
        return (candidates.into_iter().next(), None);
    };
    let probes = candidates.iter().enumerate().map(|(ix, address)| {
        let probe = probe(&address.with_port());
        async move { probe.await.map(|()| ix) }.boxed()
    });
    match futures::future::select_ok(probes).await {
        Ok((ix, _)) => (candidates.into_iter().nth(ix), Some(Ok(()))),
        Err(_) => {
            let tried: Vec<String> = candidates.iter().map(Address::with_port).collect();
            let why = tf!(
                "跳板机无法连接本机（{addresses}）",
                addresses = tried.join("、")
            );
            (candidates.into_iter().next(), Some(Err(why)))
        }
    }
}

/// 经跳板机试连设好的 `address`，连不上的给原因。同时试本机别的地址（`others`，好的在前）：有连得上的写在
/// 原因里，照着改就行。
async fn probe_set(
    address: &Address,
    others: Vec<Address>,
    probe: impl Fn(&str) -> BoxFuture<'static, anyhow::Result<()>>,
) -> Result<(), String> {
    use futures::future::{Either, select};
    let main = probe(&address.with_port());
    let others = pick_local(others, Some(&probe)).boxed_local();
    // 连不上的各自要等到超时，不能一个接一个
    let (err, other) = match select(main, others).await {
        Either::Left((Ok(()), _)) => return Ok(()),
        Either::Left((Err(err), others)) => (err, others.await),
        Either::Right((other, main)) => match main.await {
            Ok(()) => return Ok(()),
            Err(err) => (err, other),
        },
    };
    Err(match other {
        (Some(other), Some(Ok(()))) => tf!(
            "跳板机无法连接 {address}，可连接 {other}",
            address = address.with_port(),
            other = other.with_port()
        ),
        _ => format!("{err:#}"),
    })
}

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

/// 跳板机：名单里的主机（装着常驻进程，配对那一套它自己做），或者远程页的主机（不装常驻进程，存着
/// 它的那台登录上去改它的 `authorized_keys`，见 [`fr_core::pair::SshJump`]）。
#[derive(Clone)]
struct Jumper {
    conn: Arc<Connection>,
    /// 远程页的主机的 id；None 是 `conn` 那台自己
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

    /// 经它试连本机的 `address`（`主机:端口`）。`own` 是本机的主机密钥：连到的是另一台电脑（跳板机那边也有
    /// 用这个内网地址的）不算连上。
    fn probe(&self, address: &str, own: Option<String>) -> BoxFuture<'static, anyhow::Result<()>> {
        let (call, full) = match &self.ssh {
            None => (self.conn.pair_probe(address), false),
            // 原因里已经写了「跳板机无法连接 …」
            Some(host) => (self.conn.ssh_pair_probe(host, address), true),
        };
        let address = address.to_string();
        async move {
            match call.await {
                Ok(probed) if probed.elsewhere(own.as_deref()) => Err(anyhow::anyhow!(
                    "{}",
                    tf!("跳板机上的 {address} 是另一台电脑", address = address)
                )),
                Ok(_) => Ok(()),
                Err(err) if full => Err(err),
                Err(err) => Err(anyhow::anyhow!(
                    "{}",
                    tf!(
                        "跳板机无法连接 {address}：{err}",
                        address = address,
                        err = format!("{err:#}")
                    )
                )),
            }
        }
        .boxed()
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

/// 跳板机的名字、ssh 目标；名单里、远程页里删掉了的是 None。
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

/// 跳板机那一行的名字和说明；没设、删掉了的是 None。
fn jump_line(app: &AppState) -> Option<(String, String)> {
    let jump = app.settings.phone_jump.as_ref()?;
    let (name, destination) = jump_info(app, jump)?;
    let address = match jump.address.is_empty() {
        true => destination,
        false => jump.address.clone(),
    };
    let hint = format!("{address} · {}", tr("手机不在同一网络时经此主机连接本机"));
    Some((name, hint))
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

fn card(cx: &App) -> Div {
    (v_flex().w_full().rounded(px(12.)).overflow_hidden()).card_face(cx)
}

// ---------- 设置里的那一页 ----------

/// 已添加的一台手机：各主机上同一把公钥合在一起。
#[derive(Clone, Debug)]
struct PhoneRow {
    name: String,
    key: String,
    /// 登记着它的（名单里主机的 id，远程页的主机当跳板机的是 None；名字）
    hosts: Vec<(Option<String>, String)>,
    /// 逐台添加的旧版留下的：本机以外的主机上能直接登录
    old: bool,
}

/// 上次检查本机时的设置、本机的连接：变了再检查。
struct CheckedWith {
    address: String,
    jump: Option<PhoneJump>,
    conn: Option<Weak<Connection>>,
}

impl CheckedWith {
    fn of(app: &AppState) -> CheckedWith {
        CheckedWith {
            address: app.settings.phone_address.clone(),
            jump: app.settings.phone_jump.clone(),
            conn: pair_conn(app, LOCAL).ok().map(|conn| Arc::downgrade(&conn)),
        }
    }

    fn same(&self, other: &CheckedWith) -> bool {
        let conn = match (&self.conn, &other.conn) {
            (None, None) => true,
            (Some(old), Some(new)) => old.upgrade().is_some() && Weak::ptr_eq(old, new),
            _ => false,
        };
        conn && self.address == other.address && self.jump == other.jump
    }
}

pub struct PhonesPage {
    app: Entity<AppState>,
    phones: Vec<PhoneRow>,
    /// 读的时候用的连接：有新连上、重连的再读
    read_from: Vec<(String, Weak<Connection>)>,
    reading: bool,
    removing: HashSet<String>,
    /// 本机检查得怎样（「手机连接本机的地址」）；跳板机的名字（经它试连过时显示）
    local: LocalCheck,
    local_jump: Option<String>,
    checked: Option<CheckedWith>,
    checks: u64,
    _observe: Subscription,
}

impl PhonesPage {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&app, |this, _, cx| {
            this.refresh(false, cx);
            this.check_local(cx);
            cx.notify();
        });
        let mut this = Self {
            app,
            phones: Vec::new(),
            read_from: Vec::new(),
            reading: false,
            removing: HashSet::new(),
            local: LocalCheck::running(None),
            local_jump: None,
            checked: None,
            checks: 0,
            _observe: observe,
        };
        this.refresh(true, cx);
        this.check_local(cx);
        this
    }

    /// 检查本机（[`check_local`]）；设置里的地址、跳板机、本机的连接都没变的不再查。
    fn check_local(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let with = CheckedWith::of(app);
        if (self.checked.as_ref()).is_some_and(|checked| checked.same(&with)) {
            return;
        }
        self.checked = Some(with);
        let conn = pair_conn(app, LOCAL);
        let destination = local_home(app).destination;
        let configured = Address::parse(&app.settings.phone_address);
        let jump = (app.settings.phone_jump.as_ref()).map(|jump| {
            let name = jump_info(app, jump).map(|(name, _)| name);
            (Jumper::of(app, jump), name)
        });
        self.checks += 1;
        let round = self.checks;
        self.local = LocalCheck::running(None);
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let (jumper, name) = match jump {
                None => (None, None),
                Some((jumper, name)) => {
                    let ok = matches!(check_jump(&jumper).await, Check::Ok);
                    (jumper.ok().filter(|_| ok), name)
                }
            };
            let local = check_local(conn, destination, configured, jumper, executor).await;
            this.update(cx, |this, cx| {
                if this.checks == round {
                    this.local = local;
                    this.local_jump = name;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 能添加手机的各台（连着、kuaid 认得）。
    fn conns(&self, cx: &App) -> Vec<(String, String, Arc<Connection>)> {
        let app = self.app.read(cx);
        homes(app)
            .into_iter()
            .filter_map(|home| {
                let conn = pair_conn(app, &home.id).ok()?;
                Some((home.id, home.label, conn))
            })
            .collect()
    }

    /// 跳板机是远程页的主机：它和名字（名单里的主机已经在 [`Self::conns`] 里）。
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
                                old: false,
                            });
                            row.old |= !phone.jump && id.as_deref().is_some_and(|id| id != LOCAL);
                            row.hosts.push((id.clone(), name.clone()));
                        }
                    }
                    Err(err) => log::warn!("Could not list phones on {name}: {err:#}"),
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
        let picker = cx.new(|cx| JumpPicker::new(self.app.clone(), None, window, cx));
        open(picker, window, cx);
    }

    fn change_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.new(|cx| AddressPicker::new(self.app.clone(), None, window, cx));
        open(picker, window, cx);
    }

    fn confirm_remove(&mut self, phone: PhoneRow, window: &mut Window, cx: &mut Context<Self>) {
        // 登记在哪几台，行里已经写着；移除时这几台上的公钥都删
        let text = tr("此手机将无法再经本机访问主机。");
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let (page, phone) = (page.clone(), phone.clone());
            dialog
                .title(tf!("移除 {name}？", name = phone.name))
                .w(px(440.))
                .child(div().text_sm().whitespace_normal().child(text))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .secondary()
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

    /// 手机连接本机的地址：账户和地址、检查结果；「更改…」。
    fn local_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let configured = self.app.read(cx).settings.phone_address.trim().to_string();
        let local = &self.local;
        let title = match (local.address.is_some(), configured.is_empty()) {
            (true, _) => local.account(),
            (false, true) => tr("自动选择").to_string(),
            (false, false) => configured.clone(),
        };
        let hint = match &local.check {
            Check::Running => h_flex()
                .gap_2()
                .child(fr_ui::marks::sticks(15.))
                .child(muted_text(tr("正在检查…"), cx)),
            Check::Bad(why) => danger_text(why.clone(), cx),
            Check::Ok => {
                let passed = local.passed(self.local_jump.as_deref());
                let text = match configured.is_empty() {
                    true => format!("{} · {passed}", tr("自动选择")),
                    false => passed,
                };
                muted_text(text, cx)
            }
        };
        prefs::line_of(
            v_flex()
                .child(fr_ui::ui::clipped("phone-address", title).text_size(text_px(13.5)))
                .child(hint),
            prefs::button("phone-address", tr("更改…"))
                .on_click(cx.listener(|this, _, window, cx| this.change_address(window, cx))),
        )
        .into_any_element()
    }

    /// 本机的名称；「更改…」留空恢复成计算机名。
    fn name_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.app.read(cx);
        let live = state.machine(LOCAL).is_some_and(|loaded| loaded.live);
        prefs::line(
            format!("{} · {}", tr("本机名称"), local_name(state)),
            Some(tr("显示在手机、网页、通知和其他主机上").into()),
            prefs::button("phone-name", tr("更改…"))
                .disabled(!live)
                .on_click(cx.listener(|this, _, window, cx| this.change_name(window, cx))),
            cx,
        )
        .into_any_element()
    }

    fn change_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let label = (self.app.read(cx).machine(LOCAL))
            .map(|loaded| loaded.store.label.clone())
            .unwrap_or_default();
        let app = self.app.clone();
        fr_ui::ui::ask_name(
            tr("本机名称"),
            tr("留空时使用计算机名"),
            label,
            tr("保存"),
            true,
            None,
            window,
            cx,
            move |label, _, cx| {
                app.update(cx, |app, cx| {
                    app.apply(LOCAL, vec![Op::SetLabel { label }], cx)
                });
            },
        );
    }

    fn jump_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let (title, hint, button) = match jump_line(self.app.read(cx)) {
            Some((name, hint)) => (name, hint, tr("更改…")),
            None => (
                String::new(),
                tr("手机仅在与本机同一网络时可连接").to_string(),
                tr("设置…"),
            ),
        };
        let title = match title.is_empty() {
            true => tr("跳板机").to_string(),
            false => format!("{} · {title}", tr("跳板机")),
        };
        prefs::line(
            title,
            Some(hint.into()),
            prefs::button("phone-jump", button)
                .on_click(cx.listener(|this, _, window, cx| this.pick_jump(window, cx))),
            cx,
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

/// 叠开的对话框存了以后叫的（「添加手机」重新检查）。
type OnSaved = Box<dyn Fn(&mut Window, &mut App)>;

/// 对话框关掉时要收尾的（作废临时密钥）。
trait Closing {
    fn closing(&mut self, cx: &mut Context<Self>)
    where
        Self: Sized;
}

impl Render for PhonesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (muted, warning) = (cx.theme().muted_foreground, cx.theme().warning);
        let mut phones: Vec<AnyElement> = (self.phones.clone().into_iter().enumerate())
            .map(|(ix, phone)| {
                let hosts: Vec<&str> = phone.hosts.iter().map(|(_, name)| name.as_str()).collect();
                let busy = self.removing.contains(&phone.key);
                let row = phone.clone();
                let words = v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(text_px(13.5)).child(phone.name.clone()))
                    .child(muted_text(hosts.join(tr("、")), cx))
                    .when(phone.old, |col| {
                        col.child(
                            div()
                                .text_size(text_px(12.))
                                .text_color(warning)
                                .whitespace_normal()
                                .child(tr("旧版添加，请移除后重新添加")),
                        )
                    });
                prefs::line_of(
                    h_flex()
                        .gap(px(12.))
                        .child(
                            Icon::new(IconName::Smartphone)
                                .size(px(16.))
                                .flex_none()
                                .text_color(muted),
                        )
                        .child(words),
                    prefs::button(("phone-remove", ix), tr("移除…"))
                        .loading(busy)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_remove(row.clone(), window, cx)
                        })),
                )
                .into_any_element()
            })
            .collect();
        if phones.is_empty() {
            phones.push(prefs::nothing(
                match self.reading {
                    true => tr("正在读取…"),
                    false => tr("暂无手机"),
                },
                cx,
            ));
        }
        let name = vec![self.name_row(cx)];
        let ways = vec![self.local_row(cx), self.jump_row(cx)];
        v_flex()
            .w_full()
            .child(prefs::lead(
                tr("手机经本机访问全部主机；本机关机或睡眠时无法访问。"),
                cx,
            ))
            .child(prefs::section(None, prefs::card(phones, cx), cx))
            .child(
                prefs::acts().child(
                    Button::new("phone-add")
                        .primary()
                        .small()
                        .icon(IconName::Plus)
                        .label(tr("添加手机…"))
                        .on_click(cx.listener(|this, _, window, cx| this.add_phone(window, cx))),
                ),
            )
            .child(prefs::section(None, prefs::card(name, cx), cx))
            .child(prefs::section(
                Some(tr("手机连接本机的地址").into()),
                prefs::card(ways, cx),
                cx,
            ))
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
    /// 存了、移除了以后（「添加手机」里打开的：回去重新检查）
    saved: Option<OnSaved>,
    /// 输入框一改就重画（提示、「保存」跟着地址变）
    _typing: Subscription,
}

impl Closing for JumpPicker {
    fn closing(&mut self, _: &mut Context<Self>) {}
}

/// 候选的跳板机：远程页的主机（各台存着的）在前，名单里的主机在后。
fn jump_choices(app: &AppState) -> Vec<JumpChoice> {
    let servers = app.settings.servers();
    let homes = std::iter::once(LOCAL.to_string()).chain(servers.iter().map(|s| s.id.clone()));
    let mut choices = Vec::new();
    for home in homes {
        let kind = match home == LOCAL {
            true => trc("类型", "SSH 主机").to_string(),
            false => tf!("SSH 主机 · {host}", host = app.machine_name(&home)),
        };
        // 用插件连的（Telnet、FTP、VNC）不是 SSH 主机，当不了
        let hosts = app.ssh_hosts(&home).into_iter();
        for host in hosts.filter(|host| host.connect.is_none()) {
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
    // 手机只会用 SSH 连
    let by_ssh = servers.iter().filter(|server| server.reach.is_none());
    choices.extend(by_ssh.map(|server| JumpChoice {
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
    fn new(
        app: Entity<AppState>,
        saved: Option<OnSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
            saved,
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
        self.done(window, cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.phone_jump = None)
        });
        self.done(window, cx);
    }

    fn done(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        if let Some(saved) = &self.saved {
            saved(window, cx);
        }
    }

    /// 「添加 SSH 主机…」：到远程页的添加表单，加好了再回来选。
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
        // 「添加手机」里打开的不给：要到远程页去，「添加手机」还开着
        rows.extend(self.saved.is_none().then(|| {
            h_flex()
                .id("jump-add-host")
                .px_3()
                .py_2()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .cursor_pointer()
                .hover(|row| row.text_color(fg))
                .child(Icon::new(IconName::Plus).small())
                .child(tr("添加 SSH 主机…"))
                .on_click(cx.listener(|this, _, window, cx| this.add_host(window, cx)))
                .into_any_element()
        }));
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
                .child(fr_ui::marks::sticks(15.))
                .child(muted_text(tr("正在检查…"), cx)),
            Some(Ok(user)) if user.is_empty() => div(),
            Some(Ok(user)) => h_flex()
                .gap_2()
                .text_xs()
                .text_color(cx.theme().foreground)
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
            .child(muted_text(tr("手机不在同一网络时经此主机连接本机。"), cx))
            .child(
                div()
                    .id("jump-list")
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .child(card(cx).children(rows)),
            )
            .when(picked.is_some(), |this| {
                this.child(div().mt_2().text_sm().child(tr("手机连接的地址")))
                    .child(ui::input(&self.input, cx))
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
                            .secondary()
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

// ---------- 检查本机 ----------

/// 一项检查得怎样。
#[derive(Clone, Debug)]
enum Check {
    Running,
    Ok,
    Bad(String),
}

/// 本机（手机登录的那台）检查得怎样（[`check_local`]）。
#[derive(Clone)]
struct LocalCheck {
    /// 手机连本机用的地址
    address: Option<Address>,
    user: String,
    /// 地址是内网的
    private: bool,
    check: Check,
    /// 经跳板机试连过、连上了
    via_jump: bool,
    /// 毛病出在地址上（连不上、跳板机连不上）：可以改地址
    address_trouble: bool,
}

impl LocalCheck {
    /// 还在查：`address` 是设好的地址，没设的是 None
    fn running(address: Option<Address>) -> LocalCheck {
        LocalCheck {
            address,
            user: String::new(),
            private: false,
            check: Check::Running,
            via_jump: false,
            address_trouble: false,
        }
    }

    /// `账户@地址:端口`
    fn account(&self) -> String {
        match &self.address {
            Some(address) if !self.user.is_empty() => {
                format!("{}@{}", self.user, address.with_port())
            }
            Some(address) => address.with_port(),
            None => String::new(),
        }
    }

    /// 通过了的那行字：「SSH 服务正常 · gateway 可连接」。
    fn passed(&self, jump: Option<&str>) -> String {
        let mut parts = vec![tr("SSH 服务正常").to_string()];
        if let (true, Some(name)) = (self.via_jump, jump) {
            parts.push(tf!("{name} 可连接", name = name));
        }
        parts.join(" · ")
    }
}

/// 检查跳板机：能登录、能写 `authorized_keys`。
async fn check_jump(jumper: &Result<Jumper, String>) -> Check {
    match jumper {
        Err(why) => Check::Bad(why.clone()),
        Ok(jumper) => match jumper.check().await {
            Ok(check) => match check.problem {
                Some(problem) => Check::Bad(problem),
                None => Check::Ok,
            },
            Err(err) => Check::Bad(format!("{err:#}")),
        },
    }
}

/// 本机给手机连的地址。
struct Here {
    /// 出网那块网卡的在最前（[`local_addresses`]）
    all: Vec<Address>,
    /// SSH 服务在听的
    open: Vec<Address>,
    /// 本机 SSH 服务的主机密钥；问不出的是 None
    own: Option<String>,
}

/// 列本机的地址，`look` 时再各自连一下。会阻塞。
fn here(look: bool) -> Here {
    let all: Vec<Address> = (local_addresses().into_iter())
        .map(|(address, _)| address)
        .collect();
    let open: Vec<Address> = (all.iter())
        .filter(|address| look && reachable(&address.with_port()))
        .cloned()
        .collect();
    let own = (open.first()).and_then(|address| host_key(&address.with_port()));
    Here { all, open, own }
}

/// 检查本机：常驻进程能写 `authorized_keys`；手机连本机的地址是设置里填的（`configured`），没填的用
/// 名单里配的（`destination`），都没有就在本机 sshd 在听的地址里挑（[`pick_local`]）；内网地址经跳板机
/// （`jump`，检查过能用的）试连。
async fn check_local(
    conn: Result<Arc<Connection>, String>,
    destination: Option<String>,
    configured: Option<Address>,
    jump: Option<Jumper>,
    executor: BackgroundExecutor,
) -> LocalCheck {
    // 常驻进程先查能不能写公钥：查不过的不用再试连
    let checked = match &conn {
        Err(why) => Err(why.clone()),
        Ok(conn) => conn.pair_check().await.map_err(|err| format!("{err:#}")),
    };
    let (user, problem) = match checked {
        Err(why) => (String::new(), Some(why)),
        Ok(check) => (check.user, check.problem),
    };
    let fine = problem.is_none();
    let auto = configured.is_none() && destination.is_none();
    // 经跳板机试连过的结果是 `reached`（后面不再试）；本机的 sshd 都不在听是 `silent`
    let (address, reached, silent) = match (configured, destination) {
        (Some(address), _) => (Some(address), None, false),
        (None, Some(destination)) => {
            let address = executor.spawn(async move { resolve(&destination) }).await;
            (address, None, false)
        }
        (None, None) => {
            let here = executor.spawn(async move { here(fine) }).await;
            match here.open.is_empty() {
                true => (here.all.into_iter().next(), None, fine),
                false => {
                    let own = here.own;
                    let probe = (jump.as_ref())
                        .map(|jump| move |address: &str| jump.probe(address, own.clone()));
                    let (address, reached) = pick_local(here.open, probe).await;
                    (address, reached, false)
                }
            }
        }
    };
    let private = match &address {
        Some(address) => {
            let (host, port) = (address.host.clone(), address.port);
            executor
                .spawn(async move { fr_core::pair::private_host(&host, port) })
                .await
        }
        None => false,
    };
    // 填的、名单里配的内网地址：自己连一下（公网的也许是端口转发，从里面连不一定通）
    let silent = silent
        || match (&address, fine && !auto && private) {
            (Some(address), true) => {
                let target = address.with_port();
                !executor.spawn(async move { reachable(&target) }).await
            }
            _ => false,
        };
    // Ok 是经没经跳板机；Err 是原因、毛病是不是出在地址上
    let outcome: Result<bool, (String, bool)> = match (problem, &address) {
        (Some(problem), _) => Err((problem, false)),
        (None, None) => Err((tr("无法确定本机的局域网地址").to_string(), true)),
        (None, Some(address)) if silent => Err((
            tf!(
                "无法连接本机的 SSH 服务（{address}）",
                address = address.with_port()
            ),
            !auto,
        )),
        (None, Some(address)) => match (private, &jump, reached) {
            (true, Some(_), Some(reached)) => reached.map(|()| true).map_err(|why| (why, true)),
            (true, Some(jump), None) => {
                let here = executor.spawn(async { here(true) }).await;
                let others = (here.open.into_iter())
                    .filter(|other| other != address)
                    .collect();
                probe_set(address, others, |address| {
                    jump.probe(address, here.own.clone())
                })
                .await
                .map(|()| true)
                .map_err(|why| (why, true))
            }
            _ => Ok(false),
        },
    };
    let (check, via_jump, address_trouble) = match outcome {
        Ok(via_jump) => (Check::Ok, via_jump, false),
        Err((why, trouble)) => (Check::Bad(why), false, trouble),
    };
    LocalCheck {
        address,
        user,
        private,
        check,
        via_jump,
        address_trouble,
    }
}

// ---------- 手机连接本机的地址 ----------

/// 选的哪个地址。
#[derive(Clone, Debug, PartialEq)]
enum AddressChoice {
    /// 自动选择（[`check_local`]）
    Auto,
    /// 本机的一个地址（[`local_addresses`]）
    Listed(String),
    /// 填的
    Other,
}

/// 「手机连接本机的地址」：自动选择，或者指定本机的一个地址、填一个（端口转发后的公网地址这种）。
struct AddressPicker {
    app: Entity<AppState>,
    /// 本机的地址和网卡名；还在列是 None
    listed: Option<Vec<(Address, String)>>,
    picked: AddressChoice,
    input: Entity<InputState>,
    /// 存了以后（「添加手机」里打开的：回去重新检查）
    saved: Option<OnSaved>,
    _typing: Subscription,
}

impl Closing for AddressPicker {
    fn closing(&mut self, _: &mut Context<Self>) {}
}

impl AddressPicker {
    fn new(
        app: Entity<AppState>,
        saved: Option<OnSaved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let current = app.read(cx).settings.phone_address.trim().to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tf!("例如 {example}", example = "192.168.1.20:22"))
        });
        let picked = match current.is_empty() {
            true => AddressChoice::Auto,
            false => AddressChoice::Listed(current),
        };
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async { local_addresses() }).await;
            this.update_in(cx, |this, window, cx| {
                // 设的不是本机的哪个地址：放进「其他地址」
                if let AddressChoice::Listed(address) = &this.picked
                    && !listed
                        .iter()
                        .any(|(listed, _)| listed.with_port() == *address)
                {
                    let address = address.clone();
                    this.input
                        .update(cx, |state, cx| state.set_value(address, window, cx));
                    this.picked = AddressChoice::Other;
                }
                this.listed = Some(listed);
                cx.notify();
            })
            .ok();
        })
        .detach();
        let typing = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        Self {
            app,
            listed: None,
            picked,
            input,
            saved,
            _typing: typing,
        }
    }

    /// 要存的：空的是自动选择；填的不像 `主机:端口` 是 None。
    fn value(&self, cx: &App) -> Option<String> {
        match &self.picked {
            AddressChoice::Auto => Some(String::new()),
            AddressChoice::Listed(address) => Some(address.clone()),
            AddressChoice::Other => {
                let typed = self.input.read(cx).value().trim().to_string();
                Address::parse(&typed).map(|address| address.with_port())
            }
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = self.value(cx) else {
            return;
        };
        self.app.update(cx, |app, cx| {
            app.update_settings(cx, |s| s.phone_address = address)
        });
        window.close_dialog(cx);
        if let Some(saved) = &self.saved {
            saved(window, cx);
        }
    }
}

impl Render for AddressPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mut choices = vec![(AddressChoice::Auto, tr("自动选择").to_string(), None)];
        choices.extend((self.listed.iter().flatten()).map(|(address, interface)| {
            (
                AddressChoice::Listed(address.with_port()),
                address.with_port(),
                Some(interface.clone()).filter(|name| !name.is_empty()),
            )
        }));
        choices.push((AddressChoice::Other, tr("其他地址").to_string(), None));
        let rows: Vec<AnyElement> = choices
            .into_iter()
            .enumerate()
            .map(|(ix, (choice, label, interface))| {
                let on = self.picked == choice;
                let other = choice == AddressChoice::Other;
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Radio::new(("address-pick", ix))
                                    .label(label)
                                    .checked(on)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.picked = choice.clone();
                                        if other {
                                            this.input.focus_handle(cx).focus(window, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .children(interface.map(|name| {
                                fr_ui::ui::clipped(("address-interface", ix), name)
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                            })),
                    )
                    .when(other && on, |row| row.child(ui::input(&self.input, cx)))
                    .into_any_element()
            })
            .collect();
        let typed = self.input.read(cx).value().trim().to_string();
        let malformed = self.picked == AddressChoice::Other
            && !typed.is_empty()
            && Address::parse(&typed).is_none();
        let ok = self.value(cx).is_some();
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("手机连接本机的地址")),
            )
            .child(
                div()
                    .id("address-list")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .child(card(cx).children(rows)),
            )
            .children(malformed.then(|| danger_text(tr("地址须为 主机:端口"), cx)))
            .child(
                h_flex()
                    .mt_2()
                    .gap_2()
                    .child(div().flex_1())
                    .child(
                        Button::new("address-cancel")
                            .secondary()
                            .label(tr("取消"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("address-save")
                            .primary()
                            .label(tr("保存"))
                            .disabled(!ok)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

// ---------- 添加手机 ----------

/// 跳板机（设置里的）检查得怎样。
struct JumpState {
    setting: PhoneJump,
    name: String,
    /// 手机连它用的地址
    address: Option<Address>,
    check: Check,
}

impl JumpState {
    /// 设置里的跳板机；没设、删掉了的是 None。
    fn of(app: &AppState) -> Option<JumpState> {
        let jump = app.settings.phone_jump.as_ref()?;
        let (name, _) = jump_info(app, jump)?;
        Some(JumpState {
            setting: jump.clone(),
            name,
            address: None,
            check: Check::Running,
        })
    }
}

/// 经本机连接的一台主机（只列出来）。
struct Other {
    name: String,
    destination: String,
}

/// 发在远程页的主机（跳板机）上的临时密钥：它不装常驻进程，进度这边记。`Allowed` 是正在写手机的公钥。
struct SshIssued {
    jumper: Jumper,
    name: String,
    id: String,
    /// 手机只许转发到这些地址
    forward: Vec<String>,
    phase: Phase,
}

/// 发出去的一张临时密钥（本机或跳板机上的）。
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
    /// 允许了，等本机（和跳板机）登记
    Finish,
    Done,
}

/// 「添加手机」：手机只登录本机，名单里的其他主机经本机的常驻进程连接（不在它们上面登记手机）。
struct AddPhone {
    app: Entity<AppState>,
    page: WeakEntity<PhonesPage>,
    /// 本机（手机登录的那台）
    home: Home,
    local: LocalCheck,
    /// 经本机连接的主机：手机连上本机以后自己读名单，这里只列出来
    others: Vec<Other>,
    jump: Option<JumpState>,
    /// 第几次检查：改了地址、跳板机重新检查时，前一次晚到的结果不要
    checks: u64,
    stage: Stage,
    error: Option<String>,
    issued: Vec<Issued>,
    ssh: Option<SshIssued>,
    qr: Option<(qrcode::QrCode, Vec<String>)>,
    expires: Instant,
    /// 允许了的手机公钥：之后报上来同一把的直接允许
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
        let home = local_home(state);
        // 停用了的手机上也不列
        let others = by_ssh(state)
            .filter(|server| !server.disabled && !state.is_this_machine(&server.id))
            .map(|server| Other {
                name: server.name.clone(),
                destination: server.destination.clone(),
            })
            .collect();
        let mut this = Self {
            app,
            page,
            home,
            local: LocalCheck::running(None),
            others,
            jump: None,
            checks: 0,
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

    /// 检查跳板机，再检查本机（[`check_local`]）：本机是内网地址时要经跳板机试连。
    fn check_all(&mut self, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        let conn = pair_conn(app, LOCAL);
        let destination = self.home.destination.clone();
        let configured = Address::parse(&app.settings.phone_address);
        self.local = LocalCheck::running(configured.clone());
        self.jump = JumpState::of(app);
        let jump = self.jump.as_ref().map(|jump| {
            let destination = jump_info(app, &jump.setting)
                .map(|(_, destination)| destination)
                .unwrap_or_default();
            (
                jump.setting.address.clone(),
                destination,
                Jumper::of(app, &jump.setting),
            )
        });
        self.checks += 1;
        let round = self.checks;
        self.error = None;
        cx.notify();
        let executor = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            let jumper = match jump {
                None => None,
                Some((configured, destination, jumper)) => {
                    let address = match configured.is_empty() {
                        true => executor.spawn(async move { resolve(&destination) }).await,
                        false => Address::parse(&configured),
                    };
                    let check = check_jump(&jumper).await;
                    let ok = matches!(check, Check::Ok);
                    this.update(cx, |this, cx| {
                        if this.checks == round
                            && let Some(jump) = &mut this.jump
                        {
                            jump.address = address;
                            jump.check = check;
                            cx.notify();
                        }
                    })
                    .ok();
                    jumper.ok().filter(|_| ok)
                }
            };
            let local = check_local(conn, destination, configured, jumper, executor).await;
            this.update(cx, |this, cx| {
                if this.checks == round {
                    this.local = local;
                    cx.notify();
                }
            })
            .ok();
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

    /// 存了回来重新检查。
    fn on_saved(&self, cx: &mut Context<Self>) -> OnSaved {
        let me = cx.entity().downgrade();
        Box::new(move |_, cx| {
            me.update(cx, |this, cx| this.check_all(cx)).ok();
        })
    }

    /// 「更改地址…」：叠一个对话框。
    fn change_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.on_saved(cx);
        let app = self.app.clone();
        let picker = cx.new(|cx| AddressPicker::new(app, Some(saved), window, cx));
        open(picker, window, cx);
    }

    /// 跳板机「更改…」「设置…」：叠一个对话框。
    fn change_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.on_saved(cx);
        let app = self.app.clone();
        let picker = cx.new(|cx| JumpPicker::new(app, Some(saved), window, cx));
        open(picker, window, cx);
    }

    /// 「生成二维码」：在本机（和跳板机）上登记临时密钥，拼出二维码。
    fn generate(&mut self, cx: &mut Context<Self>) {
        let (Check::Ok, Some(address)) = (&self.local.check, self.local.address.clone()) else {
            return;
        };
        let home = self.home.clone();
        // 经跳板机：本机是内网地址，而且设了跳板机
        let jump = (self.jump_ready())
            .filter(|_| self.local.private)
            .map(|(jump, address)| (jump.setting.clone(), jump.name.clone(), address.clone()));
        let forward = vec![address.with_port()];
        let others: Vec<String> = self.others.iter().map(|other| other.name.clone()).collect();
        let app = self.app.read(cx);
        let conn = pair_conn(app, LOCAL);
        let jump_conn = jump.as_ref().map(|(setting, ..)| Jumper::of(app, setting));
        let (conn, jump_conn) = match (conn, jump_conn.transpose()) {
            (Ok(conn), Ok(jump_conn)) => (conn, jump_conn),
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
                    s: others,
                };
                let result: anyhow::Result<()> = async {
                    // 界面上叫「本机」；手机上的名字是 `home.name`
                    let name = &home.label;
                    let start = Start {
                        batch: batch.clone(),
                        key: public.clone(),
                        forward: Vec::new(),
                        jump_only: false,
                    };
                    let ticket = start_pair(&conn, &start)
                        .await
                        .map_err(|err| anyhow::anyhow!("{name}：{err:#}"))?;
                    let host_key = ticket.host_keys.first().cloned().ok_or_else(|| {
                        anyhow::anyhow!("{}", tf!("无法读取 {name} 的主机公钥", name = name))
                    })?;
                    issued.push(Issued {
                        server: home.id.clone(),
                        name: name.clone(),
                        conn: conn.clone(),
                        id: ticket.id.clone(),
                        jump: false,
                        phase: Phase::Waiting,
                    });
                    qr.h.push(QrHost {
                        n: home.name.clone(),
                        a: address.host.clone(),
                        p: address.port,
                        u: ticket.user.clone(),
                        k: host_key,
                        t: ticket.id.clone(),
                    });
                    let (Some((setting, name, address)), Some(jumper)) = (&jump, &jump_conn) else {
                        return Ok(());
                    };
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
                    // 远程页的主机：手机不在它上面交公钥（编号留空），允许时由这边写进去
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
                        match qrcode::QrCode::with_error_correction_level(
                            qr.encode(),
                            qrcode::EcLevel::L,
                        ) {
                            Ok(code) => {
                                this.issued = issued;
                                this.ssh = ssh;
                                this.qr = Some((code, this.names()));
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

    /// 手机能访问的：本机在前，经它连接的在后（界面上的名字）。
    fn names(&self) -> Vec<String> {
        std::iter::once(self.home.label.clone())
            .chain(self.others.iter().map(|other| other.name.clone()))
            .collect()
    }

    /// 每秒问一次本机（和跳板机）配对到哪一步了。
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
                        // 点了「允许」以后还没答完（先往跳板机写公钥）：不再问一遍
                        if self.stage == Stage::Qr {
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
        // 跳板机是远程页的主机：先写进手机的公钥再允许本机（手机随后经它试连）。没写成的经它连不上，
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

    /// 允许：已经交上来的马上，后到的在 `apply` 里。
    fn allow(&mut self, key: String, cx: &mut Context<Self>) {
        self.allowed = Some(key);
        self.apply(Vec::new(), cx);
        cx.notify();
    }

    /// 本机一行：账户、线路；`status` 时第二行是检查结果，右边是「更改地址…」（还在查、查过了都能改），毛病不在
    /// 地址上的是「重新检查」。下面挂着经
    /// 它连接的主机时，图标下面引一条竖线。
    fn self_row(&self, status: bool, cx: &mut Context<Self>) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let local = &self.local;
        let jump = self.jump_ready().map(|(jump, _)| jump.name.clone());
        let route = match (local.private, &jump) {
            (false, _) => tr("直连").to_string(),
            (true, Some(name)) => tf!("直连或经 {name}", name = name),
            (true, None) => tr("仅直连").to_string(),
        };
        let line: Option<AnyElement> = match (status, &local.check) {
            (false, _) => None,
            (true, Check::Running) => Some(
                h_flex()
                    .gap_2()
                    .child(fr_ui::marks::sticks(15.))
                    .child(muted_text(tr("正在检查…"), cx))
                    .into_any_element(),
            ),
            (true, Check::Bad(why)) => Some(danger_text(why.clone(), cx).into_any_element()),
            (true, Check::Ok) => Some(
                h_flex()
                    .gap_1()
                    .text_xs()
                    .text_color(cx.theme().foreground)
                    .child(Icon::new(IconName::Check).small())
                    .child(local.passed(jump.as_deref()))
                    .into_any_element(),
            ),
        };
        let button = match &local.check {
            Check::Bad(_) if !local.address_trouble => Button::new("add-recheck")
                .label(tr("重新检查"))
                .on_click(cx.listener(|this, _, _, cx| this.check_all(cx))),
            _ => Button::new("add-address")
                .label(tr("更改地址…"))
                .on_click(cx.listener(|this, _, window, cx| this.change_address(window, cx))),
        };
        let button = status.then(|| button.small().secondary());
        // 内网、公网查完才知道
        let route =
            (local.address.is_some() && !matches!(local.check, Check::Running)).then_some(route);
        h_flex()
            .relative()
            .w_full()
            .items_start()
            .gap_3()
            .px_3()
            .py_2()
            .child(
                div()
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .child(Icon::new(IconName::Monitor).text_color(muted)),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        h_flex()
                            .h(px(20.))
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.home.label.clone()),
                            )
                            .child(
                                fr_ui::ui::clipped("add-account", local.account())
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted),
                            )
                            .children(route.map(|route| {
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .rounded_sm()
                                    .bg(cx.theme().secondary)
                                    .text_xs()
                                    .text_color(muted)
                                    .child(route)
                            })),
                    )
                    .children(line),
            )
            .children(button)
            .when(!self.others.is_empty(), |row| {
                row.child(
                    div()
                        .absolute()
                        .left(px(19.))
                        .top(px(30.))
                        .bottom_0()
                        .w(px(1.5))
                        .bg(border),
                )
            })
            .into_any_element()
    }

    /// 「手机可访问的主机」：本机一行，下面挂着经它连接的（树形）。`status`：本机那行带检查结果。
    fn hosts_card(&self, status: bool, cx: &mut Context<Self>) -> AnyElement {
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let last = self.others.len().saturating_sub(1);
        let others: Vec<AnyElement> = (self.others.iter().enumerate())
            .map(|(ix, other)| {
                h_flex()
                    .relative()
                    .w_full()
                    .gap_2()
                    .pl(px(40.))
                    .pr_3()
                    .py_1()
                    // 竖线接着本机那条往下，最后一台只到一半
                    .child(
                        div()
                            .absolute()
                            .left(px(19.))
                            .top_0()
                            .map(|line| match ix == last {
                                true => line.bottom(relative(0.5)),
                                false => line.bottom_0(),
                            })
                            .w(px(1.5))
                            .bg(border),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(19.))
                            .top(relative(0.5))
                            .w(px(14.))
                            .h(px(1.5))
                            .bg(border),
                    )
                    .child(Icon::new(IconName::Server).small().text_color(muted))
                    .child(div().flex_none().text_sm().child(other.name.clone()))
                    .child(
                        fr_ui::ui::clipped(("add-via", ix), other.destination.clone())
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted),
                    )
                    .into_any_element()
            })
            .collect();
        card(cx)
            .child(self.self_row(status, cx))
            .when(!others.is_empty(), |card| {
                card.child(v_flex().pb_1p5().children(others))
            })
            .into_any_element()
    }

    /// 跳板机一行：检查结果；「更改…」「设置…」。
    fn jump_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let line = jump_line(self.app.read(cx));
        let (title, hint, button) = match (&self.jump, line) {
            (Some(jump), Some((name, hint))) => {
                let hint = match &jump.check {
                    Check::Running => muted_text(tr("正在检查…"), cx),
                    Check::Bad(why) => danger_text(why.clone(), cx),
                    Check::Ok => muted_text(hint, cx),
                };
                (name, hint, tr("更改…"))
            }
            _ => (
                tr("未设置").to_string(),
                muted_text(tr("手机仅在与本机同一网络时可连接"), cx),
                tr("设置…"),
            ),
        };
        h_flex()
            .w_full()
            .gap_3()
            .px_3()
            .py_2()
            .child(Icon::new(IconName::Server).text_color(muted))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().child(title))
                    .child(hint),
            )
            .child(
                Button::new("add-jump")
                    .small()
                    .secondary()
                    .label(button)
                    .on_click(cx.listener(|this, _, window, cx| this.change_jump(window, cx))),
            )
            .into_any_element()
    }

    fn render_select(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let label = |text: SharedString| {
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text)
        };
        vec![
            h_flex()
                .child(label(tr("手机可访问的主机").into()).flex_1())
                .when(!self.others.is_empty(), |row| {
                    row.child(muted_text(tr("其他主机经本机连接"), cx))
                })
                .into_any_element(),
            div()
                .id("phone-hosts")
                .max_h(px(300.))
                .overflow_y_scroll()
                .child(self.hosts_card(true, cx))
                .into_any_element(),
            label(tr("跳板机").into()).mt_2().into_any_element(),
            card(cx).child(self.jump_row(cx)).into_any_element(),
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
                            .child(fr_ui::marks::sticks(15.))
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

    fn render_confirm(&self, code: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let digits = code.chars().map(|digit| {
            div()
                .w(px(44.))
                .h(px(54.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .card_face(cx)
                .text_size(px(28.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(digit.to_string())
        });
        vec![
            v_flex()
                .items_center()
                .gap_2()
                .py_2()
                .child(muted_text(tr("确认码"), cx))
                .child(h_flex().gap_2().children(digits))
                .child(muted_text(tr("手机上应显示相同的确认码。"), cx))
                .into_any_element(),
            self.hosts_card(false, cx),
        ]
    }

    fn render_finish(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let steps = (self.issued.iter())
            .map(|issued| (issued.jump, &issued.name, &issued.phase))
            .chain(self.ssh.iter().map(|ssh| (true, &ssh.name, &ssh.phase)));
        steps
            .map(|(jump, name, phase)| {
                let what = match jump {
                    true => tf!("在跳板机 {name} 上允许转发到本机", name = name),
                    false => tr("在本机登记公钥").to_string(),
                };
                let (icon, why): (AnyElement, Option<String>) = match phase {
                    Phase::Done => (
                        Icon::new(IconName::Check)
                            .small()
                            .text_color(cx.theme().foreground)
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
                    _ => (fr_ui::marks::sticks(15.).into_any_element(), None),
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
pub(crate) fn qr_view(code: &qrcode::QrCode, dim: bool) -> AnyElement {
    let width = code.width();
    let dark: Vec<bool> = code
        .to_colors()
        .into_iter()
        .map(|color| color == qrcode::Color::Dark)
        .collect();
    // 内容多（临时密钥、主机密钥），码很密：画大些，手机隔远一点也认得出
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
            Stage::Confirm { code, .. } => self.render_confirm(code, cx),
            Stage::Finish => self.render_finish(cx),
            Stage::Done => {
                let mut rows = self.render_finish(cx);
                rows.push(muted_text(tr("试连结果显示在手机上。"), cx).into_any_element());
                rows
            }
        };
        let ready = matches!(self.local.check, Check::Ok);
        // 自己的按钮关对话框不触发 `on_close`：先收尾（作废临时密钥）
        let close = |label: SharedString, cx: &mut Context<Self>| {
            Button::new("add-close")
                .secondary()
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
                        .disabled(!ready || stage == Stage::Making)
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
                    Button::new("add-deny")
                        .secondary()
                        .label(tr("拒绝"))
                        .on_click(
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

#[cfg(test)]
mod tests {
    use super::{Address, pick_local, probe_set};
    use futures::FutureExt as _;
    use futures::future::BoxFuture;

    type Probe = fn(&str) -> BoxFuture<'static, anyhow::Result<()>>;
    type Jump = Box<dyn Fn(&str) -> BoxFuture<'static, anyhow::Result<()>>>;

    fn at(host: &str) -> Address {
        Address {
            host: host.into(),
            port: 22,
        }
    }

    /// 假的跳板机：`ok` 里的连得上，`stuck` 里的一直等着（真的要等到超时），别的马上失败。
    fn jump(
        ok: &'static [&'static str],
        stuck: &'static [&'static str],
    ) -> impl Fn(&str) -> BoxFuture<'static, anyhow::Result<()>> {
        move |address: &str| {
            let host = address.trim_end_matches(":22").to_string();
            match (ok.contains(&host.as_str()), stuck.contains(&host.as_str())) {
                (true, _) => async { Ok(()) }.boxed(),
                (_, true) => futures::future::pending().boxed(),
                _ => async move { Err(anyhow::anyhow!("{host} 连不上")) }.boxed(),
            }
        }
    }

    #[test]
    fn 本机地址用跳板机先连上的_不等连不上的() {
        let candidates = vec![at("172.18.0.1"), at("192.168.56.1"), at("10.8.0.2")];
        let (address, reached) = futures::executor::block_on(pick_local(
            candidates,
            Some(jump(&["10.8.0.2"], &["172.18.0.1"])),
        ));
        assert_eq!(address, Some(at("10.8.0.2")));
        assert_eq!(reached, Some(Ok(())));
    }

    #[test]
    fn 本机地址都连不上_用出网的_报试过哪些() {
        let candidates = vec![at("192.168.1.20"), at("172.17.0.1")];
        let (address, reached) =
            futures::executor::block_on(pick_local(candidates, Some(jump(&[], &[]))));
        assert_eq!(address, Some(at("192.168.1.20")));
        let why = reached.unwrap().unwrap_err();
        assert!(why.contains("192.168.1.20:22、172.17.0.1:22"), "{why}");
    }

    #[test]
    fn 设好的地址连不上_说哪个连得上() {
        let set = |others: Vec<Address>, probe| {
            futures::executor::block_on(probe_set(&at("192.168.1.20"), others, probe))
        };
        let others = || vec![at("172.18.0.1"), at("10.8.0.2")];
        // 连得上的不等别的
        let fine = set(
            others(),
            Box::new(jump(&["192.168.1.20"], &["172.18.0.1", "10.8.0.2"])) as Jump,
        );
        assert_eq!(fine, Ok(()));
        let why = set(others(), Box::new(jump(&["10.8.0.2"], &["172.18.0.1"]))).unwrap_err();
        assert!(
            why.contains("192.168.1.20:22") && why.contains("10.8.0.2:22"),
            "{why}"
        );
        // 都连不上：照跳板机给的原因
        let why = set(others(), Box::new(jump(&[], &[]))).unwrap_err();
        assert_eq!(why, "192.168.1.20 连不上");
        let why = set(Vec::new(), Box::new(jump(&[], &[]))).unwrap_err();
        assert_eq!(why, "192.168.1.20 连不上");
    }

    #[test]
    fn 本机地址没设跳板机_用出网的() {
        let candidates = vec![at("192.168.1.20"), at("172.17.0.1")];
        let none: Option<Probe> = None;
        let (address, reached) = futures::executor::block_on(pick_local(candidates, none));
        assert_eq!(address, Some(at("192.168.1.20")));
        assert_eq!(reached, None);
        let (address, _) = futures::executor::block_on(pick_local(Vec::new(), none));
        assert_eq!(address, None);
    }
}
