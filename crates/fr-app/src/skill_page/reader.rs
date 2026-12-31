//! 看一个技能的内容：左边文件列表，右边正文。`SKILL.md` 这样的排成 Markdown，别的照原样显示。

use fr_core::skills::{Shown, method};
use fr_core::tf;
use fr_front::skills::{SkillFinding, SkillText};
use fr_ui::ui::Faces as _;
use gpui_kit::component::text::{TextView, TextViewStyle};
use std::rc::Rc;

use super::*;

/// 文件列表多宽、最多多高
const FILES: f32 = 200.;
const FILES_TALL: f32 = 480.;

pub(super) struct Reader {
    app: Entity<AppState>,
    key: String,
    /// `skills.read` 的参数：`name`，没装的带 `key`
    ask: Value,
    /// 正看着哪个；空着是正文
    file: String,
    /// 有哪些文件：换着看时一直留着
    files: Vec<String>,
    got: Option<Result<SkillText, String>>,
    /// 换了文件就丢掉：先问的不会盖掉后来的
    _task: Task<()>,
}

impl Reader {
    pub(super) fn new(
        app: Entity<AppState>,
        key: &str,
        ask: Value,
        file: &str,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut reader = Self {
            app,
            key: key.to_string(),
            ask,
            file: String::new(),
            files: Vec::new(),
            got: None,
            _task: Task::ready(()),
        };
        reader.open(file, cx);
        reader
    }

    /// 读到的；没读到、还在读的是 None。
    pub(super) fn text(&self) -> Option<&SkillText> {
        self.got.as_ref()?.as_ref().ok()
    }

    pub(super) fn open(&mut self, file: &str, cx: &mut Context<Self>) {
        self.file = file.to_string();
        self.got = None;
        let mut ask = self.ask.clone();
        ask["file"] = json!(file);
        let conn = self.app.read(cx).live_conn(&self.key);
        let file = file.to_string();
        self._task = cx.spawn(async move |this, cx| {
            let got = match conn {
                None => Err(tr("主机未连接").to_string()),
                Some(conn) => {
                    let got = conn.mcp::<Shown>(method::READ, ask).await;
                    got.map_err(|err| format!("{err:#}"))
                }
            };
            this.update(cx, |this, cx| {
                let got = got.map(|shown| skills::text(&file, &shown));
                if let Ok(text) = &got {
                    this.files = text.files.clone();
                }
                this.got = Some(got);
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// 点了正文里的链接：指着这个技能里的文件的在这里看，别的打开。
    fn follow_link(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = skills::linked(&self.files, &self.file, url) {
            return self.open(&file, cx);
        }
        if url.starts_with("https://") || url.starts_with("http://") {
            fr_ui::plugin_work::open_url(&self.app, &self.key, url, window, cx);
        }
    }

    fn render_files(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let look = Look::of(cx);
        let now = match self.file.is_empty() {
            true => fr_core::skills::FILE,
            false => self.file.as_str(),
        };
        let rows = self.files.iter().enumerate().map(|(at, file)| {
            let on = file == now;
            let to = file.clone();
            h_flex()
                .id(("skill-file", at))
                .test_support()
                .aria_label(file.clone())
                .aria_selected(on)
                .w_full()
                .flex_none()
                .h(px(28.))
                .px(px(10.))
                .rounded(px(7.))
                .when(on, |row| row.bg(cx.theme().list_active))
                .when(!on, |row| {
                    row.cursor_pointer()
                        .hover(|s| s.bg(look.hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.open(&to, cx)))
                })
                .child(
                    ui::clipped(("skill-file-name", at), file.clone())
                        .text_ellipsis_start()
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.)),
                )
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .id("skill-files")
            .flex_none()
            .w(px(FILES))
            .max_h(px(FILES_TALL))
            .overflow_y_scroll()
            .gap(px(1.))
            .children(rows)
    }

    fn render_text(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = Look::of(cx);
        let said = |text: String, color: Hsla| {
            div()
                .id("skill-text-said")
                .test_support()
                .aria_label(text.clone())
                .py(px(4.))
                .whitespace_normal()
                .text_size(ui::text_px(13.))
                .text_color(color)
                .child(text)
                .into_any_element()
        };
        let text = match &self.got {
            None => return said(tr("正在读取…").into(), look.muted),
            Some(Err(why)) => return said(why.clone(), look.danger),
            Some(Ok(text)) => text,
        };
        // 换了文件重新建一个：选中的、滚到的不带过去
        let id = SharedString::from(format!("skill-text-{}", self.file));
        if text.markdown {
            let reader = cx.entity().downgrade();
            let body = TextView::markdown(id, text.text.clone());
            return fr_ui::code_copy::code_blocks(body, StyleRefinement::default().sheet_face(cx))
                .selectable(true)
                .w_full()
                .text_size(ui::text_px(13.5))
                .line_height(relative(1.65))
                .on_link_click(move |url, _, window, cx| {
                    reader
                        .update(cx, |reader, cx| reader.follow_link(url, window, cx))
                        .ok();
                })
                .into_any_element();
        }
        let plain = StyleRefinement::default()
            .p(px(0.))
            .font_family(fr_ui::fonts::mono())
            .text_size(ui::text_px(12.5));
        let body = TextView::markdown(id, crate::plugin_view::fenced(&text.text, ""))
            .selectable(true)
            .w_full()
            .style(TextViewStyle {
                code_block: plain,
                ..TextViewStyle::default()
            })
            .code_block_actions(|_, _, _| Empty);
        let more = (text.more > 0).then(|| {
            div()
                .text_size(ui::text_px(12.))
                .text_color(look.muted)
                .child(tf!("{n} 行未显示", n = text.more))
        });
        v_flex()
            .w_full()
            .gap(px(6.))
            .child(body)
            .children(more)
            .into_any_element()
    }
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let files = (self.files.len() > 1).then(|| self.render_files(cx));
        let text = div()
            .flex_1()
            .min_w_0()
            .rounded(px(14.))
            .card_face(cx)
            .px(px(16.))
            .py(px(12.))
            .child(self.render_text(cx));
        h_flex()
            .w_full()
            .items_start()
            .gap(px(12.))
            .children(files)
            .child(text)
    }
}

pub(super) type OpenFile = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// 要留意的几处：为什么、在哪（点了看那个文件）、那一行原文。
pub(super) fn findings(
    id: impl Into<SharedString>,
    list: &[SkillFinding],
    open: Option<OpenFile>,
    cx: &App,
) -> Vec<Div> {
    let look = Look::of(cx);
    let id = id.into();
    let one = |(at, one): (usize, &SkillFinding)| {
        let (file, open) = (one.file.clone(), open.clone());
        let place = div()
            .id(ElementId::NamedInteger(id.clone(), at as u64))
            .test_support()
            .aria_label(format!("{} {}", one.risk, one.at))
            .min_w_0()
            .whitespace_normal()
            .font_family(fr_ui::fonts::mono())
            .text_size(ui::text_px(12.))
            .text_color(look.muted)
            .child(one.at.clone())
            .when_some(open, |place, open| {
                place
                    .cursor_pointer()
                    .hover(|s| s.text_color(look.fg))
                    .on_click(move |_, window, cx| open(&file, window, cx))
            });
        v_flex()
            .w_full()
            .gap(px(2.))
            .line_height(px(18.))
            .child(
                h_flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.5))
                            .text_color(look.warning)
                            .child(one.risk.clone()),
                    )
                    .child(place),
            )
            .child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .bg(ui::tones(cx).sheet)
                    .whitespace_normal()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.))
                    .child(one.text.clone()),
            )
    };
    list.iter().enumerate().map(one).collect()
}
