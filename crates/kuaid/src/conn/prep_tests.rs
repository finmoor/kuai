//! 写之前看的读（`repo/prep.rs`）和导出补丁、按磁盘比、影响预览的几个开关：经连接发请求。

use std::path::{Path, PathBuf};

use fr_core::protocol::{ApiError, ErrorCode};
use serde_json::{Value, json};

use super::Shared;
use super::tests::{Client, connect};
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = fr_core::git::run(dir, args).unwrap();
    String::from_utf8_lossy(&out).trim().to_string()
}

/// 发一个请求等回音：（结果，载荷）或错误。
fn call(
    client: &mut Client,
    method: &str,
    params: Value,
    payload: &[u8],
) -> Result<(Value, Vec<u8>), ApiError> {
    let id = client.send(method, params, payload);
    let (response, bytes) = client.next();
    assert_eq!(response.id, id);
    match response.error {
        Some(err) => Err(err),
        None => Ok((response.result.unwrap(), bytes)),
    }
}

/// 建一个仓库（`main`，作者设好），连上 kuaid：（仓库，路径的写法，客户端）。
fn setup(dir: &TempDir) -> (PathBuf, String, Client) {
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@e"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let client = connect(&shared);
    let path = repo.to_string_lossy().to_string();
    (repo, path, client)
}

/// 写几个文件、全部提交，回提交号。
fn commit(repo: &Path, files: &[(&str, &str)], subject: &str) -> String {
    for (name, text) in files {
        std::fs::write(repo.join(name), text).unwrap();
    }
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", subject]);
    git(repo, &["rev-parse", "HEAD"])
}

fn ids(value: &Value) -> Vec<String> {
    let list = value.as_array().unwrap();
    list.iter()
        .map(|item| item.as_str().unwrap_or("-").to_string())
        .collect()
}

#[test]
fn 读_整理清单_合并预判_写法_建仓库() {
    let dir = TempDir::new();
    let (repo, path, mut client) = setup(&dir);
    let c0 = commit(&repo, &[("a.txt", "a\n"), ("b.txt", "b\n")], "c0");
    git(&repo, &["branch", "up"]);
    let c1 = commit(&repo, &[("a.txt", "a1\n")], "c1");
    let c2 = commit(&repo, &[("b.txt", "b2\n"), ("c.txt", "c\n")], "c2");

    // 和上游的共同起点：本地上游也行。新的在前，每个改了几个文件，都没推送过
    git(&repo, &["branch", "--set-upstream-to=up"]);
    let (plan, _) = call(
        &mut client,
        "repo.rebase.plan",
        json!({ "repo": path }),
        &[],
    )
    .unwrap();
    assert_eq!(plan["base"], c0.as_str());
    assert_eq!(plan["base_subject"], "c0");
    let listed: Vec<&str> = (plan["commits"].as_array().unwrap().iter())
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, [c2.as_str(), c1.as_str()]);
    assert_eq!(plan["counts"][&c1], 1);
    assert_eq!(plan["counts"][&c2], 2);
    assert_eq!(plan["unpushed"].as_array().unwrap().len(), 2);
    // 给了起点：写法照 git 的理解
    let one = json!({ "repo": path, "base": format!("{c2}^") });
    let (plan, _) = call(&mut client, "repo.rebase.plan", one, &[]).unwrap();
    assert_eq!(plan["base"], c1.as_str());
    assert_eq!(plan["commits"].as_array().unwrap().len(), 1);
    // 不在当前分支上、没有上游：说怎么办
    git(&repo, &["checkout", "-q", "-b", "side", &c0]);
    let s1 = commit(&repo, &[("d.txt", "d\n")], "s1");
    git(&repo, &["checkout", "-q", "main"]);
    let off = json!({ "repo": path, "base": s1 });
    let err = call(&mut client, "repo.rebase.plan", off, &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert_eq!(err.message, "此提交不在当前分支上。");
    git(&repo, &["branch", "--unset-upstream"]);
    let err = call(
        &mut client,
        "repo.rebase.plan",
        json!({ "repo": path }),
        &[],
    )
    .unwrap_err();
    assert!(
        err.message.starts_with("无法确定与上游的共同起点"),
        "{}",
        err.message
    );

    // 合并预判：改的是不同的文件不冲突；同一行冲突说出文件；认不出的不下结论。工作区不动
    let preview = |client: &mut Client, rev: &str| {
        let ask = json!({ "repo": path, "rev": rev });
        call(client, "repo.merge.preview", ask, &[]).unwrap().0["conflicts"].clone()
    };
    assert_eq!(preview(&mut client, "side"), json!([]));
    git(&repo, &["checkout", "-q", "-b", "clash", &c0]);
    commit(&repo, &[("a.txt", "clash\n")], "clash");
    git(&repo, &["checkout", "-q", "main"]);
    assert_eq!(preview(&mut client, "clash"), json!(["a.txt"]));
    assert_eq!(preview(&mut client, "no-such-branch"), Value::Null);
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");

    // 几个写法指向哪：不存在的是 null，像选项的不收
    let revs = json!({ "repo": path, "revs": ["HEAD", "refs/heads/nope", c1] });
    let (items, _) = call(&mut client, "repo.rev.parse", revs, &[]).unwrap();
    assert_eq!(ids(&items["items"]), [c2.as_str(), "-", c1.as_str()]);
    let bad = json!({ "repo": path, "revs": ["--all"] });
    let err = call(&mut client, "repo.rev.parse", bad, &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    // 配置：按先后列出，没配是空的
    git(&repo, &["config", "--add", "remote.o.pushurl", "p1"]);
    git(&repo, &["config", "--add", "remote.o.pushurl", "p2"]);
    let config = |client: &mut Client, key: &str| {
        let ask = json!({ "repo": path, "key": key });
        call(client, "repo.config.get", ask, &[]).unwrap().0["items"].clone()
    };
    assert_eq!(config(&mut client, "remote.o.pushurl"), json!(["p1", "p2"]));
    assert_eq!(config(&mut client, "remote.o.url"), json!([]));

    // 建仓库：回仓库根；相对路径不收，目录不在说不存在
    let fresh = dir.0.join("fresh");
    std::fs::create_dir_all(&fresh).unwrap();
    let ask = json!({ "dir": fresh.to_string_lossy() });
    let (made, _) = call(&mut client, "repo.init", ask, &[]).unwrap();
    assert!(
        Path::new(made["root"].as_str().unwrap()).ends_with("fresh"),
        "{made}"
    );
    assert!(fresh.join(".git").is_dir());
    let err = call(&mut client, "repo.init", json!({ "dir": "fresh" }), &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    let gone = dir.0.join("gone").to_string_lossy().to_string();
    let err = call(&mut client, "repo.init", json!({ "dir": gone }), &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[test]
fn 读_工作区文件_重新合并冲突_解决过的_恢复的目标版本() {
    let dir = TempDir::new();
    let (repo, path, mut client) = setup(&dir);
    let read = |client: &mut Client, file: &str| {
        let ask = json!({ "repo": path, "path": file });
        call(client, "repo.file.read", ask, &[])
    };

    // 原样读：路径里有空格、中文和引号；内容带 CRLF、不是 UTF-8 的字节、末尾没有换行
    std::fs::create_dir_all(repo.join("子 目录")).unwrap();
    let name = "子 目录/a 'b'.txt";
    let original: &[u8] = b"line1\r\n\xd6\xd0\xce\xc4\r\nlast";
    std::fs::write(repo.join(name), original).unwrap();
    let (result, bytes) = read(&mut client, name).unwrap();
    assert_eq!(bytes, original);
    let hash = git(&repo, &["hash-object", "--no-filters", "--", name]);
    assert_eq!(result["hash"], hash.as_str());
    std::fs::write(repo.join("-x.txt"), b"dash\n").unwrap();
    assert_eq!(read(&mut client, "-x.txt").unwrap().1, b"dash\n");
    let err = read(&mut client, "../outside.txt").unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    std::fs::remove_dir_all(repo.join("子 目录")).unwrap();
    std::fs::remove_file(repo.join("-x.txt")).unwrap();

    // 冲突：按暂存区里的三份重新合并，和 git 写进工作区的一样；要共同祖先的带上
    commit(&repo, &[("a.txt", "head\nbase\ntail\n")], "base");
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    commit(&repo, &[("a.txt", "head\ntheirs\ntail\n")], "theirs");
    git(&repo, &["checkout", "-q", "main"]);
    let ours = commit(&repo, &[("a.txt", "head\nours\ntail\n")], "ours");
    assert!(
        fr_core::git::run(&repo, &["merge", "feature"]).is_err(),
        "应该冲突"
    );
    let merge = |client: &mut Client, file: &str, style: &str| {
        let labels = ["HEAD", "base", "feature"];
        let ask = json!({ "repo": path, "path": file, "style": style, "labels": labels });
        call(client, "repo.conflict.merge", ask, &[])
    };
    let worktree = std::fs::read(repo.join("a.txt")).unwrap();
    assert_eq!(merge(&mut client, "a.txt", "merge").unwrap().1, worktree);
    let diff3 = String::from_utf8(merge(&mut client, "a.txt", "diff3").unwrap().1).unwrap();
    assert!(diff3.contains("||||||| base\nbase\n"), "{diff3}");
    // 没有冲突的文件、不认识的样式：出错
    assert!(merge(&mut client, "nope.txt", "merge").is_err());
    let err = merge(&mut client, "a.txt", "fancy").unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    // 解决过的冲突：暂存以后才记着，能恢复成冲突状态
    let resolved = |client: &mut Client| {
        let ask = json!({ "repo": path });
        call(client, "repo.conflict.resolved", ask, &[]).unwrap().0["items"].clone()
    };
    assert_eq!(resolved(&mut client), json!([]));
    std::fs::write(repo.join("a.txt"), "head\nboth\ntail\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    assert_eq!(resolved(&mut client), json!(["a.txt"]));
    git(&repo, &["commit", "-q", "--no-edit"]);

    // 恢复文件：目标版本里有没有、之前的版本是父提交、改名来的说原路径、最早的提交之前什么都没有
    git(&repo, &["mv", "a.txt", "moved.txt"]);
    git(&repo, &["commit", "-q", "-m", "move"]);
    let moved = git(&repo, &["rev-parse", "HEAD"]);
    let root = git(&repo, &["rev-list", "--max-parents=0", "HEAD"]);
    let version = |client: &mut Client, file: &str, commit: &str, before: bool| {
        let ask = json!({ "repo": path, "path": file, "commit": commit, "before": before });
        call(client, "repo.file.version", ask, &[])
    };
    let (found, _) = version(&mut client, "moved.txt", &moved, false).unwrap();
    assert_eq!(
        (found["target"].as_str(), found["exists"].as_bool()),
        (Some(moved.as_str()), Some(true))
    );
    assert_eq!(found["subject"], "move");
    let (found, _) = version(&mut client, "moved.txt", &moved, true).unwrap();
    assert_eq!(found["exists"], Value::Null);
    assert_eq!(found["renamed_from"], "a.txt");
    assert_ne!(found["target"], moved.as_str());
    let (found, _) = version(&mut client, "a.txt", &ours, false).unwrap();
    assert_eq!(found["exists"], true);
    let (found, _) = version(&mut client, "a.txt", &root, true).unwrap();
    assert_eq!(
        (found["target"].clone(), found["subject"].clone()),
        (Value::Null, json!("base"))
    );
    let err = version(&mut client, "a.txt", "0123456789abcdef", false).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
}

#[test]
fn 读_补丁预检_导出_按磁盘比_影响预览的开关() {
    let dir = TempDir::new();
    let (repo, path, mut client) = setup(&dir);
    let mut made = Vec::new();
    for name in ["one", "two", "three"] {
        made.push(commit(&repo, &[("a.txt", &format!("{name}\n"))], name));
    }
    let export = |client: &mut Client, source: Value| {
        let ask = json!({ "repo": path, "source": source });
        call(client, "repo.patch.export", ask, &[]).map(|(_, bytes)| bytes)
    };
    // 提交：一个只出它自己（HEAD、中间的、最早的都是），几个给新的在前、出来旧的在前
    let subjects = |client: &mut Client, picked: &[&String]| -> Vec<String> {
        let patch = export(client, json!({ "kind": "commits", "ids": picked })).unwrap();
        (fr_core::patchfile::mail_commits(&patch).into_iter())
            .map(|commit| commit.subject)
            .collect()
    };
    assert_eq!(subjects(&mut client, &[&made[2]]), ["three"]);
    assert_eq!(subjects(&mut client, &[&made[1]]), ["two"]);
    assert_eq!(subjects(&mut client, &[&made[0]]), ["one"]);
    assert_eq!(
        subjects(&mut client, &[&made[2], &made[0]]),
        ["one", "three"]
    );

    // 预检：认得出文件，三种方式都能应用；认不出的补丁带 git 的原话
    let patch = export(
        &mut client,
        json!({ "kind": "range", "from": { "commit": made[1] }, "to": { "commit": made[2] } }),
    )
    .unwrap();
    git(&repo, &["reset", "-q", "--hard", &made[1]]);
    let ask = json!({ "repo": path });
    let (check, _) = call(&mut client, "repo.patch.check", ask.clone(), &patch).unwrap();
    assert_eq!(check["files"][0]["path"], "a.txt");
    for way in ["plain", "indexed", "three"] {
        assert_eq!(check[way], json!([["a.txt", "clean"]]), "{way}: {check}");
    }
    let (check, _) = call(&mut client, "repo.patch.check", ask.clone(), b"not a patch").unwrap();
    assert_eq!(check["files"], Value::Null);
    assert!(check["error"].is_string(), "{check}");
    let err = call(&mut client, "repo.patch.check", ask, &[]).unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    // 贮藏、未暂存的连同未跟踪的文件：用户配了 noprefix、textconv 照样能应用
    git(&repo, &["config", "diff.noprefix", "true"]);
    git(&repo, &["config", "diff.up.textconv", "tr a-z A-Z <"]);
    std::fs::write(repo.join(".gitattributes"), "*.txt diff=up\n").unwrap();
    commit(&repo, &[("a.txt", "one\ntwo\n")], "base");
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(repo.join("new.txt"), "fresh\n").unwrap();
    let unstaged = json!({ "kind": "unstaged", "untracked": ["new.txt"] });
    let loose = export(&mut client, unstaged).unwrap();
    git(&repo, &["stash", "push", "-u", "-q"]);
    let id = git(&repo, &["rev-parse", "stash@{0}"]);
    let stashed = export(&mut client, json!({ "kind": "stash", "id": id })).unwrap();
    // 回到干净的工作区再应用（贮藏时没删掉的未跟踪文件也清掉）
    git(&repo, &["clean", "-fdq"]);
    for patch in [loose, stashed] {
        let text = String::from_utf8(patch.clone()).unwrap();
        assert!(text.contains("diff --git a/a.txt b/a.txt"), "{text}");
        assert!(text.contains("+three") && text.contains("+fresh"), "{text}");
        let mut child = fr_core::git::command(&repo, &["apply".to_string(), "-".to_string()])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), &patch).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(
            std::fs::read_to_string(repo.join("a.txt")).unwrap(),
            "one\ntwo\nthree\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("new.txt")).unwrap(),
            "fresh\n"
        );
        git(&repo, &["reset", "-q", "--hard"]);
        git(&repo, &["clean", "-fdq"]);
    }
    let outside = json!({ "kind": "unstaged", "untracked": ["../x.txt"] });
    assert_eq!(
        export(&mut client, outside).unwrap_err().code,
        ErrorCode::BadRequest
    );
    git(&repo, &["config", "--unset", "diff.noprefix"]);

    // 按磁盘比：取消了跟踪、文件还在的，和提交里的版本比，算改了
    git(&repo, &["rm", "-q", "--cached", "a.txt"]);
    std::fs::write(repo.join("a.txt"), "one\nTWO\ntwo\n").unwrap();
    let disk = json!({ "repo": path, "from": { "commit": "HEAD" }, "to": "worktree", "paths": ["a.txt"], "disk": true });
    let (files, _) = call(&mut client, "repo.diff.files", disk.clone(), &[]).unwrap();
    assert_eq!(
        files["items"],
        json!([{ "path": "a.txt", "status": "modified", "added": 1, "removed": 0 }])
    );
    let (_, patch) = call(&mut client, "repo.diff", disk, &[]).unwrap();
    let text = String::from_utf8(patch).unwrap();
    assert!(text.starts_with("diff --git a/a.txt b/a.txt\n"), "{text}");
    assert!(text.contains("+TWO\n"), "{text}");
    let reversed = json!({ "repo": path, "from": "worktree", "to": { "commit": "HEAD" }, "paths": ["a.txt"], "disk": true });
    let (_, patch) = call(&mut client, "repo.diff", reversed, &[]).unwrap();
    assert!(String::from_utf8(patch).unwrap().contains("-TWO\n"));
    let wrong = json!({ "repo": path, "to": "worktree", "paths": ["a.txt"], "disk": true });
    assert!(call(&mut client, "repo.diff", wrong, &[]).is_err());
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "back"]);

    // 影响预览：只走第一父提交；只算没推送的（这里没有远程，都没推送）
    git(&repo, &["checkout", "-q", "-b", "topic", "HEAD~1"]);
    commit(&repo, &[("t.txt", "t\n")], "topic");
    git(&repo, &["checkout", "-q", "main"]);
    git(
        &repo,
        &["merge", "-q", "--no-ff", "-m", "merge topic", "topic"],
    );
    let impact = |client: &mut Client, extra: Value| {
        let mut ask = json!({ "repo": path, "range": ["HEAD"], "limit": 100 });
        ask.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        call(client, "repo.impact", ask, &[]).unwrap().0
    };
    let all = impact(&mut client, json!({}))["total"].as_u64().unwrap();
    let first = impact(&mut client, json!({ "first_parent": true }))["total"]
        .as_u64()
        .unwrap();
    assert_eq!(all, first + 1);
    let unpushed = impact(&mut client, json!({ "unpushed": true }));
    assert_eq!(unpushed["total"].as_u64().unwrap(), all);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD~1"]);
    let unpushed = impact(
        &mut client,
        json!({ "unpushed": true, "first_parent": true }),
    );
    assert_eq!(unpushed["total"], 1);
    assert_eq!(unpushed["commits"][0]["subject"], "merge topic");
}

#[test]
fn 新开终端的预设命令_仓库变量照目录的仓库换() {
    let dir = TempDir::new();
    let repo = dir.0.join("demo repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "feat/it's"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git(
        &repo,
        &["remote", "add", "upstream", "https://example.com/u.git"],
    );
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let cwd = repo.to_string_lossy().into_owned();
    let launch = |command: &str, repo_vars: bool| super::TermOpen {
        cwd: cwd.clone(),
        // 引号的写法看 shell：Windows 上指定 PowerShell，别处是 sh
        shell: match cfg!(windows) {
            true => vec!["powershell.exe".into()],
            false => Vec::new(),
        },
        launch: Some(fr_core::protocol::TermLaunch {
            launch: fr_core::task::Launch {
                command: command.into(),
                prompt: fr_core::task::PromptVia::Paste,
                prompt_flag: String::new(),
                exits: false,
            },
            prompt: String::new(),
            repo_vars,
        }),
        ..Default::default()
    };
    let store = fr_core::store::Store::default();
    let run = |command: &str, repo_vars: bool| {
        let mut params = launch(command, repo_vars);
        super::repo_vars_launch(&mut params, &store).unwrap();
        let first = params.launch.unwrap();
        assert!(!first.repo_vars);
        first.launch.command
    };
    let branch = match cfg!(windows) {
        true => "'feat/it''s'",
        false => r"'feat/it'\''s'",
    };
    assert_eq!(
        run("git log $branch $sha --remote=$remote $repo $HOME", true),
        format!("git log {branch} {head} --remote=upstream 'demo repo' $HOME")
    );
    // 没要求换的（Git 页换好了的、命令行给的命令）原样
    assert_eq!(run("echo $branch", false), "echo $branch");
}

#[test]
fn 直接给命令开的会话_记下恢复时照哪条命令开() {
    let start = |argv: &[&str]| {
        let params = super::TermOpen {
            argv: argv.iter().map(|arg| arg.to_string()).collect(),
            shell: vec!["bash".into()],
            ..Default::default()
        };
        super::argv_launch(params, || fr_core::preset::builtins(""))
            .unwrap()
            .start
    };
    let claude = start(&["/opt/my bin/claude", "--model", "opus", "看看 改动"]).unwrap();
    assert_eq!(
        (claude.command.as_str(), claude.name.as_str()),
        ("'/opt/my bin/claude' --model opus", "Claude Code"),
        "第一句话说过了"
    );
    // 别的程序、不是开一个会话的
    assert_eq!(start(&["npm", "test"]), None);
    assert_eq!(start(&["claude", "mcp", "list"]), None);

    // 说了从哪个预设开的照它
    let own = super::SessionStart::command("CLAUDE_CONFIG_DIR=~/b claude");
    let params = super::TermOpen {
        argv: vec!["claude".into()],
        shell: vec!["bash".into()],
        start: Some(own.clone()),
        ..Default::default()
    };
    let opened = super::argv_launch(params, || panic!("用不着预设")).unwrap();
    assert_eq!(opened.start, Some(own));
}
