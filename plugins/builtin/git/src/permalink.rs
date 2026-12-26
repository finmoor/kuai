//! 命令 `permalink`：文件、仓库、分支的菜单里「复制网页链接」（提交的菜单里 Kuai 自己有「复制提交链接」）。文件的
//! 链接带着当前提交：以后文件改了、删了，打开的还是现在这一版。

use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fr_core::plugins::{Outcome, Target};
use fr_plugin::program;
use fr_plugin::proto::*;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Host, Reply, cancelled};
use serde_json::Value;

use crate::git::{self, How};
use crate::pages::{Flavor, aliased, branch_page, flavor, forge, known, line_mark, page, web};
use crate::text;

pub struct Permalink {
    /// `kuai` 命令在哪
    kuai: OsString,
    /// 设置里选的托管平台
    chosen: OnceLock<String>,
}

impl Permalink {
    pub fn new() -> Arc<Permalink> {
        Arc::new(Permalink::with(crate::kuai()))
    }

    fn with(kuai: OsString) -> Permalink {
        Permalink {
            kuai,
            chosen: OnceLock::new(),
        }
    }

    /// 「管理此主机 › 托管平台」里给 `host` 指定的是哪种。没指定、问不到的是 None。
    fn listed(&self, host: &str) -> Reply<Option<Flavor>> {
        let how = program::How {
            limit: Duration::from_secs(10),
            ..program::How::default()
        };
        let kuai = self.kuai.to_string_lossy();
        let args = ["api", fr_core::forge::method::LIST, "{}"];
        let ran = match program::run(&kuai, &args, how) {
            Ok(ran) if ran.code == 0 => ran,
            _ if cancelled() => return Err(RpcError::cancelled()),
            _ => return Ok(None),
        };
        let all: Value = serde_json::from_slice(&ran.stdout).unwrap_or_default();
        let mut sites = all["sites"].as_array().into_iter().flatten();
        let own = sites.find(|site| {
            (site["host"].as_str()).is_some_and(|name| name.eq_ignore_ascii_case(host))
        });
        Ok(own.and_then(|site| forge(site["forge"].as_str()?)))
    }

    /// 远程 `remote` 的网页和平台。没有的、认不出平台的报错。
    fn site(&self, at: At<'_>, remote: &str) -> Reply<(String, Flavor)> {
        if remote.is_empty() {
            return Err(RpcError::other("仓库没有远程").en("The repository has no remote"));
        }
        let url = at.ask(&["remote", "get-url", remote])?.unwrap_or_default();
        // 一台电脑几个账号的，远程写的是 ssh 配置里起的名字
        let real = match aliased(&url) {
            Some(alias) => resolve(&alias)?,
            None => None,
        };
        let site = web(&url, real.as_deref()).ok_or_else(|| {
            RpcError::other(format!("远程 {remote} 没有网页"))
                .en(format!("The remote {remote} has no web page"))
        })?;
        let host = &site.host;
        let chosen = self.chosen.get().map_or("", String::as_str);
        let own = match known(host) {
            Some(flavor) => Some(flavor),
            None => self.listed(host)?.or_else(|| flavor(host, chosen)),
        };
        let flavor = own.ok_or_else(|| {
            let zh = format!("无法识别 {host} 的托管平台，请在「管理此主机 › 托管平台」中指定");
            RpcError::other(zh).en(format!(
                "Cannot tell which platform {host} runs. Choose it in Manage host › Hosting platforms"
            ))
        })?;
        Ok((site.base, flavor))
    }
}

/// 在哪个目录里问 git。
#[derive(Clone, Copy)]
struct At<'a>(&'a Path);

impl At<'_> {
    /// 运行 git，回它写的（去掉末尾的换行）；退出码不是 0 的是 None。
    fn ask(self, args: &[&str]) -> Reply<Option<String>> {
        let said = git::run(self.0, args, How::default())?;
        let out = said.out.trim_end_matches(['\r', '\n', '\0']);
        Ok(said.ok().then(|| out.to_string()))
    }

    /// 不在仓库里、git 不肯打开（仓库是别的用户建的）的报错。
    fn check(self) -> Reply<()> {
        let how = How {
            env: &[("LC_ALL", "C")],
            ..How::default()
        };
        let said = git::run(self.0, &["rev-parse", "--git-dir"], how)?;
        if said.ok() {
            return Ok(());
        }
        if said.err.to_lowercase().contains("not a git repository") {
            return Err(crate::outside());
        }
        let mut lines = said.err.lines();
        let why = lines.find_map(|line| line.strip_prefix("fatal: "));
        Err(crate::unopened(why.unwrap_or(said.err.trim())))
    }

    /// 用哪个远程：当前分支的上游在哪个远程，没有就 `origin`，再没有就头一个。
    fn remote(self) -> Reply<String> {
        if let Some(branch) = self.ask(&["symbolic-ref", "-q", "HEAD"])? {
            let format = "--format=%(upstream:remotename)";
            let upstream = self.ask(&["for-each-ref", format, &branch])?;
            if let Some(upstream) = upstream.filter(|name| !name.is_empty() && name != ".") {
                return Ok(upstream);
            }
        }
        let all = self.ask(&["remote"])?.unwrap_or_default();
        let all: Vec<&str> = all.lines().filter(|name| !name.is_empty()).collect();
        Ok(match all.contains(&"origin") {
            true => "origin".into(),
            false => all.first().copied().unwrap_or_default().into(),
        })
    }

    /// 分支：在哪个远程上叫什么、推送过没有。没推送过的照同名的写。
    fn branch(self, target: &Target) -> Reply<(String, String, bool)> {
        let branch = &target.branch;
        if !target.remote.is_empty() {
            return Ok((target.remote.clone(), branch.clone(), true));
        }
        let there = |name: &str| -> Reply<bool> {
            Ok(self.ask(&["rev-parse", "-q", "--verify", name])?.is_some())
        };
        let format = "--format=%(upstream:remotename) %(upstream:remoteref) %(upstream)";
        let local = format!("refs/heads/{branch}");
        let upstream = self.ask(&["for-each-ref", format, &local])?;
        let upstream = upstream.unwrap_or_default();
        let words: Vec<&str> = upstream.lines().next().unwrap_or("").split(' ').collect();
        match words[..] {
            // 跟着本地分支的，远程写作 `.`
            [on, name, tracking] if !["", "."].contains(&on) && !name.is_empty() => {
                let name = name.strip_prefix("refs/heads/").unwrap_or(name);
                Ok((on.into(), name.into(), there(tracking)?))
            }
            _ => {
                let remote = self.remote()?;
                let pushed = there(&format!("refs/remotes/{remote}/{branch}"))?;
                Ok((remote, branch.clone(), pushed))
            }
        }
    }
}

/// `~/.ssh/config` 里这个名字真正连到哪台：只读配置，不联网。没有 ssh 的、问不到的是 None。
fn resolve(host: &str) -> Reply<Option<String>> {
    let how = program::How {
        limit: Duration::from_secs(5),
        ..program::How::default()
    };
    let ran = match program::run("ssh", &["-G", "--", host], how) {
        Ok(ran) if ran.code == 0 => ran,
        _ if cancelled() => return Err(RpcError::cancelled()),
        _ => return Ok(None),
    };
    let out = String::from_utf8_lossy(&ran.stdout);
    let real = out.lines().find_map(|line| line.strip_prefix("hostname "));
    Ok(real.map(str::to_string))
}

/// 没推送的说一句：链接照给，推送以后就能打开。
fn copied(link: String, pushed: bool, by: &By, what: &str, en: &str) -> Outcome {
    let message = match by.lang.as_str() {
        _ if pushed => String::new(),
        "en" => format!("{en} is not pushed yet. The link works after you push it"),
        _ => format!("{what}尚未推送，推送后才能打开此链接"),
    };
    Outcome {
        copy: link,
        message,
        ..Outcome::default()
    }
}

impl Agent for Permalink {
    fn initialize(&self, init: Initialize, _: Host) -> Initialized {
        let _ = self.chosen.set(text(&init.settings, "flavor"));
        Initialized {
            protocol: fr_plugin::PROTOCOL,
            lanes: Lanes::default(),
            methods: None,
        }
    }

    fn command_run(&self, CommandRun { target, by, .. }: CommandRun) -> Reply<Outcome> {
        let path = Path::new(&target.path);
        let file = (target.kind == "file").then(|| path.file_name().unwrap_or_default());
        let at = At(match file {
            Some(_) => path.parent().unwrap_or(path),
            None => path,
        });
        at.check()?;

        if target.kind == "branch" {
            let (remote, name, pushed) = at.branch(&target)?;
            let (base, flavor) = self.site(at, &remote)?;
            let link = branch_page(&base, flavor, &name);
            return Ok(copied(link, pushed, &by, "此分支", "This branch"));
        }

        let commit = (at.ask(&["rev-parse", "-q", "--verify", "HEAD^{commit}"])?)
            .filter(|commit| !commit.is_empty())
            .ok_or_else(|| RpcError::other("仓库中没有提交").en("The repository has no commits"))?;
        let (mut dir, mut inside) = (true, String::new());
        if let Some(name) = file {
            let name = name.to_string_lossy();
            let found = at.ask(&["ls-tree", "-z", "--full-name", "HEAD", "--", &name])?;
            // `100644 blob <编号>\t<从仓库根目录起的路径>`
            let found = found.unwrap_or_default();
            let (about, whole) = found.split_once('\t').ok_or_else(|| {
                RpcError::other("当前提交中没有此文件").en("This file is not in the current commit")
            })?;
            dir = about.split(' ').nth(1) == Some("tree");
            inside = whole.to_string();
        }
        let remote = at.remote()?;
        let (base, flavor) = self.site(at, &remote)?;
        let (contains, on) = (
            format!("--contains={commit}"),
            format!("refs/remotes/{remote}"),
        );
        let pushed = at.ask(&["for-each-ref", "--count=1", &contains, &on])?;
        let pushed = pushed.is_some_and(|found| !found.is_empty());
        let mut link = page(&base, flavor, &commit, dir, &inside);
        if !dir {
            link += &line_mark(flavor, &inside, target.line);
        }
        Ok(copied(link, pushed, &by, "当前提交", "The current commit"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::{Bin, Repo};

    /// 自己搭的平台：先看「托管平台」里指定的，再看插件设置里选的。
    #[test]
    fn 自己搭的照托管平台里指定的() {
        let repo = Repo::new();
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["commit", "-q", "--allow-empty", "-m", "x"]);
        repo.git(&[
            "remote",
            "add",
            "origin",
            "https://git.example.com/acme/app",
        ]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        let copy = |sites: &str, chosen: &str| {
            let said = format!(r#"{{"kinds":[],"sites":[{sites}]}}"#);
            let bin = Bin::new("kuai", &format!("@echo {said}"), &format!("echo '{said}'"));
            let name = if cfg!(windows) { "kuai.cmd" } else { "kuai" };
            let plugin = Permalink::with(bin.0.join(name).into());
            plugin.chosen.set(chosen.into()).unwrap();
            let ask = CommandRun {
                target: Target {
                    kind: "repo".into(),
                    path: repo.dir.to_string_lossy().into(),
                    ..Target::default()
                },
                ..CommandRun::default()
            };
            plugin.command_run(ask).map(|done| done.copy)
        };
        let site = |forge: &str| {
            format!(
                r#"{{"host":"other.example.com","forge":"github/github"}},{{"host":"Git.example.com","forge":"{forge}"}}"#
            )
        };
        let base = "https://git.example.com/acme/app";
        let gitlab = format!("{base}/-/tree/{head}");
        assert_eq!(copy(&site("gitlab/gitlab"), "auto").unwrap(), gitlab);
        // 两边都写了的，照「托管平台」
        assert_eq!(copy(&site("gitlab/gitlab"), "gitea").unwrap(), gitlab);
        // 那边没指定、不认识的，照插件设置
        for forge in ["", "acme/own"] {
            let gitea = format!("{base}/src/commit/{head}");
            assert_eq!(copy(&site(forge), "gitea").unwrap(), gitea);
            let err = copy(&site(forge), "auto").unwrap_err();
            assert!(err.message.contains("「管理此主机 › 托管平台」"), "{err:?}");
        }
    }

    #[test]
    fn 文件_仓库_分支的链接_没推送的说一句() {
        let repo = Repo::new();
        let git = |args: &[&str]| repo.git(args);
        let dir = repo.dir.to_string_lossy().into_owned();
        let run = |target: Target| {
            let ask = CommandRun {
                target,
                ..CommandRun::default()
            };
            Permalink::with(repo.dir.join("没有这个程序").into()).command_run(ask)
        };
        let whole = Target {
            kind: "repo".into(),
            path: dir.clone(),
            ..Target::default()
        };
        let fails = |target: &Target| run(target.clone()).unwrap_err().message;
        assert_eq!(fails(&whole), "不在 Git 仓库中");
        git(&["init", "-q", "-b", "main"]);
        assert_eq!(fails(&whole), "仓库中没有提交");
        std::fs::create_dir(repo.dir.join("文 档")).unwrap();
        std::fs::write(repo.dir.join("文 档/README.md"), "x").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "x"]);
        assert_eq!(fails(&whole), "仓库没有远程");
        git(&["remote", "add", "origin", "../far"]);
        assert_eq!(fails(&whole), "远程 origin 没有网页");
        git(&[
            "remote",
            "set-url",
            "origin",
            "https://git.example.com/acme/app",
        ]);
        assert!(fails(&whole).starts_with("无法识别 git.example.com 的托管平台"));
        git(&[
            "remote",
            "set-url",
            "origin",
            "https://github.com/acme/app.git",
        ]);

        let head = git(&["rev-parse", "HEAD"]);
        let file = Target {
            kind: "file".into(),
            path: repo
                .dir
                .join("文 档")
                .join("README.md")
                .to_string_lossy()
                .into(),
            line: 3,
            ..Target::default()
        };
        let link = format!(
            "https://github.com/acme/app/blob/{head}/%E6%96%87%20%E6%A1%A3/README.md?plain=1#L3"
        );
        let got = run(file.clone()).unwrap();
        assert_eq!(
            (got.copy, got.message.as_str()),
            (link.clone(), "当前提交尚未推送，推送后才能打开此链接")
        );
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let got = run(file).unwrap();
        assert_eq!((got.copy, got.message.as_str()), (link, ""));
        let folder = Target {
            kind: "file".into(),
            path: repo.dir.join("文 档").to_string_lossy().into(),
            ..Target::default()
        };
        let link = format!("https://github.com/acme/app/tree/{head}/%E6%96%87%20%E6%A1%A3");
        assert_eq!(run(folder).unwrap().copy, link);
        let gone = Target {
            kind: "file".into(),
            path: repo.dir.join("new.txt").to_string_lossy().into(),
            ..Target::default()
        };
        assert_eq!(fails(&gone), "当前提交中没有此文件");

        // 分支照上游的名字写；没推送过的照同名的
        let branch = |name: &str, remote: &str| {
            let target = Target {
                kind: "branch".into(),
                branch: name.into(),
                remote: remote.into(),
                ..whole.clone()
            };
            let got = run(target).unwrap();
            (got.copy, got.message.is_empty())
        };
        git(&["branch", "mine"]);
        let at = |name: &str| format!("https://github.com/acme/app/tree/{name}");
        assert_eq!(branch("mine", ""), (at("mine"), false));
        git(&["update-ref", "refs/remotes/origin/feat/a", "HEAD"]);
        git(&["branch", "-q", "--set-upstream-to=origin/feat/a", "mine"]);
        assert_eq!(branch("mine", ""), (at("feat/a"), true));
        git(&["branch", "-q", "--set-upstream-to=main", "mine"]);
        assert_eq!(branch("mine", ""), (at("mine"), false));
        assert_eq!(branch("main", "origin"), (at("main"), true));
    }
}
