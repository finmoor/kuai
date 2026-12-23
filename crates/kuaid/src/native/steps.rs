//! 定时任务要问插件的：任务种类运行什么（`job.plan`），步骤（`step.run`）。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::Result;
use fr_core::form;
use fr_core::i18n::tr;
use fr_core::offers::What;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::steps::{Job, JobKind, Kinds, Step, StepKind, When};
use fr_core::tasks::Task;
use fr_core::tf;
use fr_plugin::proto::{JobAsk, JobPlan, StepAsk, StepAt, StepDone, TaskName, TerminalPlan};

use super::Native;
use super::caller::{self, Caller};
use super::connects::find_program;
use super::points::failed;

/// 插件报的输出往哪放
pub type Said = Arc<dyn Fn(&str) + Send + Sync>;

fn missing(plugin: &str) -> String {
    tf!("插件「{name}」未安装或未启用", name = plugin)
}

impl Native {
    /// `task.kinds`：能用的步骤、任务种类，Kuai 自带的在前。
    pub fn task_kinds(&self) -> Kinds {
        let mut kinds = Kinds::own();
        for offer in self.0.plugins.offers() {
            let (key, name) = (offer.key(), offer.shown().to_string());
            match offer.what {
                What::Step { when } => kinds.steps.push(StepKind {
                    key,
                    name,
                    when,
                    fields: offer.fields,
                }),
                What::Job {} => kinds.jobs.push(JobKind {
                    key,
                    name,
                    fields: offer.fields,
                }),
                _ => {}
            }
        }
        kinds
    }

    /// 任务里插件带来的步骤、任务种类：在不在、要填的填了没有。`old`：存着的那一份，没动过的不查（插件停用了
    /// 的任务照样改得了别的）。
    pub fn check_steps(&self, task: &Task, old: Option<&Task>) -> Result<(), String> {
        let kinds = self.task_kinds();
        if let Some(job) = &task.job
            && old.and_then(|old| old.job.as_ref()) != Some(job)
            && let Some((plugin, _)) = job.plugged()
        {
            let kind = kinds.job(&job.job).ok_or_else(|| missing(plugin))?;
            form::check(&kind.fields, &job.values)?;
        }
        for (when, list) in [(When::Before, &task.before), (When::After, &task.after)] {
            let kept: &[Step] = match (old, when) {
                (None, _) => &[],
                (Some(old), When::Before) => &old.before,
                (Some(old), When::After) => &old.after,
            };
            for step in list.iter().filter(|step| !kept.contains(step)) {
                let Some((plugin, _)) = step.plugged() else {
                    continue;
                };
                let kind = kinds.step(&step.step).ok_or_else(|| missing(plugin))?;
                if !kind.when.contains(&when) {
                    return Err(match when {
                        When::Before => tf!("「{step}」只能用于运行后", step = kind.name.as_str()),
                        When::After => tf!("「{step}」只能用于运行前", step = kind.name.as_str()),
                    });
                }
                form::check(&kind.fields, &step.values)?;
            }
        }
        Ok(())
    }

    /// `job.plan`：插件带来的任务种类 `job` 在 `cwd` 里运行什么。`find`：程序照用户的 PATH 找好（在运行环境里的
    /// 不用，由那边找）。
    pub fn job_plan(
        &self,
        job: &Job,
        cwd: &str,
        task: TaskName,
        find: bool,
    ) -> Result<TerminalPlan> {
        let plugins = &self.0.plugins;
        let (plugin, id) = job.plugged().unwrap_or_default();
        let kind = (plugins.offer(plugin, "job", id))
            .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, missing(plugin)))?;
        let values = form::filled(&kind.fields, &job.values);
        form::check(&kind.fields, &values)
            .map_err(|said| ApiError::new(ErrorCode::Failed, said))?;
        let ask = JobAsk {
            job: id.to_string(),
            values,
            cwd: cwd.to_string(),
            task,
            by: Default::default(),
        };
        let plan: JobPlan = (plugins.get(plugin))
            .and_then(|running| running.call("job.plan", &ask))
            .map_err(failed(plugin, "定时任务"))?;
        let mut plan = TerminalPlan {
            argv: plan.argv,
            env: plan.env,
            cwd: match plan.cwd.is_empty() {
                true => cwd.to_string(),
                false => plan.cwd,
            },
        };
        if plan.argv.first().is_none_or(|program| program.is_empty()) {
            let empty = tf!("插件「{name}」未给出要运行的命令", name = plugin);
            return Err(ApiError::new(ErrorCode::Failed, empty).into());
        }
        if find {
            find_program(&mut plan)?;
        }
        Ok(plan)
    }

    /// `step.run`：做插件带来的一步。`stopped` 置位了请它停手；`said` 收它报的输出。
    pub fn run_step(
        &self,
        step: &Step,
        when: When,
        run: StepAt,
        stopped: &Arc<AtomicBool>,
        said: Said,
    ) -> Result<StepDone> {
        let plugins = &self.0.plugins;
        let (plugin, id) = step.plugged().unwrap_or_default();
        let kind = (plugins.offer(plugin, "step", id))
            .ok_or_else(|| ApiError::new(ErrorCode::Unsupported, missing(plugin)))?;
        let values = form::filled(&kind.fields, &step.values);
        form::check(&kind.fields, &values)
            .map_err(|said| ApiError::new(ErrorCode::Failed, said))?;
        let name = match run.task.name.is_empty() {
            true => kind.shown(),
            false => run.task.name.as_str(),
        };
        let held = plugins.opens.add(plugin, "step", name);
        let ask = StepAsk {
            key: held.key.clone(),
            step: id.to_string(),
            values,
            when,
            run,
            by: Default::default(),
        };
        // 没人在场：不给它问人的记号
        let _nobody = caller::scoped(Some(Caller::nobody(stopped.clone())));
        let done = plugins.get(plugin).and_then(|running| {
            running.listen(&held.key, Some(said));
            let done = running.call::<StepDone>("step.run", &ask);
            running.listen(&held.key, None);
            done
        });
        Ok(done.map_err(failed(plugin, tr("任务步骤")))?)
    }
}
