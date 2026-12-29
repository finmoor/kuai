//! 文件页里网页（`.html`）的预览：标题行「源文件｜预览」切过去才载入，经本机网页服务
//! （[`fr_ui::web_serve`]）读，远程主机上的也能看。
//!
//! 页面里的脚本是仓库的内容，不一定信得过：每个文件都从源文件看起，不记住上次看的是预览；各仓库的
//! Cookie、存储互相分开（端口本来就各是各的，但 Cookie 不分端口）。
//!
//! 预览的是磁盘上的那一版：保存了、磁盘上的变了就重新载入，还没保存的在上面提示。

use std::hash::{BuildHasher as _, BuildHasherDefault, DefaultHasher};
use std::time::Duration;

use fr_core::i18n::tr;
use fr_ui::open_with::is_html;
use fr_ui::settings::RepoEntry;
use fr_ui::web_serve;
use fr_webview::WebView;
use gpui_kit::*;

use super::RepoView;
use super::files::OpenFile;

/// 正看着的网页每隔这么久核对一次磁盘：改过的文件又改了，仓库的状态没变，主机不会说（网页端看文件
/// 时也是这样核对）。
const FOLLOW: Duration = Duration::from_secs(3);

/// 一个文件嵌着的网页：网页的预览，看 PDF 的那一页（[`super::pdf`]）。
pub(super) struct WebPreview {
    pub(super) view: Entity<WebView>,
    /// PDF 打开时照的样子
    pub(super) look: Option<super::pdf::Look>,
    pub(super) _follow: Task<()>,
}

impl OpenFile {
    /// 正看着的网页预览、PDF。
    pub(super) fn shown_web(&self) -> Option<&Entity<WebView>> {
        let shown = self.is_pdf() || (self.rendered && !self.via_plugin());
        let web = self.web.as_ref().filter(|_| shown)?;
        Some(&web.view)
    }
}

impl RepoView {
    /// 这个文件的网页预览，没有就建一个。不是网页的是 None。
    pub(super) fn html_preview(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<WebView>> {
        let space = space_of(&self.entry);
        let html = |tab: &&mut OpenFile| is_html(&tab.path) && !tab.via_plugin();
        let tab = self.files.tab_mut(id).filter(html)?;
        if let Some(web) = &tab.web {
            return Some(web.view.clone());
        }
        let path = tab.path.clone();
        let (asked, outside) = (path.clone(), path);
        let (asking, opening) = (cx.weak_entity(), cx.weak_entity());
        let ask = move |_: &mut Window, cx: &mut App| {
            let url = asking.read_with(cx, |this, _| this.html_url(&asked));
            Task::ready(url.unwrap_or_else(|err| Err(err.to_string())))
        };
        let open = move |window: &mut Window, cx: &mut App| {
            let _ = opening.update(cx, |this, cx| {
                this.open_in_browser(outside.clone(), window, cx)
            });
        };
        let view = cx.new(|cx| WebView::live(&space, ask, window, cx).on_open_outside(open));
        let web = WebPreview {
            view: view.clone(),
            look: None,
            _follow: self.follow_disk(id, window, cx),
        };
        self.files.tab_mut(id)?.web = Some(web);
        Some(view)
    }

    /// 正看着时隔一会儿核对一次磁盘。
    pub(super) fn follow_disk(
        &self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(FOLLOW).await;
                let looked = this.update_in(cx, |this, window, cx| {
                    if window.is_visible() && this.is_showing_web(id) {
                        this.check_open_file(id, cx);
                    }
                });
                if looked.is_err() {
                    return;
                }
            }
        })
    }

    fn is_showing_web(&self, id: u64) -> bool {
        let shown = |tab: &OpenFile| tab.id == id && tab.shown_web().is_some();
        self.visible && self.on_files() && self.files.active_tab().is_some_and(shown)
    }

    fn html_url(&self, path: &str) -> Result<String, String> {
        let Some(channel) = self.channel.clone() else {
            return Err(tr("主机未连接，无法读取此文件。").into());
        };
        web_serve::url_for(&self.entry, channel, path)
    }

    /// 磁盘上的变了（保存过，或者别处改的）：预览跟着重新载入。
    pub(super) fn reload_html(&mut self, id: u64, cx: &mut Context<Self>) {
        let web = self.files.tab_mut(id).and_then(|tab| tab.web.as_ref());
        if let Some(view) = web.map(|web| web.view.clone()) {
            view.update(cx, |view, cx| view.reload(cx));
        }
    }
}

/// 一个仓库一份 Cookie、存储。
pub(super) fn space_of(repo: &RepoEntry) -> String {
    let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(repo);
    format!("files-{hash:016x}")
}

#[cfg(test)]
mod tests {
    use fr_ui::settings::RepoEntry;

    use super::space_of;

    #[test]
    fn 各仓库的网页存储互相分开() {
        let repo = |server: Option<&str>, path: &str| RepoEntry {
            server: server.map(Into::into),
            path: path.into(),
        };
        let one = space_of(&repo(None, "/srv/one"));
        assert_eq!(one, space_of(&repo(None, "/srv/one")));
        assert_ne!(one, space_of(&repo(None, "/srv/two")));
        assert_ne!(one, space_of(&repo(Some("a"), "/srv/one")));
    }
}
