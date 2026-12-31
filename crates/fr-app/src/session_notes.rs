//! 右侧栏点开的两个弹窗：程序读的指令（`CLAUDE.md`、`AGENTS.md`……，几个范围各一份）和它自己记的记忆。
//! 文件照文件页那样读写（`fs.*`）：编码、换行不变，打开以后别处改过的先问。

use std::rc::Rc;
use std::sync::Arc;

use fr_channel::{Channel, Connection};
use fr_core::i18n::tr;
use fr_core::protocol::{FsStat, FsWrite};
use fr_core::textfile::{Encoding, decode, encode};
use fr_core::tf;
use fr_front::mods::{MemoryPage, MemoryRow, RuleRow};
use fr_ui::leave::{self, Filling, Leave};
use fr_ui::ui::{self, Faces as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

/// 编辑框最高、最矮（窗口矮时缩小）
const SHEET_HIGH: f32 = 340.;
const SHEET_LOW: f32 = 120.;

/// 存好、删了以后：右侧栏再问一次。
pub(crate) type Changed = Rc<dyn Fn(&mut App)>;
/// 「在文件页中打开」：文件的绝对路径。
pub(crate) type OpenFile = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// 「开启…」「使用」：改用 Kuai 的项目记忆。
pub(crate) type TurnOn = Rc<dyn Fn(&mut Window, &mut App)>;

// ---------- 改一个文件 ----------

enum Phase {
    Reading,
    Ready,
    Broken(SharedString),
}

/// 一个文本文件：读进来、改、存回去。
struct Sheet {
    channel: Channel,
    dir: String,
    name: String,
    input: Entity<TextareaState>,
    phase: Phase,
    /// 读到时的样子；没有这个文件的 `exists` 是假
    stat: FsStat,
    saved: SharedString,
    /// 写回去照原来的编码、BOM、换行
    kept: (Encoding, bool, bool),
    readonly: Option<&'static str>,
    saving: bool,
    /// 存的时候磁盘上的已经变了
    clash: bool,
    failed: Option<SharedString>,
    task: Option<Task<()>>,
    _typed: Subscription,
}

/// 存好了。
struct Saved;

impl EventEmitter<Saved> for Sheet {}

impl Sheet {
    fn new(
        channel: Channel,
        dir: String,
        name: String,
        hint: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(hint));
        let typed = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let mut sheet = Self {
            channel,
            dir,
            name,
            input,
            phase: Phase::Reading,
            stat: FsStat::default(),
            saved: SharedString::default(),
            kept: (Encoding::Utf8, false, false),
            readonly: None,
            saving: false,
            clash: false,
            failed: None,
            task: None,
            _typed: typed,
        };
        sheet.load(window, cx);
        sheet
    }

    /// 从头读一次，没存的修改不要了。
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.clash, self.failed) = (false, None);
        self.phase = Phase::Reading;
        let most = fr_core::files::READ_MAX;
        let call = self
            .channel
            .fs_read(&self.dir, &self.name, 0, most, Some(most));
        let look = (self.channel.clone(), self.dir.clone(), self.name.clone());
        self.task = Some(cx.spawn_in(window, async move |this, cx| {
            let got = match call.await {
                Ok(got) => Ok(got),
                // 还没有的读不了：当空的，存的时候新建
                Err(err) => match look.0.fs_stat(&look.1, &look.2).await {
                    Ok(stat) if !stat.exists => Ok((stat, Vec::new())),
                    _ => Err(err),
                },
            };
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok((stat, bytes)) if !stat.exists || !stat.dir => {
                        this.came(stat, &bytes, window, cx)
                    }
                    Ok(_) => this.phase = Phase::Broken(tr("无法打开目录").into()),
                    Err(err) => {
                        let text = tf!("读取失败：{err}", err = format!("{err:#}"));
                        this.phase = Phase::Broken(text.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn came(&mut self, stat: FsStat, bytes: &[u8], window: &mut Window, cx: &mut Context<Self>) {
        let short = stat.exists && (bytes.len() as u64) < stat.size;
        let Some(found) = decode(bytes).filter(|_| !short) else {
            self.phase = Phase::Broken(tr("无法读取：不是文本文件，或文件过大。").into());
            return;
        };
        self.kept = (found.encoding, found.bom, found.crlf);
        self.readonly = match stat.exists && stat.readonly {
            true => Some(tr("文件只读。")),
            false => found.readonly,
        };
        self.stat = stat;
        self.input.update(cx, |input, cx| {
            input.set_value(found.text.clone(), window, cx);
        });
        // 框里的字和给的可能不完全一样：照框里的记
        self.saved = self.input.read(cx).value();
        self.phase = Phase::Ready;
    }

    fn text(&self, cx: &App) -> SharedString {
        self.input.read(cx).value()
    }

    fn filling(&self, cx: &App) -> Filling {
        Filling {
            changed: matches!(self.phase, Phase::Ready) && self.text(cx) != self.saved,
            saving: self.saving,
        }
    }

    /// 能存：改过、没在存、不是只读。
    fn can_save(&self, cx: &App) -> bool {
        let now = self.filling(cx);
        now.changed && !now.saving && self.readonly.is_none()
    }

    /// `over`：磁盘上变过也换掉。
    fn save(&mut self, over: bool, cx: &mut Context<Self>) {
        if !self.can_save(cx) {
            return;
        }
        let text = self.text(cx);
        let (encoding, bom, crlf) = self.kept;
        let params = FsWrite {
            repo: self.dir.clone(),
            path: self.name.clone(),
            create: !self.stat.exists && !over,
            expect: (self.stat.exists && !over).then(|| self.stat.into()),
        };
        let call = (self.channel).fs_write(params, encode(&text, encoding, bom, crlf));
        self.saving = true;
        self.failed = None;
        self.task = Some(cx.spawn(async move |this, cx| {
            let got = call.await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match got {
                    Ok(got) if got.conflict => this.clash = true,
                    Ok(got) => {
                        this.clash = false;
                        this.stat = got.stat;
                        this.saved = text;
                        cx.emit(Saved);
                    }
                    Err(err) => {
                        let text = tf!("保存失败：{err}", err = format!("{err:#}"));
                        this.failed = Some(text.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// 编辑框，出了什么事写在它上面。`room` 是最多给它多高。
    fn draw(&self, view: &Entity<Self>, room: Pixels, cx: &App) -> AnyElement {
        let high = room.clamp(px(SHEET_LOW), px(SHEET_HIGH));
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let note = |text: SharedString, color: Hsla| {
            div()
                .id("sheet-note")
                .test_support()
                .aria_label(text.clone())
                .flex_1()
                .min_w_0()
                .text_color(color)
                .child(text)
        };
        let line = match &self.phase {
            _ if self.clash => {
                let (load, over) = (view.clone(), view.clone());
                let text = tr("其他程序已修改磁盘文件，与未保存的修改冲突。").into();
                Some(
                    h_flex()
                        .gap(px(8.))
                        .child(note(text, cx.theme().foreground))
                        .child(
                            Button::new("sheet-reload")
                                .secondary()
                                .small()
                                .label(tr("重新载入"))
                                .on_click(move |_, window, cx| {
                                    load.update(cx, |this, cx| this.load(window, cx))
                                }),
                        )
                        .child(
                            Button::new("sheet-over")
                                .secondary()
                                .small()
                                .label(tr("覆盖保存"))
                                .on_click(move |_, _, cx| {
                                    over.update(cx, |this, cx| this.save(true, cx))
                                }),
                        ),
                )
            }
            Phase::Broken(why) => Some(h_flex().child(note(why.clone(), danger))),
            _ => (self.failed.clone())
                .map(|why| h_flex().child(note(why, danger)))
                .or_else(|| (self.readonly).map(|why| h_flex().child(note(why.into(), muted)))),
        };
        let line = line.map(|line| line.flex_none().text_size(ui::text_px(12.5)));
        let tones = ui::tones(cx);
        let ready = matches!(self.phase, Phase::Ready);
        v_flex()
            .gap(px(8.))
            .children(line)
            .child(
                // 读好了才点得进去
                div()
                    .id(match ready {
                        true => "sheet-text",
                        false => "sheet-wait",
                    })
                    .test_support()
                    .child(
                        Textarea::new(&self.input)
                            .h(high)
                            .bg(tones.card)
                            .border_color(tones.field_line)
                            .font_family(fr_ui::fonts::mono())
                            .text_size(ui::text_px(13.))
                            .disabled(!ready || self.readonly.is_some()),
                    ),
            )
            .into_any_element()
    }
}

/// 目录和文件名拼成绝对路径。
fn joined(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches(['/', '\\']))
}

/// 写给人看的路径：主目录里的写 `~/…`。
fn brief(channel: &Channel, dir: &str, name: &str) -> String {
    let path = joined(dir, name);
    match channel {
        Channel::Remote(conn) => {
            fr_core::dir::spell(&path, &conn.hello.home, conn.hello.os == "windows")
        }
        Channel::Local => path,
    }
}

// ---------- 指令 ----------

struct Rules {
    channel: Channel,
    rows: Vec<RuleRow>,
    at: usize,
    sheet: Entity<Sheet>,
    changed: Changed,
    _saved: Subscription,
}

impl Rules {
    fn new(
        conn: Arc<Connection>,
        rows: Vec<RuleRow>,
        changed: Changed,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // 先看有内容的那一份
        let at = rows.iter().position(|row| row.exists).unwrap_or(0);
        let channel = Channel::Remote(conn);
        let (sheet, saved) = Self::open(&channel, &rows[at], window, cx);
        Self {
            channel,
            rows,
            at,
            sheet,
            changed,
            _saved: saved,
        }
    }

    fn open(
        channel: &Channel,
        row: &RuleRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<Sheet>, Subscription) {
        let (channel, dir, name) = (channel.clone(), row.dir.clone(), row.name.clone());
        let hint = match row.exists {
            true => "",
            false => tr("尚未创建，保存后新建"),
        };
        let sheet = cx.new(|cx| Sheet::new(channel, dir, name, hint, window, cx));
        // 存好了就关：这时窗口最上面的对话框是它自己
        let saved = cx.subscribe_in(&sheet, window, |this, _, _: &Saved, window, cx| {
            (this.changed)(cx);
            window.close_dialog(cx);
        });
        (sheet, saved)
    }

    fn pick(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if at == self.at {
            return;
        }
        self.at = at;
        (self.sheet, self._saved) = Self::open(&self.channel, &self.rows[at], window, cx);
        cx.notify();
    }
}

impl Render for Rules {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size().height - px(320.);
        let row = &self.rows[self.at];
        let muted = cx.theme().muted_foreground;
        let tabs = (self.rows.iter().enumerate()).map(|(at, row)| {
            let on = at == self.at;
            ui::seg(("rule-tab", at), row.label.clone(), on, cx)
                .test_support()
                .aria_label(row.label.clone())
                .aria_selected(on)
                .when(!on, |seg| {
                    seg.on_click(cx.listener(move |this, _, window, cx| {
                        let (view, now) = (cx.entity(), this.sheet.read(cx).filling(cx));
                        // 正在更新它自己：等这一下做完再问、再换
                        window.defer(cx, move |window, cx| {
                            leave::go(now, window, cx, move |window, cx| {
                                view.update(cx, |this, cx| this.pick(at, window, cx))
                            })
                        });
                    }))
                })
        });
        let tabs: Vec<_> = tabs.collect();
        let sheet = self.sheet.read(cx).draw(&self.sheet, room, cx);
        v_flex()
            .gap(px(8.))
            .child(h_flex().child(ui::segs(cx).children(tabs)))
            .child(
                h_flex()
                    .gap(px(16.))
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(div().flex_1().min_w_0().child(row.note.clone()))
                    .child(
                        ui::clipped("rule-path", brief(&self.channel, &row.dir, &row.name))
                            .max_w(px(320.))
                            .font_family(fr_ui::fonts::mono()),
                    ),
            )
            .child(sheet)
    }
}

/// 「指令」：各个范围各一份，直接改。
pub(crate) fn rules_dialog(
    conn: Arc<Connection>,
    rows: Vec<RuleRow>,
    open: OpenFile,
    changed: Changed,
    window: &mut Window,
    cx: &mut App,
) {
    if rows.is_empty() {
        return;
    }
    let view = cx.new(|cx| Rules::new(conn, rows, changed, window, cx));
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, _, cx| {
        let leave = {
            let view = view.clone();
            Leave::new(move |cx| view.read(cx).sheet.read(cx).filling(cx))
        };
        let this = view.read(cx);
        let row = this.rows[this.at].clone();
        let sheet = this.sheet.clone();
        let (can, saving) = {
            let sheet = sheet.read(cx);
            (sheet.can_save(cx), sheet.saving)
        };
        let there = sheet.read(cx).stat.exists;
        let to_file = {
            let (open, view) = (open.clone(), view.clone());
            Button::new("rule-file")
                .secondary()
                .label(tr("在文件页中打开"))
                .disabled(!there)
                .on_click(move |_, window, cx| {
                    let now = view.read(cx).sheet.read(cx).filling(cx);
                    let (open, path) = (open.clone(), joined(&row.dir, &row.name));
                    leave::go(now, window, cx, move |window, cx| {
                        window.close_dialog(cx);
                        open(path.clone(), window, cx);
                    });
                })
        };
        let footer = DialogFooter::new()
            .child(h_flex().flex_1().child(to_file))
            .child(leave.button("cancel", cx))
            .child(
                Button::new("rule-save")
                    .primary()
                    .label(tr("保存"))
                    .loading(saving)
                    .disabled(!can)
                    .on_click(move |_, _, cx| sheet.update(cx, |this, cx| this.save(false, cx))),
            );
        leave
            .on(dialog.title(tr("指令")).w(px(720.)), cx)
            // 回车是换行
            .on_ok(|_, _, _| false)
            .child(view.clone())
            .footer(footer)
    });
}

// ---------- 记忆 ----------

struct Memories {
    conn: Arc<Connection>,
    /// 会话在主机上的编号
    term: String,
    page: Option<Result<MemoryPage, SharedString>>,
    /// 看着哪个文件
    on: String,
    /// 看着的那一条的正文，和它是哪个文件的
    text: Option<(String, Result<SharedString, SharedString>)>,
    /// 正在改
    sheet: Option<(Entity<Sheet>, Subscription)>,
    asking: Option<Task<()>>,
    reading: Option<Task<()>>,
    changed: Changed,
}

impl Memories {
    fn new(conn: Arc<Connection>, term: String, changed: Changed, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            conn,
            term,
            page: None,
            on: String::new(),
            text: None,
            sheet: None,
            asking: None,
            reading: None,
            changed,
        };
        this.ask(cx);
        this
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let call = self.conn.chat_memory(&self.term);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let got = call.await;
            this.update(cx, |this, cx| {
                match got {
                    Ok(got) => {
                        let page = fr_front::mods::memories(&got);
                        // 看着的那条没了：看头一条
                        if !page.rows.iter().any(|row| row.file == this.on) {
                            this.on = page
                                .rows
                                .first()
                                .map_or(String::new(), |row| row.file.clone());
                        }
                        this.page = Some(Ok(page));
                        this.read(cx);
                    }
                    Err(err) => {
                        let text = tf!("读取失败：{err}", err = format!("{err:#}"));
                        this.page = Some(Err(text.into()));
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn list(&self) -> Option<&MemoryPage> {
        self.page.as_ref()?.as_ref().ok()
    }

    fn row(&self) -> Option<&MemoryRow> {
        self.list()?.rows.iter().find(|row| row.file == self.on)
    }

    /// 读看着的那一条。
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = self.list().map(|page| page.dir.clone()) else {
            return;
        };
        if self.on.is_empty() {
            self.text = None;
            return;
        }
        let most = fr_core::files::READ_MAX;
        let file = self.on.clone();
        let call = Channel::Remote(self.conn.clone()).fs_read(&dir, &file, 0, most, Some(most));
        self.reading = Some(cx.spawn(async move |this, cx| {
            let got = call.await;
            this.update(cx, |this, cx| {
                let text = match got {
                    Ok((_, bytes)) => match decode(&bytes) {
                        Some(found) => Ok(SharedString::from(body(&found.text).to_string())),
                        None => Err(tr("无法读取：不是文本文件，或文件过大。").into()),
                    },
                    Err(err) => Err(tf!("读取失败：{err}", err = format!("{err:#}")).into()),
                };
                this.text = Some((file, text));
                cx.notify();
            })
            .ok();
        }));
    }

    fn pick(&mut self, file: String, cx: &mut Context<Self>) {
        self.sheet = None;
        self.on = file;
        self.read(cx);
        cx.notify();
    }

    fn filling(&self, cx: &App) -> Filling {
        (self.sheet.as_ref()).map_or(Filling::default(), |(sheet, _)| sheet.read(cx).filling(cx))
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.list().map(|page| page.dir.clone()) else {
            return;
        };
        let (channel, file) = (Channel::Remote(self.conn.clone()), self.on.clone());
        let sheet = cx.new(|cx| Sheet::new(channel, dir, file, "", window, cx));
        let saved = cx.subscribe(&sheet, |this, _, _: &Saved, cx| {
            this.sheet = None;
            (this.changed)(cx);
            this.ask(cx);
            cx.notify();
        });
        self.sheet = Some((sheet, saved));
        cx.notify();
    }

    fn delete(&mut self, file: &str, window: &mut Window, cx: &mut Context<Self>) {
        let call = self.conn.chat_memory_delete(&self.term, file);
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let done = call.await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(()) => (this.changed)(cx),
                    Err(err) => {
                        let text = tf!("删除失败：{err}", err = format!("{err:#}"));
                        window.push_notification(fr_ui::failure::from_text(&text), cx);
                    }
                }
                this.ask(cx);
            })
            .ok();
        }));
    }

    fn render_row(&self, at: usize, row: &MemoryRow, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, hover, selected) =
            (theme.muted_foreground, theme.list_hover, theme.list_active);
        let (on, file) = (row.file == self.on, row.file.clone());
        v_flex()
            .id(("memory-row", at))
            .test_support()
            .aria_label(row.name.clone())
            .aria_selected(on)
            .flex_none()
            .px(px(10.))
            .py(px(7.))
            .gap(px(1.))
            .rounded(px(8.))
            .cursor_pointer()
            .map(|el| match on {
                true => el.bg(selected),
                false => el.hover(|s| s.bg(hover)),
            })
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
                    .when(!row.kind.is_empty(), |line| {
                        line.child(
                            div()
                                .flex_none()
                                .px(px(7.))
                                .rounded(px(6.))
                                .bg(hover)
                                .text_size(ui::text_px(12.))
                                .text_color(muted)
                                .child(row.kind.clone()),
                        )
                    }),
            )
            .when(!row.about.is_empty(), |el| {
                el.child(
                    div()
                        .truncate()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(row.about.clone()),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.on == file {
                    return;
                }
                let (view, now, file) = (cx.entity(), this.filling(cx), file.clone());
                window.defer(cx, move |window, cx| {
                    leave::go(now, window, cx, move |_, cx| {
                        view.update(cx, |this, cx| this.pick(file.clone(), cx))
                    })
                });
            }))
            .into_any_element()
    }

    fn render_one(
        &self,
        row: &MemoryRow,
        dir: &str,
        room: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let channel = Channel::Remote(self.conn.clone());
        let head = v_flex()
            .flex_none()
            .gap(px(3.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        ui::clipped("memory-name", row.name.clone())
                            .flex_1()
                            .text_size(ui::text_px(14.5))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .when(self.sheet.is_none(), |line| {
                        line.child(
                            Button::new("memory-edit")
                                .secondary()
                                .small()
                                .label(tr("编辑"))
                                .on_click(cx.listener(|this, _, window, cx| this.edit(window, cx))),
                        )
                        .when(!row.index, |line| {
                            let (file, name) = (row.file.clone(), row.name.clone());
                            line.child(
                                Button::new("memory-delete")
                                    .secondary()
                                    .small()
                                    .label(tr("删除"))
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        let (view, file) = (cx.entity(), file.clone());
                                        ui::confirm_in(
                                            tr("删除记忆？").to_string(),
                                            tf!("将删除「{name}」，此操作无法撤销。", name),
                                            tr("删除"),
                                            true,
                                            window,
                                            cx,
                                            move |window, cx| {
                                                view.update(cx, |this, cx| {
                                                    this.delete(&file, window, cx)
                                                })
                                            },
                                        );
                                    })),
                            )
                        })
                    }),
            )
            .child(
                ui::clipped("memory-path", brief(&channel, dir, &row.file))
                    .text_size(ui::text_px(12.))
                    .font_family(fr_ui::fonts::mono())
                    .text_color(muted),
            );
        let body = match (&self.sheet, &self.text) {
            (Some((sheet, _)), _) => {
                let (save, cancel) = (sheet.clone(), cx.entity());
                let (can, saving) = {
                    let sheet = sheet.read(cx);
                    (sheet.can_save(cx), sheet.saving)
                };
                v_flex()
                    .gap(px(10.))
                    .child(sheet.read(cx).draw(sheet, room, cx))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                Button::new("memory-cancel")
                                    .secondary()
                                    .small()
                                    .label(tr("取消"))
                                    .disabled(saving)
                                    .on_click(move |_, window, cx| {
                                        let now = cancel.read(cx).filling(cx);
                                        let view = cancel.clone();
                                        leave::go(now, window, cx, move |_, cx| {
                                            view.update(cx, |this, cx| {
                                                this.sheet = None;
                                                cx.notify();
                                            })
                                        });
                                    }),
                            )
                            .child(
                                Button::new("memory-save")
                                    .primary()
                                    .small()
                                    .label(tr("保存"))
                                    .loading(saving)
                                    .disabled(!can)
                                    .on_click(move |_, _, cx| {
                                        save.update(cx, |this, cx| this.save(false, cx))
                                    }),
                            ),
                    )
                    .into_any_element()
            }
            (None, Some((file, Ok(text)))) if *file == row.file => div()
                .id(SharedString::from(format!("memory-body-{file}")))
                .flex_1()
                .min_h_0()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(12.))
                .sheet_face(cx)
                .overflow_y_scroll()
                .child(
                    fr_ui::code_copy::code_blocks(
                        TextView::markdown("memory-text", text.clone()),
                        StyleRefinement::default(),
                    )
                    .selectable(true)
                    .w_full()
                    .text_size(ui::text_px(13.5))
                    .line_height(relative(1.65)),
                )
                .into_any_element(),
            (None, Some((file, Err(why)))) if *file == row.file => div()
                .text_size(ui::text_px(13.))
                .text_color(cx.theme().danger)
                .child(why.clone())
                .into_any_element(),
            _ => div().into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(px(12.))
            .child(head)
            .child(body)
            .into_any_element()
    }
}

/// 一条记忆的正文：头上 `---` 之间的不要。
fn body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };
    match rest.find("\n---") {
        Some(at) => (rest[at + 4..].trim_start_matches('-')).trim_start_matches('\n'),
        None => text,
    }
}

impl Render for Memories {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let room = memory_high(window) - px(110.);
        let (muted, border) = (cx.theme().muted_foreground, cx.theme().border);
        let note = |text: SharedString| {
            div()
                .id("memory-note")
                .test_support()
                .aria_label(text.clone())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(ui::text_px(13.))
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let page = match &self.page {
            None => return div().size_full(),
            Some(Err(why)) => return div().size_full().child(note(why.clone())),
            Some(Ok(page)) if page.rows.is_empty() => {
                return div().size_full().child(note(tr("暂无记忆").into()));
            }
            Some(Ok(page)) => page.clone(),
        };
        let rows: Vec<AnyElement> = (page.rows.iter().enumerate())
            .map(|(at, row)| self.render_row(at, row, cx))
            .collect();
        let one = (self.row().cloned()).map(|row| self.render_one(&row, &page.dir, room, cx));
        h_flex()
            .size_full()
            .items_start()
            .text_size(ui::text_px(13.))
            .child(
                v_flex()
                    .id("memory-list")
                    .w(px(280.))
                    .flex_none()
                    .h_full()
                    .pr(px(12.))
                    .mr(px(18.))
                    .gap(px(1.))
                    .border_r_1()
                    .border_color(border)
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(one)
    }
}

/// 记忆弹窗里面多高。
fn memory_high(window: &Window) -> Pixels {
    (window.viewport_size().height - px(200.)).clamp(px(260.), px(480.))
}

/// 程序自己的「记忆」：左边一列，右边是选着的那一条，能改能删。`on`：此项目能改用 Kuai 的记忆，按钮上写什么。
pub(crate) fn memory_dialog(
    conn: Arc<Connection>,
    term: String,
    changed: Changed,
    on: Option<(&'static str, TurnOn)>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| Memories::new(conn, term, changed, cx));
    ui::cancel_pending_tip(window, cx);
    window.open_dialog(cx, move |dialog, window, cx| {
        let (wide, height) = (window.viewport_size().width, memory_high(window));
        let leave = {
            let view = view.clone();
            Leave::new(move |cx| view.read(cx).filling(cx))
        };
        let offer = on.clone().map(|(label, on)| {
            let muted = cx.theme().muted_foreground;
            h_flex()
                .mb(px(12.))
                .gap(px(10.))
                .text_size(ui::text_px(13.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(muted)
                        .child(tr(
                            "以下仅此程序使用。开启后，此项目中的各程序共用一份记忆。",
                        )),
                )
                .child(
                    Button::new("memory-turn-on")
                        .secondary()
                        .small()
                        .label(label)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            on(window, cx)
                        }),
                )
        });
        leave
            .on(dialog.title(tr("记忆")), cx)
            .w((wide - px(48.)).min(px(900.)))
            .on_ok(|_, _, _| false)
            .children(offer)
            .child(div().h(height).child(view.clone()))
    });
}

#[cfg(test)]
mod tests {
    // 不用 `*`：gpui 的 `test` 会盖住标准库的
    use super::{body, joined};

    #[test]
    fn 正文不带头() {
        assert_eq!(body("---\nname: a\n---\n\n正文\n"), "正文\n");
        assert_eq!(body("正文\n---\n别的"), "正文\n---\n别的");
        assert_eq!(body("---\n没有结尾"), "---\n没有结尾");
    }

    #[test]
    fn 目录和文件名() {
        assert_eq!(joined("/work/", "CLAUDE.md"), "/work/CLAUDE.md");
        assert_eq!(joined("C:\\work", "a.md"), "C:\\work/a.md");
    }
}
