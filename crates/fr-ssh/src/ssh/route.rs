//! 找路的样子：连接图（正在连、连不上）、卡片上的路径标记、详情里的路径链、选连接路径的下拉。

use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

use fr_core::i18n::tr;
use fr_core::protocol::{Leg, PathTry};
use fr_core::store::{AUTO, DIRECT, RouteTry};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::ssh_state::RouteNow;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 连接图里的一站：发起连接的那台、经的那台、跳板机、目标主机。
#[derive(Clone)]
pub(super) struct Stop {
    pub name: SharedString,
    /// 装着 kuaid 的电脑（画电脑图标）
    pub machine: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tone {
    Plain,
    Bad,
}

/// 连接图的一行：一条路径。
pub(super) struct GraphRow {
    /// 「直连」「经 X」；没找路的没有
    label: Option<SharedString>,
    stops: Vec<Stop>,
    /// 相邻两站之间各段
    links: Vec<Leg>,
    result: SharedString,
    tone: Tone,
    /// 还没试
    dim: bool,
}

/// 连接图各行。`route` 是找路试的各条（空的是没找路：一行，按登录进度）；`origin` 发起连接的那台；
/// `chain` 跳板机和目标主机；`stage` 已登录上几台；`failed` 没连上。
pub(super) fn rows(
    route: &[PathTry],
    origin: &SharedString,
    chain: &[SharedString],
    stage: u32,
    failed: bool,
) -> Vec<GraphRow> {
    let stage = stage as usize;
    // 第一台以后的各段：登录上前一台才开始连
    let logins = |passed: bool| -> Vec<Leg> {
        (1..chain.len())
            .map(|at| match () {
                _ if !passed || stage < at => Leg::Idle,
                _ if stage > at => Leg::Ok,
                _ if failed => Leg::Bad,
                _ => Leg::Run,
            })
            .collect()
    };
    let stops = |via: Option<&str>| {
        let mut stops = vec![Stop {
            name: origin.clone(),
            machine: true,
        }];
        stops.extend(via.map(|name| Stop {
            name: name.to_string().into(),
            machine: true,
        }));
        stops.extend(chain.iter().map(|name| Stop {
            name: name.clone(),
            machine: false,
        }));
        stops
    };
    if route.is_empty() {
        let first = match () {
            _ if stage > 0 => Leg::Ok,
            _ if failed => Leg::Bad,
            _ => Leg::Run,
        };
        let mut links = vec![first];
        links.extend(logins(true));
        let result: SharedString = match failed {
            true => SharedString::default(),
            false => tr("正在连接…").into(),
        };
        return vec![GraphRow {
            label: None,
            stops: stops(None),
            links,
            result,
            tone: Tone::Plain,
            dim: false,
        }];
    }
    (route.iter())
        .map(|path| {
            let via = (!path.via.is_empty()).then_some(path.name.as_str());
            let passed = path.tcp == Leg::Ok;
            let mut links = Vec::new();
            if via.is_some() {
                links.push(path.hop);
            }
            links.push(path.tcp);
            links.extend(logins(passed));
            let label: SharedString = match via {
                Some(name) => tf!("经 {m}", m = name).into(),
                None => tr("直连").into(),
            };
            let tried = path.hop != Leg::Idle || path.tcp != Leg::Idle;
            let bad = path.hop == Leg::Bad || path.tcp == Leg::Bad;
            let (result, tone): (SharedString, Tone) = match () {
                _ if passed && failed => (tr("未连接").into(), Tone::Bad),
                _ if passed => (tr("正在登录…").into(), Tone::Plain),
                _ if bad && !path.said.is_empty() => (path.said.clone().into(), Tone::Bad),
                _ if bad || (failed && tried) => (tr("未连接").into(), Tone::Bad),
                _ if tried => (tr("正在连接…").into(), Tone::Plain),
                _ if failed => (tr("未尝试").into(), Tone::Plain),
                _ => (SharedString::default(), Tone::Plain),
            };
            GraphRow {
                label: Some(label),
                stops: stops(via),
                links,
                result,
                tone,
                dim: !tried,
            }
        })
        .collect()
}

/// 不知道连到哪一段的（插件连的），一行：`result` 写在右边。没连上时，经跳板机的不知道断在哪，各段都灰着。
pub(super) fn once(
    origin: &SharedString,
    chain: &[SharedString],
    result: SharedString,
    failed: bool,
) -> Vec<GraphRow> {
    let stop = |name: &SharedString| Stop {
        name: name.clone(),
        machine: false,
    };
    let mut stops = vec![Stop {
        name: origin.clone(),
        machine: true,
    }];
    stops.extend(chain.iter().map(stop));
    let first = match (failed, chain.len()) {
        (false, _) => Leg::Run,
        (true, 1) => Leg::Bad,
        (true, _) => Leg::Idle,
    };
    let links = (0..chain.len()).map(|at| if at == 0 { first } else { Leg::Idle });
    vec![GraphRow {
        label: None,
        links: links.collect(),
        stops,
        result,
        tone: if failed { Tone::Bad } else { Tone::Plain },
        dim: false,
    }]
}

/// 画连接图：一条路径一行，各站之间的连线标出连到哪了。
pub(super) fn graph(rows: Vec<GraphRow>, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, danger) = (theme.foreground, theme.muted_foreground, theme.danger);
    let dim = ui::tones(cx).dim;
    v_flex()
        .w_full()
        .gap(px(4.))
        .children(rows.into_iter().enumerate().map(|(index, row)| {
            let mut line = h_flex().flex_1().min_w_0().overflow_hidden();
            for (at, stop) in row.stops.iter().enumerate() {
                if at > 0 {
                    let leg = row.links.get(at - 1).copied().unwrap_or_default();
                    line = line.child(link(leg, cx));
                }
                let reached = row.links.iter().take(at).all(|leg| *leg == Leg::Ok);
                let kind = match (at, reached) {
                    (0, _) => Kind::Origin,
                    (_, true) => Kind::Reached,
                    (_, false) => Kind::Ahead,
                };
                line = line.child(node(stop, kind, cx));
            }
            let tone = match row.tone {
                Tone::Bad => danger,
                Tone::Plain => muted,
            };
            h_flex()
                .w_full()
                .min_h(px(40.))
                .gap(px(14.))
                .children(row.label.map(|label| {
                    div()
                        .w(px(76.))
                        .flex_none()
                        .truncate()
                        .text_size(ui::text_px(13.))
                        .text_color(if row.dim { dim } else { fg })
                        .child(label)
                }))
                .child(line)
                .child(
                    ui::clipped(("ssh-route-result", index), row.result)
                        .w(px(150.))
                        .flex_none()
                        .text_size(ui::text_px(12.5))
                        .text_color(tone),
                )
        }))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Origin,
    Reached,
    Ahead,
}

fn node(stop: &Stop, kind: Kind, cx: &App) -> Div {
    let theme = cx.theme();
    let (fg, muted, primary, border, chip) = (
        theme.foreground,
        theme.muted_foreground,
        theme.primary,
        theme.border,
        theme.secondary,
    );
    let dim = ui::tones(cx).dim;
    let icon = match (kind, stop.machine) {
        (Kind::Origin, _) => Some(IconName::Monitor),
        (_, true) => Some(IconName::Server),
        _ => None,
    };
    let (text, mark) = match kind {
        Kind::Origin => (primary, primary),
        Kind::Reached => (fg, muted),
        Kind::Ahead => (dim, dim),
    };
    h_flex()
        .flex_none()
        .max_w(px(170.))
        .h(px(26.))
        .px(px(9.))
        .gap(px(5.))
        .rounded(px(8.))
        .text_size(ui::text_px(12.5))
        .text_color(text)
        .map(|node| match kind {
            Kind::Origin => node.bg(primary.opacity(0.16)),
            Kind::Reached => node.bg(chip),
            Kind::Ahead => node.border_1().border_color(border),
        })
        .children(icon.map(|icon| Icon::new(icon).size(px(13.)).flex_none().text_color(mark)))
        .child(div().min_w_0().truncate().child(stop.name.clone()))
}

/// 连线动起来的起点
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// 两站之间的一段：没试是灰的虚线，正在连是走动的虚线，连通是实线，断了是红的虚线加叉。
fn link(leg: Leg, cx: &App) -> Div {
    let theme = cx.theme();
    let (color, dashed, moving) = match leg {
        Leg::Idle => (ui::tones(cx).line_strong, true, false),
        Leg::Run => (theme.primary, true, true),
        Leg::Ok => (theme.success, false, false),
        Leg::Bad => (theme.danger.opacity(0.6), true, false),
    };
    let (danger, bg) = (theme.danger, theme.background);
    let line = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (left, width) = (f32::from(bounds.origin.x), f32::from(bounds.size.width));
            let top = f32::from(bounds.origin.y) + (f32::from(bounds.size.height) - 2.) / 2.;
            let bar = |from: f32, to: f32| {
                Bounds::new(point(px(from), px(top)), size(px(to - from), px(2.)))
            };
            if !dashed {
                window.paint_quad(fill(bar(left, left + width), color));
                return;
            }
            let shift = match moving {
                true => 8. * (START.elapsed().as_millis() % 450) as f32 / 450.,
                false => 0.,
            };
            let mut x = left - 8. + shift;
            while x < left + width {
                let (from, to) = (x.max(left), (x + 4.).min(left + width));
                if to > from {
                    window.paint_quad(fill(bar(from, to), color));
                }
                x += 8.;
            }
            if moving {
                window.request_animation_frame();
            }
        },
    )
    .size_full();
    div()
        .relative()
        .flex_1()
        .min_w(px(24.))
        .h(px(18.))
        .mx(px(5.))
        .child(line)
        .when(leg == Leg::Bad, |link| {
            link.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .bg(bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::X).size(px(11.)).text_color(danger)),
                    ),
            )
        })
}

/// 详情里的路径链：本机 › 经的那台 › 跳板机 › 目标主机。
pub(super) fn chain(stops: &[Stop], cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, primary, chip) = (theme.muted_foreground, theme.primary, theme.secondary);
    let dim = ui::tones(cx).dim;
    let last = stops.len().saturating_sub(1);
    let mut line = h_flex().flex_wrap().gap(px(4.)).text_size(ui::text_px(13.));
    for (at, stop) in stops.iter().enumerate() {
        if at > 0 {
            line = line.child(div().text_color(dim).child("›"));
        }
        let origin = at == 0;
        let icon = (stop.machine || origin).then_some(match origin {
            true => IconName::Monitor,
            false => IconName::Server,
        });
        line = line.child(
            h_flex()
                .flex_none()
                .max_w(px(200.))
                .h(px(24.))
                .px(px(8.))
                .gap(px(5.))
                .rounded(px(7.))
                .map(|node| match origin {
                    true => node.bg(primary.opacity(0.16)).text_color(primary),
                    false => node.bg(chip),
                })
                .when(at == last, |node| node.font_weight(FontWeight::MEDIUM))
                .children(icon.map(|icon| {
                    Icon::new(icon)
                        .size(px(13.))
                        .flex_none()
                        .text_color(if origin { primary } else { muted })
                }))
                .child(div().min_w_0().truncate().child(stop.name.clone())),
        );
    }
    line
}

/// 从 `origin` 连一台走的各站：经的那台（有的话）、跳板机、目标主机。
pub(super) fn stops(
    origin: SharedString,
    now: &RouteNow,
    jumps: &[SharedString],
    target: SharedString,
) -> Vec<Stop> {
    let mut stops = vec![Stop {
        name: origin,
        machine: true,
    }];
    stops.extend(now.via.as_ref().map(|(_, name)| Stop {
        name: name.clone(),
        machine: true,
    }));
    stops.extend(jumps.iter().chain([&target]).map(|name| Stop {
        name: name.clone(),
        machine: false,
    }));
    stops
}

/// 卡片上的路径标记：固定了的标图钉，经别的主机连通过的标路径图标；自动直连的不标。
pub(super) fn tag(
    id: impl Into<ElementId>,
    app: &AppState,
    home: &str,
    now: &RouteNow,
    path: &[Stop],
    cx: &App,
) -> Option<Stateful<Div>> {
    let pinned = now.pin.is_some();
    let text = match (&now.via, &now.pin) {
        (Some((_, name)), _) => name.clone(),
        (None, Some(pin)) => app.ssh_route_name(home, Some(pin)),
        (None, None) => return None,
    };
    let names: Vec<&str> = path.iter().map(|stop| stop.name.as_ref()).collect();
    let tip: SharedString = match (pinned, now.via.is_some()) {
        (true, true) => tf!("经由 {path} · 已固定", path = names.join(" → ")).into(),
        (true, false) => tr("已固定").into(),
        (false, _) => tf!("经由 {path}", path = names.join(" → ")).into(),
    };
    let theme = cx.theme();
    let (muted, chip) = (theme.muted_foreground, theme.secondary);
    let icon = match pinned {
        true => IconName::Pin,
        false => IconName::Route,
    };
    Some(
        h_flex()
            .id(id)
            .flex_none()
            .max_w(px(120.))
            .h(px(18.))
            .px(px(6.))
            .gap(px(4.))
            .rounded(px(5.))
            .bg(chip)
            .text_size(ui::text_px(11.5))
            .text_color(muted)
            .child(Icon::new(icon).size(px(11.)).flex_none())
            .child(div().min_w_0().truncate().child(text))
            .tooltip(move |window, cx| ui::tip(tip.clone(), window, cx)),
    )
}

/// 连接路径下拉里的一项。
#[derive(Clone)]
pub(crate) struct Choice {
    /// None 是沿用分组、上级（没有可沿用的就是自动）
    pub value: Option<String>,
    pub name: SharedString,
    /// 上次的结果（详情里的才有）
    pub sub: Option<SharedString>,
}

/// 连接路径的几个选项：沿用（或自动）、自动（有可沿用的才单列）、直连、经各台。`inherit` 是沿用的
/// 那条的说法（「沿用分组：经 X（甲公司）」），没有可沿用的是 None；`now` 现在选的（选着名单里没有的
/// 那台也列上）；`tries` 是各条上次的结果（详情里的）。
pub(crate) fn choices(
    app: &AppState,
    home: &str,
    inherit: Option<SharedString>,
    now: Option<&str>,
    tries: Option<(&std::collections::BTreeMap<String, RouteTry>, Option<&str>)>,
) -> Vec<Choice> {
    let result = |key: &str| -> Option<SharedString> {
        let (tries, _) = tries?;
        Some(match tries.get(key) {
            Some(tried) => tried_text(tried),
            None => tr("尚未使用").into(),
        })
    };
    // 自动那一项：现在经哪台（上次连通的）
    let auto_sub = tries.map(|(_, last)| -> SharedString {
        match last {
            None => tr("先直连，不通再经其他主机").into(),
            Some(DIRECT) => tr("当前直连").into(),
            Some(machine) => tf!("当前经 {m}", m = app.ssh_machine_name(home, machine)).into(),
        }
    });
    let mut list = Vec::new();
    let auto = Choice {
        value: None,
        name: tr("自动").into(),
        sub: auto_sub,
    };
    match inherit {
        Some(inherit) => {
            list.push(Choice {
                value: None,
                name: inherit,
                sub: None,
            });
            list.push(Choice {
                value: Some(AUTO.to_string()),
                ..auto
            });
        }
        None => list.push(auto),
    }
    list.push(Choice {
        value: Some(DIRECT.to_string()),
        name: tr("直连").into(),
        sub: result(DIRECT),
    });
    let mut peers = app.ssh_route_peers(home);
    if let Some(now) = now.filter(|now| ![AUTO, DIRECT].contains(now))
        && !peers.iter().any(|(machine, _)| machine == now)
    {
        peers.push((now.to_string(), app.ssh_machine_name(home, now)));
    }
    for (machine, name) in peers {
        let sub = result(&machine);
        list.push(Choice {
            value: Some(machine),
            name: tf!("经 {m}", m = name).into(),
            sub,
        });
    }
    list
}

/// 一条路径上次的结果：「用时 1.4 秒 · 3 分钟前」「超时 · 昨天」。
fn tried_text(tried: &RouteTry) -> SharedString {
    let when = fr_core::task_text::ago(tried.at / 1000, fr_core::store::now_ms() / 1000);
    match tried.ok {
        // 不到 1 秒的写毫秒，免得写成「0.0 秒」
        true if tried.took < 1000 => {
            tf!("用时 {ms} 毫秒 · {d}", ms = tried.took.max(1), d = when).into()
        }
        true => tf!(
            "用时 {s} 秒 · {d}",
            s = format!("{:.1}", tried.took as f64 / 1000.),
            d = when
        )
        .into(),
        false => {
            // 「超时（3 秒）」只留「超时」
            let said = tried
                .said
                .split(['（', '('])
                .next()
                .unwrap_or_default()
                .trim();
            let said = match said.is_empty() {
                true => tr("未连接").to_string(),
                false => said.to_string(),
            };
            tf!("{why} · {d}", why = said, d = when).into()
        }
    }
}

/// 选连接路径的下拉。`compact` 是详情里的小按钮，否则是表单里占满一格的。
pub(crate) fn picker(
    id: &'static str,
    list: Vec<Choice>,
    now: Option<String>,
    compact: bool,
    pick: impl Fn(Option<String>, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let shown = (list.iter())
        .find(|choice| choice.value == now)
        .map(|choice| choice.name.clone())
        .unwrap_or_else(|| tr("自动").into());
    let pick = Rc::new(pick);
    let button = Button::new(id)
        .secondary()
        .child(h_flex().min_w_0().child(div().truncate().child(shown)))
        .dropdown_caret(true);
    let button = match compact {
        true => button.small(),
        false => button.w_full(),
    };
    button.dropdown_menu(move |menu, _, cx| {
        let muted = cx.theme().muted_foreground;
        let mut menu = menu.min_w(px(240.)).max_h(px(360.)).scrollable(true);
        for (at, choice) in list.iter().enumerate() {
            // 沿用、自动之后隔开
            if at > 0 && choice.value.as_deref() == Some(DIRECT) {
                menu = menu.separator();
            }
            let (name, sub) = (choice.name.clone(), choice.sub.clone());
            let (to, pick) = (choice.value.clone(), pick.clone());
            menu = menu.item(
                PopupMenuItem::element(move |_, _| {
                    v_flex()
                        .gap(px(1.))
                        .child(name.clone())
                        .children(sub.clone().map(|sub| {
                            div()
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(sub)
                        }))
                })
                .checked(choice.value == now)
                .on_click(move |_, window, cx| pick(to.clone(), window, cx)),
            );
        }
        menu
    })
}

#[cfg(test)]
mod tests {
    use fr_core::protocol::{Leg, PathTry};
    use fr_core::store::RouteTry;
    use gpui_kit::SharedString;

    use super::{GraphRow, rows, tried_text};

    fn tried(via: &str, name: &str, hop: Leg, tcp: Leg, said: &str) -> PathTry {
        PathTry {
            via: via.into(),
            name: name.into(),
            hop,
            tcp,
            said: said.into(),
            took: 0,
        }
    }

    fn texts(rows: &[GraphRow]) -> Vec<(String, Vec<Leg>, String)> {
        (rows.iter())
            .map(|row| {
                let names: Vec<&str> = row.stops.iter().map(|stop| stop.name.as_ref()).collect();
                (names.join(">"), row.links.clone(), row.result.to_string())
            })
            .collect()
    }

    #[test]
    fn 连接图_直连超时后经别的主机逐跳连上() {
        let route = [
            tried("", "", Leg::Idle, Leg::Bad, "超时（3 秒）"),
            tried("m1", "atlas", Leg::Ok, Leg::Ok, ""),
        ];
        let chain: Vec<SharedString> = vec!["gw".into(), "web".into()];
        let origin: SharedString = "本机".into();
        // 登录上跳板机，正在连目标主机
        let got = texts(&rows(&route, &origin, &chain, 1, false));
        assert_eq!(
            got,
            [
                (
                    "本机>gw>web".into(),
                    vec![Leg::Bad, Leg::Idle],
                    "超时（3 秒）".into()
                ),
                (
                    "本机>atlas>gw>web".into(),
                    vec![Leg::Ok, Leg::Ok, Leg::Run],
                    "正在登录…".into()
                ),
            ]
        );
        // 目标主机没登录上：那一段断了
        let got = texts(&rows(&route, &origin, &chain, 1, true));
        assert_eq!(got[1].1, [Leg::Ok, Leg::Ok, Leg::Bad]);
        assert_eq!(got[1].2, "未连接");
    }

    #[test]
    fn 连接图_没试的路径灰着_连不上时写未尝试() {
        let route = [
            tried("", "", Leg::Idle, Leg::Run, ""),
            tried("m1", "atlas", Leg::Idle, Leg::Idle, ""),
        ];
        let chain: Vec<SharedString> = vec!["web".into()];
        let origin: SharedString = "本机".into();
        let connecting = rows(&route, &origin, &chain, 0, false);
        assert!(!connecting[0].dim && connecting[1].dim);
        assert_eq!(connecting[0].result, "正在连接…");
        assert_eq!(connecting[1].result, "");
        let failed = rows(&route, &origin, &chain, 0, true);
        assert_eq!(failed[0].result, "未连接");
        assert_eq!(failed[1].result, "未尝试");
    }

    #[test]
    fn 连接图_没找路的一行按登录进度() {
        let chain: Vec<SharedString> = vec!["gw".into(), "web".into()];
        let origin: SharedString = "本机".into();
        let got = texts(&rows(&[], &origin, &chain, 0, false));
        assert_eq!(got[0].1, [Leg::Run, Leg::Idle]);
        let got = texts(&rows(&[], &origin, &chain, 1, true));
        assert_eq!(got[0].1, [Leg::Ok, Leg::Bad]);
    }

    #[test]
    fn 上次的结果_超时只留超时() {
        let now = fr_core::store::now_ms();
        let bad = RouteTry {
            at: now,
            ok: false,
            took: 0,
            said: "超时（3 秒）".into(),
        };
        assert_eq!(tried_text(&bad), "超时 · 刚刚");
        let ok = RouteTry {
            at: now,
            ok: true,
            took: 1400,
            said: String::new(),
        };
        assert_eq!(tried_text(&ok), "用时 1.4 秒 · 刚刚");
        let quick = RouteTry { took: 42, ..ok };
        assert_eq!(tried_text(&quick), "用时 42 毫秒 · 刚刚");
    }
}
