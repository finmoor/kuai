//! 「管理此主机 → 插件」（见 [`fr_core::plugins`]）：此主机上的插件，安装、启用（先确认）、停用、更新、
//! 卸载。「AI 程序」页的提供方读的也是这里存的那一份（[`PluginsPage::view`]），经这里改
//! （[`PluginsPage::pick`]）。

use fr_core::i18n::{tr, tr_key, trc};
use fr_core::plugins::{Configure, Confirm, Named, Pick, PluginRow, Remove, Source, View, method};
use fr_ui::app_state::AppState;
use fr_ui::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;
use serde_json::{Value, json};

pub enum PluginsEvent {
    /// 到主机（设备键）的插件页：复制过去的插件要在那里启用
    Show(String),
}

impl EventEmitter<PluginsEvent> for PluginsPage {}

pub struct PluginsPage {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 读到的；还没读过是 None
    list: Option<Result<View, String>>,
    loading: bool,
    /// 正在等主机做完一个改动：按钮灰着
    busy: bool,
}

impl PluginsPage {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            app,
            key: key.to_string(),
            list: None,
            loading: false,
            busy: false,
        };
        page.load(cx);
        page
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    /// 读到的那一份；没读到是 None。
    pub fn view(&self) -> Option<&View> {
        self.list.as_ref()?.as_ref().ok()
    }

    /// 等着确认的有几个（左栏「插件」后面的数）。
    pub fn waiting(&self) -> usize {
        self.view().map_or(0, |view| view.waiting)
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// 问主机（它顺带核对一遍各个插件的文件变没变）；读到之前留着上次的。
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            self.list = Some(Err(tr("主机未连接").to_string()));
            cx.notify();
            return;
        };
        self.loading = true;
        let ask = conn.plugins(method::LIST, json!({}));
        cx.spawn(async move |this, cx| {
            let got = ask.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                this.list = Some(match got {
                    Ok(list) => Ok(list.view()),
                    Err(err) => Err(format!("{err:#}")),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 让主机做一个改动（回的是改完以后的整份）；出错弹一条不自动消失的通知，再读一遍。
    fn run(
        &mut self,
        method: &'static str,
        params: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(conn) = self.app.read(cx).live_conn(&self.key) else {
            return;
        };
        self.busy = true;
        let ask = conn.plugins(method, params);
        cx.spawn_in(window, async move |this, cx| {
            let got = ask.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match got {
                    Ok(list) => this.list = Some(Ok(list.view())),
                    Err(err) => {
                        log::warn!("插件：{method}：{err:#}");
                        let note = fr_ui::failure::from_text(&format!("{err:#}"));
                        window.push_notification(note, cx);
                        this.load(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 指定 `program`（`group` 不空时是其中一个组）由 `plugin` 提供；`plugin` 空着是自动（组上是跟随整家）。
    pub fn pick(
        &mut self,
        program: &str,
        group: &str,
        plugin: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ask = Pick {
            program: program.to_string(),
            group: group.to_string(),
            plugin: plugin.to_string(),
        };
        self.run(method::PICK, json!(ask), window, cx);
    }

    fn named(name: &str, digest: &str) -> Value {
        json!(Named {
            name: name.to_string(),
            digest: digest.to_string(),
            ..Named::default()
        })
    }

    /// 启用前的确认：它能做什么、怎么运行、从哪来。回车不算，要点「启用」。
    fn enable_dialog(
        &mut self,
        name: String,
        confirm: Confirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, cx| {
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let field = |label: &'static str, value: &str| {
                h_flex()
                    .items_start()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(52.))
                            .flex_none()
                            .text_color(muted)
                            .child(tr(label)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_xs()
                            .font_family(mono.clone())
                            .child(value.to_string()),
                    )
            };
            let points = confirm.points.iter().map(|point| {
                h_flex()
                    .items_start()
                    .gap(px(8.))
                    .child(div().flex_none().text_color(muted).child("•"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .child(point.clone()),
                    )
            });
            let (page, name, digest) = (page.clone(), name.clone(), confirm.digest.clone());
            dialog
                .title(confirm.title.clone())
                .w(px(520.))
                .on_ok(|_, _, _| false)
                .child(
                    v_flex()
                        .gap(px(8.))
                        .text_sm()
                        .child(div().whitespace_normal().child(confirm.lead.clone()))
                        .child(v_flex().gap(px(3.)).children(points))
                        .when(!confirm.run.is_empty(), |body| {
                            body.child(field(tr_key("运行"), &confirm.run))
                        })
                        .when(!confirm.source.is_empty(), |body| {
                            body.child(field(tr_key("来源"), &confirm.source))
                        }),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("ok").primary().label(tr("启用")).on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                let ask = Self::named(&name, &digest);
                                page.update(cx, |page, cx| {
                                    page.run(method::ENABLE, ask, window, cx)
                                })
                                .ok();
                            },
                        )),
                )
        });
    }

    /// 「安装插件…」：填主机上的目录或 git 地址。
    fn add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr("此主机上的目录，或 git 地址")));
        let page = cx.entity().downgrade();
        let first_build = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let submit = {
                let (input, page) = (input.clone(), page.clone());
                move |window: &mut Window, cx: &mut App| {
                    let source = input.read(cx).value().trim().to_string();
                    if source.is_empty() {
                        return;
                    }
                    window.close_dialog(cx);
                    let ask = json!(Source {
                        source,
                        ..Source::default()
                    });
                    page.update(cx, |page, cx| page.run(method::ADD, ask, window, cx))
                        .ok();
                }
            };
            let enter = submit.clone();
            dialog
                .title(tr("安装插件"))
                .w(px(520.))
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    false
                })
                .child(
                    v_flex().gap_1().child(Input::new(&input)).child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("安装后为「未确认」，启用前不会运行。")),
                    ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(tr("安装"))
                                .on_click(move |_, window, cx| submit(window, cx)),
                        ),
                )
        });
    }

    /// 「设置」：清单里声明的几样；存下后插件下次用到时照新的起。
    fn settings_dialog(
        &mut self,
        name: String,
        settings: fr_core::plugins::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let save = move |values: fr_core::form::Values, window: &mut Window, cx: &mut App| {
            let ask = json!(Configure {
                name: name.clone(),
                values,
            });
            page.update(cx, |page, cx| page.run(method::CONFIGURE, ask, window, cx))
                .ok();
        };
        crate::plugins_settings::open(settings, save, window, cx);
    }

    /// 「复制到…」：选其他主机。
    fn copy_dialog(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let show = move |key: String, _: &mut Window, cx: &mut App| {
            page.update(cx, |_, cx| cx.emit(PluginsEvent::Show(key)))
                .ok();
        };
        crate::plugins_copy::open(&self.app.clone(), &self.key, name, show, window, cx);
    }

    /// 卸载前的确认：删什么；它存过数据的多一个勾选项（默认不删）。回车不算。
    fn remove_dialog(
        &mut self,
        name: String,
        confirm: Remove,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        let data = std::rc::Rc::new(std::cell::Cell::new(false));
        window.open_dialog(cx, move |dialog, _, _| {
            let data_box = (!confirm.data.is_empty()).then(|| {
                let data = data.clone();
                Checkbox::new("plugin-remove-data")
                    .label(confirm.data.clone())
                    .checked(data.get())
                    .on_click(move |checked: &bool, window, _| {
                        data.set(*checked);
                        window.refresh();
                    })
            });
            let (page, name, data) = (page.clone(), name.clone(), data.clone());
            dialog
                .title(confirm.title.clone())
                .w(px(460.))
                .on_ok(|_, _, _| false)
                .child(
                    v_flex()
                        .gap_3()
                        .text_sm()
                        .child(div().whitespace_normal().child(confirm.body.clone()))
                        .children(data_box),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .with_variant(ButtonVariant::Danger)
                                .label(tr("卸载"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let ask = json!(Named {
                                        name: name.clone(),
                                        data: data.get(),
                                        ..Named::default()
                                    });
                                    page.update(cx, |page, cx| {
                                        page.run(method::REMOVE, ask, window, cx)
                                    })
                                    .ok();
                                }),
                        ),
                )
        });
    }

    fn render_row(&self, index: usize, row: &PluginRow, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, border, mono) = (
            theme.muted_foreground,
            theme.border,
            theme.mono_font_family.clone(),
        );
        let accent = theme.primary;
        let tone = match row.tone {
            "ok" => theme.success,
            "warn" => theme.warning,
            "bad" => theme.danger,
            _ => muted,
        };
        let name = v_flex()
            .min_w_0()
            .child(
                // 放不下时小牌折到下一行，名称不截
                h_flex()
                    .flex_wrap()
                    .gap_x(px(8.))
                    .gap_y(px(2.))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(row.version.clone()),
                    )
                    .when(!row.resident.is_empty(), |line| {
                        line.child(
                            div()
                                .flex_none()
                                .px(px(6.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(border)
                                .text_xs()
                                .text_color(muted)
                                .child(row.resident.clone()),
                        )
                    })
                    .when(!row.newer.is_empty(), |line| {
                        line.child(
                            div()
                                .id(("plugin-newer", index))
                                .test_support()
                                .flex_none()
                                .px(px(6.))
                                .rounded(px(8.))
                                .bg(accent.opacity(0.14))
                                .text_xs()
                                .text_color(accent)
                                .child(row.newer.clone()),
                        )
                    }),
            )
            .when(!row.source.is_empty(), |cell| {
                cell.child(
                    ui::clipped(("plugin-source", index), row.source.clone())
                        .text_xs()
                        .font_family(mono)
                        .text_color(muted),
                )
            });
        let state = v_flex()
            .items_start()
            .gap(px(2.))
            .child(
                div()
                    .px(px(7.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(match row.tone {
                        "" => border,
                        _ => tone.opacity(0.4),
                    })
                    .text_xs()
                    .text_color(tone)
                    .child(row.state.clone()),
            )
            .when(!row.note.is_empty(), |cell| {
                cell.child(
                    ui::clipped(("plugin-note", index), row.note.clone())
                        .max_w_full()
                        .text_xs()
                        .text_color(muted),
                )
            });
        let mut actions = h_flex().flex_wrap().gap(px(6.)).justify_end();
        let busy = self.busy;
        if let Some(enable) = &row.enable {
            let (name, confirm) = (row.name.clone(), enable.confirm.clone());
            let button = Button::new(("plugin-enable", index))
                .small()
                .label(enable.label.clone())
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.enable_dialog(name.clone(), confirm.clone(), window, cx)
                }));
            actions = actions.child(match enable.primary {
                true => button.primary(),
                false => button.outline(),
            });
        }
        if let Some(settings) = row.settings.clone() {
            let name = row.name.clone();
            actions = actions.child(
                Button::new(("plugin-settings", index))
                    .small()
                    .label(tr("设置"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.settings_dialog(name.clone(), settings.clone(), window, cx)
                    })),
            );
        }
        if row.disable {
            let name = row.name.clone();
            actions = actions.child(
                Button::new(("plugin-disable", index))
                    .small()
                    .outline()
                    .label(tr("停用"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.run(method::DISABLE, Self::named(&name, ""), window, cx)
                    })),
            );
        }
        if row.update {
            let update = row.name.clone();
            // 来源里有新版本的突出它
            let button = Button::new(("plugin-update", index)).small();
            let button = match row.newer.is_empty() {
                true => button.ghost(),
                false => button.primary(),
            };
            actions = actions.child(
                button
                    .label(tr("更新"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let ask = json!(Source {
                            name: update.clone(),
                            ..Source::default()
                        });
                        this.run(method::UPDATE, ask, window, cx)
                    })),
            );
        }
        // 只有这一台主机时没有别处可复制
        let elsewhere = !self.key.is_empty() || !self.app.read(cx).settings.servers().is_empty();
        if row.copy && elsewhere {
            let copy = row.name.clone();
            actions = actions.child(
                Button::new(("plugin-copy", index))
                    .small()
                    .ghost()
                    .label(tr("复制到…"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.copy_dialog(copy.clone(), window, cx)
                    })),
            );
        }
        if let Some(confirm) = &row.remove {
            let (remove, confirm) = (row.name.clone(), confirm.clone());
            actions = actions.child(
                Button::new(("plugin-remove", index))
                    .small()
                    .ghost()
                    .label(tr("卸载"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_dialog(remove.clone(), confirm.clone(), window, cx)
                    })),
            );
        }
        cells(
            border,
            name.into_any_element(),
            ui::clipped(("plugin-program", index), row.program.clone()).into_any_element(),
            ui::clipped(("plugin-groups", index), row.groups.clone()).into_any_element(),
            state.into_any_element(),
            actions.into_any_element(),
        )
    }
}

/// 表格的一行：名称、程序、提供、状态、按钮。窗口窄时名称以外的各列收窄（字截断、悬停看全，按钮折行）。
fn cells(
    border: Hsla,
    name: AnyElement,
    program: AnyElement,
    groups: AnyElement,
    state: AnyElement,
    act: AnyElement,
) -> Div {
    h_flex()
        .gap(px(12.))
        .px(px(14.))
        .py(px(6.))
        .min_h(px(44.))
        .border_t_1()
        .border_color(border)
        .child(div().flex_1().min_w(px(140.)).child(name))
        .child(div().w(px(120.)).min_w_0().child(program))
        .child(div().w(px(170.)).min_w_0().child(groups))
        .child(div().w(px(170.)).min_w(px(76.)).child(state))
        .child(div().w(px(290.)).min_w(px(130.)).child(act))
}

impl Render for PluginsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, panel) = (theme.muted_foreground, theme.border, theme.sidebar);
        let live = self.app.read(cx).live_conn(&self.key).is_some();
        // 和「仓库」「常驻进程」一样：标题、说明一行，按钮靠右
        let head = h_flex()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(trc("列表", "插件")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(muted)
                    .child(tr(
                        "插件为 AI 程序提供对话功能。另装的插件需确认后才会运行。",
                    )),
            )
            .child(
                Button::new("plugins-check")
                    .small()
                    .ghost()
                    .label(tr("检查更新"))
                    .disabled(!live || self.busy)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.run(method::OUTDATED, json!({}), window, cx)
                    })),
            )
            .child(
                Button::new("plugins-add")
                    .small()
                    .outline()
                    .icon(ui::icon(IconName::Plus))
                    .label(tr("安装插件…"))
                    .disabled(!live || self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.add_dialog(window, cx))),
            );
        let head_cell = |text: &'static str| {
            div()
                .text_xs()
                .text_color(muted)
                .child(tr(text))
                .into_any_element()
        };
        let message = |text: String| {
            div()
                .px(px(14.))
                .py(px(12.))
                .border_t_1()
                .border_color(border)
                .text_color(muted)
                .whitespace_normal()
                .child(text)
        };
        let mut table = v_flex()
            .border_1()
            .border_color(border)
            .rounded(px(8.))
            .bg(panel)
            .text_sm()
            .child(
                cells(
                    border,
                    head_cell(tr_key("名称")),
                    head_cell(tr_key("程序")),
                    head_cell(tr_key("提供")),
                    head_cell(tr_key("状态")),
                    div().into_any_element(),
                )
                .min_h(px(32.))
                .border_t_0(),
            );
        match &self.list {
            None => table = table.child(message(tr("正在读取…").to_string())),
            Some(Err(err)) => table = table.child(message(err.clone())),
            Some(Ok(view)) => {
                let rows: Vec<Div> = (view.rows.iter().enumerate())
                    .map(|(index, row)| self.render_row(index, row, cx))
                    .collect();
                table = table.children(rows);
            }
        }
        v_flex().gap(px(16.)).child(head).child(table)
    }
}
