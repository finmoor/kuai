//! 「运行时间」一页：什么时候运行、触发器、错过了和上一次没跑完时怎么办。

use fr_core::i18n::tr;
use fr_core::protocol::CAP_TASK_ZONE;
use fr_core::schedule::{Cron, CronError, Date, Schedule, Time};
use fr_core::task_time::Times;
use fr_core::tasks::{Missed, Overlap};
use fr_core::tf;
use fr_ui::ui;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::{Kind, TaskEditor, fixed, text};

/// 平均每天超过这么多次时提醒一句额度
const BUSY_PER_DAY: f64 = 24.;

/// 表达式那里给的几个例子：(说法, 表达式)。
fn examples() -> [(&'static str, &'static str); 3] {
    [
        (tr("每 30 分钟"), "*/30 * * * *"),
        (tr("工作日 09:00、18:00"), "0 9,18 * * 1-5"),
        (tr("每月 1 日 03:00"), "0 3 1 * *"),
    ]
}

/// 任务的时间拆成各栏里写的。
pub(super) struct Picked {
    pub kind: Kind,
    pub advanced: bool,
    pub time: String,
    /// 「仅一次」的才有
    pub date: Option<String>,
    pub days: Vec<u32>,
    pub cron: String,
}

impl Picked {
    pub(super) fn of(schedule: &Schedule) -> Picked {
        let mut now = Picked {
            kind: Kind::Daily,
            advanced: false,
            time: "09:00".into(),
            date: None,
            days: vec![1],
            cron: String::new(),
        };
        match schedule {
            Schedule::Once { date, time } => {
                (now.kind, now.time) = (Kind::Once, time.to_string());
                now.date = Some(date.to_string());
            }
            Schedule::Hourly => now.kind = Kind::Hourly,
            Schedule::Daily { time } => now.time = time.to_string(),
            Schedule::Weekdays { time } => {
                (now.kind, now.time) = (Kind::Weekdays, time.to_string());
            }
            Schedule::Weekly { days, time } => {
                (now.kind, now.time) = (Kind::Weekly, time.to_string());
                now.days = days.clone();
            }
            Schedule::Cron { expr } => (now.advanced, now.cron) = (true, expr.clone()),
            Schedule::Manual => now.kind = Kind::Manual,
        }
        now
    }
}

/// 表达式接下来几次：时区一样的只有一栏，不一样的我的、主机的各一栏。
fn coming(rows: &[(String, String)], times: &Times, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, fg) = (theme.muted_foreground, theme.foreground);
    let two = rows.iter().any(|(_, host)| !host.is_empty());
    let column = |head: String, cells: Vec<String>, color: Hsla| {
        (v_flex().gap(px(3.)).text_color(color))
            .child(div().text_color(muted).child(head))
            .children(cells)
    };
    let mine = rows.iter().map(|(mine, _)| mine.clone()).collect();
    let head = match two {
        true => times.clocks.mine.city(),
        false => tr("接下来").to_string(),
    };
    h_flex()
        .items_start()
        .gap(px(22.))
        .text_xs()
        .child(column(head, mine, fg))
        .when(two, |line| {
            let host = rows.iter().map(|(_, host)| host.clone()).collect();
            line.child(column(fr_core::zone::whose(true).to_string(), host, muted))
        })
        .into_any_element()
}

impl TaskEditor {
    /// 现在填的时间；写错了的是 Err（说明）。
    pub(super) fn schedule(&self, cx: &App) -> Result<Schedule, String> {
        if self.advanced {
            let expr = self.cron.read(cx).value().trim().to_string();
            return match Cron::parse(&expr) {
                Ok(_) => Ok(Schedule::Cron { expr }),
                Err(err) => Err(cron_problem(&err)),
            };
        }
        let time = || {
            Time::parse(&self.time.read(cx).value())
                .ok_or_else(|| tr("时间格式：时:分（如 09:30）").to_string())
        };
        Ok(match self.kind {
            Kind::Once => {
                let date = Date::parse(&self.date.read(cx).value())
                    .ok_or_else(|| tr("日期格式：年-月-日（如 2026-11-28）").to_string())?;
                Schedule::Once {
                    date,
                    time: time()?,
                }
            }
            Kind::Hourly => Schedule::Hourly,
            Kind::Daily => Schedule::Daily { time: time()? },
            Kind::Weekdays => Schedule::Weekdays { time: time()? },
            Kind::Weekly => {
                if self.days.is_empty() {
                    return Err(tr("请至少选一天").to_string());
                }
                Schedule::Weekly {
                    days: text::sorted_days(&self.days),
                    time: time()?,
                }
            }
            Kind::Manual => Schedule::Manual,
        })
    }

    /// 在「常用」和「高级」之间切。切到高级时把常用里选的换成表达式带过去。
    fn set_advanced(&mut self, advanced: bool, window: &mut Window, cx: &mut Context<Self>) {
        if advanced == self.advanced {
            return;
        }
        if advanced
            && let Ok(schedule) = self.schedule(cx)
            && let Some(expr) = schedule.cron_text()
        {
            self.cron
                .update(cx, |state, cx| state.set_value(expr, window, cx));
        }
        self.advanced = advanced;
        self.miss = None;
        cx.notify();
    }

    fn times(&self, cx: &App) -> Option<Times> {
        let book = self.book(cx)?;
        book.file.clock.as_ref().map(Times::new)
    }

    /// 填的时间按谁的时区；两边一样的、主机的常驻进程不认得的不用选。
    fn zone_drop(&self, times: Option<&Times>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let conn = self.app.read(cx).live_conn(&self.machine);
        if !conn.is_some_and(|conn| conn.can(CAP_TASK_ZONE)) {
            return None;
        }
        let picks = times?.picks(&self.zone);
        if picks.len() < 2 {
            return None;
        }
        let now = picks.iter().position(|(zone, ..)| *zone == self.zone);
        let zones: Vec<String> = picks.iter().map(|(zone, ..)| zone.clone()).collect();
        let items = (picks.into_iter().enumerate())
            .map(|(at, (_, label, offset))| (at, format!("{label} {offset}"), true))
            .collect();
        let now = now.unwrap_or_default();
        Some(Self::drop(
            "task-zone",
            items,
            now,
            false,
            cx,
            move |this, at| {
                this.zone = zones[at].clone();
            },
        ))
    }

    /// 页名下面那一句：什么时候运行，后面写上触发器；手动的只写触发器。
    pub(super) fn time_brief(&self, cx: &App) -> String {
        let at = match self.schedule(cx) {
            Ok(schedule) => match self.times(cx) {
                Some(times) => times.brief(&schedule, &self.zone),
                None => text::schedule(&schedule),
            },
            Err(_) if self.advanced => tr("高级").to_string(),
            Err(_) => self.kind.label().to_string(),
        };
        let manual = self.kind == Kind::Manual && !self.advanced;
        match self.trigger.read(cx).name() {
            None => at,
            Some(hooked) if manual => hooked,
            Some(hooked) => format!("{at} · {hooked}"),
        }
    }

    pub(super) fn render_timing(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let missed = [Missed::CatchUp, Missed::Skip]
            .map(|one| (one, text::missed(one).to_string(), true))
            .into();
        let missed = Self::drop(
            "task-missed",
            missed,
            self.missed,
            false,
            cx,
            |this, one| this.missed = one,
        );
        let overlap = [Overlap::Skip, Overlap::Run]
            .map(|one| (one, text::overlap(one).to_string(), true))
            .into();
        let overlap = Self::drop("task-overlap", overlap, self.overlap, false, cx, {
            |this, one| this.overlap = one
        });
        let mut rows = vec![fixed(self.render_time(cx))];
        rows.extend(self.render_trigger(cx).map(fixed));
        rows.push(fixed(
            v_flex()
                .gap(px(8.))
                .child(Self::line(
                    tr("错过运行时间"),
                    missed.into_any_element(),
                    (self.missed == Missed::Skip)
                        .then(|| tr("停机不超过 3 分钟时仍会运行").to_string()),
                    cx,
                ))
                .child(Self::line(
                    tr("上一次仍在运行"),
                    overlap.into_any_element(),
                    None,
                    cx,
                )),
        ));
        rows
    }

    fn render_time(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, warning, danger) = (theme.muted_foreground, theme.warning, theme.danger);
        let toggle = Self::segmented(
            "task-time-mode",
            vec![
                (false, tr("常用").to_string()),
                (true, tr("高级").to_string()),
            ],
            &self.advanced,
            false,
            cx,
            |this, advanced, window, cx| this.set_advanced(advanced, window, cx),
        );
        let times = self.times(cx);
        let schedule = self.schedule(cx);
        let preview = (times.as_ref().zip(schedule.as_ref().ok())).map(|(times, schedule)| {
            let rows = if self.advanced { 3 } else { 0 };
            times.preview(schedule, &self.zone, rows)
        });
        let mut body = v_flex().gap(px(8.));
        if self.advanced {
            let examples: Vec<AnyElement> = examples()
                .into_iter()
                .enumerate()
                .map(|(ix, (label, expr))| {
                    Self::chip(
                        ("task-cron-example", ix),
                        label.to_string(),
                        false,
                        false,
                        cx,
                    )
                    .tooltip(move |window, cx| ui::tip(expr, window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.cron
                            .update(cx, |state, cx| state.set_value(expr, window, cx));
                        cx.notify();
                    }))
                    .into_any_element()
                })
                .collect();
            body = body
                .child(
                    h_flex()
                        .gap(px(10.))
                        .child(
                            div()
                                .w(px(220.))
                                .font_family(fr_ui::fonts::mono())
                                .child(ui::input(&self.cron, cx).small().aria_label(tr("时间"))),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .font_family(fr_ui::fonts::mono())
                                .child(tr("分 时 日 月 周")),
                        ),
                )
                .children(self.zone_drop(times.as_ref(), cx))
                .child(h_flex().flex_wrap().gap(px(6.)).children(examples));
            match (&schedule, &times) {
                (Ok(schedule), Some(times)) => {
                    if let Some(preview) = &preview {
                        body = body.child(coming(&preview.rows, times, cx));
                    }
                    let now = times.zone(&self.zone).wall_at(times.now);
                    let per_day = schedule.per_day(&now);
                    if self.job.is_empty() && per_day > BUSY_PER_DAY {
                        body = body.child(div().text_xs().text_color(warning).child(tf!(
                            "每天约 {n} 次，每次运行均消耗额度。",
                            n = format!("{per_day:.0}")
                        )));
                    }
                }
                (Err(problem), _) => {
                    body = body.child(div().text_xs().text_color(danger).child(problem.clone()));
                }
                _ => {}
            }
        } else {
            let kinds: Vec<(Kind, String)> = Kind::ALL
                .iter()
                .map(|k| (*k, k.label().to_string()))
                .collect();
            body = body.child(h_flex().child(Self::segmented(
                "task-kind",
                kinds,
                &self.kind,
                false,
                cx,
                |this, kind, _, _| this.kind = kind,
            )));
            let needs_time = !matches!(self.kind, Kind::Hourly | Kind::Manual);
            let mut row = h_flex().gap(px(8.)).flex_wrap();
            if self.kind == Kind::Once {
                row = row.child(
                    div()
                        .w(px(120.))
                        .child(ui::input(&self.date, cx).small().aria_label(tr("日期"))),
                );
            }
            if needs_time {
                row = row.child(
                    div()
                        .w(px(80.))
                        .child(ui::input(&self.time, cx).small().aria_label(tr("时间"))),
                );
                row = row.children(self.zone_drop(times.as_ref(), cx));
            }
            if self.kind == Kind::Weekly {
                for (ix, day) in [1u32, 2, 3, 4, 5, 6, 0].into_iter().enumerate() {
                    let on = self.days.contains(&day);
                    row = row.child(
                        Self::chip(
                            ("task-day", ix),
                            text::weekday(day).to_string(),
                            on,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            match this.days.contains(&day) {
                                true => this.days.retain(|d| *d != day),
                                false => this.days.push(day),
                            }
                            this.miss = None;
                            cx.notify();
                        })),
                    );
                }
            }
            if matches!(self.kind, Kind::Hourly) {
                row = row.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(tr("每小时整点运行")),
                )
            }
            if self.kind != Kind::Manual {
                body = body.child(row);
            }
            if let Err(problem) = &schedule {
                body = body.child(div().text_xs().text_color(danger).child(problem.clone()));
            }
        }
        // 换成另一边是几点，下次什么时候
        if let Some(preview) = &preview {
            let note = |text: String| {
                let note = div().text_xs().text_color(muted).whitespace_normal();
                note.child(text)
            };
            let line = |text: &String| (!text.is_empty()).then(|| note(text.clone()));
            body = body.children(line(&preview.other));
            // 表达式的上面列了
            body = body.children(line(&preview.next).filter(|_| preview.rows.is_empty()));
        }
        v_flex()
            .gap(px(6.))
            .child(
                h_flex()
                    .child(Self::label(tr("时间"), cx))
                    .child(div().flex_1())
                    .child(toggle),
            )
            .child(body)
            .into_any_element()
    }

    /// 触发器：和时间并存。主机的常驻进程不认得的不出这一栏（存的时候照原来的）。
    fn render_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let trigger = self.trigger.read(cx);
        if !trigger.usable(&self.machine, cx) {
            return None;
        }
        let timed = self.advanced || self.kind != Kind::Manual;
        let both = trigger.picked() && timed;
        let muted = cx.theme().muted_foreground;
        Some(
            v_flex()
                .gap(px(6.))
                .child(Self::label(tr("触发器"), cx))
                .child(self.trigger.clone())
                .when(both, |col| {
                    col.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .whitespace_normal()
                            .child(tr("仅由触发器运行时，时间请选择「手动」。")),
                    )
                })
                .into_any_element(),
        )
    }
}

/// 表达式写错了怎么说。
fn cron_problem(err: &CronError) -> String {
    match err {
        CronError::Fields(n) => tf!("表达式须有 5 段，实际为 {n} 段", n = *n),
        // 写明这一段能填多少：不是数字、超出范围、范围写反了，看了就知道怎么改
        CronError::Field { index, text } => {
            let (field, range) = match index {
                0 => (tr("分"), "0～59"),
                1 => (tr("时"), "0～23"),
                2 => (tr("日"), "1～31"),
                3 => (tr("月"), "1～12"),
                _ => (tr("周"), tr("0～7（0、7 均为周日）")),
            };
            tf!(
                "第 {n} 段（{field}）：「{text}」无效，范围 {range}",
                n = index + 1,
                field,
                text = text.as_str(),
                range
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::cron_problem;
    use fr_core::schedule::Cron;

    #[test]
    fn 表达式写错了说是哪一段() {
        let err = Cron::parse("*/30 * *").unwrap_err();
        assert_eq!(cron_problem(&err), "表达式须有 5 段，实际为 3 段");
        let err = Cron::parse("0 25 * * *").unwrap_err();
        assert_eq!(cron_problem(&err), "第 2 段（时）：「25」无效，范围 0～23");
        let err = Cron::parse("0 9 * * 8").unwrap_err();
        assert_eq!(
            cron_problem(&err),
            "第 5 段（周）：「8」无效，范围 0～7（0、7 均为周日）"
        );
    }
}
