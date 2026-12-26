//! 端口转发页（左栏「端口转发」）：窗口的那台主机上保存的转发规则。
//!
//! 开着的由那台主机的 kuaid 一直开着（`ssh_forward_set`；关了 Kuai 还在，断了它自己重连），这一页
//! 显示着时隔一会儿问一遍各条连上没有（`ssh.forward.states`）。别的主机的窗口里监听在本机的
//! （[`Forward::client`]）分两段：那台主机起到目标的一段（`ssh.forward.open`），本机的 kuaid 再把它
//! 接到本机的端口上（`host.forward`）；开没开只在这一页记着，换主机、关窗口就停。

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use fr_channel::Connection;
use fr_core::protocol::{ForwardNow, ForwardState, HostForward};
use fr_core::store::{Forward, ForwardKind, forward_target};
use futures::StreamExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;

use super::table::{self, Col};
use super::*;

const NAME: Col = Col::Share(0.6, 120.);
const KIND: Col = Col::Fixed(44.);
const PATH: Col = Col::Share(2., 200.);
const STATE: Col = Col::Share(1.2, 150.);
const ACTIONS: Col = Col::Fixed(72.);
/// 隔多久问一遍各条连上没有
const POLL: Duration = Duration::from_millis(1500);
/// 重开监听在本机的一条时，等上一次的端口放开：隔多久试一次、试几次
const REOPEN_WAIT: Duration = Duration::from_millis(500);
const REOPEN_TRIES: u32 = 10;
/// 监听在本机的一条，本机到主机的那一段断了：隔多久重连，一次比一次长。都没连上就等主机重新连接
const RETRY: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
    Duration::from_secs(30),
];

/// 端口转发页的状态。
#[derive(Default)]
pub(super) struct Forwards {
    /// 窗口的那台主机上开着的各条连上没有，按 id
    states: HashMap<String, ForwardState>,
    /// 问到过了
    asked: bool,
    /// 正在开、关的（等那台主机答复）：要它开还是关
    setting: HashMap<String, bool>,
    draft: Option<Draft>,
    /// 监听在本机的那些里，这边开着的
    near: HashMap<String, Near>,
    /// 第几轮问：换了一轮，上一轮就停
    turn: u64,
    /// 正在隔一会儿问一遍（看得见转发时，见 [`SshPage::sync_forward_watch`]）
    watching: bool,
}

/// 添加、编辑的那一块。
struct Draft {
    /// 改哪一条；添加是 None
    id: Option<String>,
    name: Entity<InputState>,
    port: Entity<InputState>,
    target: Entity<InputState>,
    host: Option<String>,
    kind: ForwardKind,
    /// 监听在本机
    client: bool,
    /// 改的那条原来开没开
    on: bool,
    _watch: [Subscription; 3],
}

enum NearState {
    Connecting,
    On,
    /// 断了，正在重连
    Lost(SharedString),
    Failed(SharedString),
}

/// 开着的一条不再是刚才那样了。
enum Turn {
    /// 到目标的那一段换了端口
    Moved(u16),
    /// 本机到主机的那一段断了
    Near(String),
    /// 到目标的那一段没法再连
    Over(String),
}

/// 监听在本机的一条：丢掉就停（两段的流跟着丢弃，各自的 ssh 结束）。
struct Near {
    state: NearState,
    /// 开的时候照的规则和路线：别处（另一个窗口、另一台电脑）改了、删了就停（见 [`SshPage::check_near`]）
    rule: Forward,
    route: (String, Vec<(String, String)>),
    /// 开成过的：那时窗口那台主机的连接。断了以后主机换了新的连接就再开（见 [`SshPage::revive_near`]）
    on: Option<Arc<Connection>>,
    _task: Task<()>,
}

/// 两条规则连的是不是同一处（名字、开关不算）。
fn same_route(a: &Forward, b: &Forward) -> bool {
    (a.host == b.host && a.kind == b.kind && a.port == b.port)
        && (a.target == b.target && a.client == b.client)
}

/// 一条转发现在怎么样。
#[derive(Clone, Debug, PartialEq)]
enum Light {
    Off,
    Connecting,
    On,
    Failed(SharedString),
}

fn kind_name(kind: ForwardKind) -> &'static str {
    match kind {
        ForwardKind::Local => tr("本地"),
        ForwardKind::Remote => tr("远程"),
        ForwardKind::Dynamic => tr("动态"),
    }
}

/// 没起名字的转发显示成什么：端口和目标。
fn rule(forward: &Forward) -> String {
    match forward.kind {
        ForwardKind::Dynamic => format!("{} SOCKS5", forward.port),
        _ => format!("{} → {}", forward.port, forward.target),
    }
}

/// 一条转发经过哪几台：监听的一端在最前，目标在最后；各是名字和后面跟的（端口、目标）。
/// `host` 是经过的主机，`home` 是保存它的那台，`here` 是本机。
fn hops(forward: &Forward, host: &str, home: &str, here: &str) -> Vec<(String, String)> {
    let listen = format!(":{}", forward.port);
    let target = match forward.kind {
        ForwardKind::Dynamic => "SOCKS5".to_string(),
        _ => forward.target.clone(),
    };
    let hop = |name: &str, value: String| (name.to_string(), value);
    match (forward.kind, forward.client) {
        (ForwardKind::Remote, _) => vec![hop(host, listen), hop(home, target)],
        (_, false) => vec![hop(home, listen), hop(host, target)],
        (_, true) => vec![
            hop(here, listen),
            hop(home, String::new()),
            hop(host, target),
        ],
    }
}

/// 那台主机一直开着的那种现在怎么样：存着开没开（`on`），和问到的。
fn kept_light(on: bool, asked: bool, state: Option<&ForwardState>) -> Light {
    match (on, state) {
        (false, _) => Light::Off,
        (true, Some(state)) if state.on => Light::On,
        (true, Some(state)) => match &state.reason {
            Some(reason) => Light::Failed(reason.clone().into()),
            None => Light::Connecting,
        },
        // 还没问到的先当它在连；问到了却没有它：那台主机没在转发
        (true, None) if !asked => Light::Connecting,
        (true, None) => Light::Failed(tr("未转发").into()),
    }
}

impl SshPage {
    pub(super) fn show_forwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.scene = Scene::Forwards;
        self.focus.focus(window, cx);
        self.watch_forwards(window, cx);
        cx.notify();
    }

    /// 这一页显示着的时候，隔一会儿问一遍各条连上没有。
    pub(super) fn watch_forwards(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.start_forward_watch(cx);
    }

    /// 看得见转发的状态：端口转发页，或者主机详情（主机列表里选着的、终端右边的详情）。
    fn forwards_shown(&self) -> bool {
        self.visible
            && match self.scene {
                Scene::Forwards => true,
                Scene::Hosts => {
                    self.group_form.is_none() && self.picks.len() < 2 && self.picked.is_some()
                }
                Scene::Term => self.detail && self.look == Look::Term && !self.splitting(),
                _ => false,
            }
    }

    /// 看得见转发、还没在问时开始问（画的时候调用；不看了它自己停）。
    pub(super) fn sync_forward_watch(&mut self, cx: &mut Context<Self>) {
        if !self.forwards.watching && self.forwards_shown() {
            self.start_forward_watch(cx);
        }
    }

    fn start_forward_watch(&mut self, cx: &mut Context<Self>) {
        self.forwards.turn += 1;
        self.forwards.watching = true;
        let (turn, home) = (self.forwards.turn, self.home.clone());
        cx.spawn(async move |this, cx| {
            loop {
                let conn = this.update(cx, |this, cx| {
                    let mine = this.forwards.turn == turn;
                    let watching = mine && this.forwards_shown() && this.home == home;
                    if mine && !watching {
                        this.forwards.watching = false;
                    }
                    watching.then(|| this.app.read(cx).ssh_conn(&home))
                });
                let Ok(Some(conn)) = conn else {
                    return;
                };
                if let Some(conn) = conn
                    && let Ok(states) = conn.ssh_forwards().await
                {
                    let states: HashMap<String, ForwardState> = states
                        .into_iter()
                        .map(|state| (state.id.clone(), state))
                        .collect();
                    let told = this.update(cx, |this, cx| {
                        let forwards = &mut this.forwards;
                        if forwards.turn == turn && (!forwards.asked || forwards.states != states) {
                            (forwards.states, forwards.asked) = (states, true);
                            cx.notify();
                        }
                    });
                    if told.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(POLL).await;
            }
        })
        .detach();
    }

    /// 监听在本机的转发，本机的那一段由本机的 kuaid 连到窗口的那台主机（经别的主机连的也行）：途中
    /// 替哪几台问的话怎么写明（它的名字，依次经过的跳板机）。窗口的主机已经不在名单里的是 None。
    fn near_route(&self, cx: &App) -> Option<(String, Vec<(String, String)>)> {
        self.app.read(cx).forward_names(&self.home)
    }

    /// 开关拨在哪边。
    fn forward_wanted(&self, forward: &Forward) -> bool {
        let forwards = &self.forwards;
        match forward.client {
            true => (forwards.near.get(&forward.id))
                .is_some_and(|near| !matches!(near.state, NearState::Failed(_))),
            false => (forwards.setting.get(&forward.id).copied()).unwrap_or(forward.on),
        }
    }

    fn forward_light(&self, forward: &Forward) -> Light {
        let forwards = &self.forwards;
        if forward.client {
            return match forwards.near.get(&forward.id).map(|near| &near.state) {
                None => Light::Off,
                Some(NearState::Connecting) => Light::Connecting,
                Some(NearState::On) => Light::On,
                Some(NearState::Lost(why) | NearState::Failed(why)) => Light::Failed(why.clone()),
            };
        }
        match forwards.setting.get(&forward.id) {
            Some(true) => Light::Connecting,
            Some(false) => Light::Off,
            None => kept_light(forward.on, forwards.asked, forwards.states.get(&forward.id)),
        }
    }

    /// 共享的设置变了以后：这边开着的本机监听，规则删了、改了、路线变了的停掉（只有这边编辑、
    /// 删除时停的话，别的窗口改了它还照旧开着）。
    pub(super) fn check_near(&mut self, cx: &mut Context<Self>) {
        if self.forwards.near.is_empty() || self.app.read(cx).machine(&self.home).is_none() {
            return;
        }
        let forwards = self.app.read(cx).ssh_forwards(&self.home);
        let route = self.near_route(cx);
        let before = self.forwards.near.len();
        self.forwards.near.retain(|id, near| {
            let kept = (forwards.iter()).any(|it| it.id == *id && same_route(it, &near.rule));
            kept && route.as_ref().is_none_or(|route| *route == near.route)
        });
        if self.forwards.near.len() != before {
            cx.notify();
        }
    }

    /// 监听在本机、开成过又断了的：主机重新连上了就再开。一条连接只试一次。
    pub(super) fn revive_near(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let failed = |near: &Near| matches!(near.state, NearState::Failed(_)) && near.on.is_some();
        if !self.forwards.near.values().any(failed) {
            return;
        }
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            return;
        };
        let lost: Vec<Forward> = (self.forwards.near.values())
            .filter(|near| failed(near))
            .filter(|near| (near.on.as_ref()).is_some_and(|on| !Arc::ptr_eq(on, &conn)))
            .map(|near| near.rule.clone())
            .collect();
        for rule in lost {
            self.open_near(&rule, Some(conn.clone()), window, cx);
        }
    }

    /// 左栏「端口转发」那一行后面写的：开着几条；没有开着的不写。
    pub(super) fn render_forwards_count(&self, cx: &App) -> Option<Div> {
        let forwards = self.app.read(cx).ssh_forwards(&self.home);
        let on = (forwards.iter())
            .filter(|forward| self.forward_wanted(forward))
            .count();
        (on > 0).then(|| {
            div()
                .flex_none()
                .text_size(ui::text_px(12.5))
                .text_color(cx.theme().muted_foreground)
                .child(on.to_string())
        })
    }

    /// 开、关一条。
    fn set_forward(
        &mut self,
        forward: &Forward,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if forward.client {
            return self.set_near(forward, on, window, cx);
        }
        let (home, id) = (self.home.clone(), forward.id.clone());
        if self.forwards.setting.contains_key(&id) {
            return;
        }
        self.forwards.setting.insert(id.clone(), on);
        self.forwards.states.remove(&id);
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let set = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let set = conn.ssh_forward_set(&id, on, BTreeMap::new()).await;
                set.map_err(|err| err.to_string())
            }
            .await;
            this.update_in(cx, |this, window, cx| {
                if this.home != home {
                    return;
                }
                this.forwards.setting.remove(&id);
                match set {
                    Ok(store) => {
                        // 下一次问到之前先当它在连
                        if on {
                            let state = ForwardState {
                                id: id.clone(),
                                ..Default::default()
                            };
                            this.forwards.states.insert(id.clone(), state);
                        }
                        this.app
                            .update(cx, |app, cx| app.store_arrived(&home, store, cx));
                    }
                    Err(err) => {
                        window.push_notification(Notification::error(err).autohide(false), cx)
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 开、关监听在本机的一条：那台主机起到目标的一段，本机的 kuaid 再把它接到本机的端口上。
    fn set_near(
        &mut self,
        forward: &Forward,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match on {
            true => self.open_near(forward, None, window, cx),
            false => {
                self.forwards.near.remove(&forward.id);
                cx.notify();
            }
        }
    }

    /// `again`：断了、改了以后重开的，那时主机的连接。
    fn open_near(
        &mut self,
        forward: &Forward,
        again: Option<Arc<Connection>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (key, id) = (forward.id.clone(), forward.id.clone());
        self.forwards.near.remove(&key);
        cx.notify();
        let Some((name, jumps)) = self.near_route(cx) else {
            return;
        };
        let on = again.clone();
        let (rule, route) = (forward.clone(), (name.clone(), jumps.clone()));
        let (home, port) = (self.home.clone(), forward.port);
        // 本机的 kuaid 照自己那份名单连：这边刚改的先等交到它那里
        let (connecting, local, synced) = self.app.update(cx, |app, cx| {
            let connecting = app.ssh_connect(&home, cx);
            (connecting, app.connect_local(cx), app.local_synced())
        });
        let task = cx.spawn_in(window, async move |this, cx| {
            let ended = async {
                let gone = || tr("连接已断开").to_string();
                // 本机的端口被占了就不用连了；重开的，上一次的可能正在放开
                let free = async |mut tries: u32, cx: &mut AsyncWindowContext| {
                    while TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
                        if tries == 0 {
                            return Err(tf!("端口 {port} 已被占用", port = port));
                        }
                        tries -= 1;
                        cx.background_executor().timer(REOPEN_WAIT).await;
                    }
                    Ok(())
                };
                free(if again.is_some() { REOPEN_TRIES } else { 0 }, cx).await?;
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let mut far = conn.ssh_forward_open(&id, BTreeMap::new());
                let far_port = match far.next().await {
                    Some(Ok(ForwardNow::Port(port))) => port,
                    Some(Ok(ForwardNow::Lost(why))) => return Err(why),
                    Some(Err(err)) => return Err(err.to_string()),
                    None => return Err(gone()),
                };
                // 本机的那一段：点名要这个端口，用不了就算没成
                let local = local.await.map_err(|err| err.to_string())?;
                synced.await;
                let mut ask = HostForward {
                    host: home,
                    port: far_port,
                    listen: Some(port),
                    strict: true,
                    // 那一段只听 127.0.0.1
                    ipv4: true,
                };
                let tell = |state: NearState, cx: &mut AsyncWindowContext| {
                    this.update(cx, |this, cx| {
                        if let Some(near) = this.forwards.near.get_mut(&id) {
                            if matches!(state, NearState::On) {
                                near.on = Some(conn.clone());
                            }
                            near.state = state;
                        }
                        cx.notify();
                    })
                    .map_err(|err| err.to_string())
                };
                // 本机到主机的那一段连着没成的次数；开成过没有
                let (mut tries, mut opened) = (0, false);
                loop {
                    let mut near = local.host_forward(&ask, Some(&name), &jumps);
                    let turn = match near.next().await {
                        Some(Ok(_)) => {
                            (tries, opened) = (0, true);
                            tell(NearState::On, cx)?;
                            // 一直开着：到目标的那一段断了，那台主机自己重连
                            loop {
                                futures::select_biased! {
                                    item = far.next().fuse() => match item {
                                        Some(Ok(ForwardNow::Port(port))) if port == ask.port => {
                                            tell(NearState::On, cx)?;
                                        }
                                        Some(Ok(ForwardNow::Port(port))) => break Turn::Moved(port),
                                        Some(Ok(ForwardNow::Lost(why))) => {
                                            tell(NearState::Lost(why.into()), cx)?;
                                        }
                                        Some(Err(err)) => break Turn::Over(err.to_string()),
                                        None => break Turn::Over(gone()),
                                    },
                                    item = near.next().fuse() => match item {
                                        Some(Err(err)) => break Turn::Near(format!("{err:#}")),
                                        _ => break Turn::Near(gone()),
                                    },
                                }
                            }
                        }
                        Some(Err(err)) => Turn::Near(format!("{err:#}")),
                        None => Turn::Near(gone()),
                    };
                    drop(near);
                    match turn {
                        Turn::Moved(port) => ask.port = port,
                        Turn::Over(why) => return Err::<(), String>(why),
                        // 主机停用了、改了设置的，由本机的 kuaid 停掉，这一条跟着去掉（[`SshPage::check_near`]）
                        Turn::Near(why) => {
                            let Some(wait) = RETRY.get(tries).filter(|_| opened) else {
                                return Err(why);
                            };
                            tries += 1;
                            tell(NearState::Lost(why.into()), cx)?;
                            cx.background_executor().timer(*wait).await;
                        }
                    }
                    free(REOPEN_TRIES, cx).await?;
                }
            }
            .await;
            if let Err(why) = ended {
                this.update_in(cx, |this, window, cx| {
                    if let Some(near) = this.forwards.near.get_mut(&id) {
                        near.state = NearState::Failed(why.into());
                    }
                    // 主机可能已经先连上了
                    this.revive_near(window, cx);
                    cx.notify();
                })
                .ok();
            }
        });
        let near = Near {
            state: NearState::Connecting,
            rule,
            route,
            on,
            _task: task,
        };
        self.forwards.near.insert(key, near);
    }

    /// 打开添加、编辑的那一块。`host`：添加时先选好的主机。
    pub(super) fn open_forward_draft(
        &mut self,
        forward: Option<&Forward>,
        host: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 别的主机的窗口里先选监听在本机
        let near = !self.is_local() && self.near_route(cx).is_some();
        let mut field = |hint: &'static str, value: String| {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value, window, cx);
                state
            });
            let watch =
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.save_forward(window, cx),
                        InputEvent::Change => cx.notify(),
                        _ => {}
                    }
                });
            (input, watch)
        };
        let text = |pick: fn(&Forward) -> String| forward.map(pick).unwrap_or_default();
        let (name, name_watch) = field(tr("名称"), text(|forward| forward.name.clone()));
        let (port, port_watch) = field(tr("端口"), text(|forward| forward.port.to_string()));
        let (target, target_watch) = field(
            tr("目标（地址:端口）"),
            text(|forward| forward.target.clone()),
        );
        name.focus_handle(cx).focus(window, cx);
        self.forwards.draft = Some(Draft {
            id: forward.map(|forward| forward.id.clone()),
            name,
            port,
            target,
            host: forward.map(|forward| forward.host.clone()).or(host),
            kind: forward.map_or(ForwardKind::Local, |forward| forward.kind),
            client: forward.map_or(near, |forward| forward.client),
            on: forward.is_some_and(|forward| forward.on),
            _watch: [name_watch, port_watch, target_watch],
        });
        cx.notify();
    }

    fn close_forward_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.forwards.draft.take().is_some() && self.scene == Scene::Forwards {
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    /// 那一块里填的一条；没填全、填得不对就没有。新添的还没有 id。
    fn forward_typed(&self, cx: &App) -> Option<Forward> {
        let draft = self.forwards.draft.as_ref()?;
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let port = read(&draft.port).parse::<u16>().ok()?;
        let target = match draft.kind {
            ForwardKind::Dynamic => String::new(),
            _ => forward_target(&read(&draft.target))?,
        };
        Some(Forward {
            id: draft.id.clone().unwrap_or_default(),
            name: read(&draft.name),
            host: draft.host.clone()?,
            kind: draft.kind,
            port: Some(port).filter(|port| *port != 0)?,
            target,
            client: draft.client && draft.kind != ForwardKind::Remote && !self.is_local(),
            on: draft.on,
        })
    }

    fn save_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut forward) = self.forward_typed(cx) else {
            return;
        };
        if forward.id.is_empty() {
            forward.id = self.app.read(cx).ssh_new_id(&self.home, 'f');
        }
        let home = self.home.clone();
        if !(self.app).update(cx, |app, cx| app.put_forward(&home, forward.clone(), cx)) {
            return;
        }
        // 问到的情况是照旧设置的，不留。本机开着的一段：只改了名字的接着用，改了路线的照新的重开
        self.forwards.states.remove(&forward.id);
        let near = self.forwards.near.get_mut(&forward.id);
        let reopens = near.is_some_and(|near| {
            let same = same_route(&near.rule, &forward);
            near.rule = forward.clone();
            !same
        });
        if reopens {
            let conn = self.app.read(cx).ssh_conn(&self.home);
            match forward.client {
                true => self.open_near(&forward, conn, window, cx),
                false => drop(self.forwards.near.remove(&forward.id)),
            }
        }
        self.close_forward_draft(window, cx);
    }

    fn remove_forward(&mut self, forward: &Forward, window: &mut Window, cx: &mut Context<Self>) {
        let name = match forward.name.is_empty() {
            true => rule(forward),
            false => forward.name.clone(),
        };
        let (this, app) = (cx.entity().downgrade(), self.app.clone());
        let (home, id) = (self.home.clone(), forward.id.clone());
        // 开着的（主机上、本机这一段）删了就停：经它的连接断开
        let active = forward.on || self.forwards.near.contains_key(&forward.id);
        let description = match active {
            true => tr("正在转发的连接将断开。"),
            false => tr("此操作无法撤销。"),
        };
        fr_ui::ui::confirm(
            tf!("删除端口转发 {name}？", name = name),
            description.to_string(),
            tr("删除"),
            true,
            window,
            cx,
            move |cx| {
                if app.update(cx, |app, cx| app.remove_forward(&home, &id, cx)) {
                    this.update(cx, |this, cx| {
                        this.forwards.near.remove(&id);
                        cx.notify();
                    })
                    .ok();
                }
            },
        );
    }

    /// 路径：每一台一个小牌，监听的一端标出来。
    fn render_path(hops: Vec<(String, String)>, cx: &App) -> Div {
        let theme = cx.theme();
        // 底色不用悬停的那个：鼠标移到行上时小牌还看得出来
        let (fg, muted, primary, hover) = (
            theme.foreground,
            theme.muted_foreground,
            theme.primary,
            theme.secondary,
        );
        let dim = ui::tones(cx).dim;
        let mut path = h_flex().min_w_0().gap(px(6.)).overflow_hidden();
        for (at, (name, value)) in hops.into_iter().enumerate() {
            let listening = at == 0;
            if !listening {
                let arrow = Icon::new(IconName::ChevronRight).size(px(12.));
                path = path.child(arrow.flex_none().text_color(dim));
            }
            let (bg, color) = match listening {
                true => (primary.opacity(0.16), primary),
                false => (hover, fg),
            };
            let value = (!value.is_empty()).then(|| {
                div()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(value)
            });
            path = path.child(
                h_flex()
                    .flex_none()
                    .h(px(24.))
                    .px(px(9.))
                    .gap(px(7.))
                    .rounded(px(7.))
                    .bg(bg)
                    .text_size(ui::text_px(13.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color)
                            .child(name),
                    )
                    .children(value),
            );
        }
        path
    }

    fn render_forward_draft(
        &self,
        draft: &Draft,
        hosts: &[(String, SharedString)],
        choices: &[(String, SharedString)],
        cx: &mut Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let typed = self.forward_typed(cx);
        let this = cx.entity().downgrade();
        let host_name = |id: &str| {
            let found = hosts.iter().find(|(other, _)| other == id);
            found.map(|(_, name)| name.clone())
        };
        let picked = draft.host.as_deref().and_then(host_name);
        let current = draft.host.clone();
        let choices = choices.to_vec();
        let host = Button::new("forward-host")
            .secondary()
            .label(picked.unwrap_or_else(|| tr("选择主机").into()))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                if choices.is_empty() {
                    return menu.item(PopupMenuItem::new(tr("暂无主机")).disabled(true));
                }
                menu = menu.max_h(px(360.)).scrollable(true);
                for (id, name) in &choices {
                    let on = current.as_ref() == Some(id);
                    let (this, id) = (this.clone(), id.clone());
                    let item = PopupMenuItem::new(name.clone()).checked(on);
                    menu = menu.item(item.on_click(move |_, _, cx| {
                        this.update(cx, |this, cx| {
                            if let Some(draft) = &mut this.forwards.draft {
                                draft.host = Some(id.clone());
                            }
                            cx.notify();
                        })
                        .ok();
                    }));
                }
                menu
            });
        let kind = |id: &'static str, kind: ForwardKind| {
            table::segment(id, kind_name(kind), draft.kind == kind, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(draft) = &mut this.forwards.draft {
                        draft.kind = kind;
                    }
                    cx.notify();
                },
            ))
        };
        let kinds = table::segments(cx)
            .child(kind("forward-kind-local", ForwardKind::Local))
            .child(kind("forward-kind-remote", ForwardKind::Remote))
            .child(kind("forward-kind-dynamic", ForwardKind::Dynamic));
        // 监听在哪：别的主机的窗口里，本地、动态转发才有得选
        let listen = |id: &'static str, label: SharedString, client: bool| {
            table::segment(id, label, draft.client == client, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Some(draft) = &mut this.forwards.draft {
                        draft.client = client;
                    }
                    cx.notify();
                },
            ))
        };
        let choosing =
            !self.is_local() && draft.kind != ForwardKind::Remote && self.near_route(cx).is_some();
        let listens = choosing.then(|| {
            h_flex()
                .flex_none()
                .gap(px(8.))
                .child(
                    div()
                        .ml(px(4.))
                        .text_size(ui::text_px(12.5))
                        .text_color(muted)
                        .child(tr("监听")),
                )
                .child(
                    table::segments(cx)
                        .child(listen("forward-listen-here", tr("本机").into(), true))
                        .child(listen("forward-listen-home", self.home_name(cx), false)),
                )
        });
        let target = match draft.kind {
            ForwardKind::Dynamic => div()
                .flex_1()
                .min_w_0()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child("SOCKS5"),
            _ => div().flex_1().min_w_0().child(Input::new(&draft.target)),
        };
        let first = h_flex()
            .gap(px(8.))
            .child(div().flex_none().w(px(128.)).child(Input::new(&draft.name)))
            .child(host)
            .child(kinds)
            .children(listens)
            .child(div().flex_none().w(px(78.)).child(Input::new(&draft.port)))
            .child(target);
        let preview = typed.as_ref().map(|forward| {
            let host = host_name(&forward.host).unwrap_or_default();
            let (home, here) = (self.home_name(cx), tr("本机"));
            Self::render_path(hops(forward, &host, &home, here), cx)
        });
        let save = match draft.id {
            Some(_) => tr("保存"),
            None => tr("添加"),
        };
        let second = h_flex()
            .gap(px(8.))
            .children(preview)
            .child(div().flex_1())
            .child(
                Button::new("forward-cancel")
                    .secondary()
                    .label(tr("取消"))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.close_forward_draft(window, cx)),
                    ),
            )
            .child(
                Button::new("forward-save")
                    .primary()
                    .label(save)
                    .disabled(typed.is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.save_forward(window, cx))),
            );
        table::add_rows(cx).gap(px(10.)).child(first).child(second)
    }

    fn render_forward_row(
        &self,
        index: usize,
        forward: &Forward,
        host: SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, success, danger) = (theme.muted_foreground, theme.success, theme.danger);
        let name = match forward.name.is_empty() {
            true => rule(forward),
            false => forward.name.clone(),
        };
        let quiet = |text: &'static str| {
            div()
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(text)
        };
        let state = h_flex().justify_end().gap(px(6.));
        let state = match self.forward_light(forward) {
            Light::Off => state,
            Light::Connecting => state
                .child(fr_ui::marks::sticks(13.))
                .child(quiet(tr("正在连接"))),
            Light::On => state
                .child(div().flex_none().size(px(7.)).rounded_full().bg(success))
                .child(quiet(tr("转发中"))),
            Light::Failed(why) => {
                let again = forward.clone();
                let retry = Button::new(("forward-retry", index))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::RotateCw))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_forward(&again, true, window, cx)
                    }));
                state
                    .child(
                        ui::clipped_with_tip(("forward-why", index), why.clone(), why)
                            .min_w_0()
                            .text_size(ui::text_px(12.5))
                            .text_color(danger),
                    )
                    .child(
                        div()
                            .id(("forward-retry-tip", index))
                            .flex_none()
                            .tooltip(|window, cx| ui::tip(tr("重试"), window, cx))
                            .child(retry),
                    )
            }
        };
        // 窗口的主机已经不在名单里：监听在本机的开不了
        let blocked = forward.client && self.near_route(cx).is_none();
        let toggled = forward.clone();
        let mut switch = Switch::new(("forward-on", index))
            .small()
            .checked(self.forward_wanted(forward))
            .disabled(blocked)
            .on_click(cx.listener(move |this, on: &bool, window, cx| {
                this.set_forward(&toggled, *on, window, cx)
            }));
        if blocked {
            switch = switch.tooltip(tr("未找到主机设置"));
        }
        let this = cx.entity().downgrade();
        let (for_edit, for_remove) = (forward.clone(), forward.clone());
        let more = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            let (edit, remove) = (this.clone(), this.clone());
            let (for_edit, for_remove) = (for_edit.clone(), for_remove.clone());
            menu.item(
                PopupMenuItem::new(tr("编辑")).on_click(move |_, window, cx| {
                    edit.update(cx, |this, cx| {
                        this.open_forward_draft(Some(&for_edit), None, window, cx)
                    })
                    .ok();
                }),
            )
            .separator()
            .item(
                PopupMenuItem::new(tr("删除…")).on_click(move |_, window, cx| {
                    remove
                        .update(cx, |this, cx| this.remove_forward(&for_remove, window, cx))
                        .ok();
                }),
            )
        };
        let tools = h_flex().justify_end().gap(px(4.)).child(switch).child(
            Button::new(("forward-more", index))
                .ghost()
                .small()
                .icon(ui::icon(IconName::Ellipsis))
                .dropdown_menu_with_anchor(Anchor::TopRight, more.clone()),
        );
        let (home, here) = (self.home_name(cx), tr("本机"));
        table::row(("forward-row", index), cx)
            .child(NAME.cell().child(table::name_cell(
                ("forward-name", index),
                IconName::ArrowLeftRight,
                muted,
                name,
            )))
            .child(KIND.cell().child(quiet(kind_name(forward.kind))))
            .child(
                PATH.cell()
                    .child(Self::render_path(hops(forward, &host, &home, here), cx)),
            )
            .child(STATE.cell().child(state))
            .child(ACTIONS.cell().child(tools))
            .context_menu(more)
            .into_any_element()
    }

    /// 主机详情里的「端口转发」：经这台主机的各条和开关，最后是添加。
    pub(super) fn render_host_forwards(&self, host: &str, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let forwards = self.app.read(cx).ssh_forwards(&self.home);
        let mut list = v_flex().pt(px(6.)).gap(px(2.)).child(
            div()
                .pb(px(4.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(tr("端口转发")),
        );
        let own = forwards.iter().filter(|forward| forward.host == host);
        for (index, forward) in own.enumerate() {
            let tip = match forward.name.is_empty() {
                true => rule(forward),
                false => forward.name.clone(),
            };
            let blocked = forward.client && self.near_route(cx).is_none();
            // 实际连上没有（和端口转发页一样）：失败的悬停看原因，拨一下开关重试
            let dot = |color: Hsla| div().flex_none().size(px(7.)).rounded_full().bg(color);
            let light: Option<AnyElement> = match self.forward_light(forward) {
                Light::Off => None,
                Light::Connecting => Some(fr_ui::marks::sticks(13.).into_any_element()),
                Light::On => Some(
                    div()
                        .id(("host-forward-light", index))
                        .child(dot(cx.theme().success))
                        .tooltip(|window, cx| ui::tip(tr("转发中"), window, cx))
                        .into_any_element(),
                ),
                Light::Failed(why) => Some(
                    div()
                        .id(("host-forward-light", index))
                        .child(dot(cx.theme().danger))
                        .tooltip(move |window, cx| ui::tip(why.clone(), window, cx))
                        .into_any_element(),
                ),
            };
            let toggled = forward.clone();
            let switch = Switch::new(("host-forward-on", index))
                .small()
                .checked(self.forward_wanted(forward))
                .disabled(blocked)
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    this.set_forward(&toggled, *on, window, cx)
                }));
            let kind = div()
                .flex_none()
                .text_size(ui::text_px(12.5))
                .text_color(muted)
                .child(kind_name(forward.kind));
            let text = ui::clipped_with_tip(("host-forward", index), rule(forward), tip)
                .flex_1()
                .min_w_0()
                .font_family(fr_ui::fonts::mono())
                .text_size(ui::text_px(12.5));
            list = list.child(
                h_flex()
                    .h(px(28.))
                    .gap(px(8.))
                    .child(kind)
                    .child(text)
                    .children(light)
                    .child(switch),
            );
        }
        let host = host.to_string();
        list.child(
            h_flex()
                .id("host-forward-add")
                .h(px(28.))
                .mx(px(-6.))
                .px(px(6.))
                .gap(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .hover(move |s| s.bg(hover))
                .child(Icon::new(IconName::Plus).size(px(14.)))
                .child(tr("添加端口转发"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_forwards(window, cx);
                    this.open_forward_draft(None, Some(host.clone()), window, cx);
                })),
        )
    }

    pub(super) fn render_forwards(&self, cx: &mut Context<Self>) -> AnyElement {
        let bg = cx.theme().background;
        let forwards = self.app.read(cx).ssh_forwards(&self.home);
        let all = self.app.read(cx).ssh_hosts(&self.home);
        // 能选的：插件连的不经 SSH，转发不了
        let choices: Vec<(String, SharedString)> = (all.iter())
            .filter(|host| host.connect.is_none())
            .map(|host| (host.id.clone(), host.name.clone().into()))
            .collect();
        let hosts: Vec<(String, SharedString)> = (all.into_iter())
            .map(|host| (host.id, host.name.into()))
            .collect();
        let on = (forwards.iter())
            .filter(|forward| self.forward_wanted(forward))
            .count();
        let head = table::head(
            tr("端口转发"),
            tf!("已启用 {n} 条", n = on).into(),
            self.kept_note(cx),
            cx,
        )
        .child(
            Button::new("forward-new")
                .primary()
                .icon(ui::icon(IconName::Plus))
                .label(tr("添加…"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_forward_draft(None, None, window, cx)
                })),
        );
        let draft = (self.forwards.draft.as_ref())
            .map(|draft| self.render_forward_draft(draft, &hosts, &choices, cx));
        let page = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(bg)
            .child(head)
            .children(draft);
        if forwards.is_empty() {
            return page
                .child(table::empty(tr("暂无端口转发"), cx))
                .into_any_element();
        }
        let host_name = |id: &str| {
            let found = hosts.iter().find(|(other, _)| other == id);
            found.map_or_else(|| "?".into(), |(_, name)| name.clone())
        };
        let rows = (forwards.iter().enumerate())
            .map(|(index, forward)| {
                self.render_forward_row(index, forward, host_name(&forward.host), cx)
            })
            .collect();
        page.child(table::header(
            &[
                (NAME, tr("名称")),
                (KIND, tr("类型")),
                (PATH, tr("路径")),
                (STATE, ""),
                (ACTIONS, ""),
            ],
            cx,
        ))
        .child(table::body("forward-rows", rows))
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Forward, ForwardKind, ForwardState, Light, hops, kept_light, rule};

    fn forward(kind: ForwardKind, target: &str, client: bool) -> Forward {
        Forward {
            id: "f1".into(),
            host: "db".into(),
            kind,
            port: 15432,
            target: target.into(),
            client,
            ..Default::default()
        }
    }

    #[test]
    fn 路径_监听的一端在前_目标在后() {
        let path = |forward: &Forward| {
            let hops = hops(forward, "db", "dev", "本机");
            let join = |(name, value): &(String, String)| format!("{name}{value}");
            hops.iter().map(join).collect::<Vec<_>>().join(" > ")
        };
        let local = forward(ForwardKind::Local, "127.0.0.1:5432", false);
        assert_eq!(path(&local), "dev:15432 > db127.0.0.1:5432");
        // 监听在本机的：中间隔着保存它的那台
        let near = forward(ForwardKind::Local, "127.0.0.1:5432", true);
        assert_eq!(path(&near), "本机:15432 > dev > db127.0.0.1:5432");
        // 远程：主机上监听，转回保存它的那台
        let remote = forward(ForwardKind::Remote, "127.0.0.1:3000", false);
        assert_eq!(path(&remote), "db:15432 > dev127.0.0.1:3000");
        let dynamic = forward(ForwardKind::Dynamic, "", false);
        assert_eq!(path(&dynamic), "dev:15432 > dbSOCKS5");
        assert_eq!(rule(&local), "15432 → 127.0.0.1:5432");
        assert_eq!(rule(&dynamic), "15432 SOCKS5");
    }

    #[test]
    fn 一直开着的那种_照问到的显示() {
        let state = |on, reason: Option<&str>| ForwardState {
            id: "f1".into(),
            on,
            reason: reason.map(str::to_string),
        };
        assert_eq!(
            kept_light(false, true, Some(&state(true, None))),
            Light::Off
        );
        assert_eq!(kept_light(true, true, Some(&state(true, None))), Light::On);
        assert_eq!(
            kept_light(true, true, Some(&state(false, None))),
            Light::Connecting
        );
        assert_eq!(
            kept_light(true, true, Some(&state(false, Some("端口已被占用")))),
            Light::Failed("端口已被占用".into())
        );
        // 还没问到的先当它在连；问到了却没有它，是没在转发
        assert_eq!(kept_light(true, false, None), Light::Connecting);
        assert!(matches!(kept_light(true, true, None), Light::Failed(_)));
    }
}
