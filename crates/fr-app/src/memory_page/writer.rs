//! 整理用哪家程序、哪个模型：沿用一次性问答的，或者另选一个（同提交框里选写说明的那个弹层）。选好存在主机上，自动、
//! 手动的整理都用它。

use fr_core::agent::{Caps, CapsAsk};
use fr_core::memory::Setup;
use fr_core::oneshot;
use fr_core::program::Program;
use fr_core::tf;
use fr_front::memory::{MemSetup, MemWriter};
use fr_front::message::{WriterModel, models};
use fr_ui::ui::{SEARCH_FROM, model_hit};
use fr_ui::{fonts, pick, presets};
use gpui_kit::component::popover::{Popover, PopoverState};

use super::*;

/// 选着的那家有哪些模型。
enum Models {
    Loading,
    Failed(String),
    Ready(Box<Caps>),
}

pub(super) struct Writer {
    id: &'static str,
    host: Host,
    /// 主机上存着的；从会话里点开的先没有，自己去读
    now: Option<Setup>,
    setting: Option<Setting>,
    models: Models,
    /// 正在读哪家的模型；换了程序就丢掉
    reading: Option<Task<()>>,
    query: Entity<InputState>,
}

impl Writer {
    pub(super) fn new(
        id: &'static str,
        host: Host,
        now: Option<Setup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索模型")));
        let list = (now.is_none()).then(|| host.call::<Shelf>(method::LIST, json!({}), cx));
        let mut writer = Self {
            id,
            host,
            now,
            setting: None,
            models: Models::Loading,
            reading: None,
            query,
        };
        writer.ask(cx);
        if let Some(list) = list {
            cx.spawn(async move |this, cx| {
                let got = list.await;
                this.update(cx, |this, cx| {
                    if let Ok(shelf) = got {
                        this.set_now(shelf.setup, cx);
                    }
                })
                .ok();
            })
            .detach();
        }
        writer
    }

    pub(super) fn set_now(&mut self, now: Setup, cx: &mut Context<Self>) {
        self.now = Some(now);
        cx.notify();
    }

    /// 一次性问答现在用哪家：打开时再问，别处可能换了。
    fn ask(&mut self, cx: &mut Context<Self>) {
        let ask = (self.host).call::<Setting>(oneshot::GET, json!({}), cx);
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                if let Ok(setting) = got {
                    this.setting = Some(setting);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn view(&self) -> MemSetup {
        let now = self.now.clone().unwrap_or_default();
        memory::setup(&now, self.setting.as_ref())
    }

    fn used(&self) -> Option<MemWriter> {
        self.view().programs.into_iter().find(|one| one.on)
    }

    fn rows(&self) -> Vec<WriterModel> {
        match (&self.models, self.used()) {
            (Models::Ready(caps), Some(used)) => models(caps, &used.model),
            _ => Vec::new(),
        }
    }

    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(cx);
        self.load(false, window, cx);
    }

    /// 读选着的那家有哪些模型；`again` 是不用主机上存着的。
    fn load(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.models = Models::Loading;
        self.reading = None;
        self.query
            .update(cx, |query, cx| query.set_value("", window, cx));
        cx.notify();
        let Some(used) = self.used() else { return };
        let conn = self.host.app.read(cx).live_conn(&self.host.key);
        let (Some(conn), Some(agent)) = (conn, Program::by_id(&used.id)) else {
            self.models = Models::Failed(tr("主机未连接").into());
            return;
        };
        let read = conn.agent_caps(&CapsAsk {
            agent,
            command: used.command,
            refresh: again,
            wait: false,
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let got = read.await;
            this.update(cx, |this, cx| {
                this.models = match got {
                    Ok(reply) => Models::Ready(Box::new(reply.caps)),
                    Err(err) => Models::Failed(format!("{err:#}")),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// 改用 `program`（空的是沿用一次性问答）的 `model`，存到主机上。
    fn set(&mut self, program: String, model: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = &self.now else { return };
        let other = self.used().map(|used| used.id) != Some(program.clone());
        let next = memory::set(
            now,
            &MemSet {
                program: Some(program),
                model,
                ..MemSet::default()
            },
        );
        let was = self.now.replace(next.clone());
        if other {
            self.load(false, window, cx);
        }
        cx.notify();
        let ask = (self.host).call::<Shelf>(method::SETUP, json!(next), cx);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                match got {
                    Ok(shelf) => this.now = Some(shelf.setup),
                    Err(err) => {
                        this.now = was;
                        window.push_notification(fr_ui::failure::from_text(&err.message), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 弹层：沿用一次性问答，一排程序，选着的那家的模型。
    fn list(&self, popover: &WeakEntity<PopoverState>, cx: &mut Context<Self>) -> AnyElement {
        let view = self.view();
        let used = self.used();
        let link = cx.theme().link;
        let follow = pick::row("mem-follow", true, view.follows, cx)
            .aria_label(view.follow.clone())
            .aria_selected(view.follows)
            .test_support()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(view.follow.clone()),
            )
            .when(view.follows, |row| row.child(pick::check(cx)))
            .on_click({
                let popover = popover.clone();
                cx.listener(move |this, _, window, cx| {
                    this.set(String::new(), String::new(), window, cx);
                    popover
                        .update(cx, |popover, cx| popover.dismiss(window, cx))
                        .ok();
                })
            });
        let cells = view.programs.iter().enumerate().map(|(at, one)| {
            let color = presets::color(&one.logo, None, cx);
            let id = one.id.clone();
            let tip = (!one.installed).then(|| tr("未安装"));
            pick::program(
                ("mem-program", at),
                presets::icon(&one.logo).text_color(color),
                one.name.clone(),
                (one.on, one.installed),
                cx,
            )
            .test_support()
            .when_some(tip, |cell, tip| {
                cell.tooltip(move |window, cx| ui::tip(tip, window, cx))
            })
            .when(one.installed && !one.on, |cell| {
                cell.on_click(cx.listener(move |this, _, window, cx| {
                    this.set(id.clone(), String::new(), window, cx)
                }))
            })
            .into_any_element()
        });
        let programs = pick::programs(cells.collect());
        let rows = self.rows();
        let search = rows.len() > SEARCH_FROM;
        let query = match search {
            true => self.query.read(cx).value().trim().to_string(),
            false => String::new(),
        };
        let shown: Vec<(usize, WriterModel)> = (rows.into_iter().enumerate())
            .filter(|(_, one)| model_hit(&query, &one.id, &one.name, &one.detail))
            .collect();
        let list = v_flex()
            .id("mem-models")
            .max_h(pick::list_high(search))
            .overflow_y_scroll();
        let list = match (&used, &self.models) {
            (None, _) => None,
            (_, Models::Loading) => Some(list.child(pick::empty(tr("正在读取模型列表…"), cx))),
            (_, Models::Failed(why)) => {
                let text = tf!("模型列表读取失败：{err}", err = why.as_str());
                let again = div()
                    .id("mem-models-again")
                    .px(px(10.))
                    .cursor_pointer()
                    .text_size(fonts::chat_px(13.))
                    .text_color(link)
                    .child(tr("重试"))
                    .on_click(cx.listener(|this, _, window, cx| this.load(true, window, cx)));
                let said = pick::empty(text, cx).whitespace_normal();
                Some(list.child(said).child(again))
            }
            (Some(_), _) if shown.is_empty() => {
                Some(list.child(pick::empty(tr("没有匹配的模型"), cx)))
            }
            (Some(used), _) => Some(list.children(shown.into_iter().map(|(at, one)| {
                let on = one.id == used.model;
                let (popover, program) = (popover.clone(), used.id.clone());
                let (id, detail) = (one.id.clone(), one.detail.clone());
                pick::row(("mem-model", at), true, on, cx)
                    .aria_label(one.name.clone())
                    .test_support()
                    .child(pick::model_line(one.name.clone(), &detail, search, cx))
                    .when(!detail.is_empty(), |row| {
                        row.tooltip(move |window, cx| ui::tip(detail.clone(), window, cx))
                    })
                    .when(on, |row| row.child(pick::check(cx)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set(program.clone(), id.clone(), window, cx);
                        popover
                            .update(cx, |popover, cx| popover.dismiss(window, cx))
                            .ok();
                    }))
            }))),
        };
        v_flex()
            .w(px(300.))
            .p(px(5.))
            .child(follow)
            .child(programs)
            .when(list.is_some(), |body| {
                body.child(pick::section_head(tr("模型"), cx))
            })
            .children(search.then(|| pick::search_box(&self.query, cx)))
            .children(list)
            .into_any_element()
    }
}

impl Render for Writer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, opened) = (cx.entity(), cx.entity().downgrade());
        let shown = match &self.now {
            Some(_) => self.view().model,
            None => tr("正在读取…").to_string(),
        };
        Popover::new(self.id)
            .anchor(Anchor::TopRight)
            .p_0()
            .on_open_change(move |open, window, cx| {
                if *open {
                    opened.update(cx, |this, cx| this.opened(window, cx)).ok();
                }
            })
            .trigger_style(StyleRefinement::default().min_w_0())
            .trigger(
                ui::field_button(Button::new("mem-writer-button"), cx)
                    .small()
                    .min_w_0()
                    .label(shown)
                    .dropdown_caret(true)
                    .disabled(self.now.is_none() || !self.host.live(cx)),
            )
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                this.update(cx, |this, cx| this.list(&popover, cx))
            })
    }
}
