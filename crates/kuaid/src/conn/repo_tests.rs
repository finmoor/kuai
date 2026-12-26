//! 仓库相关请求的测试：读 diff、详情、追溯、文件，拉取，提交历史分页，订阅仓库。

use super::tests::{Client, connect};
use super::*;
use crate::term::tests::fake_registry;

/// 订阅仓库：第一条是读到的快照；改了文件推改动（只推变了的对象）；只要头部的只有 `head`；
/// `repo.status` 用订阅着的那份，不是仓库的报错、不影响别的。
/// 仓库的其余读：diff 的几种两端（未暂存、已暂存、未跟踪、提交、两个提交、改名）、改动清单、
/// 提交详情、追溯、文件树、文件内容（超过上限只给前面的）。补丁、内容在载荷里，位置对得上。
#[test]
fn 仓库的其余读_diff_详情_追溯_文件() {
    let dir = files::tests::TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
    let commit = |message: &str| {
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            message,
        ]);
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(repo.join("old name.txt"), "moved content here\n").unwrap();
    commit("first");
    std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\n").unwrap();
    commit("second\n\nbody line");
    // 未暂存、已暂存、未跟踪、改名各一个
    std::fs::write(repo.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
    git(&["mv", "old name.txt", "new name.txt"]);
    std::fs::write(repo.join("b.txt"), "staged\n").unwrap();
    git(&["add", "b.txt"]);
    std::fs::write(repo.join("u.txt"), "untracked\n").unwrap();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let path = repo.to_string_lossy().to_string();
    let mut client = connect(&shared);
    let mut call = |method: &str, params: Value| -> (Value, Vec<u8>) {
        let id = client.send(method, params, &[]);
        let (response, payload) = client.next();
        assert_eq!(response.id, id);
        assert_eq!(response.error, None, "{method}");
        (response.result.unwrap(), payload)
    };
    let diff =
        |result: Value| -> fr_core::repo::DiffResult { serde_json::from_value(result).unwrap() };
    let part = |payload: &[u8], start: u64, len: u64| {
        String::from_utf8_lossy(&payload[start as usize..(start + len) as usize]).to_string()
    };

    // 未暂存：工作区比暂存区
    let (result, patch) = call("repo.diff", json!({ "repo": path, "to": "worktree" }));
    let unstaged = diff(result);
    assert_eq!(unstaged.files.len(), 1);
    let file = &unstaged.files[0];
    assert_eq!(
        (file.path.as_str(), file.added, file.removed),
        ("a.txt", 1, 0)
    );
    assert!(part(&patch, file.hunks[0].start, file.hunks[0].len).contains("+four"));

    // 已暂存：暂存区比 HEAD，带改名
    let (result, _) = call("repo.diff", json!({ "repo": path, "to": "index" }));
    let staged = diff(result);
    let names: Vec<(&str, Option<&str>, fr_core::diff::Status)> = (staged.files.iter())
        .map(|f| (f.path.as_str(), f.old_path.as_deref(), f.status))
        .collect();
    assert!(
        names.contains(&("b.txt", None, fr_core::diff::Status::Added)),
        "{names:?}"
    );
    assert!(
        names.contains(&(
            "new name.txt",
            Some("old name.txt"),
            fr_core::diff::Status::Renamed
        )),
        "{names:?}"
    );

    // 未跟踪：空的比工作区
    let (result, patch) = call(
        "repo.diff",
        json!({ "repo": path, "from": "empty", "to": "worktree", "paths": ["u.txt"] }),
    );
    let untracked = diff(result);
    assert_eq!(untracked.files[0].status, fr_core::diff::Status::Added);
    assert!(String::from_utf8_lossy(&patch).contains("+untracked"));

    // 提交：不给 from 比第一个父提交；根提交比空的
    let log: fr_core::repo::LogPage =
        serde_json::from_value(call("repo.log", json!({ "repo": path })).0).unwrap();
    let (second, first) = (log.items[0].id.clone(), log.items[1].id.clone());
    let (result, _) = call(
        "repo.diff",
        json!({ "repo": path, "to": { "commit": second } }),
    );
    let changed = diff(result);
    assert_eq!((changed.files.len(), changed.files[0].added), (1, 1));
    let (result, _) = call(
        "repo.diff",
        json!({ "repo": path, "to": { "commit": first } }),
    );
    assert_eq!(diff(result).files.len(), 2);
    // 两个提交、整个文件、上限
    let (result, patch) = call(
        "repo.diff",
        json!({ "repo": path, "from": { "commit": first }, "to": { "commit": second }, "context": 1000000 }),
    );
    let whole = diff(result);
    assert!(part(&patch, whole.files[0].start, whole.files[0].len).contains(" three"));
    let (result, patch) = call(
        "repo.diff",
        json!({ "repo": path, "to": { "commit": first }, "max_bytes": 10 }),
    );
    let cut = diff(result);
    assert!(cut.truncated && cut.files.iter().all(|f| f.omitted) && patch.is_empty());
    // 没读完的也都列出来，增删的行数照样有；给得下的照给
    let (result, patch) = call(
        "repo.diff",
        json!({ "repo": path, "to": { "commit": first } }),
    );
    let all = diff(result);
    let counts = |diff: &fr_core::repo::DiffResult| {
        let row = |f: &fr_core::diff::File| (f.path.clone(), f.status, f.added, f.removed);
        diff.files.iter().map(row).collect::<Vec<_>>()
    };
    assert_eq!(counts(&cut), counts(&all));
    let max = all.files[0].len + 5;
    let (result, part) = call(
        "repo.diff",
        json!({ "repo": path, "to": { "commit": first }, "max_bytes": max }),
    );
    let some = diff(result);
    assert_eq!(counts(&some), counts(&all));
    assert!(some.truncated && !some.files[0].omitted && some.files[1].omitted);
    assert_eq!(part, patch[..all.files[0].len as usize]);

    // 改动清单：已暂存的，带增删行数
    let files = call("repo.diff.files", json!({ "repo": path, "to": "index" })).0;
    let files: Vec<fr_core::repo::ChangedFile> =
        serde_json::from_value(files["items"].clone()).unwrap();
    let b = files.iter().find(|f| f.path == "b.txt").unwrap();
    assert_eq!((b.added, b.removed), (Some(1), Some(0)));

    // 提交详情：几个一起，说明是完整的
    let details = call(
        "repo.commit.get",
        json!({ "repo": path, "ids": [second, first] }),
    )
    .0;
    let details: Vec<fr_core::show::Details> =
        serde_json::from_value(details["items"].clone()).unwrap();
    assert_eq!(details.len(), 2);
    assert_eq!(details[0].message, "second\n\nbody line");
    assert_eq!(details[0].parents, std::slice::from_ref(&first));

    // 追溯：工作区的，最后一行还没提交
    let (result, lines) = call("repo.blame", json!({ "repo": path, "path": "a.txt" }));
    let blame: fr_core::repo::BlameResult = serde_json::from_value(result).unwrap();
    let text: Vec<&[u8]> = lines.split(|&b| b == b'\n').collect();
    assert_eq!(text, [&b"one"[..], b"TWO", b"three", b"four"]);
    let owner = |line: usize| &blame.commits[blame.lines[line][0] as usize];
    assert_eq!(owner(1).id, second);
    assert!(owner(3).uncommitted());

    // 文件树、文件内容
    let tree = call("repo.tree.list", json!({ "repo": path, "rev": first })).0;
    assert_eq!(tree["items"], json!(["a.txt", "old name.txt"]));
    let (result, content) = call(
        "repo.blob.get",
        json!({ "repo": path, "path": "a.txt", "rev": second }),
    );
    assert_eq!(content, b"one\nTWO\nthree\n");
    assert_eq!(result["size"], json!(14));
    let (result, content) = call("repo.blob.get", json!({ "repo": path, "path": "b.txt" }));
    assert_eq!(
        (content.as_slice(), result["truncated"].is_null()),
        (&b"staged\n"[..], true)
    );
    let (result, content) = call(
        "repo.blob.get",
        json!({ "repo": path, "path": "a.txt", "rev": second, "max_bytes": 4 }),
    );
    assert_eq!(
        (content.as_slice(), result["truncated"].clone()),
        (&b"one\n"[..], json!(true))
    );
    assert_eq!(result["size"], json!(14));

    // 写法不对的提交、两端一样：参数错
    for params in [
        json!({ "repo": path, "to": { "commit": "--output=x" } }),
        json!({ "repo": path, "from": "index", "to": "index" }),
    ] {
        let id = client.send("repo.diff", params, &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        assert_eq!(
            response.error.map(|err| err.code),
            Some(ErrorCode::BadRequest)
        );
    }
}

/// 找回、影响预览、文件清单、认仓库根，提交前后看的（作者、钩子、合并说明、含某提交的分支、
/// 暂存了什么）：真 git 读出来对得上。
#[test]
fn 仓库的其余读_找回_影响_文件_提交前后() {
    let dir = files::tests::TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(repo.join("a").join("b")).unwrap();
    let git = |args: &[&str]| {
        String::from_utf8_lossy(&fr_core::git::run(&repo, args).unwrap()).into_owned()
    };
    let commit = |message: &str| {
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", message]);
        git(&["rev-parse", "HEAD"]).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "core.autocrlf", "false"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@e"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    let first = commit("first");
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    let second = commit("second");
    // 建个分支提交一个，回来删掉分支：那个提交只在 HEAD 的记录里
    git(&["checkout", "-q", "-b", "side"]);
    std::fs::write(repo.join("s.txt"), "side\n").unwrap();
    let side = commit("on side");
    git(&["checkout", "-q", "main"]);
    git(&["branch", "-q", "-D", "side"]);
    // 谁都不指着、记录里也没有的提交
    let tree = git(&["rev-parse", "HEAD^{tree}"]).trim().to_string();
    let lost = git(&["commit-tree", &tree, "-p", &first, "-m", "lost work"])
        .trim()
        .to_string();
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let path = repo.to_string_lossy().to_string();
    let client = std::cell::RefCell::new(connect(&shared));
    let send = |method: &str, params: Value| {
        let mut client = client.borrow_mut();
        let id = client.send(method, params, &[]);
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        response
    };
    let call = |method: &str, params: Value| -> Value {
        let response = send(method, params);
        assert_eq!(response.error, None, "{method}");
        response.result.unwrap()
    };

    // 记录：新的在前，HEAD 和分支的都有
    let log = call("repo.reflog", json!({ "repo": path, "limit": 50 }));
    let log: Vec<fr_core::repo::ReflogEntry> =
        serde_json::from_value(log["items"].clone()).unwrap();
    assert_eq!(log[0].reference, "HEAD");
    assert!(
        log[0]
            .action
            .starts_with("checkout: moving from side to main"),
        "{log:?}"
    );
    assert!(
        log.iter()
            .any(|entry| entry.reference == "main" && entry.id == second)
    );
    assert!(
        log.iter()
            .any(|entry| entry.id == side && entry.subject == "on side")
    );
    // 不在任何分支上的：删掉的分支上那个；不存在的跳过
    let missing = "0".repeat(40);
    let off = call(
        "repo.commit.unreachable",
        json!({ "repo": path, "ids": [side, second, missing] }),
    );
    assert_eq!(off["items"], json!([side]));
    // 零散的提交
    let loose = call("repo.dangling", json!({ "repo": path }));
    let loose: Vec<fr_core::repo::CommitRow> =
        serde_json::from_value(loose["items"].clone()).unwrap();
    assert_eq!(loose.len(), 1, "{loose:?}");
    assert_eq!(
        (loose[0].id.as_str(), loose[0].subject.as_str()),
        (lost.as_str(), "lost work")
    );
    assert_eq!(loose[0].parents, std::slice::from_ref(&first));
    // 详情：不存在的跳过
    let found = call(
        "repo.commit.get",
        json!({ "repo": path, "ids": [missing, second], "skip_missing": true }),
    );
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["id"], json!(second));

    // 影响预览：没有远程，都没推送；记下远程分支以后算推送过的
    let impact = |pushed: bool| -> fr_core::repo::Impact {
        let ask = json!({ "repo": path, "range": ["main", format!("^{first}")], "pushed": pushed });
        serde_json::from_value(call("repo.impact", ask)).unwrap()
    };
    let none = impact(true);
    assert_eq!((none.total, none.pushed), (1, Some(0)));
    assert_eq!(none.commits[0].commit.subject, "second");
    assert!(!none.commits[0].pushed);
    git(&["update-ref", "refs/remotes/origin/main", &second]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let pushed = impact(true);
    assert_eq!(pushed.pushed, Some(1));
    assert!(pushed.commits[0].pushed);
    assert_eq!(impact(false).pushed, None);
    // 只在这里的：另一条分支、标签上有的不算，自己不算「别的」
    let alone = |rev: &str| -> Vec<String> {
        let ask = json!({ "repo": path, "range": [rev], "alone": true });
        let got: fr_core::repo::Impact = serde_json::from_value(call("repo.impact", ask)).unwrap();
        assert_eq!(got.total, got.commits.len());
        (got.commits.into_iter())
            .map(|one| one.commit.subject)
            .collect()
    };
    git(&["branch", "solo", &second]);
    assert!(alone("refs/heads/solo").is_empty());
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    let only = git(&["commit-tree", tree.trim(), "-p", &second, "-m", "only"]);
    let only = only.trim();
    git(&["update-ref", "refs/heads/solo", only]);
    assert_eq!(alone("refs/heads/solo"), ["only"]);
    // 分离的 HEAD 上的：在 solo 里就不算
    assert_eq!(alone(only), Vec::<String>::new());
    git(&["branch", "-D", "solo"]);
    assert_eq!(alone(only), ["only"]);
    let bad = send("repo.impact", json!({ "repo": path, "range": ["--all"] }));
    assert_eq!(bad.error.map(|err| err.code), Some(ErrorCode::BadRequest));

    // 含某提交的分支：远程的不算 origin/HEAD
    let remote = call(
        "repo.branch.contains",
        json!({ "repo": path, "commit": second, "remote": true }),
    );
    assert_eq!(remote["items"], json!(["origin/main"]));
    let local = call(
        "repo.branch.contains",
        json!({ "repo": path, "commit": first }),
    );
    assert_eq!(local["items"], json!(["main"]));

    // 文件清单：跟踪着的、加上未跟踪的、被忽略的（目录列一项）
    std::fs::write(repo.join(".gitignore"), "build/\n").unwrap();
    std::fs::write(repo.join("u.txt"), "u\n").unwrap();
    std::fs::create_dir_all(repo.join("build")).unwrap();
    std::fs::write(repo.join("build").join("x.o"), "x").unwrap();
    let list =
        |kind: &str| call("repo.files", json!({ "repo": path, "kind": kind }))["items"].clone();
    assert_eq!(list("tracked"), json!(["a.txt"]));
    assert_eq!(list("all"), json!([".gitignore", "a.txt", "u.txt"]));
    assert_eq!(list("ignored"), json!(["build/"]));

    // 暂存了什么：HEAD 和暂存了的文件（未跟踪的不读）
    std::fs::write(repo.join("a.txt"), "three\n").unwrap();
    git(&["add", "a.txt"]);
    let staged: fr_core::repo::Staged =
        serde_json::from_value(call("repo.staged", json!({ "repo": path }))).unwrap();
    assert_eq!(staged.head.as_deref(), Some(second.as_str()));
    assert_eq!(staged.items.len(), 1);
    assert_eq!(staged.items[0].path, "a.txt");
    assert!(staged.items[0].index.is_some());

    // 作者
    let ident = call("repo.ident", json!({ "repo": path }));
    assert_eq!(ident["author"], json!({ "name": "t", "email": "t@e" }));

    // 钩子：能执行的才算（Windows 上看开头的 `#!`）；名字不对是参数错
    let hooks = repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::write(hooks.join("commit-msg"), "no shebang\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(hooks.join("pre-commit"), mode).unwrap();
    }
    let present = call(
        "repo.hooks",
        json!({ "repo": path, "names": ["pre-commit", "commit-msg", "pre-push"] }),
    );
    assert_eq!(present["items"], json!(["pre-commit"]));
    let bad = send("repo.hooks", json!({ "repo": path, "names": ["../x"] }));
    assert_eq!(bad.error.map(|err| err.code), Some(ErrorCode::BadRequest));

    // 合并说明：没有是空的；有的去掉注释行
    assert_eq!(call("repo.op.message", json!({ "repo": path })), json!({}));
    let merge_msg = repo.join(".git").join("MERGE_MSG");
    std::fs::write(&merge_msg, "Merge branch 'x'\n\n# Conflicts:\n#\ta.txt\n").unwrap();
    let message = call("repo.op.message", json!({ "repo": path }));
    assert_eq!(message["message"], json!("Merge branch 'x'"));

    // 认仓库根：子目录认出仓库根；不在仓库里的没有；目录不在、是仓库却打不开的报错
    let root = |at: &std::path::Path| call("repo.locate", json!({ "path": at.to_string_lossy() }));
    let found = root(&repo.join("a").join("b"));
    let found = found["root"].as_str().unwrap().to_string();
    assert_eq!(
        std::fs::canonicalize(found).unwrap(),
        std::fs::canonicalize(&repo).unwrap()
    );
    let plain = dir.0.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert_eq!(root(&plain), json!({}));
    // 别的仓库的工作树：认出来，不登记进仓库列表
    let tree = dir.0.join("tree");
    let at = tree.to_string_lossy();
    fr_core::git::run(&repo, &["worktree", "add", "-q", "--detach", &at]).unwrap();
    assert_eq!(root(&tree)["worktree"], json!(true));
    assert!(root(&repo).get("worktree").is_none());
    // 不是仓库的目录也列得出文件（按名称过滤用）；跟踪着的、忽略的没有这回事
    std::fs::write(plain.join("note.md"), "x").unwrap();
    let files = |kind: &str| {
        send(
            "repo.files",
            json!({ "repo": plain.to_string_lossy(), "kind": kind }),
        )
    };
    assert_eq!(
        files("all").result.unwrap(),
        json!({ "items": ["note.md"] })
    );
    assert!(files("ignored").error.is_some());
    let gone = dir.0.join("gone");
    let error = send("repo.locate", json!({ "path": gone.to_string_lossy() }))
        .error
        .unwrap();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(!gone.exists(), "不在的目录不能建出来");
    let bare = dir.0.join("bare.git");
    std::fs::create_dir_all(&bare).unwrap();
    fr_core::git::run(&bare, &["init", "-q", "--bare"]).unwrap();
    for at in [bare, repo.join(".git")] {
        let response = send("repo.locate", json!({ "path": at.to_string_lossy() }));
        assert!(response.error.is_some(), "{at:?}");
    }
}

/// 几个仓库一起拉取：落后的快进、分叉的不动、没有上游的跳过、不是仓库的报错，一项不影响别的；
/// 回操作编号，`operation.wait` 流到做完；获取也一样。
#[test]
fn 几个仓库一起拉取_只快进_各报各的() {
    let dir = files::tests::TempDir::new();
    let run = |dir: &std::path::Path, args: &[&str]| {
        fr_core::git::run(dir, args).unwrap();
    };
    let commit = |dir: &std::path::Path, file: &str, text: &str| {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "-A"]);
        run(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@e",
                "commit",
                "-q",
                "-m",
                text,
            ],
        );
    };
    let origin = dir.0.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    run(&origin, &["init", "-q", "--bare", "-b", "main"]);
    let seed = dir.0.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    run(&seed, &["init", "-q", "-b", "main"]);
    commit(&seed, "a.txt", "1");
    run(
        &seed,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    run(&seed, &["push", "-q", "-u", "origin", "main"]);
    let clone = |name: &str| {
        let path = dir.0.join(name);
        run(&dir.0, &["clone", "-q", &origin.to_string_lossy(), name]);
        path
    };
    let (behind, diverged) = (clone("behind"), clone("diverged"));
    commit(&seed, "a.txt", "2");
    run(&seed, &["push", "-q", "origin", "main"]);
    commit(&diverged, "b.txt", "local");
    let lonely = dir.0.join("lonely");
    std::fs::create_dir_all(&lonely).unwrap();
    run(&lonely, &["init", "-q", "-b", "main"]);
    commit(&lonely, "a.txt", "1");
    let missing = dir.0.join("missing");

    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let paths: Vec<String> = [&behind, &diverged, &lonely, &missing]
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let started: fr_core::operation::Operation =
        serde_json::from_value(client.call("repo.pull", json!({ "repos": paths }))).unwrap();
    assert_eq!(started.items.len(), 4);
    let wait = client.send("operation.wait", json!({ "id": started.id }), &[]);
    let done: fr_core::operation::Operation = loop {
        let (response, _) = client.next();
        assert_eq!(response.id, wait);
        assert_eq!(response.error, None);
        if !response.chunk {
            break serde_json::from_value(response.result.unwrap()).unwrap();
        }
    };
    assert!(done.done);
    let outcome = |ix: usize| done.items[ix].outcome.clone().unwrap_or_default();
    assert_eq!(
        [outcome(0), outcome(1), outcome(2), outcome(3)],
        ["fast_forwarded", "diverged", "no_upstream", "failed"],
        "{done:?}"
    );
    assert!(done.failed());
    assert_eq!(std::fs::read_to_string(behind.join("a.txt")).unwrap(), "2");
    // 分叉的没动
    assert!(diverged.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(diverged.join("a.txt")).unwrap(),
        "1"
    );

    // 再拉一次：已是最新
    let again: fr_core::operation::Operation =
        serde_json::from_value(client.call("repo.pull", json!({ "repos": [paths[0].clone()] })))
            .unwrap();
    let now = loop {
        let now: fr_core::operation::Operation =
            serde_json::from_value(client.call("operation.get", json!({ "id": again.id })))
                .unwrap();
        if now.done {
            break now;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(now.items[0].outcome.as_deref(), Some("up_to_date"));

    // 获取：分叉的那个也取得到
    let fetch: fr_core::operation::Operation = serde_json::from_value(client.call(
        "repo.fetch",
        json!({ "repos": [paths[1].clone()], "prune": true }),
    ))
    .unwrap();
    let wait = client.send("operation.wait", json!({ "id": fetch.id }), &[]);
    let done: fr_core::operation::Operation = loop {
        let (response, _) = client.next();
        assert_eq!(response.id, wait);
        if !response.chunk {
            break serde_json::from_value(response.result.unwrap()).unwrap();
        }
    };
    assert_eq!(
        done.items[0].outcome.as_deref(),
        Some("fetched"),
        "{done:?}"
    );

    let gone = client.send("operation.get", json!({ "id": "o999" }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, gone);
    assert_eq!(
        response.error.map(|err| err.code),
        Some(ErrorCode::NotFound)
    );
}

/// 提交历史按页取：几页拼起来和一次取完一样（行、父提交、图）；贮藏插在它的 HEAD 上面；只看第一
/// 父不画合并进来的；文件历史连成一条线；找得到；游标乱写报参数错。
#[test]
fn 提交历史按页取_拼起来和一次取完一样() {
    let dir = files::tests::TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            message,
        ]);
    };
    git(&["init", "-q", "-b", "main"]);
    commit("a.txt", "1", "c1");
    git(&["checkout", "-q", "-b", "feature"]);
    // 内容和 a.txt 不同：一样的话文件历史（--follow）当成从 a.txt 改名来的
    commit("b.txt", "feature 1", "x1");
    commit("b.txt", "feature 2", "x2");
    git(&["checkout", "-q", "main"]);
    commit("a.txt", "2", "c2");
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@e",
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge",
        "feature",
    ]);
    commit("a.txt", "3", "c3");
    std::fs::write(repo.join("a.txt"), "dirty").unwrap();
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@e",
        "stash",
        "push",
        "-q",
        "-m",
        "wip",
    ]);
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let path = repo.to_string_lossy().to_string();
    let mut client = connect(&shared);
    let page = |client: &mut Client, params: Value| -> fr_core::repo::LogPage {
        serde_json::from_value(client.call("repo.log", params)).unwrap()
    };

    let whole = page(&mut client, json!({ "repo": path, "limit": 100 }));
    let subjects: Vec<&str> = whole.items.iter().map(|row| row.subject.as_str()).collect();
    assert_eq!(subjects, ["c3", "merge", "c2", "x2", "x1", "c1"]);
    assert_eq!((whole.total, whole.next_cursor.as_deref()), (Some(6), None));
    assert_eq!(whole.lanes, 2);
    assert_eq!(whole.items[1].parents.len(), 2);

    let mut rows = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let next = page(
            &mut client,
            json!({ "repo": path, "limit": 4, "cursor": cursor }),
        );
        assert_eq!(next.snapshot, whole.snapshot);
        rows.extend(next.items);
        match next.next_cursor {
            Some(more) => cursor = Some(more),
            None => break,
        }
    }
    assert_eq!(rows, whole.items);

    let stashed = page(
        &mut client,
        json!({ "repo": path, "view": { "stashes": true } }),
    );
    let ids: Vec<(&str, bool)> = (stashed.items.iter())
        .map(|row| (row.subject.as_str(), row.stash))
        .collect();
    assert_eq!(ids[0], ("On main: wip", true));
    assert_eq!(ids[1], ("c3", false));
    assert_eq!(stashed.items[0].parents, [stashed.items[1].id.clone()]);
    assert_ne!(stashed.snapshot, whole.snapshot);

    // 只看第一父：全部分支里 feature 自己也是起点，从 HEAD 往回才只剩主线
    let main_line = page(
        &mut client,
        json!({ "repo": path, "view": { "first_parent": true, "refs": ["HEAD"] } }),
    );
    let subjects: Vec<&str> = main_line
        .items
        .iter()
        .map(|row| row.subject.as_str())
        .collect();
    assert_eq!(subjects, ["c3", "merge", "c2", "c1"]);
    assert_eq!(main_line.lanes, 1);

    let file = page(
        &mut client,
        json!({ "repo": path, "view": { "file": "b.txt" } }),
    );
    let subjects: Vec<&str> = file.items.iter().map(|row| row.subject.as_str()).collect();
    assert_eq!(subjects, ["x2", "x1"]);
    assert!(file.items.iter().all(|row| row.graph.lane == 0));

    // 找的字里带着十六进制以外的字母：不会碰巧是哪个提交号的开头
    let found = client.call("repo.log.find", json!({ "repo": path, "text": "X1" }));
    assert_eq!(found["row"], json!(4));
    assert_eq!(found["snapshot"], json!(whole.snapshot));
    let back = client.call(
        "repo.log.find",
        json!({ "repo": path, "text": "merge", "backward": true, "cursor": format!("{}:3", whole.snapshot) }),
    );
    assert_eq!(back["row"], json!(1));
    let by_id = client.call(
        "repo.log.find",
        json!({ "repo": path, "text": &whole.items[5].id[..8], "by_id": true }),
    );
    assert_eq!(by_id["row"], json!(5));
    // 全部匹配：行号全给，`row` 照旧是游标那一行起的第一个
    let all = client.call(
        "repo.log.find",
        json!({ "repo": path, "text": "x", "all": true, "cursor": format!("{}:4", whole.snapshot) }),
    );
    assert_eq!(all["rows"], json!([3, 4]));
    assert_eq!(all["row"], json!(4));
    // 游标里的行号再大也不出错
    let far = format!("{}:{}", whole.snapshot, usize::MAX);
    let back = client.call(
        "repo.log.find",
        json!({ "repo": path, "text": "x", "backward": true, "cursor": &far }),
    );
    assert_eq!(back["row"], json!(4));
    let past = client.call("repo.log", json!({ "repo": path, "cursor": &far }));
    assert_eq!(past["items"], json!([]));
    assert_eq!(past.get("next_cursor"), None);

    // 没有上游：都是空的
    let pending = client.call("repo.pending", json!({ "repo": path }));
    assert_eq!(pending, json!({ "ahead": [], "behind": [] }));

    let bad = client.send("repo.log", json!({ "repo": path, "cursor": "x" }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, bad);
    assert_eq!(
        response.error.map(|err| err.code),
        Some(ErrorCode::BadRequest)
    );
    // 游标的快照对不上现在的历史：前端要从头取
    let stale = client.send("repo.log", json!({ "repo": path, "cursor": "0000:3" }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, stale);
    assert_eq!(
        response.error.map(|err| err.code),
        Some(ErrorCode::Conflict)
    );
}

#[test]
fn 订阅仓库_先给快照_改了只推改动() {
    let dir = files::tests::TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| fr_core::git::run(&repo, args).unwrap();
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("tracked.txt"), "1").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@e",
        "commit",
        "-q",
        "-m",
        "first",
    ]);
    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let path = repo.to_string_lossy().to_string();
    let mut client = connect(&shared);
    let id = client.send(
        "events.subscribe",
        json!({ "topics": ["repo"], "repo": path }),
        &[],
    );
    let (first, _) = client.next();
    assert_eq!((first.id, first.chunk), (id, true), "{first:?}");
    let event: fr_core::events::Event = serde_json::from_value(first.result.unwrap()).unwrap();
    let snapshot: Vec<fr_core::events::Item> =
        serde_json::from_value(event.snapshot.expect("第一条是快照")).unwrap();
    let find = |items: &[fr_core::events::Item], kind: &str, id: &str| {
        (items.iter())
            .find(|item| item.kind == kind && item.id == id)
            .cloned()
    };
    let head: fr_core::repo::Head =
        serde_json::from_value(find(&snapshot, "head", "").unwrap().data.unwrap()).unwrap();
    assert_eq!(head.branch.as_deref(), Some("main"));
    assert_eq!(
        head.last.as_ref().map(|last| last.subject.as_str()),
        Some("first")
    );
    assert_eq!(head.changes, 0);
    assert!(find(&snapshot, "branch", "main").is_some());
    assert!(snapshot.iter().all(|item| item.kind != "file"));

    // 另一个前端同开这个仓库：两边都收到推的改动
    let mut second = connect(&shared);
    let id = second.send(
        "events.subscribe",
        json!({ "topics": ["repo"], "repo": path }),
        &[],
    );
    let (first, _) = second.next();
    assert_eq!((first.id, first.chunk), (id, true), "{first:?}");
    let (tx, rx) = std::sync::mpsc::channel();
    let tx2 = tx.clone();
    std::thread::spawn(move || while tx.send((0, client.next().0)).is_ok() {});
    std::thread::spawn(move || while tx2.send((1, second.next().0)).is_ok() {});
    // 等监听装好
    std::thread::sleep(Duration::from_millis(800));
    std::fs::write(repo.join("new.txt"), "x").unwrap();
    let mut got: [Option<Vec<fr_core::events::Item>>; 2] = [None, None];
    while got.iter().any(Option::is_none) {
        let (who, pushed) = rx.recv_timeout(Duration::from_secs(10)).expect("改了没推");
        let event: fr_core::events::Event = serde_json::from_value(pushed.result.unwrap()).unwrap();
        let changes: Vec<fr_core::events::Item> =
            serde_json::from_value(event.changes.expect("推的是改动")).unwrap();
        if find(&changes, "file", "new.txt").is_some() {
            got[who] = Some(changes);
        }
    }
    let changes = got[0].take().unwrap();
    let file: fr_core::status::Entry =
        serde_json::from_value(find(&changes, "file", "new.txt").unwrap().data.unwrap()).unwrap();
    assert_eq!(file.unstaged, Some(fr_core::status::Kind::Untracked));
    let head: fr_core::repo::Head =
        serde_json::from_value(find(&changes, "head", "").unwrap().data.unwrap()).unwrap();
    assert_eq!(head.counts.untracked, 1);
    // 没变的不推
    assert!(find(&changes, "branch", "main").is_none(), "{changes:?}");

    // 只要头部的：快照里只有 head，计数是新的
    let mut other = connect(&shared);
    let id = other.send(
        "events.subscribe",
        json!({ "topics": ["repo"], "repo": path, "summary": true }),
        &[],
    );
    let (first, _) = other.next();
    assert_eq!(first.id, id);
    let event: fr_core::events::Event = serde_json::from_value(first.result.unwrap()).unwrap();
    let snapshot: Vec<fr_core::events::Item> =
        serde_json::from_value(event.snapshot.unwrap()).unwrap();
    assert_eq!(snapshot.len(), 1, "{snapshot:?}");
    let head: fr_core::repo::Head =
        serde_json::from_value(snapshot[0].data.clone().unwrap()).unwrap();
    assert_eq!(head.changes, 1);

    let missing = dir.0.join("none").to_string_lossy().to_string();
    let status = other.call("repo.status", json!({ "repos": [path, missing] }));
    let items: Vec<fr_core::repo::StatusItem> =
        serde_json::from_value(status["items"].clone()).unwrap();
    assert_eq!(items[0].head.as_ref().map(|head| head.changes), Some(1));
    assert!(
        items[1].head.is_none() && items[1].error.is_some(),
        "{items:?}"
    );

    // 订阅里混别的主题、不给仓库：参数错
    let bad = other.send(
        "events.subscribe",
        json!({ "topics": ["repo", "state"], "repo": path }),
        &[],
    );
    let (response, _) = other.next();
    assert_eq!(response.id, bad);
    assert_eq!(
        response.error.map(|err| err.code),
        Some(ErrorCode::BadRequest)
    );
}
