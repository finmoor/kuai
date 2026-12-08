//! 「管理此主机 → 预设」下面的「kuai 技能」（原型 `docs/design/ai-skill/design-demos/skill-install.html`
//! 的 A）：此主机上的 AI 程序读技能的目录、装没装，安装、卸载，「添加目录…」装到预设里没有的程序读的
//! 目录。目录由那台的常驻进程从预设推出（`skill.list`），文件也由它写；装过的随常驻进程更新。
//!
//! 连接断开时照旧列出上次读到的，不能装、卸（和预设表一样）。

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use fr_channel::Connection;
use fr_core::i18n::{Lang, tr};
use fr_core::skill::{InstallAsk, SkillDir, SkillList, SkillState};
use fr_core::tf;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::*;

use crate::app_state::AppState;
use crate::browser::{BrowserEvent, RemoteBrowser};
use crate::ui;

/// 「添加目录」输入框里的淡字
const EXAMPLE: &str = "~/.codebuddy/skills";

/// 一台主机的「kuai 技能」卡片。
pub struct SkillCard {
    app: Entity<AppState>,
    /// 哪台主机
    key: String,
    /// 上次读到的
    list: Option<SkillList>,
    /// 读不到的原因
    failed: Option<String>,
    /// 读的时候这台的预设（名称、命令）：变了再读一次，目录是从预设推出来的
    asked_for: Option<Vec<(String, String)>>,
    /// 读的时候用的连接：重连以后再读一次
    asked_on: Option<Weak<Connection>>,
    /// 那台的主目录（路径里写成 `~`）：断开时照旧
    home: String,
    asking: bool,
    /// 正在装、卸的目录
    busy: HashSet<String>,
    _subscriptions: Vec<Subscription>,
}

impl SkillCard {
    pub fn new(app: Entity<AppState>, key: &str, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&app, |_, _, cx| cx.notify())];
        Self {
            app,
            key: key.to_string(),
            list: None,
            failed: None,
            asked_for: None,
            asked_on: None,
            home: String::new(),
            asking: false,
            busy: HashSet::new(),
            _subscriptions: subscriptions,
        }
    }

    /// 这张卡片管的是哪台主机。
    pub fn key(&self) -> &str {
        &self.key
    }

    fn conn(&self, cx: &App) -> Option<Arc<Connection>> {
        self.app.read(cx).live_conn(&self.key)
    }

    /// 这台现在的预设（名称、命令）。
    fn presets(&self, cx: &App) -> Vec<(String, String)> {
        crate::presets::all(&self.key, cx)
            .into_iter()
            .map(|preset| (preset.name, preset.command))
            .collect()
    }

    /// 没读过、预设变了、重连了：再读一次。
    fn refresh_if_stale(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else {
            return;
        };
        let presets = self.presets(cx);
        let same_conn = (self.asked_on.as_ref())
            .and_then(Weak::upgrade)
            .is_some_and(|asked| Arc::ptr_eq(&asked, &conn));
        if self.asking || (same_conn && self.asked_for.as_ref() == Some(&presets)) {
            return;
        }
        self.load(conn, presets, cx);
    }

    fn load(
        &mut self,
        conn: Arc<Connection>,
        presets: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.asking = true;
        self.asked_for = Some(presets);
        self.asked_on = Some(Arc::downgrade(&conn));
        self.home = conn.hello.home.clone();
        let ask = conn.skill_list();
        cx.spawn(async move |this, cx| {
            let result = ask.await;
            this.update(cx, |this, cx| {
                this.asking = false;
                match result {
                    Ok(list) => {
                        this.list = Some(list);
                        this.failed = None;
                    }
                    Err(err) => {
                        log::warn!("读不到 kuai 技能的目录：{err:#}");
                        this.failed = Some(format!("{err:#}"));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 重新读（装、卸完，回到预设页）。
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if let Some(conn) = self.conn(cx) {
            let presets = self.presets(cx);
            self.load(conn, presets, cx);
        }
    }

    /// 装到技能目录 `dir`（照界面的语言写）；已装的换成这一版。
    fn install(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else {
            return;
        };
        let lang = match fr_core::i18n::lang() {
            Lang::Zh => "zh",
            Lang::En => "en",
        };
        log::info!("安装 kuai 技能：{dir}");
        let ask = InstallAsk {
            dir: dir.clone(),
            lang: lang.to_string(),
            ..InstallAsk::default()
        };
        let call = conn.skill_install(&ask);
        self.run(dir, async move { call.await.map(|_| ()) }, window, cx);
    }

    fn uninstall(&mut self, dir: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(conn) = self.conn(cx) else {
            return;
        };
        log::info!("卸载 kuai 技能：{dir}");
        let call = conn.skill_uninstall(&dir);
        self.run(dir, call, window, cx);
    }

    /// 装、卸：做的时候这一行的按钮灰着，做完再读一次；出错弹一条不自动消失的通知。
    fn run(
        &mut self,
        dir: String,
        job: impl std::future::Future<Output = anyhow::Result<()>> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy.insert(dir.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            this.update_in(cx, |this, window, cx| {
                this.busy.remove(&dir);
                if let Err(err) = result {
                    log::warn!("kuai 技能：{err:#}");
                    window.push_notification(
                        Notification::error(format!("{err:#}")).autohide(false),
                        cx,
                    );
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 「添加目录…」：填一个技能目录，装到其中的 `kuai`。本机用系统的选文件夹，别的主机用目录浏览器。
    fn add_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(EXAMPLE));
        let card = cx.entity().downgrade();
        let (app, key) = (self.app.clone(), self.key.clone());
        let first_build = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first_build.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let muted = cx.theme().muted_foreground;
            let submit = {
                let (input, card) = (input.clone(), card.clone());
                move |window: &mut Window, cx: &mut App| {
                    let dir = input.read(cx).value().trim().to_string();
                    if dir.is_empty() {
                        return;
                    }
                    window.close_dialog(cx);
                    card.update(cx, |card, cx| card.install(dir, window, cx))
                        .ok();
                }
            };
            let enter = submit.clone();
            let on_browse = {
                let (input, app, key) = (input.clone(), app.clone(), key.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    browse(&app, &key, &input, window, cx)
                }
            };
            dialog
                .title(tr("添加技能目录"))
                .w(px(520.))
                .on_ok(move |_, window, cx| {
                    enter(window, cx);
                    false
                })
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_none().text_sm().child(tr("目录")))
                                .child(div().flex_1().min_w_0().child(Input::new(&input)))
                                .child(
                                    Button::new("skill-browse")
                                        .label(tr("浏览…"))
                                        .on_click(on_browse),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("将安装到其中的 kuai 子目录。")),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cancel")
                                .label(tr("取消"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child({
                            let submit = submit.clone();
                            Button::new("ok")
                                .primary()
                                .label(tr("安装"))
                                .on_click(move |_, window, cx| submit(window, cx))
                        }),
                )
        });
    }
}

/// 选技能目录：本机用系统的选文件夹，别的主机用目录浏览器（叠在「添加技能目录」上面）。
fn browse(
    app: &Entity<AppState>,
    key: &str,
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    if key == crate::machines::LOCAL {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("选择技能目录").into()),
        });
        let input = input.clone();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(dir) = paths.into_iter().next() else {
                    return;
                };
                let dir = dir.to_string_lossy().into_owned();
                cx.update(|window, cx| {
                    input.update(cx, |state, cx| state.set_value(dir, window, cx));
                })
                .ok();
            })
            .detach();
        return;
    }
    let (app, server) = (app.clone(), key.to_string());
    let start = input.read(cx).value().trim().to_string();
    let browser = cx.new(|cx| RemoteBrowser::new_dir_picker(app, server, start, window, cx));
    let input = input.clone();
    window
        .subscribe(&browser, cx, move |_, event: &BrowserEvent, window, cx| {
            if let BrowserEvent::Dir(path) = event {
                // 关掉的是叠在上面的目录浏览器，「添加技能目录」还在
                window.close_dialog(cx);
                let path = path.clone();
                input.update(cx, |state, cx| state.set_value(path, window, cx));
            }
        })
        .detach();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(tr("选择技能目录"))
            .w(px(640.))
            .on_ok(|_, _, _| false)
            .child(browser.clone())
    });
}

/// 主目录写成 `~`（Windows 上不分大小写、两种斜杠都认）。
fn shown(path: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    let norm = |text: &str| text.replace('\\', "/").to_lowercase();
    if home.is_empty() || path.len() < home.len() || !path.is_char_boundary(home.len()) {
        return path.to_string();
    }
    let (head, rest) = path.split_at(home.len());
    match norm(head) == norm(home) {
        true if rest.is_empty() => "~".into(),
        true if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

impl Render for SkillCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_if_stale(cx);
        let live = self.conn(cx).is_some();
        let home = self.home.clone();
        let theme = cx.theme();
        let (muted, border, success, warning, danger, mono) = (
            theme.muted_foreground,
            theme.border,
            theme.success,
            theme.warning,
            theme.danger,
            theme.mono_font_family.clone(),
        );
        let header = h_flex()
            .px(px(14.))
            .py(px(10.))
            .gap(px(12.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .child(tr("kuai 技能")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("供此主机上的 AI 程序使用 kuai 命令。随常驻进程更新。")),
                    ),
            )
            .child(
                Button::new("skill-add")
                    .small()
                    .icon(IconName::Plus)
                    .label(tr("添加目录…"))
                    .disabled(!live)
                    .on_click(cx.listener(|this, _, window, cx| this.add_dialog(window, cx))),
            );
        let row = |id: usize| {
            h_flex()
                .id(("skill-row", id))
                .px(px(14.))
                .min_h(px(38.))
                .gap(px(14.))
                .border_t_1()
                .border_color(border)
        };
        let mut rows: Vec<AnyElement> = Vec::new();
        match (&self.list, &self.failed) {
            (None, None) => rows.push(
                row(0)
                    .text_xs()
                    .text_color(muted)
                    .child(tr("正在读取…"))
                    .into_any_element(),
            ),
            (None, Some(failed)) => rows.push(
                row(0)
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(danger)
                            .child(tf!("无法读取：{err}", err = failed.as_str())),
                    )
                    .child(
                        Button::new("skill-retry")
                            .small()
                            .label(tr("重试"))
                            .disabled(!live || self.asking)
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    )
                    .into_any_element(),
            ),
            (Some(list), _) => {
                for (index, item) in list.items.iter().enumerate() {
                    let busy = self.busy.contains(&item.dir);
                    let dir_cell = match item.dir.is_empty() {
                        true => ui::clipped_with_tip(
                            ("skill-dir", index),
                            tr("无法确定目录"),
                            item.error.clone(),
                        )
                        .text_color(warning),
                        false => ui::clipped(("skill-dir", index), shown(&item.dir, &home))
                            .font_family(mono.clone()),
                    };
                    let who = match item.presets.is_empty() {
                        true => tr("手动添加").to_string(),
                        false => item.presets.join(tr("、")),
                    };
                    let current = list.version.as_str();
                    let state = state_cell(
                        item, current, index, busy, live, success, warning, muted, cx,
                    );
                    rows.push(
                        row(index)
                            .child(div().w(px(240.)).flex_none().text_xs().child(dir_cell))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(ui::clipped(("skill-who", index), who)),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .min_w(px(150.))
                                    .justify_end()
                                    .gap(px(10.))
                                    .text_xs()
                                    .child(state),
                            )
                            .into_any_element(),
                    );
                }
            }
        }
        v_flex()
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(border)
            .when(!live, |card| card.opacity(0.55))
            .child(header)
            .children(rows)
    }
}

/// 一行的状态和按钮：已安装（版本、卸载）、旧版或改动过（更新）、没装（安装）、别人放的。`current` 是
/// 常驻进程的版本。
#[allow(clippy::too_many_arguments)]
fn state_cell(
    item: &SkillDir,
    current: &str,
    index: usize,
    busy: bool,
    live: bool,
    success: Hsla,
    warning: Hsla,
    muted: Hsla,
    cx: &mut Context<SkillCard>,
) -> AnyElement {
    if !item.error.is_empty() {
        return div().into_any_element();
    }
    let dir = item.dir.clone();
    let enabled = live && !busy;
    let install = |label: &'static str, cx: &mut Context<SkillCard>| {
        let dir = dir.clone();
        Button::new(("skill-install", index))
            .small()
            .label(label)
            .disabled(!enabled)
            .on_click(cx.listener(move |this, _, window, cx| this.install(dir.clone(), window, cx)))
    };
    match item.state {
        SkillState::Installed => {
            let dir = dir.clone();
            h_flex()
                .gap(px(10.))
                .child(
                    h_flex()
                        .gap(px(4.))
                        .text_color(success)
                        .child(ui::icon(IconName::Check))
                        .child(tr("已安装")),
                )
                .child(div().text_color(muted).child(item.version.clone()))
                .child(
                    Button::new(("skill-uninstall", index))
                        .link()
                        .small()
                        .label(tr("卸载"))
                        .disabled(!enabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.uninstall(dir.clone(), window, cx)
                        })),
                )
                .into_any_element()
        }
        SkillState::Outdated => h_flex()
            .gap(px(10.))
            .child(
                div()
                    .text_color(warning)
                    .child(match item.version == current {
                        // 同一版、内容不一样：文件被改过
                        true => tr("已改动").to_string(),
                        false => tf!("旧版 {version}", version = item.version.as_str()),
                    }),
            )
            .child(install(tr("更新"), cx))
            .into_any_element(),
        SkillState::Foreign => div()
            .text_color(warning)
            .child(tr("已有其他 kuai 技能"))
            .into_any_element(),
        SkillState::Absent | SkillState::Other => install(tr("安装"), cx).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::shown;

    #[test]
    fn 主目录写成波浪线() {
        assert_eq!(
            shown("/home/a/.claude/skills", "/home/a"),
            "~/.claude/skills"
        );
        assert_eq!(
            shown("C:/Users/A/.agents/skills", "c:/users/a"),
            "~/.agents/skills"
        );
        assert_eq!(shown("/home/ab/x", "/home/a"), "/home/ab/x");
        assert_eq!(shown("/opt/skills", ""), "/opt/skills");
    }
}
