//! 主机重启了（常驻进程、终端一起没了），AI 干到一半的运行：开机后自动接着跑。
//!
//! - 常驻进程刚启动、会话已经没了的（[`Tasks::bereft`]）：第一轮没跑完、接得上的记成 [`Run::cut`] 等着接；接不上的
//!   记成中断，写上原因，报出去。本来就跑完了的照旧记成结束。
//! - 不接的：命令类的、运行完自己退出的；任务「错过运行时间」选了跳过；停机期间任务又到过点，由新的那次运行
//!   （[`Tasks::replaced`]）；已经接过 [`TIMES`] 次。常驻进程是被叫停的不归这里：[`Tasks::stopping`] 已经记成中断。
//! - 接（[`Tasks::revive`]）：主机开机满 [`BOOTED`]、代理就绪以后，在那次的目录、运行环境里另开一个终端，照「继续
//!   对话」的命令接回原来的会话，交一句 [`CARRY_ON`]。之后和刚启动的运行一样跟着，用时从头一次启动算。
//! - 接回来的会话里，以前的几轮都在：记录里有了接上以后说的话（[`asked_again`]），才看得出这一轮答完没有。
//! - 还没接上又断了的，下一个常驻进程接着来；交代的话没说完就断了的（[`Run::pending`]）不从头运行，再接一次。

use fr_core::i18n::tr_key;

use super::*;

/// 开机满这么久再接（`FR_KUAID_TASK_BOOTED` 毫秒可以改，测试用）：装系统更新会连着重启几次，网络也要一会儿才通
pub(super) const BOOTED: Duration = Duration::from_secs(3 * 60);
/// 同一次运行最多接几次：运行本身会让主机重启的，不能没完没了
const TIMES: u32 = 3;
/// 接上以后交给程序的话
const CARRY_ON: &str = tr_key(
    "此次任务运行曾意外中断（主机或 Kuai 重新启动），中断前在后台运行的命令均已停止。请检查当前进度，继续完成任务。",
);
/// 中断的原因（记在运行记录的 `reason`）
const CUT: &str = tr_key("主机或 Kuai 重新启动");
const REPLACED: &str = tr_key("又到运行时间，由新的一次运行代替");

/// 会话没了的一次运行怎么办。
#[derive(Debug, PartialEq, Eq)]
enum Fate {
    /// 本来就跑完了
    Over,
    /// 等着接着跑
    Waits,
    /// 没跑完，接不了
    Lost,
}

/// 会话没了的运行 `id`：没跑完的记成等着接着跑，或者中断。
fn sever(file: &mut TaskFile, id: &str) -> Fate {
    let Some(run) = file.runs.iter().find(|run| run.id == id) else {
        return Fate::Over;
    };
    if !halfway(run) {
        return Fate::Over;
    }
    let skips = (file.task(&run.task)).is_none_or(|task| task.missed == Missed::Skip);
    let able = run.stays && !run.direct && !skips && tasks::continue_target(run).is_ok();
    let spent = run.cuts >= TIMES;
    let run = file.run_mut(id).expect("上面刚找到");
    if able && !spent {
        run.sever();
        return Fate::Waits;
    }
    run.end = Some(End::Interrupted);
    run.pending = false;
    run.skip_rest();
    add_reason(run, tr(CUT));
    if able {
        let n = TIMES.to_string();
        add_reason(run, &tf!("已自动继续 {n} 次，不再继续", n));
    }
    Fate::Lost
}

/// 会话没了的时候，运行 `run` 还没跑完。读得了对话的，答完就记上了 [`Run::end`]；别的看屏幕停下没有（[`settle`]）。
fn halfway(run: &Run) -> bool {
    if run.end.is_some() || run.detached {
        return false;
    }
    run.direct || run.unfinished() || run.stays && talks(run) || run.seconds.is_none()
}

/// 里面的 AI 程序读得了对话。
fn talks(run: &Run) -> bool {
    Program::by_bin(&run.program).is_some_and(|program| program.talks())
}

/// 接着跑的（[`Run::cuts`]），记录里有了接上以后说的话：在这以前看到的「答完了」「额度用完了」都是以前那几轮的。
/// 读不了对话的没有以前的记录可看，不用等。
pub(super) fn asked_again(run: &Run, session: &Session) -> bool {
    run.cuts == 0 || !talks(run) || session.said() / 1000 >= run.term_at
}

/// 接着跑运行 `run` 要开的：照「继续对话」的命令接回原来的会话，起来以后交 [`CARRY_ON`]；仓库、运行环境是那次的。
fn again(task: &Task, run: &Run) -> Result<Task> {
    let (program, session) = tasks::continue_target(run).map_err(|why| anyhow::anyhow!("{why}"))?;
    let cwd = run_cwd(task, run)?;
    if !Path::new(&cwd).is_dir() {
        bail!("{}", tf!("目录不存在：{dir}", dir = cwd.as_str()));
    }
    let confirm = match task.custom {
        true => Default::default(),
        false => task.confirm,
    };
    let command = resume_line(task, program, run_launch(task, run), confirm, session)?;
    Ok(Task {
        prompt: tr(CARRY_ON).to_string(),
        repo: match run.repo.is_empty() {
            true => task.repo.clone(),
            false => run.repo.clone(),
        },
        launch: task::Launch {
            command,
            prompt: PromptVia::Paste,
            prompt_flag: String::new(),
            exits: false,
        },
        runner: Some(run.runner.clone().unwrap_or_default()),
        ..task.clone()
    })
}

impl Tasks {
    /// 运行 `id` 的会话没了：见 [`sever`]，不等着接的记成结束。没跑完、接不了的返回它，要报。持着 `file` 的锁调用。
    pub(super) fn bereft(
        &self,
        shared: &Shared,
        file: &mut TaskFile,
        id: &str,
    ) -> Option<(Option<Task>, Run)> {
        let fate = sever(file, id);
        if fate != Fate::Waits {
            self.close_run(shared, file, id, false);
        }
        let run = file.runs.iter().find(|run| run.id == id)?.clone();
        (fate == Fate::Lost).then(|| (file.task(&run.task).cloned(), run))
    }

    /// 常驻进程刚启动：停机期间又到过点的任务（`jobs` 是要启动的），等着接着跑的那次不接了。返回它们，要报。
    pub(super) fn replaced(
        &self,
        shared: &Shared,
        file: &mut TaskFile,
        jobs: &[Job],
    ) -> Vec<(Option<Task>, Run)> {
        let old: Vec<String> = (file.runs.iter())
            .filter(|run| run.cut && jobs.iter().any(|job| job.task == run.task))
            .map(|run| run.id.clone())
            .collect();
        let mut over = Vec::new();
        for id in old {
            if let Some(run) = file.run_mut(&id) {
                run.end = Some(End::Interrupted);
                run.skip_rest();
                add_reason(run, tr(CUT));
                add_reason(run, tr(REPLACED));
            }
            self.close_run(shared, file, &id, false);
            let run = file.runs.iter().find(|run| run.id == id).cloned();
            over.extend(run.map(|run| (file.task(&run.task).cloned(), run)));
        }
        over
    }

    /// 等着接着跑的，主机开机够久了就各起一个线程接。常驻进程正要退出、换成新程序的留给下一个。
    pub(super) fn revive(&self, shared: &Arc<Shared>) {
        if self.halted() || self.closing.load(Ordering::SeqCst) || shared.terms.opens_held() {
            return;
        }
        let cut: Vec<(String, steps::Turn)> = {
            let file = self.file.locked();
            let mut cut = file.runs.iter().filter(|run| run.cut).peekable();
            if cut.peek().is_none() || crate::system::uptime() < self.booted {
                return;
            }
            cut.filter_map(|run| Some((run.id.clone(), self.going.enter(&run.id)?)))
                .collect()
        };
        for (id, turn) in cut {
            let shared = shared.clone();
            std::thread::spawn(move || shared.tasks.pick_up(&shared, &id, turn));
        }
    }

    /// 接着跑运行 `id`：等代理就绪，开终端接回原来的会话，再交代一句。
    fn pick_up(&self, shared: &Arc<Shared>, id: &str, turn: steps::Turn) {
        let Ok((task, run)) = self.task_run(id) else {
            return;
        };
        let waited = self.wait_proxy(&task, &run, || turn.stopped());
        {
            let file = self.file.locked();
            if self.unshow(id) {
                self.notify(&file);
            }
        }
        // 取消了的已经记好了；停手了的还等着，以后再接
        if turn.stopped() {
            return;
        }
        if let Some((_, why)) = waited {
            return self.unable(shared, id, &why);
        }
        // 等的时候可能改了任务、停下了这次
        let Some((task, mut run)) = (self.task_run(id).ok()).filter(|(_, run)| run.cut) else {
            return;
        };
        let env = (self.file.locked().snap(id)).map_or_else(Vec::new, |snap| snap.env.clone());
        let opened = again(&task, &run).and_then(|task| {
            let typing = self.launch(shared, &task, &env, &mut run, &turn)?;
            Ok(typing.map(|typing| (task, typing)))
        });
        let (task, typing) = match opened {
            Ok(Some(opened)) => opened,
            Ok(None) => return,
            // 刚要开就换成了新程序：由它接
            Err(_) if shared.terms.opens_held() => return,
            Err(err) => return self.unable(shared, id, &format!("{err:#}")),
        };
        let term = typing.session.id.clone();
        let kept = {
            let mut file = self.file.locked();
            let kept = file.run_mut(id).filter(|run| run.cut && turn.seal());
            let found = kept.is_some();
            if let Some(kept) = kept {
                (run.cut, run.cuts) = (false, run.cuts + 1);
                *kept = run.clone();
                self.session_of(shared, &run);
                self.commit(&file);
            }
            found
        };
        // 开的时候停下了、任务删了
        if !kept {
            shared.terms.close(&term);
            return;
        }
        crate::daemon::log(&format!(
            "Resuming interrupted run {id} of scheduled task '{}' in terminal {term}",
            task.name
        ));
        self.type_in(shared, typing, &task, &run, false);
    }

    /// 接不上运行 `id`（原因 `why`）：记成中断，报出去。
    pub(super) fn unable(&self, shared: &Shared, id: &str, why: &str) {
        crate::daemon::log(&format!("Could not resume interrupted run {id}: {why}"));
        let why = tf!("未能自动继续：{err}", err = why);
        self.give_up(shared, id, End::Interrupted, why, false);
    }
}

#[cfg(test)]
mod tests {
    use fr_core::steps::{StepRun, StepState, When};

    use super::*;

    const SESSION: &str = "5f1c0000-0000-4000-8000-000000000001";

    fn task(missed: Missed) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": "t1", "name": "更新依赖", "prompt": "更新依赖", "repo": env!("CARGO_MANIFEST_DIR"),
            "preset": { "id": "claude", "name": "Claude Code", "command": "claude" },
            "launch": { "command": "claude --model opus", "prompt": "arg" },
            "model": "opus",
            "schedule": { "kind": "daily", "time": "09:00" },
            "missed": missed,
        }))
        .unwrap()
    }

    /// 开着终端、AI 第一轮还没完的一次。
    fn midway() -> Run {
        Run {
            id: "r1".into(),
            task: "t1".into(),
            started: 100,
            term: Some("t7".into()),
            term_at: 101,
            stays: true,
            launch: "claude --model opus".into(),
            program: "claude".into(),
            resume: Some(SESSION.into()),
            // 屏幕停过一阵：在等后台命令
            seconds: Some(40),
            ..Run::default()
        }
    }

    fn cut(run: Run, missed: Missed) -> (Fate, Run) {
        let mut file = TaskFile {
            tasks: vec![task(missed)],
            runs: vec![run],
            ..TaskFile::default()
        };
        (sever(&mut file, "r1"), file.runs.remove(0))
    }

    #[test]
    fn 会话没了_干到一半的等着接着跑_跑完了的不动() {
        let (fate, run) = cut(midway(), Missed::CatchUp);
        assert_eq!(fate, Fate::Waits);
        assert!(run.cut && run.term.is_none() && run.end.is_none() && run.reason.is_empty());
        // 答完了、闲着的，转成普通会话的
        for run in [
            Run {
                end: Some(End::Ok),
                ..midway()
            },
            Run {
                detached: true,
                ..midway()
            },
        ] {
            assert_eq!(cut(run.clone(), Missed::CatchUp), (Fate::Over, run));
        }
        // 运行后还有步骤的照样接，步骤留着
        let steps = vec![StepRun {
            when: When::After,
            state: StepState::Waiting,
            ..StepRun::default()
        }];
        let (fate, run) = cut(
            Run {
                steps: steps.clone(),
                ..midway()
            },
            Missed::CatchUp,
        );
        assert_eq!((fate, run.steps), (Fate::Waits, steps));
    }

    #[test]
    fn 接不了的记成中断_写上原因() {
        let lost = |run: Run, missed: Missed| {
            let (fate, run) = cut(run, missed);
            assert_eq!(fate, Fate::Lost, "{run:?}");
            assert_eq!(run.end, Some(End::Interrupted));
            assert!(!run.cut && !run.unfinished());
            run.reason
        };
        assert_eq!(lost(midway(), Missed::Skip), tr(CUT));
        // 还没认出会话号；命令类的，运行后的步骤也不做了
        let blank = Run {
            resume: None,
            ..midway()
        };
        assert_eq!(lost(blank, Missed::CatchUp), tr(CUT));
        let command = Run {
            direct: true,
            stays: false,
            steps: vec![StepRun {
                when: When::After,
                ..StepRun::default()
            }],
            ..midway()
        };
        assert_eq!(lost(command, Missed::CatchUp), tr(CUT));
        // 接过几次了
        let often = Run {
            cuts: TIMES,
            ..midway()
        };
        let why = lost(often, Missed::CatchUp);
        assert_eq!(why, "主机或 Kuai 重新启动；已自动继续 3 次，不再继续");
        // 在 shell 里运行、自己退出的：屏幕还在动的没跑完，停下了的当作跑完了
        let once = |seconds| Run {
            stays: false,
            program: "opencode".into(),
            seconds,
            ..midway()
        };
        assert_eq!(lost(once(None), Missed::CatchUp), tr(CUT));
        assert_eq!(cut(once(Some(9)), Missed::CatchUp).0, Fate::Over);
    }

    #[test]
    fn 接着跑的命令_接回原来的会话_目录和运行环境照那次的() {
        let here = env!("CARGO_MANIFEST_DIR");
        let run = Run {
            repo: here.into(),
            ..midway()
        };
        let moved = Task {
            repo: "/gone".into(),
            ..task(Missed::CatchUp)
        };
        let made = again(&moved, &run).unwrap();
        assert!(made.launch.command.starts_with("claude --model opus"));
        assert!(made.launch.command.contains(&format!("--resume {SESSION}")));
        assert_eq!(made.launch.prompt, PromptVia::Paste);
        assert_eq!(
            (made.repo.as_str(), made.prompt.as_str()),
            (here, tr(CARRY_ON))
        );
        // 那次在主机上运行的，预设后来选了运行环境也不换
        assert_eq!(made.runner, Some(Default::default()));
        // 工作树没了
        let gone = Run {
            worktree: Some("/no/such/tree".into()),
            ..run
        };
        let why = again(&moved, &gone).unwrap_err().to_string();
        assert!(why.contains("/no/such/tree"), "{why}");
    }
}
