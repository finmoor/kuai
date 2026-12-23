//! 一段纯文字（提交说明）：照原样显示，网址、插件加的链接（[`crate::plugin_links`]）点得了，右键出它的菜单。
//! 路径不认：说明里的多半不是这个仓库现在有的。

use fr_core::link_rule::Rules;
use fr_core::md_link::{clicked, rewrite_plain, text_links};
use fr_core::term_link::Target;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::link_open::{self, LinkAction, Open};
use crate::menu_at::MenuAt;
use crate::plugin_links::{self, LinkAt, PluginLinks};
use crate::plugin_work;

/// 菜单顶上那一行最多显示这么多个字
const SHOWN_MAX: usize = 60;

pub struct LinkedText {
    /// 是哪一段：换了就不再是同一段（选着的字不留）
    key: String,
    text: SharedString,
    /// 在哪个仓库里
    at: LinkAt,
    /// 菜单关了以后焦点还给谁
    back: FocusHandle,
    plugins: PluginLinks,
    /// 改写好的：照哪份规则、改写成什么
    written: Option<(Rules, SharedString)>,
    menu: MenuAt,
}

impl LinkedText {
    pub fn new(back: FocusHandle) -> Self {
        Self {
            key: String::new(),
            text: SharedString::default(),
            at: LinkAt::default(),
            back,
            plugins: PluginLinks::default(),
            written: None,
            menu: MenuAt::default(),
        }
    }

    /// 换成仓库 `at` 里的这一段；`key` 每段不同。没变的什么也不做。
    pub fn set(&mut self, key: &str, text: &str, at: LinkAt, cx: &mut Context<Self>) {
        if self.key == key && self.text == text && self.at == at {
            return;
        }
        (self.key, self.text, self.at) = (key.to_string(), text.to_string().into(), at);
        self.written = None;
        cx.notify();
    }

    fn written(&mut self, cx: &mut Context<Self>) -> SharedString {
        let rules = self.plugins.rules(&self.at, "", cx);
        if let Some((with, written)) = &self.written
            && with.same(&rules)
        {
            return written.clone();
        }
        let spots = text_links(&self.text, &rules);
        let written: SharedString = rewrite_plain(&self.text, &spots, |_| true).into();
        self.written = Some((rules, written.clone()));
        written
    }

    fn click(
        &mut self,
        url: &str,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((shown, target)) = clicked(url) else {
            return;
        };
        let open = match target {
            Target::Url(url) | Target::Rule { url: Some(url), .. } => Open::Url(url),
            Target::Rule { link, text, .. } => Open::Rule { link, text },
            Target::Path { .. } => return,
        };
        match event {
            ClickEvent::Mouse(click) if click.up.button == MouseButton::Right => {
                self.open_menu(click.up.position, shown, open, window, cx)
            }
            ClickEvent::Mouse(click) if click.up.button != MouseButton::Left => {}
            _ => act(open.action(), &self.at, window, cx),
        }
    }

    fn open_menu(
        &mut self,
        position: Point<Pixels>,
        shown: String,
        open: Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (at, back) = (self.at.clone(), self.back.clone());
        let menu = PopupMenu::build(window, cx, move |menu, _, cx| {
            let muted = cx.theme().muted_foreground;
            let menu = menu
                .action_context(back)
                .label(link_open::middle_cut(&shown, SHOWN_MAX))
                .separator();
            link_open::items(menu, open, None, &|label, action, kind| {
                let at = at.clone();
                link_open::entry(label, kind, muted)
                    .on_click(move |_, window, cx| act(action.clone(), &at, window, cx))
            })
        });
        MenuAt::show(self, |this| &mut this.menu, position, menu, window, cx);
    }
}

/// 打开、复制。
fn act(action: LinkAction, at: &LinkAt, window: &mut Window, cx: &mut App) {
    match action {
        LinkAction::Url(url) => {
            if let Some(app) = crate::hooks::app(cx) {
                plugin_work::open_url(&app, &at.machine, &url, window, cx);
            }
        }
        LinkAction::Rule { link, text } => plugin_links::open(&link, &text, at, window, cx),
        LinkAction::CopyText(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        _ => {}
    }
}

impl Render for LinkedText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let written = self.written(cx);
        let view = cx.entity().downgrade();
        div()
            .id("linked-text")
            .test_support()
            .w_full()
            .child(
                TextView::markdown(SharedString::from(format!("linked-{}", self.key)), written)
                    .selectable(true)
                    .w_full()
                    .when(!self.menu.is_open(), |text| {
                        text.link_tooltip(plugin_links::tip)
                    })
                    .on_link_click(move |url, event, window, cx| {
                        view.update(cx, |this, cx| this.click(url, event, window, cx))
                            .ok();
                    }),
            )
            .children(self.menu.render())
    }
}
