//! 终端右边的详情面板（地址、由谁发起、跳板机、连了多久、负载、端口转发），主机的负载，
//! 「记录输出」。
//!
//! 负载同一时间只盯一台：主机页选中的那台，或者详情面板开着时眼前这个终端的主机；不看了就停
//! （那边的 ssh 跟着结束）。

use std::sync::Arc;

use fr_core::protocol::SystemInfo;
use gpui_kit::component::notification::NotificationType;

use super::*;
use crate::load::{self, Bar, Past};

/// 详情面板的宽度
const WIDTH: f32 = 280.;

/// 正盯着的那台主机的负载。
#[derive(Default)]
pub(super) struct Load {
    host: String,
    latest: Option<SystemInfo>,
    past: Past,
    /// 读不出来（不是 Linux）：不显示
    none: bool,
    /// 正在读；前面是连不连同进程、从哪条连接读，变了就重新开始
    reading: Option<((bool, Option<usize>), Task<()>)>,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl SshPage {
    /// 现在要看哪台主机的负载。
    fn load_wanted(&self, lines: &[HostLines]) -> Option<String> {
        if !self.visible {
            return None;
        }
        let live = |id: &str| {
            let mut mine = lines.iter().filter(|host| host.id == id);
            // 插件连的读不到负载
            mine.any(|host| host.way.id.is_empty() && host.live_term().is_some())
        };
        let id = match self.scene {
            Scene::Hosts if self.group_form.is_none() && self.picks.len() < 2 => {
                self.picked.clone()?
            }
            Scene::Term if self.detail && self.look == Look::Term && !self.splitting() => {
                data::host_of(&self.shown.as_ref()?.entry)?.to_string()
            }
            _ => return None,
        };
        live(&id).then_some(id)
    }

    /// 对上要看的那台：换了就重新盯，不看了就停。
    pub(super) fn sync_load(&mut self, lines: &[HostLines], cx: &mut Context<Self>) {
        let Some(host) = self.load_wanted(lines) else {
            self.load = None;
            return;
        };
        let (home, top) = (self.home.clone(), self.load_top);
        let conn = self.app.read(cx).ssh_conn(&home);
        let from = (top, conn.map(|conn| Arc::as_ptr(&conn) as usize));
        let load = self.load.get_or_insert_default();
        if load.host != host {
            *load = Load {
                host: host.clone(),
                ..Default::default()
            };
        }
        if load.none || !self.screen.yes() {
            load.reading = None;
            return;
        }
        if (load.reading.as_ref()).is_some_and(|(now, _)| *now == from) {
            return;
        }
        let id = host.clone();
        let task = load::watch(
            cx,
            move |this: &Self, cx| {
                let conn = this.app.read(cx).ssh_conn(&home)?;
                Some(conn.ssh_load(&id, Default::default(), top))
            },
            move |this, sample, cx| this.load_arrived(&host, sample, cx),
        );
        load.reading = Some((from, task));
    }

    /// 这一页画出来了、看不见了。
    pub(super) fn screen_changed(&mut self, cx: &mut Context<Self>) {
        if !self.screen.yes()
            && let Some(load) = &mut self.load
        {
            load.reading = None;
        }
        cx.notify();
    }

    fn load_arrived(&mut self, host: &str, sample: Option<SystemInfo>, cx: &mut Context<Self>) {
        let Some(load) = self.load.as_mut().filter(|load| load.host == host) else {
            return;
        };
        load.none = sample.is_none();
        if let Some(sample) = sample {
            load.past.keep(sample.cpu.percent);
            load.latest = Some(sample);
        }
        cx.notify();
    }

    pub(super) fn drop_load(&mut self) {
        self.load = None;
    }

    /// 「负载」一段。没在盯这台、读不出来时没有；头一份没到时先占着位置。
    pub(super) fn render_load(&self, host: &str, cx: &mut Context<Self>) -> Option<Div> {
        let load = (self.load.as_ref()).filter(|load| load.host == host && !load.none)?;
        let info = (load.latest.as_ref()).map(|info| fr_front::system::view(info, ""));
        let info = info.as_ref();
        let theme = cx.theme();
        let (fg, muted, hover) = (theme.foreground, theme.muted_foreground, theme.list_hover);
        let (dim, line) = (ui::tones(cx).dim, ui::tones(cx).line_strong);
        let cpu = info.and_then(|info| info.cpu);
        let mut rows = vec![Bar::meter(tr("内存"), info.map(|info| &info.mem))];
        if let Some(info) = info {
            rows.extend((info.swap.iter()).map(|swap| Bar::meter(swap.name.clone(), Some(swap))));
        }
        match info.map(|info| info.disks.as_slice()) {
            Some(disks @ [_, _, ..]) => rows.extend(
                (disks.iter()).map(|disk| Bar::meter(disk.name.clone(), Some(disk)).path()),
            ),
            disks => rows.push(Bar::meter(
                tr("磁盘"),
                disks.and_then(|disks| disks.first()),
            )),
        }
        let head = h_flex()
            .items_baseline()
            .pb(px(2.))
            .gap(px(10.))
            .text_size(ui::text_px(12.))
            .child(div().flex_none().text_color(muted).child(tr("负载")))
            .child(
                ui::clipped(
                    "ssh-load-system",
                    info.map_or_else(String::new, |info| info.brief.clone()),
                )
                .flex_1()
                .text_right()
                .text_color(dim),
            );
        let curve = div()
            .id("ssh-load-curve")
            .relative()
            .flex_none()
            .h(px(34.))
            .mt(px(2.))
            .mb(px(6.))
            .border_b_1()
            .border_color(line)
            .child(load.past.draw(cx))
            .tooltip(|window, cx| ui::tip(tr("最近 5 分钟"), window, cx));
        let net = h_flex()
            .flex_none()
            .h(px(26.))
            .gap(px(10.))
            .text_size(ui::text_px(12.5))
            .child(div().flex_1().min_w_0().text_color(muted).child(tr("网络")))
            .child(load::flow(info, cx));
        let (open, by) = (self.load_top, self.load_by);
        let me = cx.entity().downgrade();
        let seg = open.then(|| {
            load::by_seg(by, 20., cx, move |by, _, cx| {
                me.update(cx, |this, cx| {
                    this.load_by = by;
                    cx.notify();
                })
                .ok();
            })
        });
        let fold = h_flex()
            .flex_none()
            .min_h(px(28.))
            .justify_between()
            .child(
                h_flex()
                    .id("ssh-load-top")
                    .test_support()
                    .h(px(28.))
                    .mx(px(-6.))
                    .px(px(6.))
                    .gap(px(6.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .hover(|s| s.bg(hover).text_color(fg))
                    .child(
                        Icon::new(match open {
                            true => IconName::ChevronDown,
                            false => IconName::ChevronRight,
                        })
                        .size(px(13.))
                        .flex_none(),
                    )
                    .child(tr("占用最多的进程"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.load_top = !this.load_top;
                        cx.notify();
                    })),
            )
            .children(seg);
        // 刚展开时手上那一份还没有进程
        let listed = info.filter(|info| !info.by_mem.is_empty());
        Some(
            v_flex()
                .child(head)
                .child(
                    Bar::new("CPU", cpu)
                        .value(load::percent(cpu))
                        .tip(info.map_or_else(String::new, |info| info.cpu_model.clone()))
                        .narrow(0, cx),
                )
                .child(curve)
                .children(
                    (rows.into_iter().enumerate()).map(|(index, row)| row.narrow(index + 1, cx)),
                )
                .child(net)
                .child(fold)
                .children(open.then(|| load::processes(listed, by, false, cx))),
        )
    }

    // ---- 记录输出 ----

    /// 开、关终端的「记录输出」。停下时说一声文件在哪。
    pub(super) fn set_record(
        &mut self,
        line: &Line,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(id), Some(conn)) = (line.id.clone(), self.app.read(cx).ssh_conn(&self.home))
        else {
            return;
        };
        let (was, local) = (line.record.clone(), self.is_local());
        let asked = conn.ssh_record(&id.term, on);
        cx.spawn_in(window, async move |this, cx| {
            let result = asked.await;
            cx.update(|window, cx| match (result, was) {
                (Err(err), _) => {
                    let text = tf!("无法记录输出：{err}", err = format!("{err:#}"));
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                }
                (Ok(_), Some(path)) if !on => {
                    let text = tf!("输出已保存到 {path}", path = path);
                    let note = ui::action_note(NotificationType::Info, text, move |_, _, _| {
                        let path = path.to_string();
                        // 本机的文件能直接在文件管理器里指出来；别的主机上的给路径
                        match local {
                            true => Button::new("ssh-record-reveal")
                                .secondary()
                                .label(fr_ui::shell::reveal_label())
                                .on_click(move |_, window, cx| {
                                    let shown = fr_ui::shell::reveal_in_explorer(&path);
                                    fr_ui::shell::report(shown, window, cx);
                                }),
                            false => Button::new("ssh-record-copy")
                                .secondary()
                                .label(tr("复制路径"))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                }),
                        }
                    });
                    window.push_notification(note, cx);
                }
                _ => {}
            })
            .ok();
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// 顶栏上的「正在记录」：点一下停。没在记录时没有。
    pub(super) fn render_recording(
        &self,
        line: &Line,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let path = line.record.clone()?;
        let danger = cx.theme().danger;
        let line = line.clone();
        Some(
            h_flex()
                .id("ssh-recording")
                .flex_none()
                .h(px(26.))
                .px(px(9.))
                .gap(px(6.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(ui::text_px(12.5))
                .text_color(danger)
                .bg(danger.opacity(0.1))
                .hover(|s| s.bg(danger.opacity(0.18)))
                .child(div().size(px(7.)).rounded_full().bg(danger))
                .child(tr("正在记录…"))
                .tooltip(move |window, cx| {
                    ui::tip(tf!("停止记录：{path}", path = path), window, cx)
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.set_record(&line, false, window, cx)
                    }),
                )
                .into_any_element(),
        )
    }

    // ---- 详情面板 ----

    /// 终端、网页右边的详情面板；`lost` 是网页还在、插件说断开了的原因。
    pub(super) fn render_term_detail(
        &self,
        host: &HostLines,
        line: &Line,
        server: Option<&Host>,
        since: Option<u64>,
        lost: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, bar, hover, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.sidebar,
            theme.list_hover,
            theme.danger,
        );
        let address = match server {
            Some(host) => self.address(host, cx),
            None => host.name.to_string(),
        };
        let section = || v_flex().px(px(12.)).py(px(8.));
        let info = |icon: IconName, label: SharedString, value: Option<SharedString>| {
            h_flex()
                .h(px(30.))
                .gap(px(8.))
                .text_size(ui::text_px(13.))
                .child(Icon::new(icon).size(px(14.)).flex_none().text_color(muted))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(value.map(|value| {
                    div()
                        .flex_none()
                        .max_w(px(150.))
                        .truncate()
                        .text_color(muted)
                        .child(value)
                }))
        };
        let copied = address.clone();
        let copy = fr_ui::side_row::row_button("ssh-detail-copy", IconName::Copy, cx)
            .cursor_pointer()
            .tooltip(|window, cx| ui::tip(tr("复制"), window, cx))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        let route = self.app.read(cx).ssh_jumps(&self.home, &host.id);
        let route = (!route.is_empty()).then(|| {
            let names: Vec<&str> = route.iter().map(|name| name.as_ref()).collect();
            SharedString::from(names.join(tr("、")))
        });
        let lasted = since.map(|since| {
            SharedString::from(fr_core::task_text::uptime(now_secs().saturating_sub(since)))
        });
        let facts = section()
            .child(
                info(IconName::Server, address.into(), None)
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.5))
                    .child(copy),
            )
            .when(!self.is_local(), |facts| {
                let home = Some(self.home_name(cx));
                facts.child(info(IconName::Monitor, tr("发起连接").into(), home))
            })
            .children(
                route
                    .map(|route| info(IconName::CornerDownRight, tr("跳板机").into(), Some(route))),
            )
            .children(lasted.map(|lasted| info(IconName::Clock, tr("已连接").into(), Some(lasted))))
            .children(lost.clone().map(|text| {
                let text = Some(text).filter(|text| !text.is_empty());
                info(IconName::Unplug, tr("连接已断开").into(), text)
            }));
        let action = |id: &'static str, icon: IconName, label: &'static str, color: Hsla| {
            h_flex()
                .id(id)
                .h(px(32.))
                .px(px(8.))
                .mx(px(-8.))
                .gap(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(ui::text_px(13.))
                .text_color(color)
                .hover(|s| s.bg(hover))
                .child(Icon::new(icon).size(px(14.)).flex_none())
                .child(label)
        };
        let (end, look) = (line.slot.clone(), self.look);
        let text = match lost {
            Some(_) => tr("关闭连接"),
            None => tr("断开连接"),
        };
        let actions = section().child(
            action("ssh-detail-end", IconName::X, text, danger).on_click(cx.listener(
                move |this, _, window, cx| match look {
                    Look::Term => this.end(&end, window, cx),
                    _ => this.close_view(&end, window, cx),
                },
            )),
        );
        // 负载只有 SSH 的读得到；转发存在自己的主机上
        let ssh = host.way.id.is_empty();
        let own = self.app.read(cx).ssh_found(&self.home, &host.id).is_none();
        let load = ssh.then(|| self.render_load(&host.id, cx)).flatten();
        let split = || div().flex_none().h(px(1.)).bg(border);
        let forwards = (ssh && own).then(|| {
            let forwards = self.render_host_forwards(&host.id, cx);
            v_flex().child(split()).child(section().child(forwards))
        });
        v_flex()
            .id("ssh-term-detail")
            .flex_none()
            .w(px(WIDTH))
            .h_full()
            .rounded(px(12.))
            .border_1()
            .border_color(border)
            .bg(bar)
            .overflow_y_scroll()
            .child(facts)
            .children(load.map(|load| v_flex().child(split()).child(section().child(load))))
            .children(forwards)
            .child(split())
            .child(actions)
            .into_any_element()
    }
}
