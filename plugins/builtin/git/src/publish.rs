//! 任务步骤 `git-publish`：把这次运行的改动提交、推送，再经 `kuai forge` 创建合并请求。重来一次也行：提交过的
//! 不再提交，已有合并请求的不再创建。

use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fr_plugin::program;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Host, Reply, cancelled};
use serde_json::Value;

use crate::git::{self, Said};
use crate::words::{fill, last, titled, today};
use crate::{text, word};

/// 问几句的
const ASK: Duration = Duration::from_secs(60);
/// 提交（要跑钩子）、推送
const LONG: Duration = Duration::from_secs(300);
/// 经 `kuai` 创建合并请求
const KUAI: Duration = Duration::from_secs(120);

/// `fr_core::git` 让路径按字面理解，提交时跑的钩子也会跟着带上：换回平常的，钩子里的 `*.js` 才认得
const PLAIN: [(&str, &str); 2] = [("LC_ALL", "C.UTF-8"), ("GIT_LITERAL_PATHSPECS", "0")];

pub struct Publish {
    /// `kuai` 命令在哪
    kuai: OsString,
    /// 设置里的提交说明模板
    template: OnceLock<String>,
    host: OnceLock<Host>,
}

impl Publish {
    pub fn new() -> Arc<Publish> {
        // 没说的用自己：kuaid 就是 `kuai` 命令
        let kuai = (std::env::var_os("KUAI_BIN"))
            .or_else(|| fr_core::exe::path().ok().map(Into::into))
            .unwrap_or_else(|| "kuai".into());
        Arc::new(Publish::with(kuai))
    }

    fn with(kuai: OsString) -> Publish {
        Publish {
            kuai,
            template: OnceLock::new(),
            host: OnceLock::new(),
        }
    }
}

/// 正在做的一步。
struct Step<'a> {
    of: &'a Publish,
    ask: &'a StepAsk,
    dir: &'a Path,
}

/// 推送到了哪。
struct Pushed<'a> {
    branch: &'a str,
    remote: &'a str,
}

/// `kuai` 的回答：成没成、它写的 JSON、没成时报的错。
struct Answer {
    ok: bool,
    body: Value,
    said: String,
}

impl Step<'_> {
    fn output(&self, text: &str) {
        if let Some(host) = self.of.host.get() {
            host.step_output(&self.ask.key, text);
        }
    }

    /// 跑一条 git，不管成不成都回。
    fn ask(&self, args: &[&str]) -> Reply<Said> {
        self.run(args, None, ASK)
    }

    fn run(&self, args: &[&str], input: Option<&str>, limit: Duration) -> Reply<Said> {
        let env = &PLAIN;
        git::run(self.dir, args, git::How { input, env, limit })
    }

    /// 问一句，回标准输出；没成的是它写了的那些（多半是空的）。
    fn told(&self, args: &[&str]) -> Reply<String> {
        Ok(self.ask(args)?.out.trim().to_string())
    }

    /// 命令和输出都写进这一步的输出，不成就报错。
    fn show(&self, args: &[&str], input: Option<&str>, limit: Duration) -> Reply<()> {
        self.output(&format!("$ git {}\n", args.join(" ")));
        let said = self.run(args, input, limit)?;
        self.output(&said.out);
        if !said.err.is_empty() {
            // `git::run` 去掉了末尾的换行
            self.output(&format!("{}\n", said.err.trim_end()));
        }
        done(args, said).map(drop)
    }

    /// 推送到哪个远程：分支设了的，不然 `origin`，不然唯一的那个。
    fn remote(&self, branch: &str) -> Reply<String> {
        for key in [
            &format!("branch.{branch}.pushRemote"),
            "remote.pushDefault",
            &format!("branch.{branch}.remote"),
        ] {
            let set = self.told(&["config", "--get", key])?;
            // 跟着本地分支的，远程写作 `.`
            if !set.is_empty() && set != "." {
                return Ok(set);
            }
        }
        let all = done(&["remote"], self.ask(&["remote"])?)?;
        let all: Vec<&str> = all.lines().filter(|name| !name.is_empty()).collect();
        match all[..] {
            _ if all.contains(&"origin") => Ok("origin".into()),
            [one] => Ok(one.into()),
            [] => Err(RpcError::other("仓库没有远程，无法推送")
                .en("The repository has no remote to push to")),
            _ => Err(RpcError::other("仓库有多个远程，请设置 remote.pushDefault")
                .en("The repository has several remotes; set remote.pushDefault")),
        }
    }

    /// 远程的默认分支：本地没记着的问远程，问不到的看有没有 `main`、`master`；都没有是空的。
    fn home(&self, remote: &str) -> Reply<String> {
        let near = format!("refs/remotes/{remote}/");
        let head = self.told(&["symbolic-ref", "-q", &format!("{near}HEAD")])?;
        if let Some(name) = head.strip_prefix(&near) {
            return Ok(name.to_string());
        }
        match self.ask(&["ls-remote", "--symref", remote, "HEAD"]) {
            Ok(said) => {
                let mut lines = said.out.lines();
                let found = lines.find_map(|line| {
                    let line = line.strip_prefix("ref: refs/heads/")?;
                    let (name, what) = line.split_once(char::is_whitespace)?;
                    (what.trim() == "HEAD").then_some(name)
                });
                if let Some(name) = found {
                    return Ok(name.to_string());
                }
            }
            Err(err) if cancelled() => return Err(err),
            // 连不上、太慢：照本地有的认
            Err(_) => {}
        }
        for name in ["main", "master"] {
            let at = format!("{near}{name}");
            if self.ask(&["show-ref", "--verify", "--quiet", &at])?.ok() {
                return Ok(name.into());
            }
        }
        Ok(String::new())
    }

    /// 有没有这次运行带来的提交：比工作树开出来的那个提交多的，没有工作树的比目标分支多的。
    fn ahead(&self, remote: &str, target: &str) -> Reply<bool> {
        let (since, others) = match (self.ask.run.base.as_str(), target) {
            ("", "") => ("HEAD".to_string(), format!("--remotes={remote}")),
            ("", target) => (
                format!("refs/remotes/{remote}/{target}..HEAD"),
                String::new(),
            ),
            (base, _) => (format!("{base}..HEAD"), String::new()),
        };
        let mut args = vec!["rev-list", "--count", &since];
        if !others.is_empty() {
            args.extend(["--not", &others]);
        }
        let said = self.ask(&args)?;
        Ok(!said.ok() || said.out.trim() != "0")
    }

    /// 经 `kuai` 做一件事。
    fn kuai(&self, args: &[&str]) -> Reply<Answer> {
        let how = program::How {
            input: self.ask.run.reply.clone().into_bytes(),
            env: &[("KUAI_LANG", &self.ask.by.lang)],
            limit: KUAI,
            ..program::How::default()
        };
        let ran = program::run(&self.of.kuai.to_string_lossy(), args, how)?;
        let said = String::from_utf8_lossy(&ran.stderr);
        let said = last(&said);
        Ok(Answer {
            ok: ran.code == 0,
            body: serde_json::from_slice(&ran.stdout).unwrap_or_default(),
            said: said.strip_prefix("kuai: ").unwrap_or(said).to_string(),
        })
    }

    /// 创建合并请求。平台没指定、只能打开网页的不算失败。
    fn request(&self, Pushed { branch, remote }: Pushed) -> Reply<StepDone> {
        let StepAsk {
            run, values, by, ..
        } = self.ask;
        let say = |zh: String, en: String| if by.lang == "en" { en } else { zh };
        let title = titled(&text(values, "title"), &run.task.name, &today());
        let title = format!("--title={title}");
        let target = text(values, "target");
        let mut args = vec!["--json", "forge", "create", "--repo", &run.cwd];
        args.extend([
            "--remote", remote, "--source", branch, &title, "--body", "-",
        ]);
        if !target.is_empty() {
            args.extend(["--target", &target]);
        }
        if values.get("draft").is_some_and(|draft| draft == true) {
            args.push("--draft");
        }
        let Answer { ok, body, said } = self.kuai(&args)?;
        let made = &body["request"];
        let (id, url) = (word(&made["id"]), word(&made["url"]));
        let done = |message, url| StepDone {
            message,
            url,
            clean: true,
            ..StepDone::default()
        };
        if made.is_object() {
            let name = match word(&body["place"]["request"]) {
                name if !name.is_empty() => name,
                _ => say("合并请求".into(), "pull request".into()),
            };
            if ok {
                self.output(&format!("{id}  {url}\n"));
                let message = say(format!("已创建{name} {id}"), format!("Created {name} {id}"));
                return Ok(done(message, url));
            }
            // 已经有了：上次做到一半，或者 AI 自己创建的
            let message = say(
                format!("已推送到{name} {id}"),
                format!("Pushed to {name} {id}"),
            );
            return Ok(done(message, url));
        }
        let why = body["trouble"]["why"].as_str().unwrap_or_default();
        if ["nowhere", "unset", "plain"].contains(&why) {
            self.output(&format!("{said}\n"));
            let message = say(
                format!("已推送 {branch}，未创建合并请求：{said}"),
                format!("Pushed {branch}, no pull request created: {said}"),
            );
            return Ok(done(message, String::new()));
        }
        Err(
            RpcError::other(format!("已推送 {branch}，创建合并请求失败：{said}")).en(format!(
                "Pushed {branch}, but creating the pull request failed: {said}"
            )),
        )
    }
}

/// 成了的回它写的，不成的报错：挑要紧的一行。
fn done(args: &[&str], said: Said) -> Reply<String> {
    if said.ok() {
        return Ok(said.out.trim().to_string());
    }
    let why = [last(&said.err), last(&said.out)];
    Err(match why.into_iter().find(|why| !why.is_empty()) {
        Some(why) => RpcError::other(why),
        None => RpcError::other(format!("git {}：{}", args[0], said.code)),
    })
}

impl Agent for Publish {
    fn initialize(&self, init: Initialize, host: Host) -> Initialized {
        let _ = self.template.set(text(&init.settings, "message"));
        let _ = self.host.set(host);
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn step_run(&self, ask: StepAsk) -> Reply<StepDone> {
        let run = &ask.run;
        let step = Step {
            of: self,
            ask: &ask,
            dir: Path::new(&run.cwd),
        };
        if step.told(&["rev-parse", "--is-inside-work-tree"])? != "true" {
            return Err(RpcError::other(format!("不是 git 仓库：{}", run.cwd))
                .en(format!("Not a git repository: {}", run.cwd)));
        }
        // 不用 `--short`：有同名标签的会写成 `heads/<名字>`
        let head = step.told(&["symbolic-ref", "-q", "HEAD"])?;
        let Some(branch) = head.strip_prefix("refs/heads/") else {
            return Err(RpcError::other("当前未检出分支，无法推送")
                .en("No branch is checked out, nothing to push"));
        };
        let remote = step.remote(branch)?;
        let home = step.home(&remote)?;
        let target = match text(&ask.values, "target") {
            target if target.is_empty() => home.clone(),
            target => target,
        };
        // 不在新建的工作树里，说不准现在是不是就在主分支上：不替用户提交、推送
        if target.is_empty() && run.base.is_empty() {
            return Err(RpcError::other(format!(
                "无法确定 {remote} 的默认分支，请填写「目标分支」"
            ))
            .en(format!(
                "Cannot tell the default branch of {remote}; fill in \"Target branch\""
            )));
        }
        // 直接推到主分支上就没有合并请求了，也不该替用户这么做
        if [target.as_str(), &home].contains(&branch) {
            return Err(RpcError::other(format!(
                "不能直接提交到 {branch}，请在「运行前」添加「新建工作树」"
            ))
            .en(format!(
                "Cannot commit directly to {branch}; add \"New worktree\" to the steps before the run"
            )));
        }

        let status = ["status", "--porcelain"];
        if !done(&status, step.ask(&status)?)?.is_empty() {
            step.show(&["add", "--all"], None, ASK)?;
            let template = self.template.get().map_or("", String::as_str);
            let message = fill(template, &run.task.name, &run.reply, &today());
            step.show(&["commit", "--file", "-"], Some(&message), LONG)?;
        } else if !step.ahead(&remote, &target)? {
            let message = match ask.by.lang.as_str() {
                "en" => "No changes",
                _ => "没有改动",
            };
            return Ok(StepDone {
                skip: true,
                message: message.into(),
                ..StepDone::default()
            });
        }
        let to = format!("HEAD:refs/heads/{branch}");
        step.show(&["push", "--set-upstream", &remote, &to], None, LONG)?;
        step.request(Pushed {
            branch,
            remote: &remote,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::Repo;
    use serde_json::json;

    struct Work {
        repo: Repo,
        publish: Publish,
    }

    impl Work {
        fn new() -> Work {
            // 创建合并请求的由集成测试看：这里的 `kuai` 找不到
            let publish = Publish::with("/none/kuai".into());
            publish.template.set("{task}".into()).unwrap();
            Work {
                repo: Repo::new(),
                publish,
            }
        }

        fn run(&self, target: &str, base: &str) -> Reply<StepDone> {
            let run = StepAt {
                task: TaskName {
                    id: "t1".into(),
                    name: "更新依赖".into(),
                },
                cwd: self.repo.dir.to_string_lossy().into_owned(),
                base: base.into(),
                ..StepAt::default()
            };
            self.publish.step_run(StepAsk {
                values: [
                    ("target".into(), json!(target)),
                    ("draft".into(), json!(false)),
                ]
                .into(),
                run,
                ..StepAsk::default()
            })
        }

        fn fails(&self, target: &str) -> String {
            self.run(target, "").unwrap_err().message
        }
    }

    #[test]
    fn 做不了的_不是仓库_没有远程_就在目标分支上_没有改动的跳过() {
        let work = Work::new();
        let git = |args: &[&str]| work.repo.git(args);
        assert!(work.fails("").starts_with("不是 git 仓库"));
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        assert!(work.fails("").contains("没有远程"));
        let none = work.repo.dir.join("none.git");
        for name in ["one", "two"] {
            git(&["remote", "add", name, &none.to_string_lossy()]);
        }
        assert!(work.fails("").contains("有多个远程"));
        git(&["remote", "remove", "two"]);
        git(&["remote", "rename", "one", "origin"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(work.fails("").contains("不能直接提交到 main"));
        git(&["checkout", "-q", "-b", "topic"]);
        assert!(work.fails("topic").contains("不能直接提交到 topic"));
        let nothing = StepDone {
            skip: true,
            message: "没有改动".into(),
            ..StepDone::default()
        };
        assert_eq!(work.run("", "").unwrap(), nothing);
        let head = git(&["rev-parse", "HEAD"]);
        assert_eq!(work.run("", &head).unwrap(), nothing);
        git(&["commit", "-q", "--allow-empty", "-m", "two"]);
        let err = work.fails("");
        assert!(
            err.contains("none.git") || err.contains("repository"),
            "{err}"
        );
        git(&["checkout", "-q", "--detach"]);
        assert!(work.fails("").contains("未检出分支"));
    }

    #[test]
    fn 主分支叫别的_问远程_问不到又没填的不动用户的改动() {
        let work = Work::new();
        let git = |args: &[&str]| work.repo.git(args);
        git(&["init", "-q", "-b", "trunk"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let (none, far) = (
            work.repo.dir.join("none.git"),
            work.repo.dir.join("far.git"),
        );
        let far = far.to_string_lossy();
        git(&["remote", "add", "origin", &none.to_string_lossy()]);
        std::fs::write(work.repo.dir.join("mine.txt"), "1").unwrap();
        assert!(work.fails("").starts_with("无法确定 origin 的默认分支"));
        git(&["init", "-q", "--bare", "-b", "trunk", &far]);
        git(&["remote", "set-url", "origin", &far]);
        git(&["push", "-q", "origin", "trunk"]);
        assert!(work.fails("").starts_with("不能直接提交到 trunk"));
        assert!(work.fails("release").starts_with("不能直接提交到 trunk"));
        assert_eq!(git(&["status", "--porcelain", "mine.txt"]), "?? mine.txt");
    }

    #[test]
    fn 有同名标签的分支_推送到的还是这个分支() {
        let work = Work::new();
        let git = |args: &[&str]| work.repo.git(args);
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let far = work.repo.dir.join("far.git");
        let far = far.to_string_lossy();
        git(&["init", "-q", "--bare", "-b", "main", &far]);
        git(&["remote", "add", "origin", &far]);
        git(&["push", "-q", "origin", "main"]);
        git(&["checkout", "-q", "-b", "topic"]);
        git(&["tag", "topic", "main"]);
        std::fs::write(work.repo.dir.join("a.txt"), "1").unwrap();
        let hook = work.repo.dir.join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        // 钩子里的通配符照平常的认
        let script = "#!/bin/sh\ngit diff --cached --name-only -- '*.txt' > hooked\n";
        std::fs::write(&hook, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (key, value) in [
            ("user.name", "dev"),
            ("user.email", "dev@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            git(&["config", key, value]);
        }
        assert_eq!(work.fails(""), "未找到命令 kuai");
        let made = git(&["-C", &far, "log", "-1", "--format=%s", "refs/heads/topic"]);
        assert_eq!(made, "更新依赖");
        let hooked = std::fs::read_to_string(work.repo.dir.join("hooked")).unwrap();
        assert!(hooked.contains("a.txt"), "{hooked}");
    }
}
