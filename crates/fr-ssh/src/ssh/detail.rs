//! 终端右边的详情面板（地址、由谁发起、跳板机、连了多久、负载、端口转发），主机的负载，
//! 「记录输出」。
//!
//! 负载同一时间只盯一台：主机页选中的那台，或者详情面板开着时眼前这个终端的主机；不看了就停
//! （那边的 ssh 跟着结束）。

use std::time::Duration;

use fr_core::protocol::SshLoad;
use futures::StreamExt as _;
use gpui_kit::component::notification::NotificationType;

use super::*;

/// 详情面板的宽度
const WIDTH: f32 = 280.;
/// 负载读不到（主机连不上、断了）时隔这么久再试
const RETRY: Duration = Duration::from_secs(15);

/// 正盯着的那台主机的负载。
pub(super) struct Load {
    host: String,
    latest: Option<SshLoad>,
    /// 读不出来（不是 Linux、连不上）：不显示
    none: bool,
    _task: Task<()>,
}

/// 占了百分之几。
fn percent(used: u64, total: u64) -> Option<u32> {
    (total > 0).then(|| (used.min(total) * 100 / total) as u32)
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
            mine.any(|host| host.lines.iter().any(|line| line.mark == Mark::On))
        };
        let id = match self.scene {
            Scene::Hosts if self.group_form.is_none() && self.picks.len() < 2 => {
                self.picked.clone()?
            }
            Scene::Term if self.detail && !self.filing && !self.splitting() => {
                data::host_of(&self.shown.as_ref()?.entry)?.to_string()
            }
            _ => return None,
        };
        live(&id).then_some(id)
    }

    /// 对上要看的那台：换了就重新盯，不看了就停。
    pub(super) fn sync_load(&mut self, lines: &[HostLines], cx: &mut Context<Self>) {
        let wanted = self.load_wanted(lines);
        if self.load.as_ref().map(|load| &load.host) == wanted.as_ref() {
            return;
        }
        self.load = wanted.map(|host| {
            let (home, id) = (self.home.clone(), host.clone());
            let task = cx.spawn(async move |this, cx| {
                loop {
                    let asked = this.update(cx, |this, cx| {
                        let app = this.app.read(cx);
                        let conn = app.ssh_conn(&home)?;
                        Some(conn.ssh_load(&id, app.ssh_secrets(&home, &id)))
                    });
                    let Ok(stream) = asked else {
                        return;
                    };
                    let (mut seen, mut failed) = (false, stream.is_none());
                    if let Some(mut stream) = stream {
                        while let Some(item) = stream.next().await {
                            let Ok(load) = item else {
                                failed = true;
                                break;
                            };
                            seen = true;
                            let told =
                                this.update(cx, |this, cx| this.load_arrived(&id, Some(load), cx));
                            if told.is_err() {
                                return;
                            }
                        }
                    }
                    let told = this.update(cx, |this, cx| this.load_arrived(&id, None, cx));
                    // 一份都没来、也没出错：这台报不出负载（不是 Linux），不再试
                    if told.is_err() || !(seen || failed) {
                        return;
                    }
                    cx.background_executor().timer(RETRY).await;
                }
            });
            Load {
                host,
                latest: None,
                none: false,
                _task: task,
            }
        });
    }

    fn load_arrived(&mut self, host: &str, latest: Option<SshLoad>, cx: &mut Context<Self>) {
        if let Some(load) = self.load.as_mut().filter(|load| load.host == host) {
            load.none = latest.is_none();
            load.latest = latest;
            cx.notify();
        }
    }

    pub(super) fn drop_load(&mut self) {
        self.load = None;
    }

    /// 「负载」一段：CPU、内存、磁盘各一条。没在盯这台、读不出来时没有。
    pub(super) fn render_load(&self, host: &str, cx: &App) -> Option<Div> {
        let load = (self.load.as_ref()).filter(|load| load.host == host && !load.none)?;
        let theme = cx.theme();
        let (fg, muted, track, primary) = (
            theme.foreground,
            theme.muted_foreground,
            theme.secondary,
            theme.primary,
        );
        let row = |label: &'static str, part: Option<u32>, value: String| {
            let filled = part.unwrap_or(0).min(100) as f32 / 100.;
            h_flex()
                .h(px(26.))
                .gap(px(10.))
                .text_size(ui::text_px(12.5))
                .child(
                    div()
                        .flex_none()
                        .w(px(52.))
                        .whitespace_nowrap()
                        .text_color(muted)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .h(px(5.))
                        .rounded(px(3.))
                        .bg(track)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(filled))
                                .rounded(px(3.))
                                .bg(primary),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w(px(74.))
                        .text_right()
                        .text_color(fg)
                        .child(value),
                )
        };
        let latest = load.latest.as_ref();
        let share = |part: Option<u32>| match part {
            Some(part) => format!("{part}%"),
            None => "—".to_string(),
        };
        let cpu = latest.and_then(|load| load.cpu);
        let memory = latest.and_then(|load| percent(load.mem_used, load.mem_total));
        let disk = latest.and_then(|load| percent(load.disk_used, load.disk_total));
        let memory_text = match latest.filter(|load| load.mem_total > 0) {
            Some(load) => format!(
                "{} / {}",
                fr_ui::text::human_size(load.mem_used),
                fr_ui::text::human_size(load.mem_total)
            ),
            None => "—".to_string(),
        };
        Some(
            v_flex()
                .child(
                    div()
                        .pb(px(2.))
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tr("负载")),
                )
                .child(row("CPU", cpu, share(cpu)))
                .child(row(tr("内存"), memory, memory_text))
                .child(row(tr("磁盘"), disk, share(disk))),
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
                    window.push_notification(Notification::error(text).autohide(false), cx);
                }
                (Ok(_), Some(path)) if !on => {
                    let text = tf!("输出已保存到 {path}", path = path);
                    let note = ui::action_note(NotificationType::Info, text, move |_, _, _| {
                        let path = path.to_string();
                        // 本机的文件能直接在文件管理器里指出来；别的主机上的给路径
                        match local {
                            true => Button::new("ssh-record-reveal")
                                .label(fr_ui::shell::reveal_label())
                                .on_click(move |_, window, cx| {
                                    let shown = fr_ui::shell::reveal_in_explorer(&path);
                                    fr_ui::shell::report(shown, window, cx);
                                }),
                            false => Button::new("ssh-record-copy")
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
                .child(tr("正在记录"))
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

    /// 终端右边的详情面板。
    pub(super) fn render_term_detail(
        &self,
        host: &HostLines,
        line: &Line,
        server: Option<&Host>,
        since: Option<u64>,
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
            Some(host) => where_text(&self.app.read(cx).ssh_destination(&self.home, host)),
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
        let copy = Self::row_button("ssh-detail-copy", IconName::Copy, cx)
            .cursor_pointer()
            .tooltip(|window, cx| ui::tip(tr("复制"), window, cx))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
            });
        let route = self.app.read(cx).ssh_route(&self.home, &host.id);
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
            .children(
                lasted.map(|lasted| info(IconName::Clock, tr("已连接").into(), Some(lasted))),
            );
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
        let end = line.slot.clone();
        let actions = section().child(
            action("ssh-detail-end", IconName::X, tr("断开连接"), danger)
                .on_click(cx.listener(move |this, _, window, cx| this.end(&end, window, cx))),
        );
        let load = self.render_load(&host.id, cx);
        let split = || div().flex_none().h(px(1.)).bg(border);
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
            .child(split())
            .child(section().child(self.render_host_forwards(&host.id, cx)))
            .child(split())
            .child(actions)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::percent;

    #[test]
    fn 占了百分之几_总数读不到时没有() {
        assert_eq!(percent(1, 4), Some(25));
        assert_eq!(percent(9, 4), Some(100));
        assert_eq!(percent(1, 0), None);
    }
}
