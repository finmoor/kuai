//! 「管理此主机 → 来源」（同网页 `ManageSources.tsx`）：插件、技能、MCP 服务共用的一份名单，加一个地址，里面有什么由主机
//! 认。一行一行、移除时问什么由 [`fr_front::sources`] 定，这里只画、只调接口。

use std::cell::Cell;

use fr_channel::Connection;
use fr_core::i18n::{tr, trc};
use fr_core::skills::{self, Shelf};
use fr_core::source::{Add, ListAsk, Remove, Set, Source, method};
use fr_front::sources::{self, SrcItem};
use fr_ui::app_state::AppState;
use fr_ui::browser::{BrowserEvent, RemoteBrowser};
use fr_ui::lay::{self, Look};
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::{prefs, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

use crate::mcp_page::menu_item;
use crate::memory_page::{Host, Turn, clock};

pub struct SourcePage {
    host: Host,
    /// 读到的；读到之前留着上次的
    list: Option<Vec<Source>>,
    /// 没读到的原因
    error: Option<String>,
    /// 正在重新取各个来源
    busy: bool,
    seen: Option<Turn>,
    /// 先发出去的不会盖掉后来的
    reading: Option<Task<()>>,
    _watch: Subscription,
}

/// 名单变了：插件库照它列。
pub struct Moved;

impl EventEmitter<Moved> for SourcePage {}

/// 到「管理此主机 › 来源」。
pub(crate) fn open(cx: &mut App) {
    crate::windows::with_front(cx, |ws, window, cx| {
        ws.open_host_section(crate::manager::Section::Sources, window, cx)
    });
}

/// 主机 `conn` 有没有这一页。
pub(crate) fn has(conn: Option<&Connection>) -> bool {
    conn.is_some_and(|conn| conn.can(fr_core::protocol::CAP_SOURCES))
}

impl SourcePage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let watch = cx.observe(&app, |this: &mut Self, _, cx| this.follow(cx));
        let mut page = Self {
            host: Host::new(app, key),
            list: None,
            error: None,
            busy: false,
            seen: None,
            reading: None,
            _watch: watch,
        };
        page.follow(cx);
        page
    }

    pub fn key(&self) -> &str {
        self.host.key()
    }

    /// 重新连上了、同步过来新的：再读一遍。
    fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(turn) = self.host.turn(cx) else {
            // 上面的按钮要变灰
            return cx.notify();
        };
        if self.seen.as_ref() != Some(&turn) {
            self.seen = Some(turn);
            self.load(self.busy, cx);
        }
    }

    /// 又到了这一页。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.host.live(cx) {
            self.load(self.busy, cx);
        }
    }

    /// 读名单；`refresh` 是各个来源都重新取一遍。
    fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.busy = refresh;
        let ask = json!(ListAsk { refresh });
        let ask = self.host.call::<Vec<Source>>(method::LIST, ask, cx);
        self.reading = Some(cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match got {
                    Ok(list) => {
                        (this.list, this.error) = (Some(list), None);
                        if refresh {
                            cx.emit(Moved);
                        }
                    }
                    Err(err) => this.error = Some(err.message),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 名单在这里改过了。
    fn moved(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
        cx.emit(Moved);
    }

    fn set(&mut self, set: Set, window: &mut Window, cx: &mut Context<Self>) {
        let ask = self.host.call::<Value>(method::SET, json!(set), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(err) = got {
                    window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                }
                this.moved(cx);
            })
            .ok();
        })
        .detach();
    }

    // ---------- 画 ----------

    fn row(&self, at: usize, item: &SrcItem, off: bool, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let icon = match item.icon.as_str() {
            "branch" => IconName::GitBranch,
            "folder" => IconName::Folder,
            "puzzle" => IconName::Plug,
            _ => IconName::Globe,
        };
        let line: Vec<&str> = [item.line.as_str(), item.note.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect();
        let line = line.join(" · ");
        let small = |id: &'static str, text: String, color: Hsla| {
            div()
                .id((id, at))
                .test_support()
                .aria_label(text.clone())
                .whitespace_normal()
                .text_size(ui::text_px(12.))
                .line_height(px(18.))
                .text_color(color)
                .child(text)
        };
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                ui::clipped_with_tip(("source-name", at), item.name.clone(), item.url.clone())
                    .text_size(ui::text_px(13.5)),
            )
            .when(!line.is_empty(), |words| {
                words.child(small("source-line", line, look.muted))
            })
            .when(!item.error.is_empty(), |words| {
                words.child(small("source-error", item.error.clone(), look.danger))
            });
        let switch = item.switch.then(|| {
            let (url, on) = (item.url.clone(), item.on);
            Switch::new(("source-on", at))
                .small()
                .accessibility_label(item.name.clone())
                .checked(on)
                .disabled(off)
                .on_click(cx.listener(move |this, _: &bool, window, cx| {
                    let set = Set {
                        url: url.clone(),
                        off: Some(on),
                        ..Set::default()
                    };
                    this.set(set, window, cx)
                }))
        });
        let more = (item.joins || item.remove).then(|| self.more(at, item, off, cx));
        let dim = item.switch && !item.on;
        prefs::list_row(("source-row", at), cx)
            .test_support()
            .aria_label(item.name.clone())
            .child(ui::icon(icon).flex_none().text_color(look.muted))
            .child(words.when(dim, |words| words.opacity(0.55)))
            .children(switch)
            .children(more)
            .into_any_element()
    }

    /// 「⋯」：自动加入新增的技能，移除。
    fn more(
        &self,
        at: usize,
        item: &SrcItem,
        off: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (page, item) = (cx.entity().downgrade(), item.clone());
        lay::more(("source-more", at))
            .disabled(off)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let auto = {
                    let (page, item) = (page.clone(), item.clone());
                    menu_item("source-auto", tr("自动加入新增的技能"), false)
                        .checked(item.auto)
                        .on_click(move |_, window, cx| {
                            let set = Set {
                                url: item.url.clone(),
                                auto: Some(!item.auto),
                                ..Set::default()
                            };
                            page.update(cx, |page, cx| page.set(set, window, cx)).ok();
                        })
                };
                let remove = {
                    let (page, url) = (page.clone(), item.url.clone());
                    menu_item("source-remove", tr("移除…"), true).on_click(move |_, window, cx| {
                        page.update(cx, |page, cx| page.remove_dialog(&url, window, cx))
                            .ok();
                    })
                };
                menu.min_w(px(180.))
                    .when(item.joins, |menu| menu.item(auto))
                    .when(item.joins && item.remove, |menu| menu.separator())
                    .when(item.remove, |menu| menu.item(remove))
            })
    }

    // ---------- 添加 ----------

    fn add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity();
        let form = cx.new(|cx| AddForm::new(page, window, cx));
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| form.read(cx).filling(cx))
        };
        let first = Cell::new(true);
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                form.read(cx).url.focus_handle(cx).focus(window, cx);
            }
            let (enter, send) = (form.clone(), form.clone());
            let (waiting, ready) = (form.read(cx).waiting, form.read(cx).ready(cx));
            leave
                .on(dialog, cx)
                .title(tr("添加来源"))
                .w(px(520.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |form, cx| form.send(window, cx));
                    false
                })
                .child(form.clone())
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("source-add-go")
                            .primary()
                            .label(tr("添加"))
                            .loading(waiting)
                            .disabled(!ready)
                            .on_click(move |_, window, cx| {
                                send.update(cx, |form, cx| form.send(window, cx))
                            }),
                    ),
                )
        });
    }

    // ---------- 移除 ----------

    /// 装着的技能一起删不删，照技能清单问；没读到的（旧版主机没有）就不问。
    fn remove_dialog(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.list.iter().flatten().find(|one| one.url == url);
        let Some(source) = source.cloned() else {
            return;
        };
        let ask = self.host.call::<Shelf>(skills::method::LIST, json!({}), cx);
        let page = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let shelf = ask.await.unwrap_or_default();
            cx.update(|window, cx| RemoveForm::open(page, source, &shelf, window, cx))
                .ok();
        })
        .detach();
    }
}

impl Render for SourcePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let off = !self.host.live(cx);
        let buttons = h_flex()
            .flex_none()
            .gap(px(6.))
            .child(
                lay::refresh("source-refresh", self.busy, cx)
                    .disabled(off || self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
            )
            .child(
                lay::create("source-add", tr("添加…"))
                    .disabled(off)
                    .on_click(cx.listener(|this, _, window, cx| this.add_dialog(window, cx))),
            );
        let note = tr("插件、技能和 MCP 服务共用");
        let head = lay::page_head(trc("列表", "来源"), note, buttons, cx);
        let mut rows: Vec<AnyElement> = Vec::new();
        rows.extend((self.error.iter()).map(|why| prefs::nothing(why.clone(), cx)));
        match &self.list {
            None if self.error.is_some() => {}
            None => {
                let text = match off {
                    true => tr("主机未连接"),
                    false => tr("正在读取…"),
                };
                rows.push(prefs::nothing(text, cx));
            }
            Some(list) => {
                let list = sources::home(list, clock());
                let list = list.iter().enumerate();
                rows.extend(list.map(|(at, item)| self.row(at, item, off, cx)));
            }
        }
        let list = prefs::section(None, prefs::list(rows, cx), cx);
        prefs::page(
            "host-sources",
            head,
            prefs::WIDE,
            None,
            [list.into_any_element()],
        )
    }
}

/// 没做成的原因，写在框里。
fn bad_line(why: &Option<SharedString>, cx: &App) -> Option<impl IntoElement + use<>> {
    why.clone().map(|why| {
        div()
            .id("source-bad")
            .test_support()
            .aria_label(why.clone())
            .whitespace_normal()
            .text_size(ui::text_px(13.))
            .text_color(cx.theme().danger)
            .child(why)
    })
}

/// 添加一个：地址，或者主机上的文件夹；要登录的目录、网站填一个请求头。
struct AddForm {
    page: Entity<SourcePage>,
    url: Entity<InputState>,
    header: Entity<InputState>,
    value: Entity<InputState>,
    /// 请求头两格展开着
    open: bool,
    waiting: bool,
    bad: Option<SharedString>,
    _heard: [Subscription; 3],
}

impl AddForm {
    fn new(page: Entity<SourcePage>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let url = input(tr("例如 所有者/仓库、https://…"), window, cx);
        let header = input(tr("例如 Authorization"), window, cx);
        let value = input(tr("值"), window, cx);
        value.update(cx, |value, cx| value.set_masked(true, window, cx));
        let _heard = [&url, &header, &value].map(|input| {
            cx.subscribe(input, |form: &mut Self, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    form.bad = None;
                    cx.notify();
                }
            })
        });
        Self {
            page,
            url,
            header,
            value,
            open: false,
            waiting: false,
            bad: None,
            _heard,
        }
    }

    fn texts(&self, cx: &App) -> [String; 3] {
        [&self.url, &self.header, &self.value].map(|input| input.read(cx).value().to_string())
    }

    fn filling(&self, cx: &App) -> Filling {
        Filling {
            changed: self.texts(cx).iter().any(|text| !text.is_empty()),
            saving: self.waiting,
        }
    }

    fn ready(&self, cx: &App) -> bool {
        let live = self.page.read(cx).host.live(cx);
        live && !self.waiting && !self.url.read(cx).value().trim().is_empty()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let [url, header, value] = self.texts(cx);
        let header = header.trim().to_string();
        let add = Add {
            url: url.trim().to_string(),
            value: match header.is_empty() {
                true => String::new(),
                false => value,
            },
            header,
            ..Add::default()
        };
        let host = self.page.read(cx).host.clone();
        let ask = host.call::<Value>(method::ADD, json!(add), cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(_) => {
                    form.page.update(cx, |page, cx| page.moved(cx));
                    window.close_dialog(cx);
                }
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }

    /// 选主机上的文件夹，填进框里。
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start = self.url.read(cx).value().trim().to_string();
        let host = self.page.read(cx).host.clone();
        let url = self.url.clone();
        pick_folder(&host, start, window, cx, move |dir, window, cx| {
            url.update(cx, |url, cx| url.set_value(dir, window, cx));
        });
    }
}

/// 像主机上的路径。
fn local(text: &str) -> bool {
    let drive = text.as_bytes().get(1) == Some(&b':');
    drive || text.starts_with(['/', '~', '\\'])
}

/// 在主机上选一个文件夹：开一个目录浏览器，选好了关掉、叫 `then`。
pub(crate) fn pick_folder(
    host: &Host,
    start: String,
    window: &mut Window,
    cx: &mut App,
    then: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let start = match local(&start) {
        true => start,
        false => String::new(),
    };
    let (app, key) = (host.app().clone(), host.key().to_string());
    let browser = cx.new(|cx| RemoteBrowser::new_dir_picker(app, key, start, window, cx));
    window
        .subscribe(&browser, cx, move |_, event: &BrowserEvent, window, cx| {
            if let BrowserEvent::Dir(dir) = event {
                window.close_dialog(cx);
                then(dir.clone(), window, cx);
            }
        })
        .detach();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr("选择文件夹"))
            .w(px(640.))
            .on_ok(|_, _, _| false)
            .child(browser.clone())
    });
}

impl Render for AddForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let live = self.page.read(cx).host.live(cx);
        let field = |id: &'static str, input: &Entity<InputState>, label: &'static str| {
            div().id(id).test_support().flex_1().min_w_0().child(
                ui::input(input, cx)
                    .aria_label(label)
                    .readonly(self.waiting),
            )
        };
        let url = field("source-url", &self.url, trc("列表", "来源"));
        let header = field("source-header", &self.header, tr("名称"));
        let value = field("source-value", &self.value, tr("值"));
        let mark = match self.open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let fold = h_flex()
            .id("source-fold")
            .test_support()
            .aria_label(tr("请求头"))
            .aria_expanded(self.open)
            .gap(px(6.))
            .cursor_pointer()
            .text_size(ui::text_px(13.))
            .text_color(look.muted)
            .child(ui::icon(mark).size(px(14.)))
            .child(tr("请求头"))
            .on_click(cx.listener(|form, _, _, cx| {
                form.open = !form.open;
                cx.notify();
            }));
        let browse = Button::new("source-folder")
            .secondary()
            .label(tr("选择文件夹…"))
            .disabled(!live || self.waiting)
            .on_click(cx.listener(|form, _, window, cx| form.browse(window, cx)));
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(h_flex().gap(px(8.)).child(url).child(browse))
            .children(bad_line(&self.bad, cx))
            .child(h_flex().child(fold))
            .when(self.open, |body| {
                body.child(h_flex().gap(px(8.)).child(header).child(value))
            })
    }
}

/// 移除一个：要不要同时删掉装着的技能。
struct RemoveForm {
    page: Entity<SourcePage>,
    url: String,
    body: SharedString,
    /// 「同时删除其中的 3 个技能」；没有的空着
    also: SharedString,
    skills: bool,
    waiting: bool,
    bad: Option<SharedString>,
}

impl RemoveForm {
    fn open(
        page: Entity<SourcePage>,
        source: Source,
        shelf: &Shelf,
        window: &mut Window,
        cx: &mut App,
    ) {
        let view = sources::removal(&source, shelf);
        let title = SharedString::from(view.title);
        let form = cx.new(|_| RemoveForm {
            page,
            url: source.url,
            body: view.body.into(),
            also: view.also.into(),
            skills: false,
            waiting: false,
            bad: None,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        ui::cancel_pending_tip(window, cx);
        window.open_dialog(cx, move |dialog, _, cx| {
            let (enter, send) = (form.clone(), form.clone());
            let waiting = form.read(cx).waiting;
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(440.))
                .on_ok(move |_, window, cx| {
                    enter.update(cx, |form, cx| form.send(window, cx));
                    false
                })
                .child(form.clone())
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("ok")
                            .danger()
                            .label(tr("移除"))
                            .loading(waiting)
                            .disabled(waiting)
                            .on_click(move |_, window, cx| {
                                send.update(cx, |form, cx| form.send(window, cx))
                            }),
                    ),
                )
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let ask = json!(Remove {
            url: self.url.clone(),
            skills: self.skills,
        });
        let host = self.page.read(cx).host.clone();
        let ask = host.call::<Value>(method::REMOVE, ask, cx);
        let ask = async move { ask.await.map_err(|err| err.message) };
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(_) => {
                    form.page.update(cx, |page, cx| page.moved(cx));
                    window.close_dialog(cx);
                }
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }
}

impl Render for RemoveForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let also = (!self.also.is_empty()).then(|| {
            Checkbox::new("source-skills")
                .label(self.also.clone())
                .checked(self.skills)
                .on_click(cx.listener(|form, on: &bool, _, cx| {
                    form.skills = *on;
                    cx.notify();
                }))
        });
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .child(div().whitespace_normal().child(self.body.clone()))
            .children(also)
            .children(bad_line(&self.bad, cx))
    }
}
