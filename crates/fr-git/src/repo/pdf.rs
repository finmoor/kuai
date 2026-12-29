//! 文件页里的 PDF：Windows 上嵌着看 PDF 的那一页（[`fr_ui::pdf_page`]，大纲、查找、缩放都在它里面），由本机网页
//! 服务（[`fr_ui::web_serve`]）一段一段地读，远程主机上几百 MB 的也不用先下载。嵌不了的（Linux、没装
//! WebView2）是一张卡片，给「在浏览器中打开」，打开的是同一页；程序里没带那一页时照旧是卡片。
//!
//! 磁盘上的变了就再开一遍，停在原来那一页（它自己记在 `sessionStorage` 里，藏久了关掉的从头看起）；换了主题、
//! 语言也一样。

use std::collections::BTreeMap;

use fr_core::i18n::{Lang, lang, tr};
use fr_core::textfile::is_pdf;
use fr_ui::{pdf_page, web_serve};
use fr_webview::WebView;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::RepoView;
use super::files::OpenFile;
use super::html::{WebPreview, space_of};

/// 开头读这么多来认是不是真的 PDF。
pub(super) const HEAD: u64 = 1024;

/// 打开时照的样子：变了要再开一遍。
#[derive(PartialEq)]
pub(super) struct Look {
    lang: Lang,
    dark: bool,
    colors: BTreeMap<String, String>,
}

impl Look {
    fn of(cx: &App) -> Self {
        Self {
            lang: lang(),
            dark: cx.theme().is_dark(),
            colors: pdf_page::look(cx),
        }
    }
}

/// 能在文件页里看的 PDF（照名字）：带着那一页，也嵌得了网页。
pub(super) fn embeds(path: &str, cx: &mut App) -> bool {
    is_pdf(path) && pdf_page::bundled(cx) && fr_webview::available(cx)
}

/// 只能在浏览器里看的 PDF。
pub(super) fn outside(path: &str, cx: &mut App) -> bool {
    is_pdf(path) && pdf_page::bundled(cx) && !fr_webview::available(cx)
}

impl RepoView {
    /// 这个 PDF 的那一页，没有就建一个；样子变了的再开一遍。不在这里看的是 None。
    pub(super) fn pdf_view(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<WebView>> {
        let space = space_of(&self.entry);
        let tab = self.files.tab_mut(id).filter(|tab| tab.is_pdf())?;
        let look = Look::of(cx);
        if let Some(web) = &mut tab.web {
            let view = web.view.clone();
            if web.look.replace(look) != web.look {
                view.update(cx, |view, cx| view.renew(window, cx));
            }
            return Some(view);
        }
        let path = tab.path.clone();
        let (asked, outside) = (path.clone(), path);
        let (asking, opening) = (cx.weak_entity(), cx.weak_entity());
        let ask = move |_: &mut Window, cx: &mut App| {
            let url = asking.read_with(cx, |this, cx| this.pdf_url(&asked, cx));
            Task::ready(url.unwrap_or_else(|err| Err(err.to_string())))
        };
        let open = move |window: &mut Window, cx: &mut App| {
            let _ = opening.update(cx, |this, cx| {
                this.open_in_browser(outside.clone(), window, cx)
            });
        };
        let view = cx.new(|cx| {
            let view = WebView::live(&space, ask, window, cx);
            view.themed().on_open_outside(open)
        });
        let web = WebPreview {
            view: view.clone(),
            look: Some(look),
            _follow: self.follow_disk(id, window, cx),
        };
        self.files.tab_mut(id)?.web = Some(web);
        Some(view)
    }

    fn pdf_url(&self, path: &str, cx: &App) -> Result<String, String> {
        let Some(channel) = self.channel.clone() else {
            return Err(tr("主机未连接，无法读取此文件。").into());
        };
        let setup = pdf_page::setup(&self.entry, path, cx);
        web_serve::pdf_url_for(&self.entry, channel, path, setup)
    }

    /// 磁盘上的变了：再开一遍。
    pub(super) fn renew_pdf(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let pdf = self.files.tab_mut(id).filter(|tab| tab.is_pdf());
        if let Some(view) = pdf.and_then(|tab| Some(tab.web.as_ref()?.view.clone())) {
            view.update(cx, |view, cx| view.renew(window, cx));
        }
    }
}

impl OpenFile {
    /// 在这里看的 PDF。
    pub(super) fn is_pdf(&self) -> bool {
        matches!(&self.body, super::files::Body::Opaque(doc) if doc.pdf)
    }
}
