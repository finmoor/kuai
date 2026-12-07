//! 端口转发页（左栏「端口转发」）：窗口的那台主机上保存的转发规则。
//!
//! 开着的由那台主机的 kuaid 一直开着（`ssh_forward_set`；关了 Kuai 还在，断了它自己重连），这一页
//! 显示着时隔一会儿问一遍各条连上没有（`ssh.forward.states`）。别的主机的窗口里监听在本机的
//! （[`Forward::client`]）分两段：那台主机起到目标的一段（`ssh.forward.open`），本机再用 ssh 把它
//! 接到自己的端口上（[`fr_channel::forward`]）；开没开只在这一页记着，换主机、关窗口就停。

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fr_channel::ConnectOptions;
use fr_core::protocol::ForwardState;
use fr_core::store::{Forward, ForwardKind, forward_target};
use futures::StreamExt as _;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;

use super::table::{self, Col};
use super::*;
use crate::app_state::{connect_options, jump_options};

const NAME: Col = Col::Share(0.6, 120.);
const KIND: Col = Col::Fixed(44.);
const PATH: Col = Col::Share(2., 200.);
const STATE: Col = Col::Share(1.2, 150.);
const ACTIONS: Col = Col::Fixed(72.);
/// 隔多久问一遍各条连上没有
const POLL: Duration = Duration::from_millis(1500);
/// 本机的那一段起了以后等端口接得通，最多等这么久（要密码时还要输入）
const READY_WAIT: Duration = Duration::from_secs(60);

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
    Failed(SharedString),
}

/// 监听在本机的一条：丢掉就停（两段的 ssh 跟着结束）。
struct Near {
    state: NearState,
    _task: Task<()>,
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
        (true, None) => Light::Failed(tr("未在转发").into()),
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
    pub(super) fn watch_forwards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.forwards.turn += 1;
        let (turn, home) = (self.forwards.turn, self.home.clone());
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let conn = this.update(cx, |this, cx| {
                    let watching = this.forwards.turn == turn
                        && this.visible
                        && this.scene == Scene::Forwards
                        && this.home == home;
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

    /// 本机到窗口的那台主机怎么连（监听在本机的转发，本机的那一段用）。经别的主机转接的窗口没有。
    fn near_route(&self, cx: &App) -> Option<(String, ConnectOptions)> {
        let app = self.app.read(cx);
        let server = app.server(&self.home)?;
        let mut options = connect_options(server);
        let route = app.settings.route(&self.home);
        options.jumps = route.into_iter().map(jump_options).collect();
        Some((server.destination.clone(), options))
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
                Some(NearState::Failed(why)) => Light::Failed(why.clone()),
            };
        }
        match forwards.setting.get(&forward.id) {
            Some(true) => Light::Connecting,
            Some(false) => Light::Off,
            None => kept_light(forward.on, forwards.asked, forwards.states.get(&forward.id)),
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
        let secrets = match on {
            true => self.app.read(cx).ssh_secrets(&home, &forward.host),
            false => BTreeMap::new(),
        };
        self.forwards.setting.insert(id.clone(), on);
        self.forwards.states.remove(&id);
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        cx.spawn_in(window, async move |this, cx| {
            let set = async {
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let set = conn.ssh_forward_set(&id, on, secrets).await;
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

    /// 开、关监听在本机的一条：那台主机起到目标的一段，本机再接到自己的端口上。
    fn set_near(
        &mut self,
        forward: &Forward,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (key, id) = (forward.id.clone(), forward.id.clone());
        self.forwards.near.remove(&key);
        cx.notify();
        let (true, Some((destination, options))) = (on, self.near_route(cx)) else {
            return;
        };
        let (home, port) = (self.home.clone(), forward.port);
        let connecting = self.app.update(cx, |app, cx| app.ssh_connect(&home, cx));
        let task = cx.spawn_in(window, async move |this, cx| {
            let ended = async {
                // 本机的端口被占了就不用连了
                if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_err() {
                    return Err(tf!("端口 {port} 已被占用", port = port));
                }
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let mut far = conn.ssh_forward_open(&id, BTreeMap::new());
                let far_port = match far.next().await {
                    Some(Ok(port)) => port,
                    Some(Err(err)) => return Err(err.to_string()),
                    None => return Err(tr("连接已断开").to_string()),
                };
                let timer = cx.background_executor().clone();
                let near = cx.background_spawn(async move {
                    let mut process = fr_channel::forward(&destination, &options, port, far_port)
                        .map_err(|err| format!("{err:#}"))?;
                    // ssh 登录上、转发开好以后本机这一头才接得通；先退出了就是没成
                    let started = Instant::now();
                    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
                    loop {
                        if let Some(why) = process.exited() {
                            return Err(why);
                        }
                        if TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_ok()
                        {
                            return Ok(process);
                        }
                        if started.elapsed() > READY_WAIT {
                            return Err(tr("等待转发超时").to_string());
                        }
                        timer.timer(Duration::from_millis(200)).await;
                    }
                });
                let process = Arc::new(Mutex::new(Some(near.await?)));
                this.update(cx, |this, cx| {
                    crate::port_forward::hold(&home, &process, cx);
                    if let Some(near) = this.forwards.near.get_mut(&id) {
                        near.state = NearState::On;
                    }
                    cx.notify();
                })
                .map_err(|err| err.to_string())?;
                // 一直开着：哪一段断了都算断了
                loop {
                    let ended = futures::select_biased! {
                        item = far.next().fuse() => Some(match item {
                            Some(Err(err)) => err.to_string(),
                            _ => tr("连接已断开").to_string(),
                        }),
                        _ = cx.background_executor().timer(Duration::from_secs(1)).fuse() => {
                            match process.lock().unwrap().as_mut() {
                                Some(process) => process.exited(),
                                // 主机停用、改了地址：被停掉了
                                None => Some(tr("连接已断开").to_string()),
                            }
                        }
                    };
                    if let Some(why) = ended {
                        return Err::<(), String>(why);
                    }
                }
            }
            .await;
            if let Err(why) = ended {
                this.update(cx, |this, cx| {
                    if let Some(near) = this.forwards.near.get_mut(&id) {
                        near.state = NearState::Failed(why.into());
                    }
                    cx.notify();
                })
                .ok();
            }
        });
        let near = Near {
            state: NearState::Connecting,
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
        // 别的主机的窗口里先选监听在本机（连不过去的选不了）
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
        let (target, target_watch) =
            field(tr("目标 地址:端口"), text(|forward| forward.target.clone()));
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
        // 改了的那条：本机开着的一段、问到的情况都是照旧设置的，不留
        self.forwards.near.remove(&forward.id);
        self.forwards.states.remove(&forward.id);
        let home = self.home.clone();
        if (self.app).update(cx, |app, cx| app.put_forward(&home, forward, cx)) {
            self.close_forward_draft(window, cx);
        }
    }

    fn remove_forward(&mut self, forward: &Forward, window: &mut Window, cx: &mut Context<Self>) {
        let name = match forward.name.is_empty() {
            true => rule(forward),
            false => forward.name.clone(),
        };
        let (this, app) = (cx.entity().downgrade(), self.app.clone());
        let (home, id) = (self.home.clone(), forward.id.clone());
        crate::manager::confirm(
            tf!("删除端口转发 {name}？", name = name),
            String::new(),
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
                    .font_family(crate::fonts::mono())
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
        let choices = hosts.to_vec();
        let host = Button::new("forward-host")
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
        let second =
            h_flex()
                .gap(px(8.))
                .children(preview)
                .child(div().flex_1())
                .child(Button::new("forward-cancel").label(tr("取消")).on_click(
                    cx.listener(|this, _, window, cx| this.close_forward_draft(window, cx)),
                ))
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
                .child(Spinner::new().xsmall())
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
        // 经别的主机转接的窗口：本机连不过去，监听在本机的开不了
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
            switch = switch.tooltip(tr("经其他主机连接时无法在本机监听"));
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
                .font_family(crate::fonts::mono())
                .text_size(ui::text_px(12.5));
            list = list.child(
                h_flex()
                    .h(px(28.))
                    .gap(px(8.))
                    .child(kind)
                    .child(text)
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
        let hosts: Vec<(String, SharedString)> = (self.app.read(cx).ssh_hosts(&self.home))
            .into_iter()
            .map(|host| (host.id, host.name.into()))
            .collect();
        let on = (forwards.iter())
            .filter(|forward| self.forward_wanted(forward))
            .count();
        let head = table::head(
            tr("端口转发"),
            tf!("已开启 {n}", n = on).into(),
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
            .map(|draft| self.render_forward_draft(draft, &hosts, cx));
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
