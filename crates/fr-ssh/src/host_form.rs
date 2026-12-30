//! 主机表单：添加主机页（`host_add`）和「管理此主机 → 连接」（`manager`）用的是同一张（原型见
//! `docs/design/host-pages/design-demos/host-pages-v3.html`）。
//!
//! 主机地址、端口、用户名、密码各占一格；把 `用户名@地址:端口`、`ssh 用户名@地址 -p 端口` 整串粘进主机
//! 地址时拆进各格。登录方式选密码或密钥；跳板机、初始目录、转发 ssh-agent、启动时自动连接收在「高级
//! 选项」里。填了的密码、私钥口令不进名单：管理的主机的交给本机的 kuaid 存（它存进系统的凭据
//! 管理器），远程页的见下。
//!
//! - 添加（[`Mode::Add`]）：「连接」把这台存下来去连，连不上可以改了再连、「仍然保存」，取消就移除
//!   （连得上才算添加）。连到哪一步了由 [`HostForm::step`] 给添加主机页画。
//! - 改已有的（[`Mode::Edit`]）：表单是它现在的设置，改了「保存」「放弃修改」才能点；「测试连接」拿
//!   表单里现在填的逐步登录一次，不保存。
//!
//! 远程页的添加、编辑也是这一张（[`HostForm::for_ssh`]，原型见 `docs/design/ssh/design-demos/
//! ssh-v5.html`），多了分组、连接后运行、备注。远程页的主机和上面两处管理的主机是两回事，互不相干：
//!
//! - 保存在窗口那台电脑的远程页主机表里（它的 kuaid 保存），由它发起连接，只用 SSH、不装常驻进程；
//!   密码也存在那台电脑上（它的 kuaid 保存，和命令行 `kuai ssh secret` 是同一份）。
//! - 添加时由表单自己开一个 SSH 会话试着连：连上了那个会话留着，就是它的第一个终端。

use fr_channel::{Connection, SecretKind, SecretStatus, TermItem, TestSecret};
use fr_core::i18n::tr;
use fr_core::secrets::SecretRef;
use fr_core::store::{AUTO, DIRECT, GroupField, GroupTree, Host, Key};
use fr_core::tf;
use fr_front::form::{FormCell, FormSecret};
use fr_ui::app_state::{AppState, ConnStatus};
use fr_ui::lay;
use fr_ui::machines::LOCAL;
use fr_ui::plugin_form::{Changed, Entered, Layout, PluginForm, Reader};
use fr_ui::secrets::Saved;
use fr_ui::settings::{Auth, Server, Target};
use fr_ui::ui::{self, Faces as _};
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use crate::ssh::data::{KEY as SSH_KEY, kept, loose};

/// 选了跳板机以后，主机地址那一格的提示
const HOST_VIA_JUMP: &str = "跳板机能访问到的地址，例如内网 IP";

/// 「管理此主机」里表单那一栏的宽度
pub(crate) const FORM_WIDTH: f32 = 600.;

/// 窗口窄：详情盖在列表上。
pub(crate) fn tight(window: &Window) -> bool {
    window.viewport_size().width <= px(1000.)
}

#[derive(Clone, PartialEq, Eq)]
pub enum Mode {
    /// 添加一台新的
    Add,
    /// 改已有的这一台（id）
    Edit(String),
}

/// 表单的一排按钮，主按钮先放；`apart` 是画在页顶上的，从右往左排。
pub(crate) fn button_row(apart: bool) -> Div {
    let row = h_flex().flex_none().gap(px(6.));
    match apart {
        true => row.flex_row_reverse(),
        false => row.pt(px(4.)),
    }
}

pub(crate) enum HostFormEvent {
    /// 添加时不加了（没存，或者存了又移除了）；改完了
    Close,
    /// 添加时存下了但先不连（它的 id）
    Kept(String),
}

/// 添加时走到哪一步了。
pub(crate) enum Step {
    Form,
    Connecting(SharedString),
    /// 原因；后台正在重连时还有那一轮的进度
    Failed(SharedString, Option<SharedString>),
    /// kuaid、git 的版本
    Ready(SharedString),
}

/// 添加时已经存下的那台（管理的主机）连到哪了。
pub(crate) fn own_step(app: &AppState, id: &str) -> Step {
    match app.status(id) {
        // 没连上以后后台会一轮轮重连：失败的原因一直留着（不然只在两轮之间闪一下），旁边写正在重试
        ConnStatus::Idle | ConnStatus::Connecting => match app.last_failure(id) {
            Some(err) => Step::Failed(err, Some(app.connecting_text(id))),
            None => Step::Connecting(app.connecting_text(id)),
        },
        ConnStatus::Ready(conn) => Step::Ready(
            tf!(
                "kuaid {version} · {git}",
                version = conn.hello.version,
                git = fr_ui::diagnose::git_label(&conn.hello.git)
            )
            .into(),
        ),
        ConnStatus::Failed(err) => Step::Failed(err, None),
    }
}

/// 管理的主机各种接入方式都有的几样：改选接入方式时带过去。
pub(crate) struct Common {
    pub(crate) name: String,
    pub(crate) start_dir: String,
    pub(crate) auto_connect: bool,
}

/// 选连接方式、接入方式的一排：（编号，名字，图标），SSH 的编号是空的；`fixed` 时别的都不能选。
pub(crate) fn way_chips(
    ways: Vec<(String, String, String)>,
    now: &str,
    fixed: bool,
    pick: impl Fn(&str, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let (act, muted, fg) = (theme.link, theme.muted_foreground, theme.foreground);
    let hover = ui::tones(cx).card_hover;
    let pick = Rc::new(pick);
    let list = (ways.into_iter().enumerate()).map(|(at, (id, name, icon))| {
        let on = id == now;
        let still = fixed && !on;
        let color = if on { act } else { muted };
        let icon = ui::reach_mark((&id, &icon, false), 14., color);
        h_flex()
            .id(("way-chip", at))
            .test_support()
            .aria_label(name.clone())
            .h(px(30.))
            .px(px(12.5))
            .gap(px(7.))
            .rounded(px(9.))
            .text_size(ui::text_px(13.))
            .map(|chip| match on {
                true => chip.picked_face(cx).text_color(act),
                false => chip.field_face(cx).text_color(fg),
            })
            .when(still, |chip| chip.opacity(0.45))
            .when(!still && !on, |chip| {
                let pick = pick.clone();
                chip.cursor_pointer()
                    .hover(|s| s.bg(hover))
                    .on_click(move |_, window, cx| pick(&id, window, cx))
            })
            .child(icon)
            .child(name)
    });
    h_flex().flex_wrap().gap(px(6.)).children(list)
}

/// 「高级选项」那一行：点了展开、收起，收着时旁边写改过的几项。
pub(crate) fn advanced_head(
    open: bool,
    summary: Option<String>,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .gap(px(10.))
        .child(
            h_flex()
                .id("advanced")
                .test_support()
                .flex_none()
                .h(px(24.))
                .gap(px(5.))
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(tr("高级选项"))
                .child(
                    Icon::new(match open {
                        true => IconName::ChevronDown,
                        false => IconName::ChevronRight,
                    })
                    .size(px(13.)),
                )
                .on_click(toggle),
        )
        .children(summary.filter(|_| !open).map(|summary| {
            ui::clipped("advanced-summary", summary)
                .flex_1()
                .text_size(ui::text_px(12.5))
                .text_color(muted)
        }))
}

/// 保存时对存着的密码、口令做什么。
enum SecretJob {
    /// 不用动
    Keep,
    /// 存下这次填的
    Save(String),
    /// 用户点了「清除」：删掉，钥匙圈锁着就弹框要解锁
    Forget,
    /// 已经不作数了（登录方式、地址、私钥文件改了）：删掉，删不了就算了（留着也不会交错）
    Drop,
}

/// 保存改已有的主机：只把表单里改过的字段（和载入时的 `base` 比）套到现在的设置 `now` 上，没动的字段
/// 保留另一个窗口刚改的值。
fn merge_edit(base: &Server, mine: &Server, now: &Server) -> Server {
    let mut merged = now.clone();
    macro_rules! field {
        ($($f:ident),*) => {$(
            if mine.$f != base.$f {
                merged.$f = mine.$f.clone();
            }
        )*};
    }
    field!(
        name,
        destination,
        forward_agent,
        auth,
        identity_file,
        jump,
        start_dir,
        manual_connect
    );
    merged
}

/// 存着的这台主机，写成设置里的样子。`home` 是远程页的表单所在窗口的那台电脑：按它的远程页
/// 主机表找；不是远程页的表单按这台电脑管理的主机找。
fn lookup(app: &AppState, home: Option<&str>, id: &str) -> Option<Server> {
    match home {
        None => app.server(id).cloned(),
        Some(home) => app.ssh_host(home, id).map(|host| loose(&host)),
    }
}

/// 远程页的主机多出来的几样。
#[derive(Clone, Default, PartialEq)]
struct Extras {
    group: Option<String>,
    /// 连接后运行的快捷命令（它的 id）
    run: Option<String>,
    note: Option<String>,
    /// 连接路径（[`Host::route`]）；None 沿用分组
    route: Option<String>,
}

impl Extras {
    fn of(host: &Host) -> Self {
        Self {
            group: host.group.clone(),
            run: host.run.clone(),
            note: host.note.clone(),
            route: host.route.clone(),
        }
    }

    /// 保存时：只把表单里改过的（和载入时的 `base` 比）套到现在存着的 `now` 上。
    fn merged(self, base: &Extras, now: Extras) -> Self {
        let pick = |mine: Option<String>, base: &Option<String>, now: Option<String>| match mine
            == *base
        {
            true => now,
            false => mine,
        };
        Self {
            group: pick(self.group, &base.group, now.group),
            run: pick(self.run, &base.run, now.run),
            note: pick(self.note, &base.note, now.note),
            route: pick(self.route, &base.route, now.route),
        }
    }
}

/// 表单里填的这台写成远程页主机表里的样子。
fn ssh_host(server: &Server, extras: Extras) -> Host {
    Host {
        group: extras.group,
        run: extras.run,
        note: extras.note,
        route: extras.route,
        ..kept(server)
    }
}

/// 远程页打开的表单多出来的几样。
struct SshSide {
    /// 窗口的那台电脑（本机是 [`LOCAL`]）：主机保存在它上面，由它发起连接
    home: String,
    group: Option<String>,
    /// 连接后运行的快捷命令（它的 id）
    run: Option<String>,
    note: Entity<InputState>,
    /// 密钥（[`fr_core::store::Key::id`]）；None 沿用分组的，再没有照 ssh 自己的
    key: Option<String>,
    /// 连接路径；None 沿用分组的，再没有自动
    route: Option<String>,
    /// 改已有的：载入表单时分组、连接后运行、备注的样子
    base: Extras,
    /// 添加时试着连的那一次
    probe: Probe,
    probing: Option<Task<()>>,
}

/// 添加远程页的主机时，试着连到哪了。
pub(crate) enum Probe {
    Idle,
    /// 已经登录上几台
    Running(u32),
    Failed(SharedString),
    Ready,
}

/// 开主机 `id` 的第一个终端，看连不连得上：到哪一步了告诉 `heard`，它回 false 就不看了。连上的会话留在那台电脑上。
/// `secrets` 是这次填的密码。
pub(crate) async fn try_term(
    conn: Arc<Connection>,
    id: &str,
    secrets: BTreeMap<String, String>,
    mut heard: impl FnMut(Probe) -> bool,
) {
    let mut stream = conn.ssh_open(&fr_core::protocol::SshOpen {
        host: id.into(),
        key: format!("{SSH_KEY}{id}"),
        cols: 80,
        rows: 24,
        secrets,
        quiet: true,
        ..Default::default()
    });
    while let Some(item) = stream.next().await {
        let probe = match item {
            Ok(TermItem::Ssh(brief)) if brief.connected => Probe::Ready,
            Ok(TermItem::Ssh(brief)) => match brief.reason {
                Some(reason) => Probe::Failed(reason.into()),
                None => Probe::Running(brief.stage),
            },
            Ok(TermItem::Exited(_) | TermItem::Lagging) => break,
            Ok(_) => continue,
            Err(err) => Probe::Failed(format!("{err:#}").into()),
        };
        // 连上了、连不上：到此为止
        let running = matches!(probe, Probe::Running(_));
        if !heard(probe) || !running {
            return;
        }
    }
    // 没报原因就结束了
    heard(Probe::Failed(tr("连接已关闭").into()));
}

/// 选分组的下拉里「新建分组…」做的：问名称，建在 `parent` 下面，建好交给 `made`。
pub(crate) fn new_group(
    app: Entity<AppState>,
    home: String,
    parent: Option<String>,
    made: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Rc<dyn Fn(&mut Window, &mut App)> {
    let made = Rc::new(made);
    Rc::new(move |window, cx| {
        let (app, home, parent, made) = (app.clone(), home.clone(), parent.clone(), made.clone());
        ui::ask_name(
            tr("新建分组"),
            tr("例如「生产」"),
            String::new(),
            tr("创建"),
            false,
            None,
            window,
            cx,
            move |name, window, cx| {
                let added =
                    app.update(cx, |app, cx| app.add_group(&home, name, parent.clone(), cx));
                if let Some(id) = added {
                    made(id, window, cx);
                }
            },
        );
    })
}

/// 表单页右边的卡片要画的：目标、沿路的跳板机。
pub(crate) struct Outline {
    /// 填了的名字，没填是主机地址；地址也没填是空的
    pub(crate) name: SharedString,
    /// `用户名@地址[:端口]`
    pub(crate) address: SharedString,
    /// 经的那台：名字、说明（已固定、预计）；直连的没有
    pub(crate) via: Option<(SharedString, SharedString)>,
    /// 依次经过的跳板机的名字
    pub(crate) jumps: Vec<SharedString>,
    /// 连到一半：已经登录上几台
    pub(crate) stage: Option<u32>,
}

/// 密码、口令那一格在它的表单里的编号
const SECRET: &str = "secret";

/// 填密码、口令的那一格。`saved` 是存着的（引用的写从哪取），没存是 None。
fn secret_cell(label: &str, saved: Option<&Option<SecretRef>>) -> FormCell {
    FormCell {
        id: SECRET.to_string(),
        label: label.to_string(),
        kind: "secret".to_string(),
        stored: saved.is_some(),
        from: saved.and_then(|from| from.as_ref()).map(|one| FormSecret {
            from: one.from.clone(),
            name: one.name.clone(),
        }),
        placeholder: match saved {
            Some(_) => tr("留空保留原值"),
            None => tr("留空则在连接时输入"),
        }
        .to_string(),
        ..FormCell::default()
    }
}

/// 存着的密码、口令还能不能给改过的设置用：密码只对原来的地址（用户、主机、端口）作数，私钥口令
/// 只对原来的私钥文件作数。
fn same_secret_binding(old: &Server, new: &Server) -> bool {
    match new.auth {
        Auth::Password => new.destination == old.destination,
        Auth::Key => new.identity_file == old.identity_file,
    }
}

/// 粘进主机地址的一整串拆成主机、用户名、端口：`用户名@地址`、`地址:端口`、`ssh://…`，和
/// `ssh 用户名@地址 -p 端口` 这样的整条命令（VPS 控制台里常这样给）。只有主机、拆不出别的，或者认不
/// 出来的（带别的选项、后面跟着命令）返回 None，原样留着。
fn split_pasted(text: &str) -> Option<Target> {
    let text = text.trim();
    let mut port = None;
    let mut destination = text;
    if let Some(args) = text.strip_prefix("ssh ") {
        let mut found = None;
        let mut words = args.split_whitespace();
        while let Some(word) = words.next() {
            match word.strip_prefix("-p") {
                Some("") => port = Some(words.next()?),
                Some(digits) if digits.chars().all(|c| c.is_ascii_digit()) => port = Some(digits),
                _ if word.starts_with('-') || found.is_some() => return None,
                _ => found = Some(word),
            }
        }
        destination = found?;
    }
    if destination.is_empty() || !Target::well_formed(destination) {
        return None;
    }
    let mut target = Target::parse(destination);
    if let Some(port) = port {
        target.port = port.to_string();
    }
    let split = !target.user.is_empty() || !target.port.is_empty() || destination != text;
    (split && !target.host.is_empty() && (target.port.is_empty() || target.port_ok()))
        .then_some(target)
}

/// 「跳板机」下拉里的一项。
#[derive(Clone)]
pub(crate) struct JumpChoice {
    id: String,
    name: SharedString,
    destination: SharedString,
    /// 从本机到这台要先经过的跳板机的名字（它自己也经跳板机连接时才有）
    via: Vec<SharedString>,
}

/// 电脑 `home` 的远程页主机里能当主机 `id` 的跳板机的：别的、用 SSH 连的，而且不经这台连接（不然绕圈）。
pub(crate) fn ssh_jump_choices(app: &AppState, home: &str, id: &str) -> Vec<JumpChoice> {
    (app.ssh_hosts(home).into_iter())
        .filter(|host| can_jump_ssh(app, home, id, host))
        .map(|host| JumpChoice {
            via: app.ssh_jumps(home, &host.id),
            id: host.id,
            name: host.name.into(),
            destination: host.destination.into(),
        })
        .collect()
}

fn can_jump_ssh(app: &AppState, home: &str, id: &str, jump: &Host) -> bool {
    let around = |(_, via): (Host, Vec<Host>)| via.iter().any(|host| host.id == id);
    let route = app.ssh_store(home).host_route(&jump.id);
    jump.connect.is_none() && jump.id != id && route.is_ok_and(|route| !around(route))
}

/// 主机 `me` 放在分组 `group` 里，跳板机不选时沿用的：那台的 id、名称，给它的分组的名称。没给的、就是它自己的没有。
fn group_jump(
    app: &AppState,
    home: &str,
    group: Option<&str>,
    me: &str,
) -> Option<(String, SharedString, String)> {
    let groups = app.ssh_groups(home);
    let (id, from) = GroupTree(&groups).value(group?, GroupField::Jump)?;
    if id == me {
        return None;
    }
    let host = app.ssh_host(home, id);
    let name = host.map_or_else(|| id.to_string(), |host| host.name);
    Some((id.to_string(), name.into(), from.name.clone()))
}

/// 「跳板机」不选的那一项：沿用分组给的，或者直接连接。
pub(crate) fn no_jump(app: &AppState, home: &str, group: Option<&str>, me: &str) -> SharedString {
    match group_jump(app, home, group, me) {
        Some((_, name, group)) => tf!("沿用分组：{value}（{group}）", value = name, group).into(),
        None => tr("直接连接").into(),
    }
}

/// 选跳板机的下拉：`none` 是不选的那一项，`listed` 是能选的那一类叫什么。
pub(crate) fn jump_picker(
    choices: Vec<JumpChoice>,
    now: Option<String>,
    none: SharedString,
    listed: &'static str,
    pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let muted = cx.theme().muted_foreground;
    let chosen = (now.as_deref()).and_then(|id| choices.iter().find(|choice| choice.id == id));
    let shown = match chosen {
        Some(choice) => h_flex()
            .gap_2()
            .min_w_0()
            .child(div().flex_none().child(choice.name.clone()))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(fr_ui::fonts::mono())
                    .text_xs()
                    .text_color(muted)
                    .child(choice.destination.clone()),
            ),
        None => h_flex().child(none.clone()),
    };
    let pick = std::rc::Rc::new(pick);
    ui::field_button(Button::new("jump"), cx)
        .w_full()
        .child(shown)
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, cx| {
            let muted = cx.theme().muted_foreground;
            let choose = |to: Option<String>| {
                let pick = pick.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    pick(to.clone(), window, cx)
                }
            };
            let mut menu = menu.min_w(px(440.)).item(
                PopupMenuItem::new(none.clone())
                    .checked(now.is_none())
                    .on_click(choose(None)),
            );
            if choices.is_empty() {
                return menu.separator().label(tr("暂无可选主机"));
            }
            menu = menu.separator().label(listed);
            for choice in &choices {
                let (name, destination) = (choice.name.clone(), choice.destination.clone());
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex().gap_3().child(name.clone()).child(
                            div()
                                .font_family(fr_ui::fonts::mono())
                                .text_xs()
                                .text_color(muted)
                                .child(destination.clone()),
                        )
                    })
                    .checked(now.as_deref() == Some(&choice.id))
                    .on_click(choose(Some(choice.id.clone()))),
                );
            }
            menu
        })
}

/// 表单的一行：左边名称，右边填的地方，下面可以带一句话、一个小按钮。
pub(crate) fn field(
    label: &'static str,
    aside: Option<AnyElement>,
    body: impl IntoElement,
    cx: &App,
) -> Div {
    lay::form_row(label, v_flex().gap(px(5.)).child(body).children(aside), cx)
}

/// 换一种连接方式时带过去的。
#[derive(Clone, Default)]
pub(crate) struct Carry {
    pub(crate) host: String,
    pub(crate) user: String,
    pub(crate) name: String,
    pub(crate) group: Option<String>,
    pub(crate) note: String,
}

pub struct HostForm {
    app: Entity<AppState>,
    mode: Mode,
    address: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    name: Entity<InputState>,
    key_file: Entity<InputState>,
    /// 密码、口令各是只有一格的插件表单：能写成密钥来源里的一条（见 [`secret_cell`]）
    passphrase: Entity<PluginForm>,
    password: Entity<PluginForm>,
    start_dir: Entity<InputState>,
    auth: Auth,
    /// 密钥登录时私钥文件、口令两格摆出来了（没指定私钥文件时只有一句「使用默认密钥」）
    key_open: bool,
    /// 跳板机：另一台已配置的主机的 id
    jump: Option<String>,
    forward_agent: bool,
    auto_connect: bool,
    advanced: bool,
    /// 改已有的：载入表单时那台的设置。多窗口里另一个窗口改了以后，保存只套本表单改过的字段
    baseline: Option<Server>,
    /// 每次载入加一：后台读到的存着的凭据状态只认最新一次载入的
    load_gen: u64,
    /// `~/.ssh/config` 里的主机别名，后台读
    ssh_hosts: Vec<String>,
    /// 改已有的：它存着的密码或口令是什么情况
    saved: Saved,
    /// 窗口那台主机断着，没问成：重新连上再问
    unread: bool,
    /// 存的是引用：从哪个来源取哪一条
    from: Option<SecretRef>,
    /// 没填对时的提示
    problem: Option<SharedString>,
    /// 添加时：已经存下、正在连或者连过的那台
    added: Option<String>,
    /// 添加管理的主机时：它可连接其他主机，见 [`fr_front::roll`]
    can_login: bool,
    /// 按钮画在外面那一页的顶上（见 [`Self::render_buttons`]）
    pub(crate) apart: bool,
    /// 主机地址那一格上次有几个字：一下子多出几个字的是粘贴进来的（见 [`split_pasted`]）
    address_len: usize,
    /// 远程页打开的表单
    ssh: Option<SshSide>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<HostFormEvent> for HostForm {}

impl HostForm {
    pub fn new(
        app: Entity<AppState>,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(app, mode, None, window, cx)
    }

    /// 远程页的表单：主机保存在电脑 `home` 的远程页主机表里。
    pub(crate) fn for_ssh(
        app: Entity<AppState>,
        home: String,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(app, mode, Some(home), window, cx)
    }

    fn build(
        app: Entity<AppState>,
        mode: Mode,
        home: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |masked: bool| cx.new(|cx| InputState::new(window, cx).masked(masked));
        let (address, port, user, name) = (input(false), input(false), input(false), input(false));
        let (key_file, start_dir, note) = (input(false), input(false), input(false));
        let from = home.clone().unwrap_or_else(|| LOCAL.to_string());
        let mut secret = |label: &str| {
            let cells = vec![secret_cell(label, None)];
            cx.new(|cx| {
                PluginForm::of_cells(cells, Layout::Page, window, cx)
                    .gone(tr("留空则在连接时输入"))
                    .on_host(&app, &from, None, true, cx)
            })
        };
        let (passphrase, password) = (secret(tr("私钥口令")), secret(tr("密码")));
        let mut subscriptions = vec![cx.observe_in(&app, window, |this, _, window, cx| {
            this.refresh(window, cx);
            cx.notify();
        })];
        // 添加页被换走、窗口关了：没连上的那台不留（连得上才算添加）
        subscriptions.push(cx.on_release(|this, cx| {
            if matches!(this.mode, Mode::Add) && !matches!(this.step(cx), Step::Ready(_)) {
                this.discard(cx);
            }
        }));
        for field in [&address, &port, &user, &name, &key_file, &start_dir, &note] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, field, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => {
                        this.problem = None;
                        if field.entity_id() == this.address.entity_id() {
                            this.address_changed(window, cx);
                        }
                        cx.notify();
                    }
                    _ => {}
                },
            ));
        }
        for form in [&passphrase, &password] {
            subscriptions.push(cx.subscribe(form, |this, _, _: &Changed, cx| {
                this.problem = None;
                cx.notify();
            }));
            subscriptions.push(cx.subscribe_in(
                form,
                window,
                |this, _, _: &Entered, window, cx| this.submit(window, cx),
            ));
        }
        // 新加的默认用密码登录（VPS 控制台给的多半是密码），启动时自动连接
        let old = match &mode {
            Mode::Edit(id) => lookup(app.read(cx), home.as_deref(), id).unwrap_or_default(),
            Mode::Add => Server {
                auth: Auth::Password,
                ..Server::default()
            },
        };
        let ssh = home.map(|home| SshSide {
            home,
            group: None,
            run: None,
            note,
            key: None,
            route: None,
            base: Extras::default(),
            probe: Probe::Idle,
            probing: None,
        });
        let mut this = Self {
            app,
            mode,
            address,
            port,
            user,
            name,
            key_file,
            passphrase,
            password,
            start_dir,
            auth: old.auth,
            key_open: false,
            jump: None,
            forward_agent: false,
            auto_connect: true,
            advanced: false,
            baseline: None,
            load_gen: 0,
            unread: false,
            ssh_hosts: Vec::new(),
            saved: Saved::Absent,
            from: None,
            problem: None,
            added: None,
            can_login: false,
            apart: false,
            address_len: 0,
            ssh,
            _subscriptions: subscriptions,
        };
        this.load(&old, window, cx);
        // ~/.ssh/config 是这台电脑的：别的主机的窗口里由那台发起连接，不列
        if this.remote_home().is_none() {
            let reading = cx
                .background_executor()
                .spawn(async { fr_core::ssh::user_config_hosts() });
            cx.spawn(async move |this, cx| {
                let hosts = reading.await;
                this.update(cx, |this, cx| {
                    this.ssh_hosts = hosts;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        this
    }

    /// 窗口的那台电脑（不是远程页的表单时是本机）。
    fn home(&self) -> &str {
        self.ssh.as_ref().map_or(LOCAL, |ssh| ssh.home.as_str())
    }

    /// 别的主机的窗口里的表单：是哪台。主机、密钥、密码都在它上面。
    fn remote_home(&self) -> Option<&str> {
        Some(self.home()).filter(|home| *home != LOCAL)
    }

    /// 远程页的表单：分组、连接后运行、备注现在填的。
    fn extras(&self, cx: &App) -> Extras {
        let Some(ssh) = &self.ssh else {
            return Extras::default();
        };
        let note = ssh.note.read(cx).value().trim().to_string();
        Extras {
            group: ssh.group.clone(),
            run: ssh.run.clone(),
            note: (!note.is_empty()).then_some(note),
            route: ssh.route.clone(),
        }
    }

    /// 远程页的表单改已有的：那几样现在存着的。
    fn stored_extras(&self, cx: &App) -> Extras {
        let (Some(ssh), Mode::Edit(id)) = (&self.ssh, &self.mode) else {
            return Extras::default();
        };
        let host = self.app.read(cx).ssh_host(&ssh.home, id);
        host.as_ref().map(Extras::of).unwrap_or_default()
    }

    /// 改已有的：它现在存着的设置。
    fn stored(&self, cx: &App) -> Option<Server> {
        let Mode::Edit(id) = &self.mode else {
            return None;
        };
        let home = self.ssh.as_ref().map(|ssh| ssh.home.as_str());
        lookup(self.app.read(cx), home, id)
    }

    /// 远程页的表单：填的 `server` 连同分组（照表单里现在选的）套上分组默认值以后的样子，密码、
    /// 口令对它作数（同 kuaid、开终端时取的时候）。管理的主机原样返回。
    fn bound(&self, server: &Server, cx: &App) -> Server {
        let Some(ssh) = &self.ssh else {
            return server.clone();
        };
        let extras = (self.extras(cx)).merged(&ssh.base, self.stored_extras(cx));
        (self.app.read(cx)).ssh_bound(&ssh.home, &ssh_host(server, extras))
    }

    /// 同 [`Self::bound`]，用的是存着的分组（存着的设置 `stored` 对哪种登录作数）。
    fn bound_stored(&self, stored: &Server, cx: &App) -> Server {
        let Some(ssh) = &self.ssh else {
            return stored.clone();
        };
        let host = ssh_host(stored, self.stored_extras(cx));
        self.app.read(cx).ssh_bound(&ssh.home, &host)
    }

    /// `jump` 能不能当主机 `id` 的跳板机：是同一张表里的另一台主机（管理的主机、远程页的主机各选
    /// 各的），而且不经这台连接（不然绕圈）。
    fn can_jump(&self, id: &str, jump: &str, cx: &App) -> bool {
        let app = self.app.read(cx);
        if self.ssh.is_none() {
            return app.settings.can_jump(id, jump);
        }
        let host = app.ssh_host(self.home(), jump);
        host.is_some_and(|host| can_jump_ssh(app, self.home(), id, &host))
    }

    /// 问 `old` 存着的密码、口令是什么情况，写在那一格上。
    fn read_secret(&mut self, old: &Server, window: &mut Window, cx: &mut Context<Self>) {
        self.load_gen += 1;
        let generation = self.load_gen;
        let (server, shown) = (old.clone(), old.clone());
        // 远程页的主机：密码存在窗口那台电脑的 kuaid 上，问它；连不上就按「不知道」
        let conn = self.app.read(cx).ssh_conn(self.home());
        self.unread = self.ssh.is_some() && conn.is_none();
        let reading = match (self.ssh.is_some(), conn) {
            // 管理的主机：密码在本机的 kuaid 那里，问它；问不了按「不知道」
            (false, _) => {
                let asking =
                    (self.app).update(cx, |app, cx| app.host_secret_status(&server.id, cx));
                cx.background_executor().spawn(async move {
                    let Ok(one) = asking.await else {
                        return (Saved::Unknown, None);
                    };
                    let saved = match one.status {
                        SecretStatus::Usable => Saved::Usable,
                        SecretStatus::Stale => Saved::Stale,
                        SecretStatus::Absent => Saved::Absent,
                        SecretStatus::Unknown => Saved::Unknown,
                    };
                    (saved, one.from)
                })
            }
            (true, None) => Task::ready((Saved::Unknown, None)),
            (true, Some(conn)) => {
                let listing = conn.ssh_kept();
                cx.background_executor().spawn(async move {
                    match listing.await {
                        Ok(mut list) if list.items.contains(&server.id) => {
                            let refs = list.refs.remove(&server.id);
                            (Saved::Usable, refs.and_then(|mut refs| refs.remove("")))
                        }
                        Ok(_) => (Saved::Absent, None),
                        Err(_) => (Saved::Unknown, None),
                    }
                })
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let (saved, from) = reading.await;
            this.update_in(cx, |this, window, cx| {
                if this.load_gen == generation {
                    (this.saved, this.from) = (saved, from);
                    this.show_saved(&shown, window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 表单填成 `old` 的样子（打开时、「放弃修改」、保存以后）。
    fn load(&mut self, old: &Server, window: &mut Window, cx: &mut Context<Self>) {
        let editing = matches!(self.mode, Mode::Edit(_));
        self.baseline = editing.then(|| old.clone());
        let target = Target::parse(&old.destination);
        // 存没存要问（本机的 kuaid、窗口那台主机的 kuaid）：问回来以前按「不知道」处理（保存时留着
        // 原值）
        self.saved = match editing {
            true => Saved::Unknown,
            false => Saved::Absent,
        };
        // 远程页多出来的几样：照它现在存着的
        let extras = self.stored_extras(cx);
        if let Some(ssh) = &mut self.ssh {
            ssh.group = extras.group.clone();
            ssh.run = extras.run.clone();
            ssh.route = extras.route.clone();
            let note = extras.note.clone().unwrap_or_default();
            ssh.note
                .update(cx, |state, cx| state.set_value(note, window, cx));
            ssh.base = extras.clone();
            // 远程页的主机：密钥写作 `key:<id>`（见 `kept`）
            ssh.key = (old.identity_file.as_deref())
                .and_then(|file| file.strip_prefix("key:"))
                .map(str::to_string);
        }
        if editing {
            self.read_secret(old, window, cx);
        }
        self.auth = old.auth;
        self.jump = old
            .jump
            .clone()
            .filter(|jump| self.can_jump(&old.id, jump, cx));
        self.forward_agent = old.forward_agent;
        self.auto_connect = !old.manual_connect;
        let key = match self.ssh {
            Some(_) => String::new(),
            None => old.identity_file.clone().unwrap_or_default(),
        };
        let start_dir = old.start_dir.clone().unwrap_or_default();
        self.key_open = !key.is_empty();
        // 改一台这几项不是默认值的主机时展开着，免得看不到它设了什么
        self.advanced = editing
            && (self.jump.is_some()
                || !start_dir.is_empty()
                || old.forward_agent
                || old.manual_connect
                || extras.run.is_some()
                || extras.note.is_some()
                || extras.route.is_some());
        self.problem = None;
        self.address_len = target.host.chars().count();
        let user_hint = self.user_hint(cx);
        let key_hint = tr("留空则使用默认密钥和 ssh-agent").into();
        let address_hint = self.address_hint(cx);
        let mut set = |input: &Entity<InputState>, value: &str, hint: SharedString| {
            input.update(cx, |state, cx| {
                state.set_placeholder(hint, window, cx);
                state.set_value(value.to_string(), window, cx);
            });
        };
        set(&self.address, &target.host, address_hint.into());
        set(&self.port, &target.port, tr("默认 22").into());
        set(&self.user, &target.user, user_hint);
        set(&self.name, &old.name, tr("留空使用主机地址").into());
        set(&self.key_file, &key, key_hint);
        set(&self.start_dir, &start_dir, tr("留空则为主目录").into());
        drop(set);
        // 存没存还没问回来：先照上次问到的写着
        for form in [&self.passphrase, &self.password] {
            form.update(cx, |form, cx| form.reset(window, cx));
        }
        cx.notify();
    }

    /// 密码、口令两格写上存着的：可用的写「留空保留原值」，是引用的写从哪取的哪一条。
    fn show_saved(&self, old: &Server, window: &mut Window, cx: &mut Context<Self>) {
        for (form, auth, label) in [
            (&self.passphrase, Auth::Key, tr("私钥口令")),
            (&self.password, Auth::Password, tr("密码")),
        ] {
            let stored = self.saved == Saved::Usable && auth == old.auth;
            let cell = secret_cell(label, stored.then_some(&self.from));
            let reader = self.reader(&old.id);
            form.update(cx, |form, cx| {
                form.reads(reader);
                form.refill(vec![cell], window, cx)
            });
        }
    }

    /// 主机 `id` 存着的那条点「显示」时怎么读。
    fn reader(&self, id: &str) -> Reader {
        let (app, home, id) = (self.app.clone(), self.home().to_string(), id.to_string());
        let own = self.ssh.is_none();
        Rc::new(move |_, cx| {
            app.update(cx, |app, cx| match own {
                true => app.host_secret_show(&id, cx),
                false => app.ssh_secret_show(&home, &id, "", cx),
            })
        })
    }

    /// 填着的密码是点「显示」读出来的，没有改过。
    fn only_seen(&self, secret: &str, cx: &App) -> bool {
        let form = match self.auth {
            Auth::Key => &self.passphrase,
            Auth::Password => &self.password,
        };
        form.read(cx).is_seen(SECRET, secret)
    }

    /// 现在这种登录方式的那一格填的密码（写成引用的是引用的文字），和点没点「清除」：存着的不要了。
    fn secret(&self, cx: &App) -> (String, bool) {
        let form = match self.auth {
            Auth::Key => &self.passphrase,
            Auth::Password => &self.password,
        };
        let text = form.read(cx).typed(cx).remove(SECRET).unwrap_or_default();
        match text == fr_front::form::form_cleared() {
            true => (String::new(), true),
            false => (text, false),
        }
    }

    /// 现在这一格是从密钥来源取的：存的只是条目名称。
    fn picked(&self, cx: &App) -> bool {
        let old = self.stored(cx).map(|old| old.auth);
        match self.secret(cx) {
            (_, true) => false,
            (text, _) if text.is_empty() => {
                self.saved == Saved::Usable && old == Some(self.auth) && self.from.is_some()
            }
            (text, _) => SecretRef::read(&text).is_some(),
        }
    }

    /// 设置在别处（另一个窗口）变了：表单没动过就重新载入，动过的保留，保存时只套改过的字段。
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = self.stored(cx) else {
            return;
        };
        let Some(base) = &self.baseline else {
            return;
        };
        let base_extras = (self.ssh.as_ref()).map(|ssh| ssh.base.clone());
        let base_extras = base_extras.unwrap_or_default();
        let changed = *base != now || base_extras != self.stored_extras(cx);
        if changed && !self.differs(base, &base_extras, cx) {
            self.load(&now, window, cx);
        } else if self.unread && self.app.read(cx).ssh_conn(self.home()).is_some() {
            self.read_secret(&now, window, cx);
        }
    }

    /// 改的是哪台（添加时是已经存下的那台，还没存是空的）。
    fn id(&self) -> String {
        match &self.mode {
            Mode::Edit(id) => id.clone(),
            Mode::Add => self.added.clone().unwrap_or_default(),
        }
    }

    /// 添加时已经存下的那台。
    pub(crate) fn added(&self) -> Option<&String> {
        self.added.as_ref()
    }

    /// 改选连接方式时带走的：地址里写了整串 `用户名@地址:端口` 的拆开。
    pub(crate) fn carry(&self, cx: &App) -> Carry {
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let (address, user) = (read(&self.address), read(&self.user));
        let split = split_pasted(&address);
        let extras = self.extras(cx);
        Carry {
            host: (split.as_ref()).map_or_else(|| address.trim().into(), |at| at.host.clone()),
            user: (split.map(|at| at.user).filter(|user| !user.is_empty())).unwrap_or(user),
            name: read(&self.name),
            group: extras.group,
            note: extras.note.unwrap_or_default(),
        }
    }

    pub(crate) fn set_carry(&mut self, carry: Carry, window: &mut Window, cx: &mut Context<Self>) {
        self.address_len = carry.host.chars().count();
        let note = self.ssh.as_ref().map(|ssh| ssh.note.clone());
        let mut set = |input: &Entity<InputState>, value: String| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        };
        set(&self.address, carry.host);
        set(&self.user, carry.user);
        set(&self.name, carry.name);
        if let Some(note) = note {
            set(&note, carry.note);
        }
        self.set_ssh_group(carry.group, window, cx);
    }

    pub(crate) fn common(&self, cx: &App) -> Common {
        Common {
            name: self.name.read(cx).value().to_string(),
            start_dir: self.start_dir.read(cx).value().to_string(),
            auto_connect: self.auto_connect,
        }
    }

    pub(crate) fn set_common(
        &mut self,
        common: Common,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (input, text) in [
            (&self.name, common.name),
            (&self.start_dir, common.start_dir),
        ] {
            input.update(cx, |state, cx| state.set_value(text, window, cx));
        }
        self.auto_connect = common.auto_connect;
        cx.notify();
    }

    pub(crate) fn focus_address(&self, window: &mut Window, cx: &mut App) {
        self.address.focus_handle(cx).focus(window, cx);
    }

    /// 主机地址变了：一下子多出几个字的是粘贴进来的，整串的 `用户名@地址:端口` 拆进各格。一个字
    /// 一个字敲的不拆（敲到一半就拆，后面的字会落到错的格里），保存时照样认。
    fn address_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.address.read(cx).value().to_string();
        let count = now.chars().count();
        let pasted = count >= self.address_len + 2;
        self.address_len = count;
        if !pasted {
            return;
        }
        let Some(target) = split_pasted(&now) else {
            return;
        };
        self.address_len = target.host.chars().count();
        let mut set = |input: &Entity<InputState>, value: String| {
            input.update(cx, |state, cx| state.set_value(value, window, cx));
        };
        set(&self.address, target.host);
        if !target.user.is_empty() {
            set(&self.user, target.user);
        }
        if !target.port.is_empty() {
            set(&self.port, target.port);
        }
    }

    /// 把表单里填的读成一台主机，连同这次填的密码或口令；没填对就是该提示的那句话。`check_files`：
    /// 私钥文件在不在也查（只在要用它的时候查，画界面时不查）。
    fn collect(&self, check_files: bool, cx: &App) -> Result<(Server, String), SharedString> {
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let (host, user, port) = (read(&self.address), read(&self.user), read(&self.port));
        // 主机地址那一格里写了整个 user@host:端口 的也认；单独填了的用户名、端口优先。解释不了的
        // 部分不悄悄丢掉，让用户改
        if !host.trim().is_empty() && !Target::well_formed(&host) {
            return Err(tr("主机地址格式不正确").into());
        }
        let mut target = Target::parse(&host);
        if !user.trim().is_empty() {
            target.user = user.trim().to_string();
        }
        if !port.trim().is_empty() {
            target.port = port.trim().to_string();
        }
        if target.host.is_empty() {
            return Err(tr("请填写主机").into());
        }
        if !target.port.is_empty() && !target.port_ok() {
            return Err(tr("端口须为 1～65535 的整数").into());
        }
        let key = match &self.ssh {
            Some(ssh) => ssh
                .key
                .as_ref()
                .map_or_else(String::new, |id| format!("key:{id}")),
            None => read(&self.key_file).trim().to_string(),
        };
        if check_files && self.ssh.is_none() && self.auth == Auth::Key && !key.is_empty() {
            if key.to_lowercase().ends_with(".pub") {
                return Err(tr("请选择私钥文件（非 .pub）").into());
            }
            // ~ 开头的由 ssh 自己展开，这里不查；别的主机的窗口里私钥在那台上，这里查不了
            let here = self.remote_home().is_none();
            if here && !key.starts_with('~') && !std::path::Path::new(&key).is_file() {
                return Err(tr("未找到私钥文件").into());
            }
        }
        // 密码原样用，不去掉两头的空格
        let (secret, _) = self.secret(cx);
        let name = match read(&self.name).trim() {
            "" => target.default_name(),
            name => name.to_string(),
        };
        let start_dir = read(&self.start_dir).trim().to_string();
        let server = Server {
            id: self.id(),
            name,
            destination: target.compose(),
            forward_agent: self.forward_agent,
            auth: self.auth,
            // 换成密码登录时填过的私钥文件留着，换回来还在
            identity_file: (!key.is_empty()).then_some(key),
            jump: self.jump.clone(),
            start_dir: (!start_dir.is_empty()).then_some(start_dir),
            manual_connect: !self.auto_connect,
            // 上次打开的目录、映射、停用、它是哪台电脑不在这张表单里，`update_server` 留着原来的
            ..Server::default()
        };
        Ok((server, secret))
    }

    /// 表单页右边的卡片要画的（见 [`Outline`]）。
    pub(crate) fn outline(&self, cx: &App) -> Outline {
        let (name, address) = match self.collect(false, cx) {
            Ok((server, _)) => (
                server.name.into(),
                crate::ssh::where_text(&server.destination).into(),
            ),
            Err(_) => Default::default(),
        };
        // 没选跳板机的：经分组给的
        let jump = (self.jump.clone()).or_else(|| self.inherited_jump(cx).map(|(id, ..)| id));
        let jumps = (jump.as_deref())
            .and_then(|id| {
                self.jump_choices(cx)
                    .into_iter()
                    .find(|choice| choice.id == id)
            })
            .map(|choice| {
                let mut names = choice.via;
                names.push(choice.name);
                names
            })
            .unwrap_or_default();
        let stage = match self.ssh.as_ref().map(|ssh| &ssh.probe) {
            Some(Probe::Running(stage)) => Some(*stage),
            _ => None,
        };
        Outline {
            name,
            address,
            via: self.route_via(cx),
            jumps,
            stage,
        }
    }

    /// 同 [`Self::collect`]，没填对时把提示写到表单上。
    fn collect_or_show(&mut self, cx: &mut Context<Self>) -> Option<(Server, String)> {
        match self.collect(true, cx) {
            Ok(read) => {
                self.problem = None;
                Some(read)
            }
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                None
            }
        }
    }

    /// 表单上现在的样子：填的（没填对的是 None）、远程页多出来的、点没点「清除」。
    fn filled(&self, cx: &App) -> (Option<(Server, String)>, Extras, bool) {
        let fields = self.collect(false, cx).ok();
        (fields, self.extras(cx), self.secret(cx).1)
    }

    /// 改已有的：表单和存着的设置不一样了。
    pub(crate) fn dirty(&self, cx: &App) -> bool {
        let extras = self.stored_extras(cx);
        (self.stored(cx)).is_some_and(|old| self.differs(&old, &extras, cx))
    }

    /// 表单和 `old`、`extras`（远程页多出来的几样）不一样（密码、口令填了或点了清除也算）。
    fn differs(&self, old: &Server, extras: &Extras, cx: &App) -> bool {
        if self.secret(cx).1 || self.extras(cx) != *extras {
            return true;
        }
        match self.collect(false, cx) {
            Err(_) => true,
            Ok((new, secret)) => {
                !(secret.is_empty() || self.only_seen(&secret, cx))
                    || new.name != old.name
                    || new.destination != old.destination
                    || new.forward_agent != old.forward_agent
                    || new.auth != old.auth
                    || new.identity_file != old.identity_file
                    || new.jump != old.jump
                    || new.start_dir != old.start_dir
                    || new.manual_connect != old.manual_connect
            }
        }
    }

    /// 存、删这台主机的密码或口令。管理的主机：交给本机的 kuaid（它只给名单里的主机存，这边刚改的
    /// 名单它先收到）。远程页的主机：存在窗口那台电脑的 kuaid 上，主机表先落到那边再存（它也只给表里
    /// 的主机存）。出错时是给用户看的那句话。
    fn secret_task(
        &self,
        server: &Server,
        job: SecretJob,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        if self.ssh.is_none() {
            let kind = match server.auth {
                Auth::Password => SecretKind::Password,
                Auth::Key => SecretKind::Passphrase,
            };
            // 不作数了的：名单里移除的它自己会删，这里删的是改了地址、登录方式留下的；删不了不用说
            let (secret, quiet) = match job {
                SecretJob::Keep => return Task::ready(Ok(())),
                SecretJob::Save(secret) => (Some(secret), false),
                SecretJob::Forget => (None, false),
                SecretJob::Drop => (None, true),
            };
            let saving = secret.is_some();
            let doing = self.app.update(cx, |app, cx| match secret {
                // 照表单上填的那种登录存：期间别处改了地址的不存给新地址
                Some(secret) => {
                    let binding = server.binding();
                    app.set_host_secret(&server.id, secret, Some(kind), Some(binding), cx)
                }
                None => app.delete_host_secret(&server.id, cx),
            });
            return cx.background_executor().spawn(async move {
                match doing.await {
                    Ok(()) => Ok(()),
                    Err(_) if quiet => Ok(()),
                    Err(err) if saving => Err(tf!("密码保存失败：{err}。连接时请重新输入。", err)),
                    Err(err) => Err(tf!("清除保存的密码失败：{err}", err)),
                }
            });
        }
        let home = self.home().to_string();
        let secret = match job {
            SecretJob::Keep => return Task::ready(Ok(())),
            SecretJob::Save(secret) => Some(secret),
            SecretJob::Forget | SecretJob::Drop => None,
        };
        let app = self.app.read(cx);
        let Some(conn) = app.ssh_conn(&home) else {
            let name = app.machine_name(&home);
            return Task::ready(Err(tf!("{name} 未连接，无法修改。", name = name.as_ref())));
        };
        let synced = self.app.update(cx, |app, _| app.synced(&home));
        let id = server.id.clone();
        cx.background_executor().spawn(async move {
            synced.await;
            let saved = conn.ssh_secret(&id, secret.as_deref()).await;
            saved.map(drop).map_err(|err| {
                let err = format!("{err:#}");
                match secret.is_some() {
                    true => tf!("密码保存失败：{err}。连接时请重新输入。", err),
                    false => tf!("清除保存的密码失败：{err}", err),
                }
            })
        })
    }

    /// 回车：添加时是「连接」，改已有的是「保存」。
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Add => self.connect(cx),
            Mode::Edit(_) if self.dirty(cx) => self.save(window, cx),
            Mode::Edit(_) => {}
        }
    }

    // ---- 添加 ----

    /// 走到哪一步了。
    pub(crate) fn step(&self, cx: &App) -> Step {
        let Some(id) = &self.added else {
            return Step::Form;
        };
        let app = self.app.read(cx);
        // 远程页的主机：表单自己试着连的那一次
        if let Some(ssh) = &self.ssh {
            return match &ssh.probe {
                Probe::Idle => Step::Connecting(tr("正在连接…").into()),
                Probe::Running(stage) => {
                    let jumps = app.ssh_jumps(&ssh.home, id);
                    Step::Connecting(match jumps.get(*stage as usize) {
                        Some(name) => tf!("正在连接跳板机 {name}…", name = name.as_ref()).into(),
                        None => tr("正在连接…").into(),
                    })
                }
                Probe::Failed(err) => Step::Failed(err.clone(), None),
                Probe::Ready => Step::Ready(SharedString::default()),
            };
        }
        own_step(app, id)
    }

    /// 「连接」：第一次把这台存下来去连；连不上以后改了再点，是照新填的更新了再连。
    fn connect(&mut self, cx: &mut Context<Self>) {
        if matches!(self.step(cx), Step::Connecting(_) | Step::Ready(_)) {
            return;
        }
        let Some((server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        match self.ssh.is_some() {
            true => self.connect_ssh(server, secret, cx),
            false => self.connect_own(server, secret, cx),
        }
    }

    /// 「连接」，管理的主机：存进本机 kuaid 的主机名单。名单不收（原因已经说了）就不往下做。
    fn connect_own(&mut self, mut server: Server, secret: String, cx: &mut Context<Self>) {
        // 上一次存下的那台还在名单里（没在别处被移除）：照新填的改它
        let existing = (self.added.clone()).filter(|id| self.app.read(cx).server(id).is_some());
        let again = existing.is_some();
        let id = match existing {
            Some(id) => {
                server.id = id.clone();
                let updated =
                    (self.app).update(cx, |app, cx| app.update_server(server.clone(), cx));
                if updated.is_none() {
                    return;
                }
                id
            }
            None => {
                let added = (self.app).update(cx, |app, cx| app.add_server(server.clone(), cx));
                let Some(id) = added else {
                    return;
                };
                server.id = id.clone();
                self.added = Some(id.clone());
                id
            }
        };
        if self.can_login || again {
            fr_ui::roll::wish(&self.app, &id, self.can_login, cx);
        }
        // 密码、口令先交给本机的 kuaid 存，存完再连：连接时它用存着的。上一次填的这次清空了：存着的
        // 那份不要了
        let job = match (secret.is_empty(), again) {
            (false, _) => SecretJob::Save(secret),
            (true, true) => SecretJob::Drop,
            (true, false) => SecretJob::Keep,
        };
        let app = self.app.clone();
        let saving = self.secret_task(&server, job, cx);
        cx.spawn(async move |this, cx| {
            let failed = saving.await.err();
            this.update(cx, |this, cx| {
                if let Some(text) = failed {
                    this.problem = Some(text.into());
                }
                // 存的这会儿取消了添加的不连。后台正在重连的那一次不沿用：它不问人，用的还是上一次
                // 的密码
                if this.added.as_ref() == Some(&id) {
                    app.update(cx, |app, cx| drop(app.connect_fresh(&id, cx)));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 「可连接其他主机」：添加时跟着表单走；改已有的拨了先问一句，当场生效。远程页的、插件接入的没有。
    fn render_access(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.ssh.is_some() {
            return None;
        }
        let label = tr("可连接其他主机");
        let notes = [tr("仅供其他主机连接"), tr("可连接名单中的所有主机")];
        let Mode::Edit(id) = &self.mode else {
            // 本机自己都不能的给不了
            let can = fr_ui::roll::view(&self.app, cx).is_none_or(|view| view.can);
            return can.then(|| {
                let (on, note) = (self.can_login, notes[usize::from(self.can_login)]);
                Self::switch_row(
                    "can-login",
                    label,
                    note.into(),
                    on,
                    |this, on| this.can_login = on,
                    cx,
                )
            });
        };
        let row = fr_ui::roll::row(&self.app, id, cx).filter(|row| row.shown)?;
        let (app, id) = (self.app.clone(), id.clone());
        let switch = Switch::new("can-login")
            .small()
            .checked(row.on)
            .disabled(row.fixed)
            .on_click(move |on: &bool, window, cx| fr_ui::roll::switch(&app, &id, *on, window, cx));
        let body = h_flex()
            .min_h(px(32.))
            .gap(px(10.))
            .child(switch)
            .child(lay::form_note(row.note, cx).flex_1());
        Some(field(label, None, body, cx))
    }

    /// 「连接」，远程页的主机：存进窗口那台电脑的主机表，再由它开一个 SSH 会话试着连，连上了那个
    /// 会话留着，就是它的第一个终端。
    fn connect_ssh(&mut self, mut server: Server, secret: String, cx: &mut Context<Self>) {
        let Some(ssh) = &self.ssh else {
            return;
        };
        let home = ssh.home.clone();
        let again = self.added.is_some();
        let id = match self.added.clone() {
            Some(id) => id,
            None => self.app.read(cx).ssh_new_id(&home, 'h'),
        };
        server.id = id.clone();
        let host = ssh_host(&server, self.extras(cx));
        // 那台电脑没连着存不了（`put_host` 已经说了）。只交这一次：再交一遍会盖掉别处刚改的
        let Some(synced) = (self.app).update(cx, |app, cx| {
            (app.put_host(&home, host, cx)).then(|| app.synced(&home))
        }) else {
            return;
        };
        self.added = Some(id.clone());
        let job = match (secret.is_empty(), again) {
            (false, _) => SecretJob::Save(secret.clone()),
            (true, true) => SecretJob::Drop,
            (true, false) => SecretJob::Keep,
        };
        let saving = self.secret_task(&server, job, cx);
        let app = self.app.clone();
        let connecting = app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        let probing = cx.spawn(async move |this, cx| {
            let failed = saving.await.err();
            // 主机表先落到那台电脑上，再让它连（没存成的，`apply` 已经说了）
            let landed = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                synced.await;
                Ok::<_, String>(conn)
            }
            .await;
            let ready = this
                .update(cx, |this, cx| {
                    this.problem = failed.map(Into::into);
                    cx.notify();
                    match landed {
                        Ok(conn) => Some(conn),
                        Err(err) => {
                            this.set_probe(Probe::Failed(err.into()));
                            None
                        }
                    }
                })
                .ok()
                .flatten();
            let Some(conn) = ready else {
                return;
            };
            // 这次填的直接带：没存成也用得上
            let mut secrets = BTreeMap::new();
            if !secret.is_empty() {
                secrets.insert(id.clone(), secret);
            }
            try_term(conn, &id, secrets, |probe| {
                let told = this.update(cx, |this, cx| {
                    this.set_probe(probe);
                    cx.notify();
                });
                told.is_ok()
            })
            .await;
        });
        if let Some(ssh) = &mut self.ssh {
            ssh.probe = Probe::Running(0);
            ssh.probing = Some(probing);
        }
        cx.notify();
    }

    /// 「仍然保存」：照表单现在填的存下（连不上以后改过的也存上），不再连，关掉。留着这台：表单
    /// 关掉时不再当成没连上的移除。
    fn keep(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.added.clone() else {
            return;
        };
        let Some((mut server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        server.id = id;
        let saved = match &self.ssh {
            Some(ssh) => {
                let (home, host) = (ssh.home.clone(), ssh_host(&server, self.extras(cx)));
                (self.app).update(cx, |app, cx| app.put_host(&home, host, cx))
            }
            // 期间在别处移除了：不再加回来
            None => (self.app)
                .update(cx, |app, cx| app.update_server(server.clone(), cx))
                .is_some(),
        };
        if !saved {
            return;
        }
        // 这次清空了密码：存着的那份不要了（同「连接」）
        let job = match secret.is_empty() {
            false => SecretJob::Save(secret),
            true => SecretJob::Drop,
        };
        // 表单马上关掉：没存成的由主窗口提示
        let (saving, app) = (self.secret_task(&server, job, cx), self.app.clone());
        cx.spawn(async move |_, cx| {
            // 说明由 `secret_task` 写好了（「密码保存失败：…」）
            if let Err(text) = saving.await {
                app.update(cx, |_, cx| {
                    cx.emit(fr_ui::mapping::Notice::Error(text.into()))
                });
            }
        })
        .detach();
        if let Some(ssh) = &mut self.ssh {
            ssh.probing = None;
        }
        self.added = None;
        cx.emit(HostFormEvent::Kept(server.id));
    }

    fn set_probe(&mut self, probe: Probe) {
        if let Some(ssh) = &mut self.ssh {
            ssh.probe = probe;
        }
    }

    /// 添加到一半不要了：已经存下的那台移除，还在连的停下。
    pub(crate) fn discard(&mut self, cx: &mut App) {
        let Some(id) = self.added.take() else {
            return;
        };
        let Some(ssh) = &mut self.ssh else {
            // 存着的密码、口令由本机的 kuaid 跟着名单删
            self.app.update(cx, |app, cx| app.remove_server(&id, cx));
            return;
        };
        ssh.probing = None;
        ssh.probe = Probe::Idle;
        let home = ssh.home.clone();
        // 连同它开着的 SSH 会话、存着的密码
        self.app.update(cx, |app, cx| {
            crate::ssh::data::remove_host(app, &home, &id, cx);
        });
    }

    /// 「取消」：已经存下的移除（连得上才算添加）。
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.discard(cx);
        cx.emit(HostFormEvent::Close);
    }

    /// 关掉添加主机页（标签上的 ×、Ctrl+W）：连上了的留着，没连上的同「取消」。
    pub(crate) fn close(&mut self, cx: &mut Context<Self>) {
        match self.step(cx) {
            Step::Ready(_) => cx.emit(HostFormEvent::Close),
            _ => self.cancel(cx),
        }
    }

    // ---- 改已有的 ----

    /// 「保存」。
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::Edit(_)) {
            return;
        }
        let Some(old) = self.stored(cx) else {
            return;
        };
        let Some((server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        // 另一个窗口改过的字段不被这张旧表单盖回去
        let server = match &self.baseline {
            Some(base) => merge_edit(base, &server, &old),
            None => server,
        };
        let auth = server.auth;
        let (_, forget) = self.secret(cx);
        // 存着的密码、口令：填了新的就换；没填、登录方式没变、也没点清除，就留着（钥匙圈锁着读不出来
        // 的也留着）。密码只对原来的地址作数，口令只对原来的私钥文件作数：改了就不留，不然旧密码会
        // 自动交给新地址；存着的对不上现在这种登录的（见 secrets::binding）也删掉
        let had_secret = self.saved == Saved::Usable;
        // 远程页的主机按套上分组默认值以后的比：换了分组、分组的默认用户名、私钥不一样也算改了
        let bound = match self.ssh.is_some() {
            true => same_secret_binding(&self.bound_stored(&old, cx), &self.bound(&server, cx)),
            false => same_secret_binding(&old, &server),
        };
        let keep = matches!(self.saved, Saved::Usable | Saved::Unknown)
            && auth == old.auth
            && bound
            && !forget;
        // 填了新的密码、口令：没连上的拿它试一次
        let retry = !secret.is_empty() && self.ssh.is_none();
        let unbound = had_secret && secret.is_empty() && auth == old.auth && !bound;
        let job = if !secret.is_empty() {
            SecretJob::Save(secret)
        } else if forget {
            SecretJob::Forget
        } else if self.saved != Saved::Absent && !keep {
            SecretJob::Drop
        } else {
            SecretJob::Keep
        };
        let (id, stored) = (server.id.clone(), server.clone());
        let filled = self.filled(cx);
        let Ok(reconnect) = self.store_edit(server, cx) else {
            return;
        };
        // 存、删要等（交给本机的 kuaid；远程页的本机窗口里钥匙圈锁着、还没有时弹系统的框等用户），
        // 放到后台做，不卡界面；做完再连，连接时要用存着的
        let done = self.secret_task(&stored, job, cx);
        let app = self.app.clone();
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Err(text) => window.push_notification(fr_ui::failure::from_text(&text), cx),
                    Ok(()) if unbound && !forget => {
                        let text = match auth {
                            Auth::Password => tr("地址已修改，保存的密码已清除。"),
                            Auth::Key => tr("私钥文件已修改，保存的口令已清除。"),
                        };
                        window.push_notification(Notification::info(text), cx);
                    }
                    Ok(()) => {}
                }
                if reconnect {
                    // 马上开始连接，结果写在右边
                    app.update(cx, |app, cx| drop(app.connect(&id, cx)));
                    window.push_notification(
                        Notification::info(tr("重新打开仓库后，新设置生效。")),
                        cx,
                    );
                } else if retry {
                    // 只换了密码、口令：连着的不动（到主机的那条 ssh 在本机的 kuaid 手里，各个前端
                    // 共用，不为它断开），没连上的拿新的试一次
                    app.update(cx, |app, cx| drop(app.connect_fresh(&id, cx)));
                }
                let Some(now) = this.stored(cx) else {
                    return;
                };
                if this.filled(cx) == filled {
                    // 表单回到存好的样子（存着的密码、口令重新看一遍）
                    this.load(&now, window, cx);
                } else {
                    // 等着的时候又改了：填着的留着，下次只存这几处
                    this.baseline = Some(now.clone());
                    let extras = this.stored_extras(cx);
                    if let Some(ssh) = &mut this.ssh {
                        ssh.base = extras;
                    }
                    this.read_secret(&now, window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// 把改好的主机存下。返回要不要重新连接（管理的主机登录参数变了才要；远程页的主机开着的会话
    /// 不动，再开的照新设置连）。存不了（名单不收；远程页的主机，窗口那台电脑没连着）是 Err，原因
    /// 已经说了。
    fn store_edit(&self, server: Server, cx: &mut Context<Self>) -> Result<bool, ()> {
        let Some(ssh) = &self.ssh else {
            let updated = (self.app).update(cx, |app, cx| app.update_server(server, cx));
            return updated.ok_or(());
        };
        // 另一个窗口改过的那几样不被这张旧表单盖回去
        let extras = (self.extras(cx)).merged(&ssh.base, self.stored_extras(cx));
        let (home, host) = (ssh.home.clone(), ssh_host(&server, extras));
        match self.app.update(cx, |app, cx| app.put_host(&home, host, cx)) {
            true => Ok(false),
            false => Err(()),
        }
    }

    /// 「放弃修改」：回到存着的设置。
    fn revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(old) = self.stored(cx) {
            self.load(&old, window, cx);
        }
    }

    /// 「测试连接」：拿表单里现在填的打开诊断对话框，请本机的 kuaid 逐步登录一次，不保存。密码、
    /// 口令用这次填的；没填就用它知道的（存着的对不上表单里现在这种登录的它不用）；点了「清除」的
    /// 不用；没有可用的就照常弹窗问。跳板机照它们自己存着的设置登录。
    fn test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Mode::Edit(id) = self.mode.clone() else {
            return;
        };
        if self.app.read(cx).server(&id).is_none() {
            return;
        }
        let Some((server, secret)) = self.collect_or_show(cx) else {
            return;
        };
        let secret = match (secret.is_empty(), self.secret(cx).1) {
            (false, _) => TestSecret::Given(secret),
            (true, true) => TestSecret::Ask,
            (true, false) => TestSecret::Known,
        };
        // 依次经过的跳板机
        let route: Vec<Server> = {
            let settings = &self.app.read(cx).settings;
            let last = server.jump.as_deref().and_then(|id| settings.server(id));
            let before = last.map(|jump| settings.route(&jump.id));
            (before.into_iter().flatten().chain(last).cloned()).collect()
        };
        fr_ui::diagnose::Diagnose::open_form(self.app.clone(), &server, &route, secret, window, cx);
    }

    // ---- 画 ----

    /// 选一个私钥文件，填进那一格。
    fn pick_key_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            let path = path.to_string_lossy().into_owned();
            this.update_in(cx, |this, window, cx| {
                this.key_file
                    .update(cx, |state, cx| state.set_value(path, window, cx));
            })
            .ok();
        })
        .detach();
    }

    /// 选一台当跳板机（None 是直接连接）：记下来，主机地址那一格的提示跟着换。
    fn pick_jump(&mut self, to: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.jump = to;
        let hint = self.address_hint(cx);
        self.address
            .update(cx, |state, cx| state.set_placeholder(hint, window, cx));
        cx.notify();
    }

    /// 主机地址那一格的提示：经跳板机连（选了的，或所选分组给的）时写跳板机能访问到的地址。
    fn address_hint(&self, cx: &App) -> &'static str {
        match self.jump.is_some() || self.inherited_jump(cx).is_some() {
            true => tr(HOST_VIA_JUMP),
            false => tr("主机名、IP 或 ~/.ssh/config 中的别名"),
        }
    }

    fn segment(&self, label: &'static str, auth: Auth, cx: &mut Context<Self>) -> Stateful<Div> {
        ui::seg(label, label, self.auth == auth, cx).on_click(cx.listener(move |this, _, _, cx| {
            this.auth = auth;
            cx.notify();
        }))
    }

    /// 能选作跳板机的：别的已配置的主机，而且不经这台连接（不然绕圈）。
    fn jump_choices(&self, cx: &App) -> Vec<JumpChoice> {
        let app = self.app.read(cx);
        let settings = &app.settings;
        let id = self.id();
        // 远程页的主机：只经同一张主机表里的别的主机
        if self.ssh.is_some() {
            return ssh_jump_choices(app, self.home(), &id);
        }
        settings
            .servers()
            .iter()
            .filter(|server| settings.can_jump(&id, &server.id))
            // 停用的主机不能新选作跳板机（已经选着的照列，免得下拉里找不到）
            .filter(|server| !server.disabled || self.jump.as_deref() == Some(server.id.as_str()))
            .map(|server| JumpChoice {
                id: server.id.clone(),
                name: server.name.clone().into(),
                destination: server.destination.clone().into(),
                via: settings
                    .route(&server.id)
                    .iter()
                    .map(|jump| jump.name.clone().into())
                    .collect(),
            })
            .collect()
    }

    /// 「跳板机」；管理的主机选了它，下面画出要经过的几台（远程页的画在右边的卡片里）。
    fn render_jump(&self, choices: &[JumpChoice], cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let chosen = self
            .jump
            .as_deref()
            .and_then(|id| choices.iter().find(|choice| choice.id == id))
            .cloned();
        // 不选：所选分组给了跳板机的沿用它，没给是直接连接
        let direct: SharedString = match self.inherited_jump(cx) {
            Some((_, name, group)) => {
                tf!("沿用分组：{value}（{group}）", value = name, group).into()
            }
            None => tr("直接连接").into(),
        };
        // 能选的是哪一类：远程页的表单只列 SSH 主机
        let listed = match self.ssh.is_some() {
            true => tr("SSH 主机"),
            false => tr("已配置主机"),
        };
        let this = cx.entity().downgrade();
        let picker = jump_picker(
            choices.to_vec(),
            self.jump.clone(),
            direct,
            listed,
            move |to, window, cx| {
                this.update(cx, |this, cx| this.pick_jump(to, window, cx))
                    .ok();
            },
            cx,
        );
        let line = chosen.filter(|_| self.ssh.is_none()).map(|choice| {
            let typed = Target::parse(self.address.read(cx).value().as_ref()).host;
            let target: SharedString = match typed.is_empty() {
                true => tr("目标主机").into(),
                false => typed.into(),
            };
            let mut stops = vec![self.app.read(cx).machine_name(self.home())];
            stops.extend(choice.via.iter().cloned());
            stops.extend([choice.name.clone(), target]);
            let stops = stops.into_iter().enumerate().flat_map(|(at, name)| {
                let arrow = (at > 0).then(|| {
                    let arrow = Icon::new(IconName::ArrowRight).size(px(12.));
                    arrow.flex_none().into_any_element()
                });
                let name = div().max_w(px(200.)).truncate().child(name);
                arrow.into_iter().chain([name.into_any_element()])
            });
            v_flex()
                .gap(px(4.))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .children(stops),
                )
                .child(lay::form_note(tr("跳板机上不安装 kuaid。"), cx))
                .into_any_element()
        });
        field(tr("跳板机"), line, picker, cx)
    }

    /// 一行开关，旁边一句小字。
    fn switch_row(
        id: &'static str,
        label: &'static str,
        note: SharedString,
        on: bool,
        pick: impl Fn(&mut Self, bool) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let switch = Switch::new(id).small().checked(on).on_click(cx.listener(
            move |this, on: &bool, _, cx| {
                pick(this, *on);
                cx.notify();
            },
        ));
        let row = h_flex()
            .min_h(px(32.))
            .gap(px(10.))
            .child(switch)
            .when(!note.is_empty(), |row| {
                row.child(lay::form_note(note, cx).flex_1())
            });
        field(label, None, row, cx)
    }

    /// 「高级选项」里面：管理的主机的跳板机，远程页的连接路径、连接后运行、备注，初始目录、转发 ssh-agent、
    /// 启动时自动连接。
    fn render_advanced(&self, choices: &[JumpChoice], cx: &mut Context<Self>) -> Div {
        // 连接路径：远程页的主机才有
        let route_field = self.ssh.as_ref().map(|ssh| {
            let app = self.app.read(cx);
            let inherit = self.inherited(GroupField::Route, cx).map(|(value, group)| {
                let value = app.ssh_route_name(&ssh.home, Some(&value));
                tf!("沿用分组：{value}（{group}）", value, group).into()
            });
            let list =
                crate::ssh::route_choices(app, &ssh.home, inherit, ssh.route.as_deref(), None);
            let this = cx.entity().downgrade();
            let now = ssh.route.clone();
            let pick = move |to, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    if let Some(ssh) = &mut this.ssh {
                        ssh.route = to;
                    }
                    cx.notify();
                })
                .ok();
            };
            let picker = crate::ssh::route_picker("route", list, now, false, pick, cx);
            field(tr("连接路径"), None, picker, cx)
        });
        let jump = (self.ssh.is_none()).then(|| self.render_jump(choices, cx));
        let run_field = self.render_run(cx);
        let note_field =
            (self.ssh.as_ref()).map(|ssh| field(tr("备注"), None, ui::input(&ssh.note, cx), cx));
        let agent_note: SharedString = match self.remote_home() {
            Some(home) => {
                let home = self.app.read(cx).machine_name(home);
                tf!(
                    "使用 {home} 的 ssh-agent，仅限受信任的主机",
                    home = home.as_ref()
                )
                .into()
            }
            None => tr("仅限受信任的主机").into(),
        };
        let agent = Self::switch_row(
            "forward-agent",
            tr("转发 ssh-agent"),
            agent_note,
            self.forward_agent,
            |this, on| this.forward_agent = on,
            cx,
        );
        // 启动时自动连接：管理的主机才有
        let auto = (self.ssh.is_none()).then(|| {
            Self::switch_row(
                "auto-connect",
                tr("启动时自动连接"),
                SharedString::default(),
                self.auto_connect,
                |this, on| this.auto_connect = on,
                cx,
            )
        });
        v_flex()
            .gap(px(14.))
            .children(jump)
            .children(route_field)
            .children(run_field)
            .child(field(
                tr("初始目录"),
                None,
                ui::input(&self.start_dir, cx),
                cx,
            ))
            .children(note_field)
            .child(agent)
            .children(auto)
    }

    /// 一格下拉：按钮上写现在选的，点开是「空着」那一项和各个选项（id、名字）。
    fn choice_field(
        id: &'static str,
        label: &'static str,
        none: &'static str,
        options: Vec<(String, SharedString)>,
        now: Option<String>,
        pick: impl Fn(&mut Self, Option<String>, &mut Window, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let found = |id: &String| options.iter().find(|(at, _)| at == id);
        let shown: SharedString = match now.as_ref().and_then(found) {
            Some((_, name)) => name.clone(),
            None => none.into(),
        };
        let this = cx.entity().downgrade();
        let button = ui::field_button(Button::new(id), cx)
            .w_full()
            .child(h_flex().min_w_0().child(div().truncate().child(shown)))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let choose = |to: Option<String>| {
                    let (this, pick) = (this.clone(), pick.clone());
                    move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                        let to = to.clone();
                        this.update(cx, |this, cx| {
                            pick(this, to, window, cx);
                            cx.notify();
                        })
                        .ok();
                    }
                };
                let mut menu = menu.item(
                    PopupMenuItem::new(none)
                        .checked(now.is_none())
                        .on_click(choose(None)),
                );
                if !options.is_empty() {
                    menu = menu.separator();
                }
                for (id, name) in &options {
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(now.as_ref() == Some(id))
                            .on_click(choose(Some(id.clone()))),
                    );
                }
                menu
            });
        field(label, None, button, cx)
    }

    /// 「用户名」留空时用谁的。所选分组设了默认用户名就是它；否则 ssh 用发起连接那台电脑的用户名
    /// （~/.ssh/config 里给了的除外）：写出来是谁，免得拿本机的用户名去登录 VPS 还不知道。
    fn user_hint(&self, cx: &App) -> SharedString {
        if let Some((user, group)) = self.inherited(GroupField::User, cx) {
            return tf!("留空沿用分组：{user}（{group}）", user, group).into();
        }
        let local_user = fr_core::ssh::local_user();
        let remote_name = (self.remote_home()).map(|home| self.app.read(cx).machine_name(home));
        match (remote_name, local_user.is_empty()) {
            (Some(home), _) => tf!("留空使用 {home} 的用户名", home = home.as_ref()).into(),
            (None, true) => tr("留空则使用 ssh 默认值").into(),
            (None, false) => tf!("留空使用本机用户名 {user}", user = local_user).into(),
        }
    }

    /// 远程页的表单：「密钥」不选时用哪一把的说法（所选分组逐级往上设了的，再没有照 ssh 自己的）。
    fn key_none(&self, keys: &[Key], cx: &App) -> SharedString {
        match self.inherited(GroupField::Key, cx) {
            Some((id, group)) => tf!(
                "沿用分组：{value}（{group}）",
                value = crate::ssh::key_name(keys, &id),
                group
            )
            .into(),
            None => crate::ssh::key_fallback(),
        }
    }

    /// 远程页的表单：连接时实际用的那把密钥（选的、分组给的）。
    fn key_used(&self, keys: &[Key], cx: &App) -> Option<Key> {
        let ssh = self.ssh.as_ref()?;
        let id =
            (ssh.key.clone()).or_else(|| self.inherited(GroupField::Key, cx).map(|(id, _)| id))?;
        keys.iter().find(|key| key.id == id).cloned()
    }

    /// 远程页的表单选了一把密钥（None 是不选）。
    fn pick_ssh_key(&mut self, to: Option<String>, cx: &mut Context<Self>) {
        if let Some(ssh) = &mut self.ssh {
            ssh.key = to;
            self.problem = None;
        }
        cx.notify();
    }

    /// 远程页的表单：所选分组给的一项默认值（它没填的逐级沿用上级）和给它的分组的名称。
    fn inherited(&self, field: GroupField, cx: &App) -> Option<(String, String)> {
        let ssh = self.ssh.as_ref()?;
        let id = ssh.group.as_deref()?;
        let groups = self.app.read(cx).ssh_groups(&ssh.home);
        let (value, from) = GroupTree(&groups).value(id, field)?;
        Some((value.to_string(), from.name.clone()))
    }

    /// 远程页的表单：经的那台（名字、已固定还是预计）。没固定的：改的是这台上次经的，新加的按同组
    /// 主机最近一次连通的。
    fn route_via(&self, cx: &App) -> Option<(SharedString, SharedString)> {
        let ssh = self.ssh.as_ref()?;
        let app = self.app.read(cx);
        let pin = (ssh.route.clone()).or_else(|| {
            self.inherited(GroupField::Route, cx)
                .map(|(value, _)| value)
        });
        let me = app.ssh_machine(&ssh.home);
        let (machine, note) = match pin.as_deref() {
            None | Some(AUTO) => {
                let last = match &self.mode {
                    Mode::Edit(id) => app.ssh_route_last(&ssh.home, id),
                    Mode::Add => app.ssh_route_guess(&ssh.home, ssh.group.as_deref()),
                };
                (last?, tr("预计"))
            }
            Some(machine) => (machine.to_string(), tr("已固定")),
        };
        if machine == DIRECT || Some(&machine) == me.as_ref() {
            return None;
        }
        Some((app.ssh_machine_name(&ssh.home, &machine), note.into()))
    }

    /// 远程页的表单：跳板机不选时沿用的（所选分组给的，不是这台自己）：那台的 id、名称，给它的分组。
    fn inherited_jump(&self, cx: &App) -> Option<(String, SharedString, String)> {
        let ssh = self.ssh.as_ref()?;
        let me = match &self.mode {
            Mode::Edit(me) => me.as_str(),
            Mode::Add => "",
        };
        group_jump(self.app.read(cx), &ssh.home, ssh.group.as_deref(), me)
    }

    /// 远程页的表单换了分组：用户名、密钥留空时用谁的，主机地址那一格的提示跟着变。
    pub(crate) fn set_ssh_group(
        &mut self,
        group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ssh) = &mut self.ssh else {
            return;
        };
        ssh.group = group;
        let user_hint = self.user_hint(cx);
        let address_hint = self.address_hint(cx);
        (self.user).update(cx, |state, cx| state.set_placeholder(user_hint, window, cx));
        (self.address).update(cx, |state, cx| {
            state.set_placeholder(address_hint, window, cx)
        });
        cx.notify();
    }

    /// 「分组」：远程页的主机按它归拢，分组可以给组内的主机设默认的用户名、密钥、跳板机。下拉里按
    /// 层级缩进，按钮上写完整路径；末项「新建分组…」建在现在选的分组下面。
    fn render_group(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ssh = self.ssh.as_ref()?;
        let (this, made) = (cx.entity().downgrade(), cx.entity().downgrade());
        let new = new_group(
            self.app.clone(),
            ssh.home.clone(),
            ssh.group.clone(),
            move |id, window, cx| {
                made.update(cx, |this, cx| this.set_ssh_group(Some(id), window, cx))
                    .ok();
            },
        );
        let picker = crate::ssh::ways::group_picker(
            "group",
            self.app.read(cx).ssh_groups(&ssh.home),
            ssh.group.clone(),
            Some(new),
            move |to, window, cx| {
                this.update(cx, |this, cx| this.set_ssh_group(to, window, cx))
                    .ok();
            },
            cx,
        );
        Some(field(tr("分组"), None, picker, cx))
    }

    /// 「连接后运行」：终端连上后替用户输入的快捷命令。一条快捷命令都没有时不摆这一格。
    fn render_run(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ssh = self.ssh.as_ref()?;
        let snippets = self.app.read(cx).ssh_snippets(&ssh.home);
        if snippets.is_empty() {
            return None;
        }
        let options = (snippets.into_iter()).map(|snippet| (snippet.id, snippet.name.into()));
        Some(Self::choice_field(
            "run",
            tr("连接后运行"),
            tr("无"),
            options.collect(),
            ssh.run.clone(),
            |this, to, _, _| {
                if let Some(ssh) = &mut this.ssh {
                    ssh.run = to;
                }
            },
            cx,
        ))
    }

    /// 一排按钮，主按钮在头一个；画在页顶上的（[`Self::apart`]）倒过来，主按钮在最右。添加：连接（没连上以后是
    /// 重新连接）、取消，没连上时还有「仍然保存」；连上了不要这一排（去处在右边）。改已有的：保存、放弃修改（改了
    /// 才能点）、测试连接。
    pub(crate) fn render_buttons(&self, cx: &mut Context<Self>) -> Option<Div> {
        let row = button_row(self.apart);
        if matches!(self.mode, Mode::Edit(_)) {
            let dirty = self.dirty(cx);
            // 远程页的在页顶上另有「关闭」；「管理此主机」里的有「测试连接」
            let test = (self.ssh.is_none()).then(|| {
                Button::new("host-test")
                    .ghost()
                    .label(tr("测试连接"))
                    .on_click(cx.listener(|this, _, window, cx| this.test(window, cx)))
            });
            return Some(
                row.child(
                    Button::new("host-save")
                        .primary()
                        .label(tr("保存"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                )
                .child(
                    Button::new("host-revert")
                        .secondary()
                        .label(tr("放弃修改"))
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, window, cx| this.revert(window, cx))),
                )
                .children(test),
            );
        }
        let step = self.step(cx);
        let (busy, failed) = (
            matches!(step, Step::Connecting(_)),
            matches!(step, Step::Failed(..)),
        );
        if matches!(step, Step::Ready(_)) {
            return None;
        }
        Some(
            row.child(
                Button::new("add-connect")
                    .primary()
                    .label(match failed {
                        true => tr("重新连接"),
                        false => tr("连接"),
                    })
                    .loading(busy)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.connect(cx))),
            )
            .child(
                Button::new("add-cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
            )
            .when(failed, |row| {
                row.child(
                    Button::new("add-keep")
                        .secondary()
                        .label(tr("仍然保存"))
                        .tooltip(tr("保存此主机，稍后连接"))
                        .on_click(cx.listener(|this, _, _, cx| this.keep(cx))),
                )
            }),
        )
    }
}

impl Render for HostForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        // 别的主机的窗口：主机、密钥、密码都在那台上
        let remote = (self.remote_home()).map(|home| self.app.read(cx).machine_name(home));
        // ~/.ssh/config 里有配好的主机：可以直接选一个；没有就写一句 VPS 控制台里哪一项填在这里
        let hosts = self.ssh_hosts.clone();
        let address_aside = match hosts.is_empty() {
            true if remote.is_some() => None,
            true => Some(lay::form_note(tr("VPS 控制台中的公网 IP"), cx).into_any_element()),
            false => {
                let address = self.address.clone();
                let pick = Button::new("ssh-config-hosts")
                    .ghost()
                    .xsmall()
                    .label(tr("选择 ~/.ssh/config 中的主机"))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        menu = ui::long_menu(menu, hosts.len(), 360.);
                        for name in &hosts {
                            let (name, address) = (name.clone(), address.clone());
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, window, cx| {
                                    let name = name.clone();
                                    address
                                        .update(cx, |state, cx| state.set_value(name, window, cx));
                                },
                            ));
                        }
                        menu
                    });
                Some(h_flex().ml(px(-6.)).child(pick).into_any_element())
            }
        };
        let auth = ui::segs(cx)
            .child(self.segment(tr("密码"), Auth::Password, cx))
            .child(self.segment(tr("密钥"), Auth::Key, cx));
        let key_empty = self.key_file.read(cx).value().trim().is_empty();
        // 远程页：密钥从 Kuai 保存的里选；用的那把设了口令才填口令
        let ssh_keys = (self.ssh.as_ref()).map(|ssh| self.app.read(cx).ssh_keys(&ssh.home));
        let locked = (ssh_keys.as_deref())
            .and_then(|keys| self.key_used(keys, cx))
            .is_some_and(|key| key.encrypted);
        let secret: AnyElement = match (self.auth, &ssh_keys) {
            (Auth::Password, _) => self.password.clone().into_any_element(),
            (Auth::Key, Some(keys)) => {
                let this = cx.entity().downgrade();
                let now = self.ssh.as_ref().and_then(|ssh| ssh.key.as_deref());
                let picker = crate::ssh::key_picker(
                    "ssh-host-key",
                    keys,
                    now,
                    self.key_none(keys, cx),
                    move |to, _, cx| {
                        this.update(cx, |this, cx| this.pick_ssh_key(to, cx)).ok();
                    },
                    cx,
                );
                let passphrase = locked.then(|| self.passphrase.clone());
                v_flex()
                    .gap(px(14.))
                    .child(field(tr("密钥"), None, picker, cx))
                    .children(passphrase)
                    .into_any_element()
            }
            // 没指定私钥文件：一句话，点了才摆出私钥文件、口令两格
            (Auth::Key, None) if !self.key_open && key_empty => lay::form_row(
                Empty,
                h_flex()
                    .gap(px(6.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(tr("使用默认密钥和 ssh-agent。"))
                    .child(ui::link_text("key-open", tr("指定私钥文件"), cx).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.key_open = true;
                            cx.notify();
                        }),
                    )),
                cx,
            )
            .into_any_element(),
            (Auth::Key, None) => v_flex()
                .gap(px(14.))
                .child(field(
                    tr("私钥文件"),
                    None,
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(ui::input(&self.key_file, cx)),
                        )
                        .child(
                            Button::new("browse")
                                .secondary()
                                .label(tr("浏览…"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_key_file(window, cx)
                                })),
                        ),
                    cx,
                ))
                .child(self.passphrase.clone())
                .into_any_element(),
        };
        // 填密码、口令的格子摆着时，下面写一句存在哪里；从密钥来源取的不存
        let typing = match (self.auth, ssh_keys.is_some()) {
            (Auth::Password, _) => true,
            (Auth::Key, true) => locked,
            (Auth::Key, false) => self.key_open || !key_empty,
        };
        let stored = (typing && !self.picked(cx)).then(|| {
            let text: SharedString = match (&remote, cfg!(windows)) {
                (Some(home), _) => {
                    tf!("密码和私钥口令保存在 {home}。", home = home.as_ref()).into()
                }
                (None, true) => tr("密码和私钥口令存入 Windows 凭据管理器。").into(),
                (None, false) => tr("密码和私钥口令存入 ~/.kuai 下仅本人可读的文件。").into(),
            };
            lay::form_row(Empty, lay::form_note(text, cx), cx).mt(px(-8.))
        });
        // 高级选项：收着时在那一行上写出改过的几项
        let choices = self.jump_choices(cx);
        let summary = {
            let mut parts: Vec<String> = Vec::new();
            if let Some(choice) = self
                .jump
                .as_deref()
                .and_then(|id| choices.iter().find(|choice| choice.id == id))
            {
                parts.push(tf!("经 {name}", name = choice.name));
            }
            if let Some(ssh) = &self.ssh
                && ssh.route.is_some()
            {
                let route = self
                    .app
                    .read(cx)
                    .ssh_route_name(&ssh.home, ssh.route.as_deref());
                parts.push(tf!("连接路径：{route}", route));
            }
            let dir = self.start_dir.read(cx).value().trim().to_string();
            if !dir.is_empty() {
                parts.push(tf!("初始目录 {dir}", dir));
            }
            if self.forward_agent {
                parts.push(tr("转发 ssh-agent").to_string());
            }
            if !self.auto_connect {
                parts.push(tr("启动时不自动连接").to_string());
            }
            (!parts.is_empty()).then(|| parts.join(tr("，")))
        };
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.advanced = !this.advanced;
            cx.notify();
        });
        let advanced_toggle = advanced_head(self.advanced, summary, toggle, cx);
        let advanced = self.advanced.then(|| self.render_advanced(&choices, cx));
        let buttons = (!self.apart).then(|| self.render_buttons(cx)).flatten();
        let access = self.render_access(cx);
        let more = match &self.mode {
            Mode::Edit(id) if self.ssh.is_none() => fr_ui::roll::row(&self.app, id, cx)
                .map(|row| row.addresses.join(tr("、")))
                .filter(|all| !all.is_empty()),
            _ => None,
        };
        let more = more.map(|all| {
            let note = lay::form_note(tf!("自动获取：{addresses}", addresses = all), cx);
            lay::form_row(Empty, note, cx).mt(px(-8.))
        });
        let group = self.render_group(cx);
        let jump = (self.ssh.is_some()).then(|| self.render_jump(&choices, cx));
        let address = h_flex()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::input(&self.address, cx).aria_label(tr("主机地址"))),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(tr("端口")),
            )
            .child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .child(ui::input(&self.port, cx)),
            );
        v_flex()
            .w_full()
            .gap(px(14.))
            .child(field(tr("主机地址"), address_aside, address, cx))
            .children(more)
            .child(field(
                tr("名称"),
                None,
                ui::input(&self.name, cx).aria_label(tr("名称")),
                cx,
            ))
            .child(field(
                tr("用户名"),
                None,
                ui::input(&self.user, cx).aria_label(tr("用户名")),
                cx,
            ))
            .children(access)
            .child(field(
                tr("登录方式"),
                None,
                h_flex().min_h(px(32.)).child(auth),
                cx,
            ))
            .child(secret)
            .children(stored)
            .children(group)
            .children(jump)
            .child(advanced_toggle)
            .children(advanced)
            .children(self.problem.clone().map(|problem| {
                div()
                    .text_sm()
                    .text_color(danger)
                    .whitespace_normal()
                    .child(problem)
            }))
            .children(buttons)
    }
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::Server;

    use super::{merge_edit, split_pasted};

    #[test]
    fn 保存只套表单改过的字段() {
        let base = Server {
            id: "a".into(),
            name: "旧名".into(),
            destination: "old.test".into(),
            ..Server::default()
        };
        // 另一个窗口把地址改成了 new.test
        let now = Server {
            destination: "new.test".into(),
            ..base.clone()
        };
        // 本表单只改了名字
        let mine = Server {
            name: "新名".into(),
            ..base.clone()
        };
        let merged = merge_edit(&base, &mine, &now);
        assert_eq!(merged.name, "新名");
        assert_eq!(merged.destination, "new.test");
        // 本表单也改了地址：以表单为准
        let mine = Server {
            destination: "mine.test".into(),
            ..base.clone()
        };
        assert_eq!(merge_edit(&base, &mine, &now).destination, "mine.test");
    }

    fn split(text: &str) -> Option<(String, String, String)> {
        split_pasted(text).map(|target| (target.host, target.user, target.port))
    }

    fn parts(host: &str, user: &str, port: &str) -> Option<(String, String, String)> {
        Some((host.to_string(), user.to_string(), port.to_string()))
    }

    #[test]
    fn 粘进来的整串拆成主机_用户名_端口() {
        assert_eq!(split("dev@192.0.2.10"), parts("192.0.2.10", "dev", ""));
        assert_eq!(
            split("dev@192.0.2.10:2222"),
            parts("192.0.2.10", "dev", "2222")
        );
        assert_eq!(split("192.0.2.10:2222"), parts("192.0.2.10", "", "2222"));
        assert_eq!(
            split("ssh://dev@example.test:2222"),
            parts("example.test", "dev", "2222")
        );
        assert_eq!(
            split("ssh root@192.0.2.10 -p 2222"),
            parts("192.0.2.10", "root", "2222")
        );
        assert_eq!(
            split("ssh -p2222 root@192.0.2.10"),
            parts("192.0.2.10", "root", "2222")
        );
        assert_eq!(
            split(" ssh root@192.0.2.10 "),
            parts("192.0.2.10", "root", "")
        );
        assert_eq!(
            split("[2001:db8::1]:2222"),
            parts("2001:db8::1", "", "2222")
        );
    }

    #[test]
    fn 只有主机_认不出来的原样留着() {
        assert_eq!(split("192.0.2.10"), None);
        assert_eq!(split("example.test"), None);
        assert_eq!(split("2001:db8::1"), None);
        // 带别的选项、后面跟着命令的不拆
        assert_eq!(split("ssh -i key root@192.0.2.10"), None);
        assert_eq!(split("ssh root@192.0.2.10 uptime"), None);
        assert_eq!(split("ssh -p"), None);
        assert_eq!(split("dev@"), None);
        assert_eq!(split("dev@host:99999"), None);
    }
}
