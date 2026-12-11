//! `kuai worktree`：新建会话开的工作树（`kuai session new --worktree`）。仓库的设置存在主机上
//! （`fr_core::store::WorktreeSetup`），和桌面端「管理此主机 → 仓库」里的是同一份。

use anyhow::Result;
use fr_core::i18n::{tr, trc};
use fr_core::protocol::{CAP_WORKTREE, method as m};
use fr_core::store::{AfterEnd, Op, WorktreeSetup};
use fr_core::tf;
use fr_core::worktree::Row;
use serde_json::json;

use super::args::{AfterArg, WorktreeCmd};
use super::client::Client;
use super::data::{is_dir, repo_path};
use super::out::{self, Ctx, Table};
use super::path::absolute;

pub fn run(ctx: &Ctx, cmd: WorktreeCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(CAP_WORKTREE)?;
    let windows = client.windows();
    let store = client.store()?;
    let repo_of = |client: &mut Client, query: &str| {
        repo_path(&store, query, windows, |full| is_dir(client, full))
    };
    match cmd {
        WorktreeCmd::Show { repo } => {
            let path = repo_of(&mut client, &repo)?;
            show(ctx, &path, &store.worktree_of(&path, windows))
        }
        WorktreeCmd::Set {
            repo,
            dir,
            prep,
            copy,
            after,
        } => {
            let path = repo_of(&mut client, &repo)?;
            let mut setup = store.worktree_of(&path, windows);
            if let Some(dir) = dir {
                setup.dir = dir;
            }
            if let Some(prep) = prep {
                setup.prep = prep;
            }
            if let Some(copy) = copy {
                setup.copy = copy;
            }
            if let Some(after) = after {
                setup.after = match after {
                    AfterArg::Keep => AfterEnd::Keep,
                    AfterArg::Ask => AfterEnd::Ask,
                    AfterArg::Clean => AfterEnd::Clean,
                };
            }
            let store = client.apply(vec![Op::SetWorktree {
                path: path.clone(),
                setup,
            }])?;
            show(ctx, &path, &store.worktree_of(&path, windows))
        }
        WorktreeCmd::List { repo } => {
            let path = repo_of(&mut client, &repo)?;
            let listed = client.call(m::WORKTREE_LIST, json!({ "repo": path }))?;
            let rows: Vec<Row> = serde_json::from_value(listed["items"].clone())?;
            if ctx.json {
                return out::json(&json!({ "items": rows }));
            }
            // 工作树没有编号：-q 只输出目录
            if ctx.quiet {
                return out::ids(rows.iter().map(|row| row.path.as_str()));
            }
            let mut table = Table::new(&[tr("分支"), tr("目录"), tr("状态")]);
            for row in rows {
                let state = match (row.main, row.gone, row.changed) {
                    (true, ..) => tr("主工作树").to_string(),
                    (_, true, _) => tr("目录已不存在").to_string(),
                    (_, _, 0) => String::new(),
                    (_, _, n) => tf!("{n} 个文件未提交", n),
                };
                table.row(vec![row.branch, row.path, state]);
            }
            table.print()
        }
        WorktreeCmd::Remove { path } => {
            let full = absolute(&path);
            out::confirm(
                ctx,
                &[format!("  {full}")],
                &tf!("删除工作树 {path} 吗？分支保留。", path = full),
            )?;
            client.call(m::WORKTREE_REMOVE, json!({ "path": full }))?;
            if !ctx.quiet && !ctx.json {
                outln!("{}", tf!("已删除 {path}", path = full));
            }
            Ok(())
        }
    }
}

fn show(ctx: &Ctx, repo: &str, setup: &WorktreeSetup) -> Result<()> {
    if ctx.json {
        return out::json(&json!({ "repo": repo, "setup": setup }));
    }
    if ctx.quiet {
        return Ok(());
    }
    let dir = match setup.dir.is_empty() {
        true => format!("{}.worktrees", repo.trim_end_matches(['/', '\\'])),
        false => setup.dir.clone(),
    };
    let after = match setup.after {
        AfterEnd::Keep => trc("工作树", "保留"),
        AfterEnd::Ask => tr("询问"),
        AfterEnd::Clean => tr("无改动时删除"),
    };
    let none = trc("设置", "无");
    let mut table = Table::new(&[tr("设置"), tr("值")]);
    table.row(vec![tr("新工作树的位置").to_string(), dir]);
    table.row(vec![
        tr("准备命令").to_string(),
        match setup.prep.is_empty() {
            true => none.to_string(),
            false => setup.prep.clone(),
        },
    ]);
    table.row(vec![
        tr("拷贝的文件").to_string(),
        match setup.copy.is_empty() {
            true => none.to_string(),
            false => setup.copy.join(tr("、")),
        },
    ]);
    table.row(vec![tr("会话结束后").to_string(), after.to_string()]);
    table.print()
}
