//! 「运行内容」一页：叫什么、在哪运行、运行什么。AI 程序的选预设、模型（[`AiPick`]）、写提示词；命令写几行；插件带
//! 来的照它声明的填。

use fr_core::i18n::{tr, trc};
use fr_core::steps;
use fr_core::task::{self, Confirm, PromptVia};
use fr_core::tf;
use fr_front::pick::{AiNow, AiRule, AiSeat, AiSource, seats};
use fr_front::task_edit::{KindChoice, Kit};
use fr_ui::ai_pick::{AiEvent, AiGive, AiPick, AiRead};
use fr_ui::machines::LOCAL;
use fr_ui::repo_pick::{self, RepoEvent, RepoGive, RepoPick};
use fr_ui::settings::RepoEntry;
use fr_ui::ui::Faces as _;
use fr_ui::{fonts, kinds, ui};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, button::Button, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Models, Page, TaskEditor, choices, fixed, preset_ref, text};

/// 任务用的预设删了：它在弹层第一排的编号
const GONE: &str = "@gone";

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
        fr_ui::logo::logo(icon, hue, size).into_any_element()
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let name = v_flex()
            .gap(px(6.))
            .child(Self::label(tr("名称"), cx))
            .child(
                ui::input(&self.name, cx)
                    .small()
                    .aria_label(tr("名称"))
                    .into_any_element(),
            );
        let mut rows = vec![fixed(two(
            name.into_any_element(),
            self.render_place(window, cx),
            narrow,
        ))];
        rows.extend(self.render_trust(cx).map(fixed));
        rows.extend(self.render_runner(narrow, cx).map(fixed));
        rows.push(fixed(self.render_jobs(kit, cx)));
        let kind = (kit.jobs(&self.job).into_iter()).find(|one| one.key == self.job);
        match kind {
            _ if self.job.is_empty() => {
                let ai = self.render_ai(window, cx);
                rows.push(fixed(two(ai, self.render_confirm(cx), narrow)));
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
    fn render_place(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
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
        let label = match &self.repo {
            None => tr("不选仓库").to_string(),
            Some(_) => self.repo_name(cx),
        };
        let give = self.give_repos(cx);
        self.repos.update(cx, |pick, _| pick.give(give));
        let trigger = ui::field_button(Button::new("task-repo"), cx)
            .small()
            .min_w(px(96.))
            .label(label)
            .dropdown_caret(true);
        let button = RepoPick::popover(&self.repos, trigger, |drop| drop, window, cx);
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
            .child(h_flex().gap(px(6.)).child(shown).child(button))
            .children(note)
            .into_any_element()
    }

    /// 任务存的仓库；不在列表里的照路径认。
    fn repo_entry(&self, known: &[RepoEntry], cx: &App) -> Option<RepoEntry> {
        let path = self.repo.as_ref()?;
        let known = known.iter().find(|entry| entry.path == *path).cloned();
        Some(known.unwrap_or_else(|| {
            let windows = (self.app.read(cx).machine(&self.machine)).is_some_and(|one| one.windows);
            fr_ui::machines::own_entry(&self.machine, windows, path)
        }))
    }

    /// 弹层里列哪些仓库；没开着的不算。
    fn give_repos(&self, cx: &App) -> RepoGive {
        let mut known = self.repos(cx);
        let now = self.repo_entry(&known, cx);
        let chosen = now.iter().map(repo_pick::id_of).collect();
        // 编辑的任务用的仓库已从列表移除：照样列着
        if let Some(now) = now.filter(|now| !known.contains(now)) {
            known.insert(0, now);
        }
        let (named, items) = match self.repos.read(cx).is_open() {
            true => repo_pick::of_repos(self.app.read(cx), &self.machine, &known),
            false => Default::default(),
        };
        RepoGive {
            items,
            named,
            chosen,
            one: true,
            // 在任务自己的目录里运行
            none: Some(tr("不选仓库").into()),
            ..RepoGive::default()
        }
    }

    pub(super) fn repo_event(
        &mut self,
        _: Entity<RepoPick>,
        event: &RepoEvent,
        cx: &mut Context<Self>,
    ) {
        if let RepoEvent::Set(chosen) = event {
            let mut known = self.repos(cx);
            known.extend(self.repo_entry(&known, cx));
            let one = known
                .into_iter()
                .find(|entry| chosen.first() == Some(&repo_pick::id_of(entry)));
            self.repo = one.map(|entry| entry.path);
            if self.repo.is_none() {
                // 没有仓库就没有工作树可建
                self.before.retain(|fill| fill.one.key != steps::WORKTREE);
            }
            self.miss = None;
        }
        cx.notify();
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
                .px(px(12.))
                .py(px(10.))
                .rounded(px(11.))
                .card_face(cx)
                .text_size(ui::text_px(12.5))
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
            .rounded(px(10.))
            .card_face(cx)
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
        let (muted, act) = (cx.theme().muted_foreground, cx.theme().link);
        let chips = (kit.jobs(&self.job).into_iter().enumerate()).map(|(ix, one)| {
            let on = one.key == self.job;
            let key = one.key.clone();
            let icon = Some(kinds::mark(&one.mark, 14., if on { act } else { muted }));
            Self::icon_chip(("task-job", ix), icon, one.name, on, cx)
                .when(!one.by.is_empty(), |chip| {
                    let tip = tf!("由插件「{name}」提供", name = one.by.as_str());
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
                div().font_family(fonts::mono()).child(
                    ui::textarea(&self.line, cx)
                        .aria_label(tr("命令"))
                        .h(px(96.)),
                ),
            )
            .child(Self::note(note, cx))
            .into_any_element()
    }

    /// 选的预设在弹层第一排的编号。
    fn seat(&self, all: &[fr_core::preset::Preset]) -> String {
        match all.iter().any(|one| one.id == self.preset.id) {
            true => self.preset.id.clone(),
            false if self.preset.name.is_empty() => String::new(),
            false => GONE.to_string(),
        }
    }

    /// 模型读到哪了。命令是自定义的不选模型；没读到时先列着常用的，列表外的照样能填。
    fn ai_read(&self, cx: &App) -> AiRead {
        let Some(program) = self.program().filter(|_| !self.custom) else {
            return AiRead::Ready(AiSource::None);
        };
        let id = program.id.to_string();
        let known = AiSource::Known {
            program: id.clone(),
        };
        if !program.lists_models() || !self.host_live(cx) {
            return AiRead::Ready(known);
        }
        let app = self.app.read(cx);
        match app.task_models(&self.machine, program, &self.preset.command) {
            None | Some(Models::Loading) => AiRead::Meanwhile(known, None),
            Some(Models::Failed(why)) => AiRead::Meanwhile(known, Some(why.clone())),
            Some(Models::Ready(list) | Models::Refreshing(list)) => AiRead::Ready(AiSource::List {
                program: id,
                list: list.clone(),
            }),
        }
    }

    /// 画之前交给弹层。
    fn give_ai(&self, cx: &mut Context<Self>) {
        let all: Vec<_> = (choices(&self.machine, cx).into_iter())
            .filter(|one| one.shown || one.id == self.preset.id)
            .collect();
        let used = |preset: &fr_core::preset::Preset| {
            fr_ui::quota_state::weekly_used(&self.machine, &preset.name, cx)
        };
        let mut seats = seats(&all, used, false, false);
        let seat = self.seat(&all);
        // 编辑时任务用的预设已经删了：照样列出来、选中
        if seat == GONE {
            let program = self.program();
            seats.push(AiSeat {
                id: seat.clone(),
                program: program.map_or(String::new(), |program| program.id.into()),
                name: self.preset.name.clone(),
                icon: self.preset.icon.clone(),
                color: fr_front::board::icon_color(&self.preset.icon, self.preset.hue),
                command: self.preset.command.clone(),
                tip: tr("预设已删除，任务保留原命令").into(),
                ..AiSeat::default()
            });
        }
        let give = AiGive {
            seats,
            now: AiNow {
                seat,
                model: self.model.clone(),
                effort: self.effort.clone(),
                ..AiNow::default()
            },
            rule: AiRule {
                usual: true,
                custom: true,
                ..AiRule::default()
            },
            reload: (self.models_at()).map(|_| tr("重新读取，不使用缓存").into()),
            ..AiGive::default()
        };
        let read = self.ai_read(cx);
        self.ai.update(cx, |ai, _| ai.give(give, |_| read.clone()));
    }

    /// 弹层里点了什么。
    pub(super) fn ai_event(&mut self, _: Entity<AiPick>, event: &AiEvent, cx: &mut Context<Self>) {
        match event {
            AiEvent::Set(next) => {
                if next.seat != GONE
                    && let Some(preset) =
                        (choices(&self.machine, cx).iter()).find(|one| one.id == next.seat)
                {
                    self.preset = preset_ref(preset);
                }
                (self.model, self.effort) = (next.model.clone(), next.effort.clone());
                self.miss = None;
            }
            AiEvent::Reload(_) => {
                if let Some((machine, program, command)) = self.models_at() {
                    let app = self.app.clone();
                    app.update(cx, |app, cx| {
                        app.load_task_models(&machine, program, &command, true, cx)
                    });
                }
            }
            AiEvent::Open(_) | AiEvent::HandOff(_) | AiEvent::Follow => {}
        }
        cx.notify();
    }

    /// 预设、模型、思考深度：一个按钮，点开选。
    fn render_ai(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.give_ai(cx);
        let program = self.program();
        let trigger = self.ai.read(cx).button("task-ai", None, cx).w_full();
        let button = AiPick::popover(&self.ai, trigger, |drop| drop.fill(), window, cx);
        // 填错了的模型名（保存时 `model::check` 也拦）
        let problem =
            task::model_problem(&self.model).filter(|_| program.is_some() && !self.custom);
        let note: Option<String> = match program {
            _ if self.custom => Some(tr("模型、思考深度及确认方式以自定义命令为准。").into()),
            None => Some(tr("无法识别预设程序。请在预设命令中指定模型和思考深度。").into()),
            Some(program) if !program.term_model() && !self.model.is_empty() => Some(tf!(
                "指定模型时使用 {command}，完成即退出，输出保留在终端。",
                command = format!("{} run", program.bin())
            )),
            _ => None,
        };
        let danger = cx.theme().danger;
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .child(Self::label(tr("模型"), cx))
                    .child(div().flex_1())
                    .child(
                        ui::link_text("task-manage-presets", tr("管理预设…"), cx)
                            .test_support()
                            .text_xs()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.leave(window, cx, |_, cx| {
                                    fr_ui::hooks::host_page(fr_ui::hooks::HostPage::Presets, cx)
                                })
                            })),
                    ),
            )
            .child(button)
            .children(problem.map(|problem| Self::note(problem, cx).text_color(danger)))
            .children(note.map(|note| Self::note(note, cx)))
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
                    ui::textarea(&self.prompt, cx)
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
        let (muted, plate) = (theme.muted_foreground, theme.foreground.opacity(0.09));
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
                .child(
                    ui::input(&self.command, cx)
                        .small()
                        .aria_label(tr("将运行")),
                )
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
            .rounded(px(10.))
            .card_face(cx)
            .text_size(ui::text_px(12.5))
            .child(div().flex_none().text_color(muted).child(tr("将运行")))
            .child(command)
            .child(
                div()
                    .id("task-prompt-via")
                    .flex_none()
                    .px(px(6.))
                    .rounded(px(5.))
                    .bg(plate)
                    .text_color(muted)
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
