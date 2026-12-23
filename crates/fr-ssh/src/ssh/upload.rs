//! 把文件拖进 SSH 终端：传到终端所在的目录（从标题里认，见 [`files::title_dir`]；认不出是主目录），
//! 走那台主机的传输队列（[`FilesView::upload`]），进度在终端下面。拖到终端上面时盖一句传到哪。

use std::path::PathBuf;

use super::*;

impl SshPage {
    /// 主机 `host` 的文件（没有就建）。
    pub(super) fn ensure_files(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FilesView> {
        if let Some(view) = self.files.get(host) {
            return view.clone();
        }
        let (app, home) = (self.app.clone(), self.home.clone());
        let id = host.to_string();
        let view = cx.new(|cx| FilesView::new(app, home, id, window, cx));
        let of = host.to_string();
        cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &FilesEvent, window, cx| match event {
                FilesEvent::Terminal(dir) => this.open_terminal_in(&of, dir.clone(), window, cx),
                FilesEvent::Follow => this.report_dir(window, cx),
            },
        )
        .detach();
        // 传输的进度也画在终端下面：队列变了这一页跟着重画
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        self.files.insert(host.to_string(), view.clone());
        view
    }

    /// 终端 `slot` 现在的目录（标题里认出来的）。
    fn term_dir(&self, slot: &TermSlot, cx: &App) -> Option<String> {
        let title = self.tab(slot)?.view.read(cx).title()?;
        files::title_dir(&title).map(str::to_string)
    }

    fn term_ready(&self, slot: &TermSlot, cx: &App) -> bool {
        self.tab(slot)
            .is_some_and(|tab| matches!(tab.view.read(cx).ssh_state(), SshState::Ready))
    }

    /// 文件拖进了终端 `slot`。
    pub(super) fn dropped(
        &mut self,
        slot: &TermSlot,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drop_over = None;
        cx.notify();
        let Some(host) = data::host_of(&slot.entry).map(str::to_string) else {
            return;
        };
        // 没有文件的连接方式（Telnet 这类）不接
        if !self.takes_files(&host, cx) {
            return;
        }
        if !self.term_ready(slot, cx) {
            let text = tr("终端未连接，无法上传").to_string();
            window.push_notification(fr_ui::failure::from_text(&text), cx);
            return;
        }
        let dir = self.term_dir(slot, cx);
        let files = self.ensure_files(&host, window, cx);
        files.update(cx, |files, cx| files.upload(paths, dir, window, cx));
    }

    /// 接在终端那一格上：文件拖到它上面时记下来（[`Self::render_drop_tip`] 照着画）。
    pub(super) fn drag_watch(
        slot: TermSlot,
        cx: &mut Context<Self>,
    ) -> impl Fn(&DragMoveEvent<ExternalPaths>, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
            let inside = event.bounds.contains(&event.event.position);
            let mine = this.drop_over.as_ref() == Some(&slot);
            if inside != mine {
                this.drop_over = inside.then(|| slot.clone());
                cx.notify();
            }
        })
    }

    /// 文件正拖在终端 `slot` 上面：盖一句传到哪。
    pub(super) fn render_drop_tip(
        &self,
        host: &HostLines,
        slot: &TermSlot,
        cx: &App,
    ) -> Option<AnyElement> {
        let over = self.drop_over.as_ref() == Some(slot) && cx.has_active_drag();
        if !over || !self.term_ready(slot, cx) || !self.takes_files(&host.id, cx) {
            return None;
        }
        let dir = self.term_dir(slot, cx).unwrap_or_else(|| "~".to_string());
        let place = format!("{}:{}", host.name, dir);
        let theme = cx.theme();
        let tip = h_flex()
            .max_w(relative(0.9))
            .gap(px(8.))
            .px(px(14.))
            .py(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.primary.opacity(0.5))
            .bg(theme.background)
            .shadow_md()
            .text_size(ui::text_px(13.))
            .text_color(theme.foreground)
            .child(
                Icon::new(IconName::Upload)
                    .size(px(15.))
                    .flex_none()
                    .text_color(theme.primary),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(tf!("上传到 {place}", place)),
            );
        Some(
            h_flex()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(tip)
                .into_any_element(),
        )
    }

    /// 这几台主机的传输队列（正在传的、没传成的），画在终端下面。
    pub(super) fn render_uploads(&self, hosts: &[&str], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut strips = Vec::new();
        for (index, host) in hosts.iter().enumerate() {
            if hosts[..index].contains(host) {
                continue;
            }
            let Some(files) = self.files.get(*host).cloned() else {
                continue;
            };
            if let Some(queue) = files.update(cx, |files, cx| files.render_queue(cx)) {
                let strip = div()
                    .id(("ssh-uploads", index))
                    .flex_none()
                    .mx(px(12.))
                    .mb(px(12.))
                    .child(queue);
                strips.push(strip.into_any_element());
            }
        }
        strips
    }
}
