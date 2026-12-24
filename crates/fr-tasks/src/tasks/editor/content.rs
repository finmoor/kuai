//! 「运行内容」一页：叫什么、在哪运行、运行什么。AI 程序的选预设、模型、写提示词；命令写几行；插件带来的照它声明的填。

use fr_core::i18n::{tr, trc};
use fr_core::program::Program;
use fr_core::steps;
use fr_core::task::{self, Confirm, EFFORTS, PromptVia};
use fr_core::tf;
use fr_front::task_edit::{KindChoice, Kit};
use fr_ui::machines::LOCAL;
use fr_ui::{fonts, kinds, presets, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Page, TaskEditor, choices, fixed, preset_ref, text};

impl TaskEditor {
    /// 「将运行」在「自动」和「自定义」之间切。切到自定义时输入框里先放拼好的命令（每次都重新放：
    /// 切回自动时写过的不留），焦点进去。
    fn set_custom(&mut self, custom: bool, window: &mut Window, cx: &mut Context<Self>) {
        if custom == self.custom {
            return;
        }
        if custom {
            let command = self.composed(cx).command;
            self.command.update(cx, |state, cx| {
                state.set_value(command, window, cx);
                state.focus(window, cx);
            });
        }
        self.custom = custom;
        self.miss = None;
        cx.notify();
    }

    /// 换一种运行内容；换过的各自填着的都在。
    fn pick_job(&mut self, key: String, cx: &mut Context<Self>) {
        if !key.is_empty() && !self.jobs.contains_key(&key) {
            let fill = self.fresh(&key);
            self.jobs.insert(key.clone(), fill);
        }
        self.job = key;
        self.miss = None;
        cx.notify();
    }

    /// 运行的叫什么：AI 程序写预设的名字，别的写种类。
    pub(super) fn run_name(&self, kit: &Kit, cx: &App) -> String {
        let program = self.run_program(cx).0;
        match program {
            _ if !self.job.is_empty() => kit.job_name(&self.job),
            // 自定义的命令和预设不一定是一回事
            Some(program) if self.custom => program.name.to_string(),
            _ if !self.custom && !self.preset.name.is_empty() => self.preset.name.clone(),
            Some(program) => program.name.to_string(),
            None => trc("种类", "AI 程序").to_string(),
        }
    }

    /// 运行内容的图标：AI 程序画预设的。
    pub(super) fn run_icon(&self, kit: &Kit, size: f32, cx: &App) -> AnyElement {
        if !self.job.is_empty() {
            let color = cx.theme().muted_foreground;
            return kinds::mark(&kit.job_mark(&self.job), size, color);
        }
        let own = self.run_program(cx).0.filter(|_| self.custom);
        let (icon, hue) = match own {
            Some(program) => (program.logo.unwrap_or("prompt").to_string(), None),
            None => (self.preset.icon.clone(), self.preset.hue),
        };
        (presets::icon(&icon).size(px(size)).flex_none())
            .text_color(presets::color(&icon, hue, cx))
            .into_any_element()
    }

    /// 选的仓库叫什么；没选是空的。
    fn repo_name(&self, cx: &App) -> String {
        let Some(path) = &self.repo else {
            return String::new();
        };
        let app = self.app.read(cx);
        let known = (self.repos(cx).into_iter()).find(|entry| entry.path == *path);
        known.map_or_else(
            || {
                let windows = app.machine(&self.machine).is_some_and(|m| m.windows);
                let entry = fr_ui::machines::own_entry(&self.machine, windows, path);
                app.repo_name(&entry).to_string()
            },
            |entry| app.repo_name(&entry).to_string(),
        )
    }

    /// 页名下面那一句。
    pub(super) fn content_brief(&self, kit: &Kit, cx: &App) -> String {
        let place = match self.repo {
            None => tr("不选仓库").to_string(),
            Some(_) => self.repo_name(cx),
        };
        format!("{} · {place}", self.run_name(kit, cx))
    }

    pub(super) fn render_content(
        &mut self,
        kit: &Kit,
        narrow: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let name = v_flex()
            .gap(px(6.))
            .child(Self::label(tr("名称"), cx))
            .child(
                Input::new(&self.name)
                    .small()
                    .aria_label(tr("名称"))
                    .into_any_element(),
            );
        let mut rows = vec![fixed(two(
            name.into_any_element(),
            self.render_place(cx),
            narrow,
        ))];
        rows.extend(self.render_trust(cx).map(fixed));
        rows.extend(self.render_runner(narrow, cx).map(fixed));
        rows.push(fixed(self.render_jobs(kit, cx)));
        let kind = (kit.jobs(&self.job).into_iter()).find(|one| one.key == self.job);
        match kind {
            _ if self.job.is_empty() => {
                rows.push(fixed(self.render_presets(cx)));
                let right = v_flex()
                    .gap(px(14.))
                    .child(self.render_effort(cx))
                    .child(self.render_confirm(cx));
                let model = self.render_model(cx);
                rows.push(fixed(two(model, right.into_any_element(), narrow)));
                rows.push(self.render_prompt(cx));
                rows.push(fixed(self.render_command(cx)));
            }
            Some(kind) if kind.gone => rows.push(fixed(self.render_job_gone(&kind, cx))),
            _ if self.job == steps::COMMAND => rows.push(fixed(self.render_line(cx))),
            _ => rows.extend(
                (self.jobs.get(&self.job))
                    .and_then(|fill| fill.form.clone())
                    .map(|form| fixed(div().max_w(px(560.)).child(form))),
            ),
        }
        rows
    }

    /// 在哪运行：主机是窗口定的，这里只写出来；仓库可以不选。
    fn render_place(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let muted = cx.theme().muted_foreground;
        let app = self.app.read(cx);
        let host = app.machine_name(&self.machine).to_string();
        let glyph = match self.machine == LOCAL {
            true => IconName::Monitor,
            false => IconName::Server,
        };
        let shown = h_flex()
            .id("task-host")
            .min_w_0()
            .flex_shrink(1.)
            .gap(px(5.))
            .text_sm()
            .text_color(muted)
            .child(ui::icon_small(glyph).flex_none())
            .child(div().min_w_0().truncate().child(host.clone()))
            .tooltip(|window, cx| ui::tip(tr("任务由此主机保存和运行"), window, cx));
        let items: Vec<(String, String)> = (self.repos(cx).iter())
            .map(|entry| (entry.path.clone(), app.repo_name(entry).to_string()))
            .collect();
        let label = match &self.repo {
            None => tr("不选仓库").to_string(),
            Some(_) => self.repo_name(cx),
        };
        let now = self.repo.clone();
        let button = Button::new("task-repo")
            .small()
            .min_w(px(96.))
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                // 第一项「不选仓库」：在任务自己的目录里运行
                let pick = this.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        h_flex().gap(px(10.)).child(tr("不选仓库")).child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(tr("在任务目录中运行")),
                        )
                    })
                    .checked(now.is_none())
                    .on_click(move |_, _, cx| {
                        pick.update(cx, |this, cx| {
                            this.repo = None;
                            // 没有仓库就没有工作树可建
                            this.before.retain(|fill| fill.one.key != steps::WORKTREE);
                            this.miss = None;
                            cx.notify();
                        })
                        .ok();
                    }),
                );
                if !items.is_empty() {
                    menu = menu.separator();
                }
                for (path, label) in items.clone() {
                    let pick = this.clone();
                    let checked = now.as_deref() == Some(path.as_str());
                    menu = menu.item(PopupMenuItem::new(label).checked(checked).on_click(
                        move |_, _, cx| {
                            let path = path.clone();
                            pick.update(cx, |this, cx| {
                                this.repo = Some(path);
                                this.miss = None;
                                cx.notify();
                            })
                            .ok();
                        },
                    ));
                }
                menu.max_h(px(360.)).scrollable(true)
            });
        let note = (self.repo.is_none() && self.host_live(cx)).then(|| {
            let dir = text::task_dir(&self.dir_name(cx));
            let line = tf!(
                "任务目录：{host} · {dir}（首次运行时新建）",
                host = host.as_str(),
                dir
            );
            Self::note(text::fit_host(line, &host), cx)
        });
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("位置"), cx))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(shown)
                    .child(div().min_w_0().child(button)),
            )
            .children(note)
            .into_any_element()
    }

    /// 选了仓库、程序还没信任它：提示，「保存时信任此目录」。
    fn render_trust(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.job.is_empty() || !self.host_live(cx) || !self.untrusted(cx) {
            return None;
        }
        let program = self.run_program(cx).0?;
        let theme = cx.theme();
        let (muted, warning, fg) = (theme.muted_foreground, theme.warning, theme.foreground);
        let trees = match self
            .before
            .iter()
            .any(|fill| fill.one.key == steps::WORKTREE)
        {
            true => tr("新工作树也将自动信任。"),
            false => "",
        };
        let after =
            fr_core::i18n::sentences([tr("信任后将启用项目设置（钩子、MCP 服务器等）。"), trees]);
        Some(
            v_flex()
                .gap(px(6.))
                .mt(px(2.))
                .px(px(10.))
                .py(px(8.))
                .rounded(px(ui::RADIUS))
                .border_1()
                .border_color(warning.opacity(0.45))
                .bg(warning.opacity(0.07))
                .text_xs()
                .child(
                    h_flex()
                        .items_start()
                        .gap(px(7.))
                        .text_color(fg)
                        .child(
                            ui::icon(IconName::ShieldAlert)
                                .size(px(14.))
                                .flex_none()
                                .text_color(warning),
                        )
                        .child(div().min_w_0().whitespace_normal().child(tf!(
                            "{program} 尚未信任 {repo}，无人确认时任务将暂停。",
                            program = program.name,
                            repo = self.repo_name(cx)
                        ))),
                )
                .child(
                    div().pl(px(21.)).child(
                        Checkbox::new("task-trust")
                            .label(tr("保存时信任此目录"))
                            .checked(self.trust_on_save)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.trust_on_save = *on;
                                cx.notify();
                            })),
                    ),
                )
                .child(
                    div()
                        .pl(px(45.))
                        .text_color(muted)
                        .whitespace_normal()
                        .child(after),
                )
                .into_any_element(),
        )
    }

    /// 「运行环境」：左边选主机或哪一种，右边是要填的（插件不在的写缺什么）。放不进去的写在下面。
    fn render_runner(&self, narrow: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let look = self.runner.read(cx).look().clone();
        if !look.shown {
            return None;
        }
        let danger = cx.theme().danger;
        let (drop, lack) = self.runner.update(cx, |field, cx| {
            let lack = look.gone.then(|| field.render_lack(13., cx));
            let button = Button::new("task-runner").small().w_full();
            (field.render_drop(button, cx), lack)
        });
        let left = v_flex()
            .gap(px(6.))
            .child(Self::label(trc("字段", "运行环境"), cx))
            .child(drop);
        let right = match lack {
            Some(lack) => Some(self.lack_box("task-runner-gone", lack, cx)),
            None => (self.runner.read(cx).form()).map(|form| form.into_any_element()),
        };
        let row = match narrow {
            true => v_flex().gap(px(14.)).child(left).children(right),
            false => h_flex()
                .items_start()
                .gap(px(16.))
                .child(left.w(px(148.)).flex_none())
                .children(right.map(|right| div().flex_1().min_w_0().child(right))),
        };
        let why = match (look.problem.is_empty(), look.key.is_empty()) {
            (false, _) => Some(Self::note(look.problem, cx).text_color(danger)),
            (true, true) if !look.blocked.is_empty() => Some(Self::note(look.blocked, cx)),
            _ => None,
        };
        Some(
            v_flex()
                .gap(px(6.))
                .child(row)
                .children(why)
                .into_any_element(),
        )
    }

    /// 插件不在了的那一样占的一格：`row` 是缺什么、去处理的按钮。
    fn lack_box(&self, id: &'static str, row: Vec<AnyElement>, cx: &App) -> AnyElement {
        let theme = cx.theme();
        h_flex()
            .id(id)
            .test_support()
            .gap(px(9.))
            .min_h(px(42.))
            .pl(px(12.))
            .pr(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.45))
            .child(
                ui::icon(IconName::Unplug)
                    .size(px(15.))
                    .flex_none()
                    .text_color(theme.warning),
            )
            .children(row)
            .into_any_element()
    }

    /// 运行哪一种：AI 程序、命令、插件带来的。
    fn render_jobs(&self, kit: &Kit, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let chips = (kit.jobs(&self.job).into_iter().enumerate()).map(|(ix, one)| {
            let on = one.key == self.job;
            let key = one.key.clone();
            let icon = Some(kinds::mark(&one.mark, 14., muted));
            Self::icon_chip(("task-job", ix), icon, one.name, on, cx)
                .when(!one.plugin.is_empty(), |chip| {
                    let tip = tf!("由插件「{name}」提供", name = one.plugin.as_str());
                    chip.tooltip(move |window, cx| ui::tip(tip.clone(), window, cx))
                })
                .when(!on, |chip| {
                    chip.on_click(cx.listener(move |this, _, _, cx| this.pick_job(key.clone(), cx)))
                })
        });
        let chips: Vec<_> = chips.collect();
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("运行内容"), cx))
            .child(h_flex().flex_wrap().gap(px(6.)).children(chips))
            .into_any_element()
    }

    /// 用着的那种插件不在了：写缺什么，后面是去处理的按钮；存着的原样留着。
    fn render_job_gone(&self, kind: &KindChoice, cx: &mut Context<Self>) -> AnyElement {
        let row = self.render_lack("job", &kind.plugin, &kind.key, 13., cx);
        self.lack_box("task-job-gone", row, cx)
    }

    /// 运行的是命令：写几行。
    fn render_line(&self, cx: &mut Context<Self>) -> AnyElement {
        let note = tf!(
            "退出码为 0 时算作成功。输出保留最后 {n} 行。",
            n = fr_core::protocol::TERM_HISTORY
        );
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("命令"), cx))
            .child(
                div()
                    .font_family(fonts::mono())
                    .child(Textarea::new(&self.line).aria_label(tr("命令")).h(px(96.))),
            )
            .child(Self::note(note, cx))
            .into_any_element()
    }

    fn render_presets(&self, cx: &mut Context<Self>) -> AnyElement {
        let all = choices(&self.machine, cx);
        let mut chips: Vec<AnyElement> = all
            .iter()
            .enumerate()
            .map(|(ix, preset)| {
                let on = preset.id == self.preset.id;
                let picked = preset_ref(preset);
                let icon = presets::icon(&preset.icon)
                    .size(px(14.))
                    .text_color(presets::color(&preset.icon, preset.hue, cx))
                    .into_any_element();
                Self::icon_chip(("task-preset", ix), Some(icon), preset.name.clone(), on, cx)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        // 换到另一个程序：模型是各家自己的名字（Claude Code 的 sonnet 给 Antigravity CLI
                        // 不认），悄悄清掉，不另外提示；同一种写法的
                        // （Claude Code 和自己加的 Claude）留着
                        let changed =
                            Program::with_args_on(&this.on, &picked.command) != this.program();
                        if changed && !this.model_text(cx).is_empty() {
                            this.model
                                .update(cx, |state, cx| state.set_value("", window, cx));
                        }
                        this.preset = picked.clone();
                        this.miss = None;
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        // 编辑时任务用的预设已经删了：照样列出来、选中
        if !self.preset.name.is_empty() && !all.iter().any(|p| p.id == self.preset.id) {
            chips.push(
                Self::icon_chip("task-preset-gone", None, self.preset.name.clone(), true, cx)
                    .tooltip(|window, cx| ui::tip(tr("预设已删除，任务保留原命令"), window, cx))
                    .into_any_element(),
            );
        }
        let accent = cx.theme().primary;
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .child(Self::label(tr("终端预设"), cx))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("task-manage-presets")
                            .test_support()
                            .text_xs()
                            .text_color(accent)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .child(tr("管理预设…"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave(window, cx, |_, cx| {
                                    fr_ui::hooks::host_page(fr_ui::hooks::HostPage::Presets, cx)
                                })
                            })),
                    ),
            )
            .child(h_flex().flex_wrap().gap(px(6.)).children(chips))
            .into_any_element()
    }

    fn render_effort(&self, cx: &mut Context<Self>) -> AnyElement {
        let usable = self.effort_usable(cx) && !self.custom;
        let items: Vec<(String, String)> = std::iter::once(String::new())
            .chain(EFFORTS.iter().map(|e| e.to_string()))
            .map(|e| (e.clone(), text::effort(&e)))
            .collect();
        // 自定义时照样显示选的那一档（切回自动还是它），只是灰着；模型名里带了档位的，灰着显示那一档
        let in_model = self.effort_in_model(cx);
        let current = match (in_model, self.effort_usable(cx)) {
            (Some(effort), _) => effort.to_string(),
            (None, true) => self.effort.clone(),
            (None, false) => String::new(),
        };
        let tip: Option<String> = match self.program() {
            _ if self.custom => Some(tr("模型、思考深度及确认方式以自定义命令为准。").to_string()),
            _ if in_model.is_some() => Some(tr("模型名称已含思考深度。").to_string()),
            Some(program) if program.term_model() && !program.term_effort() => Some(tf!(
                "{program} 不支持指定思考深度。",
                program = program.name
            )),
            Some(program) if program.effort_needs_model() && !usable => {
                Some(tf!("请先选择 {program} 模型。", program = program.name))
            }
            _ => None,
        };
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("思考深度"), cx))
            .child(h_flex().child(Self::segmented(
                "task-effort",
                items,
                &current,
                !usable,
                cx,
                |this, value, _, _| this.effort = value,
            )))
            .children(tip.map(|tip| Self::note(tip, cx)))
            .into_any_element()
    }

    /// 需要确认时：这个程序没有对应写法的、这台主机上用不了的（root 上 Claude Code 的全部跳过）灰着。
    fn render_confirm(&self, cx: &mut Context<Self>) -> AnyElement {
        let program = self.program();
        let root = self.host_root(cx);
        let items = std::iter::once(Confirm::Default)
            .chain(Confirm::CHOICES)
            .map(|choice| {
                let usable = program.is_some_and(|program| program.confirm_usable(choice, root));
                (choice, text::confirm(choice).to_string(), usable)
            })
            .collect();
        let off = program.is_none() || self.custom;
        let button = Self::drop("task-confirm", items, self.confirm, off, cx, |this, one| {
            this.confirm = one
        });
        v_flex()
            .gap(px(6.))
            .child(Self::label(tr("需要确认时"), cx))
            .child(h_flex().child(button))
            .when(!self.custom, |col| {
                col.child(Self::note(
                    text::confirm_tip(program, self.confirm, root),
                    cx,
                ))
            })
            .into_any_element()
    }

    /// 提示词占满剩下的高度。
    fn render_prompt(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .flex_basis(relative(0.))
            .min_h(px(118.))
            .gap(px(6.))
            .child(Self::label(tr("提示词"), cx))
            .child(
                div().flex_1().min_h(px(72.)).child(
                    Textarea::new(&self.prompt)
                        .aria_label(tr("提示词"))
                        .h(relative(1.)),
                ),
            )
            .child(Self::note(
                tr("任务无人值守。请写明范围和限制，例如「只读，不提交」。"),
                cx,
            ))
            .into_any_element()
    }

    fn render_command(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, accent, border, secondary) = (
            theme.muted_foreground,
            theme.primary,
            theme.border,
            theme.secondary,
        );
        let launch = self.launch(cx);
        let via = match (launch.prompt, launch.exits) {
            (PromptVia::Paste, _) => tr("提示词粘贴为首条消息"),
            (PromptVia::Arg, true) => tr("提示词作为参数，运行结束即退出"),
            (PromptVia::Arg, false) => tr("提示词作为第一条消息"),
        };
        let chip = match launch.prompt == PromptVia::Arg {
            true => text::prompt_chip(&launch),
            false => tr("提示词").to_string(),
        };
        let toggle = Self::segmented(
            "task-command-mode",
            vec![
                (false, tr("自动").to_string()),
                (true, tr("自定义").to_string()),
            ],
            &self.custom,
            false,
            cx,
            |this, custom, window, cx| this.set_custom(custom, window, cx),
        );
        // 自定义的是输入框，占满中间；自动的是拼好的命令，放不下截断（悬停看全文）
        let command: AnyElement = match self.custom {
            true => div()
                .flex_1()
                .min_w_0()
                .font_family(fonts::mono())
                .child(Input::new(&self.command).small().aria_label(tr("将运行")))
                .into_any_element(),
            false => ui::clipped("task-editor-command", task::shown_command(&launch.command))
                .flex_shrink(1.)
                .font_family(fonts::mono())
                .into_any_element(),
        };
        let line = h_flex()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(ui::RADIUS))
            .border_1()
            .border_color(border)
            .bg(secondary.opacity(0.6))
            .text_xs()
            .child(div().flex_none().text_color(muted).child(tr("将运行")))
            .child(command)
            .child(
                div()
                    .id("task-prompt-via")
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(4.))
                    .bg(accent.opacity(0.12))
                    .text_color(accent)
                    .child(chip)
                    .tooltip(move |window, cx| ui::tip(via, window, cx)),
            )
            .when(!self.custom, |row| row.child(div().flex_1()))
            .child(div().flex_none().child(toggle));
        v_flex()
            .gap(px(6.))
            .child(line)
            .when(self.custom, |col| {
                col.child(
                    Self::note(tr("提示词附加在命令后。切回「自动」将丢弃自定义改动。"), cx)
                        .px(px(2.)),
                )
            })
            .into_any_element()
    }

    /// 点「运行」那一行：去改运行内容。
    pub(super) fn show_content(&mut self, cx: &mut Context<Self>) {
        self.show_page(Page::Content, cx);
    }
}

/// 并排两栏；窗口窄时上下排。
fn two(left: AnyElement, right: AnyElement, narrow: bool) -> AnyElement {
    let col = |one: AnyElement| div().flex_1().min_w_0().child(one);
    match narrow {
        true => v_flex()
            .gap(px(14.))
            .child(left)
            .child(right)
            .into_any_element(),
        false => h_flex()
            .items_start()
            .gap(px(24.))
            .child(col(left))
            .child(col(right))
            .into_any_element(),
    }
}
