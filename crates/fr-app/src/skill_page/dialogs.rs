//! 技能页的几个对话框：看内容，确认会话里加的（[`AllowDialog`]），看本地改了什么（[`ChangesDialog`]），更新时选哪些换成
//! 新的、列要留意的几处（[`UpdateDialog`]）。

use std::collections::BTreeSet;
use std::rc::Rc;

use fr_core::skills::{Changes, Finding, Update};
use fr_front::skills::{Place, SkillAllow, SkillTouched, Updated};
use fr_ui::leave::{self, Filling, Leave};
use gpui_kit::component::dialog::DialogFooter;

use super::reader::findings;
use super::*;
use crate::mcp_page::{bad_line, rolling};
use crate::plugin_view::diff_file;

/// 看内容、更改的对话框多宽
const WIDE: f32 = 820.;

fn small(text: &str, color: Hsla) -> Option<Div> {
    (!text.is_empty()).then(|| {
        div()
            .whitespace_normal()
            .text_size(ui::text_px(13.))
            .line_height(px(20.))
            .text_color(color)
            .child(text.to_string())
    })
}

/// 改过的一个文件：各处改了什么。
fn edits(at: usize, one: &SkillTouched, cx: &App) -> Vec<AnyElement> {
    let look = Look::of(cx);
    (one.edits.iter().enumerate())
        .map(|(edit, one)| {
            let key = format!("skill-edit-{at}-{edit}");
            let view = &one.view;
            let said = format!("{} +{} −{}", view.path, view.added, view.removed);
            v_flex()
                .id(SharedString::from(key.clone()))
                .test_support()
                .aria_label(said)
                .w_full()
                .gap(px(6.))
                .children(small(&one.place, look.muted))
                .child(diff_file(&key, &one.view, cx))
                .children(small(&one.note, look.muted))
                .into_any_element()
        })
        .collect()
}

impl SkillsPage {
    /// 各处改过的，按文件合起来。
    fn touched(
        &self,
        name: &str,
        cx: &App,
    ) -> impl Future<Output = Result<Vec<SkillTouched>, String>> + 'static + use<> {
        let asks: Vec<_> = (self.places(name).into_iter())
            .map(|place| {
                let ask = json!({ "name": name, "dir": place });
                (place, self.call::<Changes>(method::DIFF, ask, cx))
            })
            .collect();
        async move {
            let mut places = Vec::new();
            for (place, ask) in asks {
                let changes = ask.await?;
                places.push(Place { place, changes });
            }
            Ok(skills::touched(&places))
        }
    }

    /// 用户改过的几处。
    fn places(&self, name: &str) -> Vec<String> {
        let rows = self.shelf.iter().flat_map(|shelf| &shelf.skills);
        (rows.filter(|row| row.skill.name == name))
            .flat_map(|row| row.changed.clone())
            .collect()
    }

    /// 看一个的内容：`ask` 是 `skills.read` 的参数，`file` 先看哪个。
    pub(super) fn text_dialog(
        &self,
        title: String,
        ask: Value,
        file: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (app, key) = (self.app.clone(), self.key.clone());
        let reader = cx.new(|cx| Reader::new(app, &key, ask, file, cx));
        let title = SharedString::from(title);
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(WIDE))
                .child(rolling("skill-text-body", room, reader.clone()))
                .footer(DialogFooter::new().child(close_button()))
        });
    }

    pub(super) fn changes_dialog(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = SharedString::from(format!("{name} · {}", tr("本地已修改")));
        let asking = self.touched(name, cx);
        let form = cx.new(|cx| {
            leave::wait(
                asking,
                window,
                cx,
                |form: &mut ChangesDialog, got, _, cx| {
                    form.got = Some(got);
                    cx.notify();
                },
            );
            ChangesDialog { got: None }
        });
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(WIDE))
                .child(rolling("skill-changes-body", room, form.clone()))
                .footer(DialogFooter::new().child(close_button()))
        });
    }

    pub(super) fn allow_dialog(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let shelf = self.shelf.as_ref();
        // 看到的是打开时的那一版：之后又变了的，主机不认，重新来过
        let Some(view) = shelf.and_then(|shelf| skills::allow(shelf, name)) else {
            return;
        };
        let page = cx.entity();
        let (app, key) = (self.app.clone(), self.key.clone());
        let ask = json!({ "name": name });
        let reader = cx.new(|cx| Reader::new(app, &key, ask, "", cx));
        let title = SharedString::from(view.title.clone());
        let form = cx.new(|cx| AllowDialog {
            page,
            view,
            _watch: cx.observe(&reader, |form: &mut AllowDialog, reader, cx| {
                if let Some(text) = reader.read(cx).text() {
                    form.read = true;
                    form.found = (text.warn.clone(), text.note.clone(), text.findings.clone());
                }
                cx.notify();
            }),
            reader,
            found: Default::default(),
            read: false,
            waiting: false,
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, cx| {
            let (remove, allow) = (form.clone(), form.clone());
            let (waiting, read) = (form.read(cx).waiting, form.read(cx).read);
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(WIDE))
                // 回车不算允许：要明确点按钮
                .on_ok(|_, _, _| false)
                .child(rolling("skill-allow-body", room, form.clone()))
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("skill-allow-remove")
                                .ghost()
                                .danger()
                                .label(tr("删除"))
                                .disabled(waiting)
                                .on_click(move |_, window, cx| {
                                    remove.update(cx, |form, cx| form.answer(false, window, cx))
                                }),
                        )
                        .child(div().flex_1())
                        .child(leave.button("cancel", cx))
                        .child(
                            Button::new("skill-allow")
                                .primary()
                                .label(tr("允许"))
                                .loading(waiting)
                                // 没看到内容以前不能允许
                                .disabled(waiting || !read)
                                .on_click(move |_, window, cx| {
                                    allow.update(cx, |form, cx| form.answer(true, window, cx))
                                }),
                        ),
                )
        });
    }

    /// 更新一个。改过的先选哪些换成新的；没改过的直接更新，有要留意的几处再问。
    pub(super) fn update_one(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.updating.iter().any(|one| one == name) {
            return;
        }
        if !self.places(name).is_empty() {
            return self.update_dialog(name, Vec::new(), window, cx);
        }
        self.updating.push(name.to_string());
        cx.notify();
        let ask = self.updated(name, cx);
        let name = name.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                let found = this.took_new(&name, got, window, cx);
                if !found.is_empty() {
                    this.update_dialog(&name, found, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn updated(
        &self,
        name: &str,
        cx: &App,
    ) -> impl Future<Output = Result<Updated, String>> + 'static + use<> {
        let ask = json!(Update {
            name: name.to_string(),
            ..Update::default()
        });
        self.call::<Updated>(method::UPDATE, ask, cx)
    }

    /// 收下更新一个的结果；回要留意的几处，有的是还没更新。
    fn took_new(
        &mut self,
        name: &str,
        got: Result<Updated, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Finding> {
        self.updating.retain(|one| one != name);
        let (shelf, found) = match got {
            Ok(got) => (Ok(got.shelf), got.findings),
            Err(why) => (Err(why), Vec::new()),
        };
        self.took(shelf, window, cx);
        found
    }

    /// 有新版的逐个更新。改过的、新版里有要留意的先跳过，别的都更新完了，照更新一个的问头一个。
    pub(super) fn update_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shelf) = &self.shelf else { return };
        let page = skills::page(shelf);
        let groups = page.groups.iter().flat_map(|group| &group.rows);
        let (mine, calm): (Vec<String>, Vec<String>) = (page.rows.iter().chain(groups))
            .filter(|row| row.act == SkillAct::Update)
            .map(|row| row.name.clone())
            .partition(|name| !self.places(name).is_empty());
        self.updating.extend(calm.iter().cloned());
        cx.notify();
        let went = self.went;
        cx.spawn_in(window, async move |this, cx| {
            let mut skipped = mine.into_iter().next().map(|name| (name, Vec::new()));
            for name in calm {
                let Ok(ask) = this.update(cx, |this, cx| this.updated(&name, cx)) else {
                    return;
                };
                let got = ask.await;
                let found =
                    this.update_in(cx, |this, window, cx| this.took_new(&name, got, window, cx));
                let Ok(found) = found else { return };
                if skipped.is_none() && !found.is_empty() {
                    skipped = Some((name, found));
                }
            }
            this.update_in(cx, |this, window, cx| {
                if let Some((name, found)) = skipped
                    && this.went == went
                    && this.at == At::List
                {
                    this.update_dialog(&name, found, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn update_dialog(
        &mut self,
        name: &str,
        found: Vec<Finding>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity();
        let changed = !self.places(name).is_empty();
        let title = SharedString::from(skills::updating(name, changed, &found).title);
        let asking = changed.then(|| self.touched(name, cx));
        let name = name.to_string();
        let form = cx.new(|cx| {
            if let Some(asking) = asking {
                leave::wait(asking, window, cx, |form: &mut UpdateDialog, got, _, cx| {
                    match got {
                        Ok(files) => form.files = Some(files),
                        Err(why) => form.bad = Some(why.into()),
                    }
                    cx.notify();
                });
            }
            UpdateDialog {
                page,
                name,
                files: (!changed).then(Vec::new),
                take: BTreeSet::new(),
                open: BTreeSet::new(),
                found,
                waiting: false,
                bad: None,
            }
        });
        let leave = {
            let form = form.clone();
            Leave::new(move |cx| Filling {
                changed: false,
                saving: form.read(cx).waiting,
            })
        };
        let room = window.viewport_size().height;
        window.open_dialog(cx, move |dialog, _, cx| {
            let (send, view) = (form.clone(), form.read(cx).view());
            let waiting = form.read(cx).waiting;
            let ready = form.read(cx).files.is_some();
            leave
                .on(dialog, cx)
                .title(title.clone())
                .w(px(640.))
                .on_ok(|_, _, _| false)
                .child(rolling("skill-update-body", room, form.clone()))
                .footer(
                    DialogFooter::new().child(leave.button("cancel", cx)).child(
                        Button::new("skill-update-go")
                            .primary()
                            .label(view.action)
                            .loading(waiting)
                            .disabled(waiting || !ready)
                            .on_click(move |_, window, cx| {
                                send.update(cx, |form, cx| form.send(window, cx))
                            }),
                    ),
                )
        });
    }
}

pub(super) fn close_button() -> Button {
    Button::new("skill-close")
        .secondary()
        .label(tr("关闭"))
        .on_click(|_, window, cx| window.close_dialog(cx))
}

// ---------- 本地改了什么 ----------

struct ChangesDialog {
    got: Option<Result<Vec<SkillTouched>, String>>,
}

impl Render for ChangesDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let body = v_flex().w_full().gap(px(14.));
        match &self.got {
            None => body.children(small(tr("正在读取…"), look.muted)),
            Some(Err(why)) => body.children(small(why, look.danger)),
            // 打开以前改回去了
            Some(Ok(files)) if files.is_empty() => body.children(small(tr("无改动"), look.muted)),
            Some(Ok(files)) => {
                body.children((files.iter().enumerate()).flat_map(|(at, one)| edits(at, one, cx)))
            }
        }
    }
}

// ---------- 确认会话里加的 ----------

struct AllowDialog {
    page: Entity<SkillsPage>,
    view: SkillAllow,
    reader: Entity<Reader>,
    /// 要留意的：几处、说明、各处
    found: (String, String, Vec<fr_front::skills::SkillFinding>),
    /// 内容读到了
    read: bool,
    waiting: bool,
    _watch: Subscription,
}

impl AllowDialog {
    fn answer(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        self.waiting = true;
        cx.notify();
        let name = self.view.name.clone();
        let (method, ask) = match allow {
            true => (
                method::ALLOW,
                json!({ "name": name, "digest": self.view.digest }),
            ),
            false => (method::REMOVE, json!({ "name": name })),
        };
        self.page.update(cx, |page, cx| {
            page.change(method, ask, window, cx, |_, _, window, cx| {
                window.close_dialog(cx)
            })
        });
    }
}

impl Render for AllowDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let (warn, note, list) = &self.found;
        let reader = self.reader.clone();
        let open = Rc::new(move |file: &str, _: &mut Window, cx: &mut App| {
            reader.update(cx, |reader, cx| reader.open(file, cx))
        });
        v_flex()
            .w_full()
            .gap(px(12.))
            .children(small(&self.view.from, look.muted))
            .children(small(&self.view.about, look.fg))
            .children(small(warn, look.warning))
            .children(findings("skill-allow-at", list, Some(open), cx))
            .children(small(note, look.muted))
            .child(self.reader.clone())
    }
}

// ---------- 更新 ----------

struct UpdateDialog {
    page: Entity<SkillsPage>,
    name: String,
    /// 本地改过的；还没读到的是 None
    files: Option<Vec<SkillTouched>>,
    /// 换成新的几个，别的留着
    take: BTreeSet<String>,
    /// 点开看着改了什么的
    open: BTreeSet<String>,
    /// 主机回的：新版里要留意的几处，还没更新
    found: Vec<Finding>,
    waiting: bool,
    bad: Option<SharedString>,
}

impl UpdateDialog {
    fn view(&self) -> skills::SkillUpdate {
        let changed = self.files.as_ref().is_none_or(|files| !files.is_empty());
        skills::updating(&self.name, changed, &self.found)
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting {
            return;
        }
        (self.waiting, self.bad) = (true, None);
        cx.notify();
        let ask = json!(Update {
            name: self.name.clone(),
            take: self.take.iter().cloned().collect(),
            anyway: !self.found.is_empty(),
        });
        let page = self.page.read(cx);
        let ask = page.call::<Updated>(method::UPDATE, ask, cx);
        leave::wait(ask, window, cx, |form, got, window, cx| {
            form.waiting = false;
            match got {
                Ok(got) => {
                    form.page.update(cx, |page, cx| {
                        page.put(got.shelf);
                        cx.notify();
                    });
                    form.found = got.findings;
                    if form.found.is_empty() {
                        window.close_dialog(cx);
                    }
                }
                Err(why) => form.bad = Some(why.into()),
            }
            cx.notify();
        });
    }

    /// 改过的一个文件：勾上换成新的，点名称看改了什么。
    fn file_row(&self, at: usize, one: &SkillTouched, cx: &mut Context<Self>) -> Div {
        let look = Look::of(cx);
        let (on, open) = (self.take.contains(&one.file), self.open.contains(&one.file));
        let flip = |set: fn(&mut Self) -> &mut BTreeSet<String>| {
            let file = one.file.clone();
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                let set = set(this);
                if !set.remove(&file) {
                    set.insert(file.clone());
                }
                cx.notify();
            })
        };
        let live = !self.waiting;
        let tick = h_flex()
            .id(("skill-take", at))
            .test_support()
            .aria_label(one.file.clone())
            .aria_selected(on)
            .flex_none()
            .gap(px(8.))
            .text_size(ui::text_px(12.5))
            .text_color(look.muted)
            .child(ui::check_box(("skill-take-tick", at), Some(on), live, cx))
            .child(tr("换成新版"))
            .when(live, |tick| {
                tick.cursor_pointer().on_click(flip(|form| &mut form.take))
            });
        let icon = match open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let row = h_flex()
            .w_full()
            .min_h(px(32.))
            .gap(px(8.))
            .child(
                h_flex()
                    .id(("skill-take-open", at))
                    .test_support()
                    .aria_label(one.file.clone())
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .cursor_pointer()
                    .on_click(flip(|form| &mut form.open))
                    .child(ui::icon(icon).size(px(14.)).text_color(look.muted))
                    .child(
                        ui::clipped(("skill-take-name", at), one.file.clone())
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(12.5)),
                    ),
            )
            .child(tick);
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(row)
            .when(open, |row| row.children(edits(at, one, cx)))
    }
}

impl Render for UpdateDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let view = self.view();
        let loading = self.files.is_none() && self.bad.is_none();
        let files = self.files.clone().unwrap_or_default();
        let rows: Vec<Div> = (files.iter().enumerate())
            .map(|(at, one)| self.file_row(at, one, cx))
            .collect();
        v_flex()
            .w_full()
            .gap(px(10.))
            .children(small(&view.warn, look.warning))
            .children(findings("skill-update-at", &view.findings, None, cx))
            .children(small(&view.note, look.muted))
            .children(small(&view.lead, look.fg))
            .children(
                loading
                    .then(|| small(tr("正在读取…"), look.muted))
                    .flatten(),
            )
            .children(rows)
            .children(bad_line(self.bad.clone(), cx))
    }
}
