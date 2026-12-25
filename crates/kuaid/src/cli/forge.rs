//! `kuai forge`：托管平台（见 `crate::native::forges`）：指定主机名是哪种平台、填令牌，查看和创建合并请求。
//! 任务、插件创建合并请求也经它。

use anyhow::Result;
use fr_core::forge::{
    Board, Checks, ChecksAsk, Commits, CreateAsk, Created, Kind, ListAsk, Requests, RequestsAsk,
    SetAsk, Site, State, Tested, Trouble, method as m,
};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, ErrorCode};
use fr_core::tf;
use serde_json::json;

use super::args::{ForgeCmd, ForgeRepo, RequestStateArg};
use super::client::Client;
use super::data::{is_dir, repo_path};
use super::notify::{filled, over};
use super::out::{self, Ctx, Table};

pub fn forge(ctx: &Ctx, cmd: ForgeCmd) -> Result<()> {
    let mut client = Client::connect(true)?;
    client.require(fr_core::protocol::CAP_FORGES)?;
    match cmd {
        ForgeCmd::List { check } => {
            let board: Board = client.call_as(m::LIST, json!(ListAsk { check }))?;
            sites(ctx, &board)
        }
        ForgeCmd::Types => {
            let board: Board = client.call_as(m::LIST, json!({}))?;
            types(ctx, &board)
        }
        ForgeCmd::Set {
            host,
            values,
            forge,
        } => {
            let board: Board = client.call_as(m::LIST, json!({}))?;
            let host = host.trim().to_ascii_lowercase();
            let site = board.site(&host);
            let kind = match (&forge, site) {
                (Some(key), _) => find(&board, key)?,
                (None, Some(site)) if !site.forge.is_empty() => find(&board, &site.forge)?,
                _ => return Err(out::usage(tr("请用 --forge 指定平台"))),
            };
            let kept = (site.filter(|site| site.forge == kind.key))
                .map(|site| site.values.clone())
                .unwrap_or_default();
            let ask = SetAsk {
                host: host.clone(),
                forge: kind.key.clone(),
                values: over(&kind.fields, &kept, &values)?,
            };
            let after: Board = client.call_as(m::SET, json!(ask))?;
            done(ctx, &after, tf!("已更新 {host}", host))
        }
        ForgeCmd::Delete { host } => {
            let board: Board = client.call_as(m::LIST, json!({}))?;
            let host = host.trim().to_ascii_lowercase();
            if !board.site(&host).is_some_and(|site| site.saved) {
                let missing = tf!("未设置 {host}", host = host.as_str());
                return Err(ApiError::new(ErrorCode::NotFound, missing).into());
            }
            let impact = tf!("将删除对 {host} 的设置和存着的令牌。", host);
            out::confirm(ctx, &[impact], tr("确认删除？"))?;
            let after: Board = client.call_as(m::DELETE, json!({ "host": host }))?;
            done(ctx, &after, tf!("已删除对 {host} 的设置", host))
        }
        ForgeCmd::Test { host } => {
            let ask = SetAsk {
                host,
                ..SetAsk::default()
            };
            let tested: Tested = client.call_as(m::TEST, json!(ask))?;
            match ctx.json {
                true => out::json(&tested),
                false => {
                    outln!("{}", tr("登录成功").to_string() + &after(&tested.message));
                    Ok(())
                }
            }
        }
        ForgeCmd::Requests {
            at,
            branch,
            state,
            limit,
            page,
            refresh,
        } => {
            let ask = RequestsAsk {
                repo: repo(&mut client, &at)?,
                remote: at.remote.unwrap_or_default(),
                branch: branch.unwrap_or_default(),
                state: match state {
                    RequestStateArg::Open => Some(State::Open),
                    RequestStateArg::Merged => Some(State::Merged),
                    RequestStateArg::Closed => Some(State::Closed),
                    RequestStateArg::All => None,
                },
                limit,
                page: page.unwrap_or_default(),
                refresh,
            };
            let got: Requests = client.call_as(m::REQUESTS, json!(ask))?;
            requests(ctx, &got)?;
            ended(got.trouble)
        }
        ForgeCmd::Checks {
            commits,
            at,
            refresh,
        } => {
            let ask = ChecksAsk {
                repo: repo(&mut client, &at)?,
                remote: at.remote.unwrap_or_default(),
                commits: match commits.is_empty() {
                    true => vec!["HEAD".into()],
                    false => out::targets(commits)?,
                },
                refresh,
            };
            let got: Commits = client.call_as(m::CHECKS, json!(ask))?;
            checks(ctx, &got)?;
            ended(got.trouble)
        }
        ForgeCmd::Create {
            at,
            title,
            body,
            source,
            target,
            draft,
        } => {
            let ask = CreateAsk {
                repo: repo(&mut client, &at)?,
                remote: at.remote.unwrap_or_default(),
                source: source.unwrap_or_default(),
                target: target.unwrap_or_default(),
                title: title.unwrap_or_default(),
                body: match body.as_deref() {
                    Some("-") => out::stdin_text()?,
                    _ => body.unwrap_or_default(),
                },
                draft,
            };
            let made = client.call_as::<Created>(m::CREATE, json!(ask));
            // 没建成是哪一种、已经有了的是哪一个：脚本照它分
            if let Err(err) = &made
                && ctx.json
                && let Some(ApiError { details, .. }) = err.downcast_ref()
                && !details.is_null()
            {
                let mut why = match details.get("why") {
                    Some(_) => json!({ "trouble": details }),
                    None => details.clone(),
                };
                out::times(&mut why, &[], &["trouble.retry"]);
                out::json(&why)?;
            }
            let made = made?;
            if ctx.json {
                let mut value = json!(made);
                out::times(&mut value, &[], &["request.updated"]);
                return out::json(&value);
            }
            if made.unpushed > 0 {
                errln!(
                    "{}",
                    tf!("本地有 {n} 个提交未推送，不在其中", n = made.unpushed)
                );
            }
            match ctx.quiet {
                true => outln!("{}", made.request.url),
                false => outln!("{}  {}", made.request.id, made.request.url),
            }
            Ok(())
        }
    }
}

/// 没读成的：读到过的已经列出来了，原因另写，退出码 1。
fn ended(trouble: Option<Trouble>) -> Result<()> {
    match trouble {
        Some(trouble) => Err(out::failed(trouble.message)),
        None => Ok(()),
    }
}

fn repo(client: &mut Client, at: &ForgeRepo) -> Result<String> {
    let store = client.store()?;
    let windows = client.windows();
    let query = at.repo.as_deref().unwrap_or(".");
    repo_path(&store, query, windows, |full| is_dir(client, full))
}

fn done(ctx: &Ctx, board: &Board, line: String) -> Result<()> {
    if ctx.json {
        return out::json(&board_json(board));
    }
    if !ctx.quiet {
        outln!("{line}");
    }
    Ok(())
}

/// 平台：`gitlab`、`插件名/gitlab`。只写编号、几个都叫它的，插件的在前。
fn find<'a>(board: &'a Board, text: &str) -> Result<&'a Kind> {
    let named = |kind: &&Kind| kind.key.rsplit_once('/').is_some_and(|(_, id)| id == text);
    (board.kinds.iter().find(named))
        .or_else(|| board.kind(text))
        .ok_or_else(|| out::not_found(tr("托管平台"), text))
}

/// 前面有话的接着写：空的不写。
fn after(text: &str) -> String {
    match text {
        "" => String::new(),
        text => format!("{}{text}", tr("：")),
    }
}

fn site_state(site: &Site) -> String {
    match &site.trouble {
        Some(trouble) => trouble.message.clone(),
        None if site.checked > 0 => tr("正常").to_string() + &after(&site.message),
        None => String::new(),
    }
}

/// 主机回答时的时刻（`now`）是界面对钟用的，不输出。
fn plain(got: &impl serde::Serialize) -> serde_json::Value {
    let mut all = json!(got);
    if let Some(all) = all.as_object_mut() {
        all.remove("now");
    }
    all
}

/// 时刻写成 RFC 3339。
fn board_json(board: &Board) -> serde_json::Value {
    let mut all = plain(board);
    let millis = ["sites[].checked", "sites[].trouble.retry"];
    out::times(&mut all, &[], &millis);
    all
}

fn sites(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(&board_json(board));
    }
    if ctx.quiet {
        return out::ids(board.sites.iter().map(|one| one.host.as_str()));
    }
    if board.sites.is_empty() {
        errln!("{}", tr("暂无托管平台"));
        return Ok(());
    }
    let headers = [tr("主机名"), tr("平台"), tr("仓库"), tr("状态"), tr("设置")];
    let mut table = Table::new(&headers).cap(3, 56).cap(4, 56);
    for site in &board.sites {
        let fields = (board.kind(&site.forge)).map(|kind| kind.fields.as_slice());
        table.row(vec![
            site.host.clone(),
            site.name.clone(),
            site.repos.len().to_string(),
            site_state(site),
            filled(fields.unwrap_or_default(), &site.values, &site.set),
        ]);
    }
    table.print()
}

fn types(ctx: &Ctx, board: &Board) -> Result<()> {
    if ctx.json {
        return out::json(&board.kinds);
    }
    if ctx.quiet {
        return out::ids(board.kinds.iter().map(|one| one.key.as_str()));
    }
    let mut table = Table::new(&[tr("编号"), tr("名称"), tr("支持"), tr("要填的")]);
    for kind in &board.kinds {
        let features: Vec<&str> = (kind.features.iter())
            .map(|feature| match feature.as_str() {
                "requests" => tr("查看合并请求"),
                "checks" => tr("查看检查"),
                "create" => tr("创建合并请求"),
                other => other,
            })
            .collect();
        let fields: Vec<String> = (kind.fields.iter())
            .map(|field| match field.required {
                true => field.id.clone(),
                false => format!("[{}]", field.id),
            })
            .collect();
        table.row(vec![
            kind.key.clone(),
            kind.name.clone(),
            match features.is_empty() {
                true => tr("仅打开网页").to_string(),
                false => features.join(tr("、")),
            },
            fields.join(" "),
        ]);
    }
    table.print()
}

fn requests(ctx: &Ctx, got: &Requests) -> Result<()> {
    if ctx.json {
        let mut all = plain(got);
        out::times(
            &mut all,
            &[],
            &["requests[].updated", "read", "trouble.retry"],
        );
        return out::json(&all);
    }
    if ctx.quiet {
        return out::ids(got.requests.iter().map(|one| one.id.as_str()));
    }
    if got.requests.is_empty() {
        if got.trouble.is_none() {
            errln!(
                "{}",
                tf!("暂无{request}", request = got.place.request.as_str())
            );
        }
        return Ok(());
    }
    let headers = [
        tr("编号"),
        tr("标题"),
        tr("状态"),
        tr("检查"),
        tr("评审"),
        tr("分支"),
        tr("作者"),
        tr("更新时间"),
    ];
    let mut table = Table::new(&headers).cap(1, 48).cap(5, 48);
    for one in &got.requests {
        table.row(vec![
            one.id.clone(),
            one.title.clone(),
            one.label().to_string(),
            one.checks.label().to_string(),
            one.review.label().to_string(),
            format!("{} → {}", one.source, one.target),
            one.author.clone(),
            out::local(one.updated / 1000),
        ]);
    }
    table.print()?;
    if !got.next.is_empty() {
        errln!(
            "{}",
            tf!("还有更多：--page {page}", page = got.next.as_str())
        );
    }
    Ok(())
}

fn checks(ctx: &Ctx, got: &Commits) -> Result<()> {
    if ctx.json {
        let mut all = plain(got);
        out::times(&mut all, &[], &["trouble.retry"]);
        return out::json(&all);
    }
    let mut table = Table::new(&[tr("提交"), tr("检查"), tr("结果"), tr("用时"), tr("网址")]);
    for (commit, Checks { items, .. }) in &got.checks {
        let short = commit.get(..8).unwrap_or(commit);
        for item in items {
            table.row(vec![
                short.to_string(),
                item.name.clone(),
                item.state.label().to_string(),
                match item.ms {
                    0 => String::new(),
                    ms => out::span(ms / 1000),
                },
                item.url.clone(),
            ]);
        }
    }
    if table.is_empty() {
        if got.trouble.is_none() {
            errln!("{}", tr("暂无检查"));
        }
        return Ok(());
    }
    table.print()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 平台只写编号的插件在前() {
        let kind = |key: &str| Kind {
            key: key.into(),
            plugin: key
                .split_once('/')
                .map_or(String::new(), |(plugin, _)| plugin.into()),
            ..Kind::default()
        };
        let board = Board {
            kinds: vec![kind("github"), kind("gitee"), kind("mine/github")],
            ..Board::default()
        };
        let key = |text: &str| find(&board, text).map(|kind| kind.key.clone()).ok();
        assert_eq!(key("github").as_deref(), Some("mine/github"));
        assert_eq!(key("mine/github").as_deref(), Some("mine/github"));
        assert_eq!(key("gitee").as_deref(), Some("gitee"));
        assert_eq!(key("none"), None);
    }
}
