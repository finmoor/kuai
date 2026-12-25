//! 链接 `issue-links`：工单号、`#12` 在清单里写了网址，由 Kuai 打开；提交号点了到这里：说是哪次提交，复制完整的
//! 编号。

use std::path::Path;
use std::sync::Arc;

use fr_core::plugins::Outcome;
use fr_plugin::proto::LinkOpen;
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Reply};

use crate::git::{self, How};

pub struct Issues;

impl Issues {
    pub fn new() -> Arc<Issues> {
        Arc::new(Issues)
    }
}

impl Agent for Issues {
    fn link_open(&self, LinkOpen { text, cwd, .. }: LinkOpen) -> Reply<Outcome> {
        if cwd.is_empty() {
            return Err(
                RpcError::other("不知道是哪个仓库").en("Cannot tell which repository this is")
            );
        }
        let commit = format!("{text}^{{commit}}");
        let args = [
            "log",
            "-1",
            "--no-show-signature",
            "--format=%H%n%s%n%an, %ad",
            "--date=short",
            &commit,
            "--",
        ];
        let how = How {
            env: &[("LC_ALL", "C")],
            ..How::default()
        };
        let said = git::run(Path::new(&cwd), &args, how)?;
        if !said.ok() {
            if said.err.to_lowercase().contains("not a git repository") {
                return Err(crate::outside());
            }
            // git 不肯打开：仓库是别的用户建的
            let mut lines = said.err.lines();
            let why = lines.find_map(|line| {
                (line.strip_prefix("fatal: "))
                    .filter(|why| why.starts_with("detected dubious ownership"))
            });
            return Err(why.map_or_else(
                || {
                    RpcError::other(format!("此仓库中没有提交 {text}"))
                        .en(format!("No commit {text} in this repository"))
                },
                crate::unopened,
            ));
        }
        let (commit, about) = said.out.trim().split_once('\n').unwrap_or_default();
        Ok(Outcome {
            message: about.into(),
            copy: commit.into(),
            ..Outcome::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stand::Repo;

    #[test]
    fn 提交号_说是哪次提交_复制完整的编号() {
        let repo = Repo::new();
        let git = |args: &[&str]| repo.git(args);
        let open = |text: &str, cwd: &str| {
            Issues.link_open(LinkOpen {
                text: text.into(),
                cwd: cwd.into(),
                ..LinkOpen::default()
            })
        };
        let dir = repo.dir.to_string_lossy().into_owned();
        let fails = |text: &str, cwd: &str| open(text, cwd).unwrap_err().message;
        assert_eq!(fails("abcdef0", ""), "不知道是哪个仓库");
        assert_eq!(fails("abcdef0", &dir), "不在 Git 仓库中");
        git(&["init", "-q"]);
        assert_eq!(fails("abcdef0", &dir), "此仓库中没有提交 abcdef0");
        let (date, about) = ("--date=2026-12-03T12:00:00", "修复登录");
        git(&[
            "commit",
            "-q",
            "--allow-empty",
            date,
            "-m",
            about,
            "-m",
            "细节",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        let got = open(&head[..8], &dir).unwrap();
        assert_eq!(
            (got.copy, got.message.as_str()),
            (head, "修复登录\ndev, 2026-12-03")
        );
        // 不是提交的（目录、文件的编号）不认
        let tree = git(&["rev-parse", "HEAD^{tree}"]);
        assert!(fails(&tree, &dir).starts_with("此仓库中没有提交"));
    }
}
