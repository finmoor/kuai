//! 仓库的写（[`fr_core::write`]）：经连接发请求，回的是操作的流，做完以最后的样子结束。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fr_core::operation::{ItemState, Operation};
use serde_json::{Value, json};

use super::Shared;
use super::tests::{Client, connect};
use crate::files::tests::TempDir;
use crate::term::tests::fake_registry;
use crate::workspaces::Workspaces;

pub(super) fn git(dir: &Path, args: &[&str]) -> String {
    let out = fr_core::git::run(dir, args).unwrap();
    String::from_utf8_lossy(&out).into_owned()
}

/// 暂存区里有哪些文件（按名字排）。
fn staged(dir: &Path) -> Vec<String> {
    let text = git(dir, &["diff", "--cached", "--name-only"]);
    text.lines().map(str::to_string).collect()
}

/// 发一个写请求，读流到做完：（中间来过几块，最后的样子）。
pub(super) fn write(client: &mut Client, method: &str, params: Value) -> (usize, Operation) {
    write_with(client, method, params, &[])
}

/// 同 [`write`]，带载荷。
pub(super) fn write_with(
    client: &mut Client,
    method: &str,
    params: Value,
    payload: &[u8],
) -> (usize, Operation) {
    let id = client.send(method, params, payload);
    let mut chunks = 0;
    loop {
        let (response, _) = client.next();
        assert_eq!(response.id, id);
        assert_eq!(response.error, None, "{method}");
        let op: Operation = serde_json::from_value(response.result.unwrap()).unwrap();
        if !response.chunk {
            assert!(op.done);
            return (chunks, op);
        }
        chunks += 1;
    }
}

pub(super) fn outcome(op: &Operation) -> &str {
    op.items[0].outcome.as_deref().unwrap_or_default()
}

#[test]
fn 写_暂存_取消暂存_写前核对_失败记下原话() {
    let dir = TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "1").unwrap();
    git(&repo, &["add", "-A"]);
    let who = ["-c", "user.name=t", "-c", "user.email=t@e"];
    git(&repo, &[&who[..], &["commit", "-q", "-m", "1"]].concat());
    std::fs::write(repo.join("a.txt"), "2").unwrap();
    std::fs::write(repo.join("b c.txt"), "new").unwrap();

    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let path = repo.to_string_lossy().to_string();

    // 暂存两个：路径少的直接写在命令行上
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "paths": ["a.txt", "b c.txt"] }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(op.items[0].state, ItemState::Done);
    let steps = &op.items[0].steps;
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].command, "git add -A -- a.txt b c.txt");
    assert!(steps[0].done && steps[0].code == Some(0));
    assert_eq!(staged(&repo), ["a.txt", "b c.txt"]);

    // 取消暂存一个
    let (_, op) = write(
        &mut client,
        "repo.index.unstage",
        json!({ "repo": path, "paths": ["b c.txt"] }),
    );
    assert_eq!(outcome(&op), "done");
    assert_eq!(staged(&repo), ["a.txt"]);

    // HEAD 对不上：什么都不做
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    let wrong = json!({ "head": { "branch": "refs/heads/main", "id": "0".repeat(40) } });
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "expect": wrong }),
    );
    assert_eq!(outcome(&op), "changed");
    assert!(op.items[0].steps.is_empty());
    assert_eq!(staged(&repo), ["a.txt"]);
    // 对得上就做（全部暂存）
    let right = json!({ "head": { "branch": "refs/heads/main", "id": head } });
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "expect": right }),
    );
    assert_eq!(outcome(&op), "done");
    assert_eq!(op.items[0].steps[0].command, "git add -A");
    assert_eq!(staged(&repo), ["a.txt", "b c.txt"]);

    // 文件内容和确认时不一样了：不做
    git(&repo, &["reset", "-q"]);
    let token = client.call(
        "repo.fingerprint",
        json!({ "repo": path, "tracked": ["a.txt"], "untracked": ["b c.txt"] }),
    )["token"]
        .as_str()
        .unwrap()
        .to_string();
    let same = client.call(
        "repo.fingerprint",
        json!({ "repo": path, "tracked": ["a.txt"], "untracked": ["b c.txt"] }),
    );
    assert_eq!(same["token"], token.as_str());
    std::fs::write(repo.join("b c.txt"), "changed").unwrap();
    let content = json!({ "content": {
        "tracked": ["a.txt"], "untracked": ["b c.txt"], "token": token } });
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "paths": ["a.txt"], "expect": content }),
    );
    assert_eq!(outcome(&op), "changed");
    assert!(staged(&repo).is_empty());

    // 没成：记下 git 的原话
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "paths": ["nope.txt"] }),
    );
    assert_eq!(outcome(&op), "failed");
    let step = &op.items[0].steps[0];
    assert_ne!(step.code, Some(0));
    assert!(step.stderr.contains("nope.txt"), "{step:?}");

    // 路径多的从标准输入给，写法里照样列出来
    let names: Vec<String> = (0..10).map(|n| format!("f{n}.txt")).collect();
    for name in &names {
        std::fs::write(repo.join(name), "x").unwrap();
    }
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "paths": names }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(
        op.items[0].steps[0]
            .command
            .starts_with("git add -A -- f0.txt f1.txt")
    );
    assert_eq!(staged(&repo).len(), 10);

    // 参数不对：报错，不起操作
    let id = client.send("repo.index.stage", json!({ "paths": ["a"] }), &[]);
    let (response, _) = client.next();
    assert_eq!(response.id, id);
    assert!(response.error.is_some());
    // 空的路径列表不当成全部
    let (_, op) = write(
        &mut client,
        "repo.index.stage",
        json!({ "repo": path, "paths": [] }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());
}

/// 暂存区里这个文件的内容。
fn indexed(dir: &Path, file: &str) -> String {
    git(dir, &["show", &format!(":{file}")])
}

pub(super) fn read(dir: &Path, file: &str) -> String {
    std::fs::read_to_string(dir.join(file)).unwrap_or_default()
}

/// 补丁里这一块中内容是 `text` 的那一行（去掉开头的 `+`、`-`、空格比）。
fn line_of(patch: &[u8], text: &str) -> (usize, usize) {
    let files = fr_core::patch::parse(patch);
    for (h, hunk) in files[0].hunks.iter().enumerate() {
        for (l, line) in hunk.lines.iter().enumerate() {
            if line.content == text.as_bytes() {
                return (h, l);
            }
        }
    }
    panic!("补丁里没有 {text}");
}

#[test]
fn 写_丢弃能撤销_按行暂存和丢弃_提交() {
    let dir = TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@e"]);
    // 不随这台电脑的设置换行（Windows 上全局常设 autocrlf）
    git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("a.txt"), "1\n2\n3\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "1"]);
    std::fs::write(repo.join("a.txt"), "1\nX\n3\nY\n").unwrap();
    std::fs::create_dir_all(repo.join("d")).unwrap();
    std::fs::write(repo.join("d/x.txt"), "x").unwrap();

    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let path = repo.to_string_lossy().to_string();

    // 丢弃：已跟踪的放回去，未跟踪的目录连里面的删掉；先存了一份
    let (_, op) = write(
        &mut client,
        "repo.index.discard",
        json!({ "repo": path, "tracked": ["a.txt"], "untracked": ["d/"] }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\n2\n3\n");
    assert!(!repo.join("d").exists());
    let record = op.items[0].data.as_ref().unwrap()["overwritten"].clone();
    assert_eq!(record["files"], json!(["a.txt", "d/x.txt"]));
    // 撤销：放回丢弃前的样子
    let undo = json!({ "repo": path, "record": record });
    let (_, op) = write(&mut client, "repo.undo.overwrite", undo.clone());
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\nX\n3\nY\n");
    assert_eq!(read(&repo, "d/x.txt"), "x");
    assert!(
        op.items[0]
            .steps
            .iter()
            .any(|s| s.command == "restore a.txt")
    );
    // 再撤销一次：文件已经不是丢弃后的样子了，不动
    let (_, op) = write(&mut client, "repo.undo.overwrite", undo);
    assert_eq!(outcome(&op), "changed");
    assert!(op.items[0].message.as_deref().unwrap().contains("a.txt"));
    std::fs::remove_dir_all(repo.join("d")).unwrap();

    // 已跟踪的加上 9 个以上未跟踪的一起丢弃：clean 不认 --pathspec-from-file，分开写在命令行上；
    // 名字里的 [ 照字面认（不当通配符，不连带别的文件）
    let names: Vec<String> = (0..12).map(|n| format!("n[{n}].txt")).collect();
    for name in &names {
        std::fs::write(repo.join(name), "n").unwrap();
    }
    std::fs::write(repo.join("n1.txt"), "keep").unwrap();
    let ask = json!({ "repo": path, "tracked": ["a.txt"], "untracked": names });
    let (_, op) = write(&mut client, "repo.index.discard", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\n2\n3\n");
    assert!(names.iter().all(|name| !repo.join(name).exists()));
    assert_eq!(read(&repo, "n1.txt"), "keep");
    let record = op.items[0].data.as_ref().unwrap()["overwritten"].clone();
    let (_, op) = write(
        &mut client,
        "repo.undo.overwrite",
        json!({ "repo": path, "record": record }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\nX\n3\nY\n");
    assert!(names.iter().all(|name| read(&repo, name) == "n"));
    for name in names.iter().chain(["n1.txt".to_string()].iter()) {
        std::fs::remove_file(repo.join(name)).unwrap();
    }

    // 按行暂存：只暂存 2 改成 X 的那两行
    let id = client.send(
        "repo.diff",
        json!({ "repo": path, "to": "worktree", "paths": ["a.txt"] }),
        &[],
    );
    let (response, patch) = client.next();
    assert_eq!(response.id, id);
    let rev = response.result.unwrap()["rev"]
        .as_str()
        .unwrap()
        .to_string();
    let (removed, added) = (line_of(&patch, "2"), line_of(&patch, "X"));
    let apply = |rev: &str, action: &str, lines: Vec<(usize, usize)>| {
        json!({ "repo": path, "action": action, "to": "worktree", "paths": ["a.txt"],
                "rev": rev, "lines": lines })
    };
    let (_, op) = write(
        &mut client,
        "repo.index.apply",
        apply(&rev, "stage", vec![removed, added]),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(indexed(&repo, "a.txt"), "1\nX\n3\n");
    // 改动已经变了：不做
    let (_, op) = write(
        &mut client,
        "repo.index.apply",
        apply(&rev, "stage", vec![removed]),
    );
    assert_eq!(outcome(&op), "changed");
    // 丢弃剩下的那一行（Y），能撤销
    let id = client.send(
        "repo.diff",
        json!({ "repo": path, "to": "worktree", "paths": ["a.txt"] }),
        &[],
    );
    let (response, patch) = client.next();
    assert_eq!(response.id, id);
    let rev = response.result.unwrap()["rev"]
        .as_str()
        .unwrap()
        .to_string();
    let y = line_of(&patch, "Y");
    let (_, op) = write(
        &mut client,
        "repo.index.apply",
        apply(&rev, "discard", vec![y]),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\nX\n3\n");
    assert!(op.items[0].data.as_ref().unwrap()["overwritten"].is_object());

    // 提交：暂存的和审过的不一样就不提交
    let status = fr_core::status::parse(
        git(
            &repo,
            &[
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--untracked-files=no",
            ],
        )
        .as_bytes(),
    );
    let staged = fr_core::write::staged_digest(status.head.as_deref(), status.entries.iter());
    let (_, op) = write(
        &mut client,
        "repo.commit.create",
        json!({ "repo": path, "message": "two", "expect": { "staged": "0" } }),
    );
    assert_eq!(outcome(&op), "changed");
    // 钩子没通过：记下它说的话
    let hook = repo.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho hook-said >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ask = json!({ "repo": path, "message": "two", "expect": { "staged": staged } });
    let (_, op) = write(&mut client, "repo.commit.create", ask.clone());
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps[0].stderr.contains("hook-said"), "{op:?}");
    // 跳过钩子
    let mut skip = ask;
    skip["no_verify"] = json!(true);
    let (_, op) = write(&mut client, "repo.commit.create", skip);
    assert_eq!(outcome(&op), "done", "{op:?}");
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(op.items[0].data.as_ref().unwrap()["id"], head.as_str());
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]).trim(), "two");
    // 修改上次提交
    std::fs::remove_file(&hook).unwrap();
    let (_, op) = write(
        &mut client,
        "repo.commit.create",
        json!({ "repo": path, "message": "two again\n\nbody", "amend": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%B"]).trim(),
        "two again\n\nbody"
    );
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%s", "HEAD~1"]).trim(),
        "1"
    );
    // 没写说明
    let (_, op) = write(
        &mut client,
        "repo.commit.create",
        json!({ "repo": path, "message": " " }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());
}

/// 贮藏列表的说明（新的在前）。
pub(super) fn stash_list(dir: &Path) -> Vec<String> {
    let text = git(dir, &["stash", "list", "--format=%gs"]);
    text.lines().map(str::to_string).collect()
}

pub(super) fn data(op: &Operation) -> Value {
    op.items[0].data.clone().unwrap_or_default()
}

#[test]
fn 写_分支_贮藏着切换_标签_贮藏() {
    let dir = TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@e"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    std::fs::write(repo.join("a.txt"), "1\n").unwrap();
    std::fs::write(repo.join("b.txt"), "1\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "1"]);

    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let path = repo.to_string_lossy().to_string();
    let branch = |dir: &Path| git(dir, &["branch", "--show-current"]).trim().to_string();

    // 新建分支，不切过去
    let (_, op) = write(
        &mut client,
        "repo.branch.create",
        json!({ "repo": path, "name": "feature" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(op.items[0].steps[0].command, "git branch feature");
    assert_eq!(branch(&repo), "main");

    // 带着改动切过去：暂存的还是暂存的，自动贮藏用完删掉
    std::fs::write(repo.join("a.txt"), "staged\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    std::fs::write(repo.join("b.txt"), "changed\n").unwrap();
    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    let (_, op) = write(
        &mut client,
        "repo.branch.checkout",
        json!({ "repo": path, "target": "feature", "stash": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(data(&op)["restore"], "done");
    assert_eq!(branch(&repo), "feature");
    assert_eq!(staged(&repo), ["a.txt"]);
    assert_eq!(read(&repo, "b.txt"), "changed\n");
    assert_eq!(read(&repo, "new.txt"), "new\n");
    assert!(stash_list(&repo).is_empty(), "{:?}", stash_list(&repo));

    // 没切成：改动照样放回去，报错里先是 git 的原话
    let (_, op) = write(
        &mut client,
        "repo.branch.checkout",
        json!({ "repo": path, "target": "nope", "stash": true }),
    );
    assert_eq!(outcome(&op), "failed");
    let message = op.items[0].message.clone().unwrap();
    assert!(message.contains("nope"), "{message}");
    assert_eq!(branch(&repo), "feature");
    assert_eq!(staged(&repo), ["a.txt"]);
    assert_eq!(read(&repo, "new.txt"), "new\n");
    assert!(stash_list(&repo).is_empty());

    // 贮藏起来；没有改动时说没存下东西
    let (_, op) = write(
        &mut client,
        "repo.stash.push",
        json!({ "repo": path, "message": "wip", "include_untracked": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(data(&op)["saved"], true);
    assert!(!repo.join("new.txt").exists());
    let (_, op) = write(&mut client, "repo.stash.push", json!({ "repo": path }));
    assert_eq!(data(&op)["saved"], false);

    // 放回有冲突：切换本身成了，贮藏留着
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("b.txt"), "main side\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "main b"]);
    std::fs::write(repo.join("b.txt"), "mine\n").unwrap();
    let (_, op) = write(
        &mut client,
        "repo.branch.checkout",
        json!({ "repo": path, "target": "feature", "stash": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(data(&op)["restore"], "conflict", "{op:?}");
    assert_eq!(branch(&repo), "feature");
    assert_eq!(stash_list(&repo).len(), 2);
    git(&repo, &["checkout", "-q", "-f", "feature"]);

    // 改名：同一个提交，说明换了，排在最前面
    let target = git(&repo, &["rev-parse", "stash@{1}"]).trim().to_string();
    let revs = json!({ "revs": [{ "rev": "stash@{1}", "id": target }] });
    let (_, op) = write(
        &mut client,
        "repo.stash.rename",
        json!({ "repo": path, "stash": "stash@{1}", "message": "On feature: renamed",
                "expect": revs }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(stash_list(&repo)[0], "On feature: renamed");
    assert_eq!(git(&repo, &["rev-parse", "stash@{0}"]).trim(), target);
    assert_eq!(stash_list(&repo).len(), 2);

    // 编号已经指向别的了：不删
    let (_, op) = write(
        &mut client,
        "repo.stash.drop",
        json!({ "repo": path, "stash": "stash@{1}", "expect": revs }),
    );
    assert_eq!(outcome(&op), "changed");
    let (_, op) = write(
        &mut client,
        "repo.stash.drop",
        json!({ "repo": path, "stash": "stash@{1}" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(stash_list(&repo), ["On feature: renamed"]);
    // 编号写法不对
    let (_, op) = write(
        &mut client,
        "repo.stash.apply",
        json!({ "repo": path, "stash": "--index" }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 应用（留着）、弹出（删掉）
    let (_, op) = write(
        &mut client,
        "repo.stash.apply",
        json!({ "repo": path, "stash": "stash@{0}" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "new.txt"), "new\n");
    assert_eq!(stash_list(&repo).len(), 1);
    git(&repo, &["reset", "-q", "--hard"]);
    git(&repo, &["clean", "-fdq"]);
    let (_, op) = write(
        &mut client,
        "repo.stash.pop",
        json!({ "repo": path, "stash": "stash@{0}" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(stash_list(&repo).is_empty());

    // 只贮藏几个文件，再转成分支
    let (_, op) = write(
        &mut client,
        "repo.stash.push",
        json!({ "repo": path, "paths": ["b.txt"] }),
    );
    assert_eq!(data(&op)["saved"], true, "{op:?}");
    assert_eq!(read(&repo, "new.txt"), "new\n");
    let (_, op) = write(
        &mut client,
        "repo.stash.branch",
        json!({ "repo": path, "stash": "stash@{0}", "branch": "from-stash" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(branch(&repo), "from-stash");
    assert_eq!(read(&repo, "b.txt"), "changed\n");
    assert!(stash_list(&repo).is_empty());
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "side"]);

    // 改名、删分支：没合并的不强制删不掉
    let (_, op) = write(
        &mut client,
        "repo.branch.rename",
        json!({ "repo": path, "from": "feature", "to": "feature2" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    git(&repo, &["checkout", "-q", "main"]);
    let (_, op) = write(
        &mut client,
        "repo.branch.delete",
        json!({ "repo": path, "names": ["from-stash"] }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps[0].stderr.contains("from-stash"), "{op:?}");
    let (_, op) = write(
        &mut client,
        "repo.branch.delete",
        json!({ "repo": path, "names": ["from-stash", "feature2"], "force": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(
        git(&repo, &["branch", "--format=%(refname:short)"]).trim(),
        "main"
    );
    // 以 - 开头的名字不交给 git
    let (_, op) = write(
        &mut client,
        "repo.branch.create",
        json!({ "repo": path, "name": "-f" }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 标签：轻量的、附注的，删掉
    let head = git(&repo, &["rev-parse", "HEAD"]).trim().to_string();
    let (_, op) = write(
        &mut client,
        "repo.tag.create",
        json!({ "repo": path, "name": "v1", "target": head }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    let (_, op) = write(
        &mut client,
        "repo.tag.create",
        json!({ "repo": path, "name": "v2", "target": head, "message": "说明" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(git(&repo, &["cat-file", "-t", "v1"]).trim(), "commit");
    assert_eq!(git(&repo, &["cat-file", "-t", "v2"]).trim(), "tag");
    let (_, op) = write(
        &mut client,
        "repo.tag.delete",
        json!({ "repo": path, "names": ["v1", "v2"] }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(git(&repo, &["tag"]).trim().is_empty());
}

#[test]
fn 写_工作树_远程_作者_忽略() {
    let dir = TempDir::new();
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@e"]);
    std::fs::write(repo.join("a.txt"), "1\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "1"]);
    let origin = dir.0.join("origin.git");
    let origin_path = origin.to_string_lossy().to_string();
    git(&dir.0, &["init", "-q", "--bare", &origin_path]);
    git(&repo, &["push", "-q", &origin_path, "main"]);

    let (terms, _) = fake_registry();
    let shared = Shared::with_dirs(
        terms,
        None,
        "1.0.0-abc".into(),
        dir.0.clone(),
        Workspaces::new(dir.0.join("workspaces.json")),
    );
    let mut client = connect(&shared);
    let path = repo.to_string_lossy().to_string();

    // 工作树：从 main 新建分支建一个，锁上、解锁、删掉
    let tree = dir.0.join("tree one");
    let tree_path = tree.to_string_lossy().to_string();
    let (_, op) = write(
        &mut client,
        "repo.worktree.create",
        json!({ "repo": path, "path": tree_path, "new_branch": "wt", "base": "main" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    // 建在哪：照 git 列出来的写法
    let made = data(&op)["path"].as_str().unwrap().to_string();
    assert!(Path::new(&made).ends_with("tree one"), "{made}");
    assert_eq!(git(&tree, &["branch", "--show-current"]).trim(), "wt");
    let locked = |repo: &Path| git(repo, &["worktree", "list", "--porcelain"]).contains("\nlocked");
    let (_, op) = write(
        &mut client,
        "repo.worktree.lock",
        json!({ "repo": path, "path": tree_path, "lock": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(locked(&repo));
    let (_, op) = write(
        &mut client,
        "repo.worktree.lock",
        json!({ "repo": path, "path": tree_path, "lock": false }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!locked(&repo));
    // 有改动时不强制删不掉
    std::fs::write(tree.join("a.txt"), "dirty\n").unwrap();
    let (_, op) = write(
        &mut client,
        "repo.worktree.delete",
        json!({ "repo": path, "path": tree_path }),
    );
    assert_eq!(outcome(&op), "failed");
    // 还有会话开在里面（会话页、别的窗口开的）：强制也不删，同会话页的「移除」
    let mut opener = connect(&shared);
    let open = json!({ "key": tree_path, "cwd": tree_path, "cols": 20, "rows": 4 });
    opener.send("term.open", open, &[]);
    let opened: fr_core::protocol::TermOpened =
        serde_json::from_value(opener.next().0.result.unwrap()).unwrap();
    let delete = json!({ "repo": path, "path": tree_path, "force": true });
    client.send("repo.worktree.delete", delete.clone(), &[]);
    let refused = client.next().0.error.expect("有会话时不删");
    assert!(refused.message.contains("仍有会话"), "{}", refused.message);
    assert!(tree.exists());
    client.call("session.close", json!({ "id": opened.term }));
    let (_, op) = write(&mut client, "repo.worktree.delete", delete);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!tree.exists());
    // 检出已有的分支建一个，目录删了以后清掉记录
    let (_, op) = write(
        &mut client,
        "repo.worktree.create",
        json!({ "repo": path, "path": tree_path, "branch": "wt" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    std::fs::remove_dir_all(&tree).unwrap();
    let (_, op) = write(&mut client, "repo.worktree.prune", json!({ "repo": path }));
    assert_eq!(outcome(&op), "done", "{op:?}");
    let list = git(&repo, &["worktree", "list", "--porcelain"]);
    assert_eq!(list.matches("worktree ").count(), 1, "{list}");

    // 远程：添加并获取，设上游，改地址（连推送地址一起），删掉
    let (_, op) = write(
        &mut client,
        "repo.remote.create",
        json!({ "repo": path, "name": "origin", "url": origin_path, "fetch": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    let steps = &op.items[0].steps;
    assert!(
        steps[1].net && steps[1].command == "git fetch --progress origin",
        "{steps:?}"
    );
    let (_, op) = write(
        &mut client,
        "repo.branch.upstream",
        json!({ "repo": path, "upstream": "origin/main" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    let upstream = git(&repo, &["rev-parse", "--abbrev-ref", "main@{upstream}"]);
    assert_eq!(upstream.trim(), "origin/main");
    git(&repo, &["config", "remote.origin.pushurl", "elsewhere"]);
    let (_, op) = write(
        &mut client,
        "repo.remote.update",
        json!({ "repo": path, "name": "origin", "url": "other", "clear_push": true }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(git(&repo, &["config", "remote.origin.url"]).trim(), "other");
    let push = fr_core::git::run(&repo, &["config", "remote.origin.pushurl"]);
    assert!(push.is_err() || push.unwrap().is_empty());
    let (_, op) = write(
        &mut client,
        "repo.remote.delete",
        json!({ "repo": path, "name": "origin" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(git(&repo, &["remote"]).trim().is_empty());

    // 作者（只写这个仓库的，测试不碰全局配置）
    let (_, op) = write(
        &mut client,
        "repo.ident.set",
        json!({ "repo": path, "name": "某人", "email": "x@example.com" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(git(&repo, &["config", "user.name"]).trim(), "某人");
    assert_eq!(
        git(&repo, &["config", "user.email"]).trim(),
        "x@example.com"
    );

    // 忽略：原来最后一行没换行的先补上；通配符按字面
    std::fs::write(repo.join(".gitignore"), "*.log").unwrap();
    let (_, op) = write(
        &mut client,
        "repo.ignore.add",
        json!({ "repo": path, "path": "build [1]/" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, ".gitignore"), "*.log\n/build \\[1\\]/\n");
    assert_eq!(
        op.items[0].steps[0].command,
        "echo '/build \\[1\\]/' >> .gitignore"
    );
    let (_, op) = write(
        &mut client,
        "repo.ignore.add",
        json!({ "repo": path, "path": "out.txt" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(
        read(&repo, ".gitignore"),
        "*.log\n/build \\[1\\]/\n/out.txt\n"
    );
    // 是目录（不是普通文件）时不写
    std::fs::remove_file(repo.join(".gitignore")).unwrap();
    std::fs::create_dir_all(repo.join(".gitignore")).unwrap();
    let (_, op) = write(
        &mut client,
        "repo.ignore.add",
        json!({ "repo": path, "path": "x" }),
    );
    assert_eq!(outcome(&op), "failed");
    assert_ne!(op.items[0].steps[0].code, Some(0));
}

/// 新建一个仓库（作者、换行设好），第一个提交里放 `files`；连上一个 kuaid：（仓库，路径，常驻的，连接）。
pub(super) fn setup(
    dir: &TempDir,
    files: &[(&str, &str)],
) -> (PathBuf, String, Arc<Shared>, Client) {
    let repo = dir.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@e"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    for (name, text) in files {
        std::fs::write(repo.join(name), text).unwrap();
    }
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "1"]);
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
    (repo, path, shared, client)
}

/// 在 `branch` 上提交：写好文件再提交，回新提交。
pub(super) fn commit_on(
    repo: &Path,
    branch: &str,
    file: &str,
    text: &str,
    subject: &str,
) -> String {
    git(repo, &["checkout", "-q", branch]);
    std::fs::write(repo.join(file), text).unwrap();
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", subject]);
    head(repo)
}

pub(super) fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"]).trim().to_string()
}

pub(super) fn subject(repo: &Path, rev: &str) -> String {
    git(repo, &["log", "-1", "--format=%s", rev])
        .trim()
        .to_string()
}

#[test]
fn 写_合并_继续_中止_挑拣_还原_重置() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    git(&repo, &["branch", "feature"]);
    commit_on(&repo, "feature", "b.txt", "b\n", "f1");
    commit_on(&repo, "main", "a.txt", "2\n", "m2");

    // 合并：生成合并提交；再合一次已经包含
    let merge = |rev: &str| json!({ "repo": path, "rev": rev });
    let (_, op) = write(&mut client, "repo.merge", merge("feature"));
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(data(&op)["result"], "merged");
    assert_eq!(data(&op)["head"], head(&repo).as_str());
    let (_, op) = write(&mut client, "repo.merge", merge("feature"));
    assert_eq!(data(&op)["result"], "up_to_date", "{op:?}");

    // 先不提交：停在提交前，继续时写上说明
    git(&repo, &["branch", "f2"]);
    commit_on(&repo, "f2", "c.txt", "c\n", "f2");
    git(&repo, &["checkout", "-q", "main"]);
    let (_, op) = write(
        &mut client,
        "repo.merge",
        json!({ "repo": path, "rev": "f2", "no_commit": true }),
    );
    assert_eq!(data(&op)["result"], "stopped", "{op:?}");
    // 停着的不是变基：不做
    let (_, op) = write(
        &mut client,
        "repo.op.continue",
        json!({ "repo": path, "op": "rebase" }),
    );
    assert_eq!(outcome(&op), "changed");
    // 停着时要求没有停在一半的操作的写不做
    let idle =
        json!({ "repo": path, "target": "HEAD", "mode": "keep", "expect": { "idle": true } });
    let (_, op) = write(&mut client, "repo.reset", idle);
    assert_eq!(outcome(&op), "changed");
    let (_, op) = write(
        &mut client,
        "repo.op.continue",
        json!({ "repo": path, "op": "merge", "message": "合并 f2" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD"), "合并 f2");

    // 压缩合并：放进暂存区
    git(&repo, &["branch", "f3"]);
    commit_on(&repo, "f3", "d.txt", "d\n", "f3");
    git(&repo, &["checkout", "-q", "main"]);
    let (_, op) = write(
        &mut client,
        "repo.merge",
        json!({ "repo": path, "rev": "f3", "mode": "squash" }),
    );
    assert_eq!(data(&op)["result"], "squashed", "{op:?}");
    assert_eq!(staged(&repo), ["d.txt"]);
    git(&repo, &["commit", "-q", "-m", "f3 squashed"]);

    // 有冲突：停下，记下停着的操作；合并不能跳过；中止回到原样
    let before = head(&repo);
    git(&repo, &["branch", "c1", "HEAD~1"]);
    commit_on(&repo, "c1", "a.txt", "c\n", "c1");
    commit_on(&repo, "main", "a.txt", "m\n", "m3");
    let before_conflict = head(&repo);
    assert_ne!(before, before_conflict);
    let (_, op) = write(&mut client, "repo.merge", merge("c1"));
    assert_eq!(outcome(&op), "failed");
    assert_eq!(
        op.items[0].in_progress,
        Some(fr_core::state::InProgress::Merge)
    );
    let (_, op) = write(
        &mut client,
        "repo.op.skip",
        json!({ "repo": path, "op": "merge" }),
    );
    assert_eq!(outcome(&op), "failed");
    let (_, op) = write(
        &mut client,
        "repo.op.abort",
        json!({ "repo": path, "op": "merge" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(head(&repo), before_conflict);
    assert_eq!(read(&repo, "a.txt"), "m\n");

    // 挑拣、还原
    let picked = commit_on(&repo, "c1", "p.txt", "p\n", "p1");
    git(&repo, &["checkout", "-q", "main"]);
    let (_, op) = write(
        &mut client,
        "repo.cherry_pick",
        json!({ "repo": path, "ids": [picked] }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "p.txt"), "p\n");
    let (_, op) = write(
        &mut client,
        "repo.revert",
        json!({ "repo": path, "ids": [head(&repo)] }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!repo.join("p.txt").exists());
    let (_, op) = write(
        &mut client,
        "repo.revert",
        json!({ "repo": path, "ids": ["-n"] }),
    );
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 重置：连别的分支一起挪回去；那个分支已经被动过就不改
    let now = head(&repo);
    git(&repo, &["branch", "other", &now]);
    let back = json!({ "repo": path, "target": before_conflict, "mode": "keep",
        "refs": [["refs/heads/other", before_conflict, now]],
        "expect": { "head": { "branch": "refs/heads/main", "id": now }, "idle": true } });
    let (_, op) = write(&mut client, "repo.reset", back);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(head(&repo), before_conflict);
    assert_eq!(git(&repo, &["rev-parse", "other"]).trim(), before_conflict);
    let wrong = json!({ "repo": path, "target": now, "mode": "soft",
        "refs": [["refs/heads/other", now, "0".repeat(40)]] });
    let (_, op) = write(&mut client, "repo.reset", wrong);
    assert_eq!(outcome(&op), "changed");
    assert_eq!(head(&repo), before_conflict);
    assert_eq!(git(&repo, &["rev-parse", "other"]).trim(), before_conflict);
}

#[test]
fn 写_变基_整理_并入之前的提交() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    git(&repo, &["branch", "topic"]);
    commit_on(&repo, "main", "m.txt", "m\n", "m1");
    commit_on(&repo, "topic", "t.txt", "t\n", "t1");

    // 变基：工作区的改动先收起来、做完放回
    std::fs::write(repo.join("a.txt"), "dirty\n").unwrap();
    let (_, op) = write(
        &mut client,
        "repo.rebase",
        json!({ "repo": path, "onto": "refs/heads/main" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD~1"), "m1");
    assert_eq!(read(&repo, "a.txt"), "dirty\n");
    assert_eq!(data(&op)["head"], head(&repo).as_str());
    git(&repo, &["checkout", "-q", "a.txt"]);

    // 有冲突：停下；解决后继续
    commit_on(&repo, "main", "t.txt", "main side\n", "m2");
    git(&repo, &["checkout", "-q", "topic"]);
    let (_, op) = write(
        &mut client,
        "repo.rebase",
        json!({ "repo": path, "onto": "refs/heads/main" }),
    );
    assert_eq!(outcome(&op), "failed");
    assert_eq!(
        op.items[0].in_progress,
        Some(fr_core::state::InProgress::Rebase)
    );
    assert!(op.items[0].rebase.is_some(), "{op:?}");
    std::fs::write(repo.join("t.txt"), "both\n").unwrap();
    git(&repo, &["add", "t.txt"]);
    let (_, op) = write(
        &mut client,
        "repo.op.continue",
        json!({ "repo": path, "op": "rebase" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(op.items[0].rebase.is_none());
    assert_eq!(read(&repo, "t.txt"), "both\n");

    // 整理：改说明、丢掉一个；确认后又提交了就不做
    let base = head(&repo);
    let c1 = commit_on(&repo, "topic", "x.txt", "1\n", "x1");
    let c2 = commit_on(&repo, "topic", "y.txt", "1\n", "y1");
    let c3 = commit_on(&repo, "topic", "z.txt", "1\n", "z1");
    let items = json!([
        { "id": c1, "action": { "reword": "x 改过" } },
        { "id": c2, "action": "drop" },
        { "id": c3, "action": "pick" },
    ]);
    let curate = |original: Vec<&str>| json!({ "repo": path, "base": base, "items": items, "original": original });
    let (_, op) = write(&mut client, "repo.rebase.curate", curate(vec![&c2, &c1]));
    assert_eq!(outcome(&op), "changed");
    let (_, op) = write(
        &mut client,
        "repo.rebase.curate",
        curate(vec![&c3, &c2, &c1]),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD"), "z1");
    assert_eq!(subject(&repo, "HEAD~1"), "x 改过");
    assert!(!repo.join("y.txt").exists());

    // 停下修改：按清单停下（退出码 0），继续做完
    let top = head(&repo);
    let x = git(&repo, &["rev-parse", "HEAD~1"]).trim().to_string();
    let items = json!([{ "id": x, "action": "edit" }, { "id": top, "action": "pick" }]);
    let ask = json!({ "repo": path, "base": base, "items": items, "original": [top, x] });
    let (_, op) = write(&mut client, "repo.rebase.curate", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    let paused = op.items[0].rebase.clone().expect("停下了");
    assert!(paused.curating && paused.amend.is_some(), "{paused:?}");
    // 停着时做的普通写（丢弃）不带变基状态（不是这次停下的），撤销记录照常给
    std::fs::write(repo.join("x.txt"), "scratch\n").unwrap();
    let ask = json!({ "repo": path, "tracked": ["x.txt"], "untracked": [] });
    let (_, op) = write(&mut client, "repo.index.discard", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(op.items[0].rebase.is_none(), "{op:?}");
    assert!(data(&op)["overwritten"].is_object(), "{op:?}");
    let (_, op) = write(
        &mut client,
        "repo.op.continue",
        json!({ "repo": path, "op": "rebase" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(op.items[0].rebase.is_none(), "{op:?}");
    assert_eq!(head(&repo), top);

    // 清单不对：不做
    let bad = json!({ "repo": path, "base": base, "items": [{ "id": top, "action": "drop" }],
        "original": [top] });
    let (_, op) = write(&mut client, "repo.rebase.curate", bad);
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 并入之前的提交：暂存的改动进了 x 改过 那个提交
    std::fs::write(repo.join("x.txt"), "2\n").unwrap();
    git(&repo, &["add", "x.txt"]);
    let target = git(&repo, &["rev-parse", "HEAD~1"]).trim().to_string();
    let (_, op) = write(
        &mut client,
        "repo.commit.fixup",
        json!({ "repo": path, "target": target }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD~1"), "x 改过");
    assert_eq!(git(&repo, &["show", "HEAD~1:x.txt"]), "2\n");
    assert!(staged(&repo).is_empty());
}

#[test]
fn 写_冲突_补丁_恢复文件() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n"), ("b.txt", "1\n")]);
    git(&repo, &["branch", "side"]);
    commit_on(&repo, "side", "a.txt", "side\n", "s1");
    commit_on(&repo, "main", "a.txt", "main\n", "m1");
    let conflicted =
        |repo: &Path| !git(repo, &["diff", "--name-only", "--diff-filter=U"]).is_empty();

    // 取一边；恢复成冲突；合并编辑器的结果写回去
    let merged = fr_core::git::run(&repo, &["merge", "-q", "side"]);
    assert!(merged.is_err());
    let (_, op) = write(
        &mut client,
        "repo.conflict.take",
        json!({ "repo": path, "path": "a.txt", "side": "theirs" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "side\n");
    assert!(!conflicted(&repo));
    let (_, op) = write(
        &mut client,
        "repo.conflict.reopen",
        json!({ "repo": path, "path": "a.txt" }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(conflicted(&repo));
    assert!(read(&repo, "a.txt").contains("<<<<<<<"));
    // 全部暂存（两种）不带冲突的文件，别的照暂存
    std::fs::write(repo.join("b.txt"), "2\n").unwrap();
    for tracked_only in [true, false] {
        let all = json!({ "repo": path, "tracked_only": tracked_only });
        let (_, op) = write(&mut client, "repo.index.stage", all);
        assert_eq!(outcome(&op), "done", "{op:?}");
        assert!(conflicted(&repo), "{op:?}");
        assert_eq!(indexed(&repo, "b.txt"), "2\n");
        git(&repo, &["restore", "--staged", "b.txt"]);
    }
    std::fs::write(repo.join("b.txt"), "1\n").unwrap();
    let hash = git(&repo, &["hash-object", "--no-filters", "--", "a.txt"])
        .trim()
        .to_string();
    let save = json!({ "repo": path, "path": "a.txt", "hash": "0".repeat(40) });
    let (_, op) = write_with(&mut client, "repo.conflict.save", save, b"both\n");
    assert_eq!(outcome(&op), "changed");
    // 外部合并工具的结果：只写回，不标记为已解决
    let save = json!({ "repo": path, "path": "a.txt", "hash": hash, "write_only": true });
    let (_, op) = write_with(&mut client, "repo.conflict.save", save, b"tool\n");
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "tool\n");
    assert!(conflicted(&repo));
    let hash = git(&repo, &["hash-object", "--no-filters", "--", "a.txt"])
        .trim()
        .to_string();
    let save = json!({ "repo": path, "path": "a.txt", "hash": hash });
    let (_, op) = write_with(&mut client, "repo.conflict.save", save, b"both\n");
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "both\n");
    assert!(!conflicted(&repo));
    git(&repo, &["commit", "-q", "--no-edit"]);

    // 补丁作为提交应用；读不出来的不中止；合不上的中止、回到原样
    let patch = fr_core::git::run(&repo, &["format-patch", "-1", "--stdout", "side"]).unwrap();
    git(&repo, &["branch", "fresh", "HEAD~1"]);
    git(&repo, &["checkout", "-q", "fresh"]);
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let start = head(&repo);
    let am = json!({ "repo": path, "commits": true });
    let (_, op) = write_with(&mut client, "repo.patch.apply", am.clone(), &patch);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD"), "s1");
    assert_eq!(data(&op)["head"], head(&repo).as_str());
    let applied = head(&repo);
    let (_, op) = write_with(
        &mut client,
        "repo.patch.apply",
        am.clone(),
        b"not a patch\n",
    );
    assert_eq!(outcome(&op), "failed");
    assert_eq!(head(&repo), applied);
    let apply_dir = git(&repo, &["rev-parse", "--git-path", "rebase-apply"]);
    assert!(!repo.join(apply_dir.trim()).exists());
    git(&repo, &["reset", "-q", "--hard", &start]);
    commit_on(&repo, "fresh", "a.txt", "other\n", "o1");
    let before = head(&repo);
    let (_, op) = write_with(&mut client, "repo.patch.apply", am, &patch);
    assert_eq!(outcome(&op), "failed");
    assert!(
        op.items[0]
            .message
            .as_deref()
            .is_some_and(|text| !text.is_empty()),
        "{op:?}"
    );
    assert_eq!(head(&repo), before);
    let apply_dir = git(&repo, &["rev-parse", "--git-path", "rebase-apply"]);
    let apply_dir = repo.join(apply_dir.trim());
    assert!(!apply_dir.exists());
    // 终端里停着的 git am（git 的状态里认不出，目录在）：要求空闲的不做
    std::fs::create_dir_all(&apply_dir).unwrap();
    let idle = json!({ "repo": path, "commits": true, "expect": { "idle": true } });
    let (_, op) = write_with(&mut client, "repo.patch.apply", idle, &patch);
    assert_eq!(outcome(&op), "changed", "{op:?}");
    assert_eq!(head(&repo), before);
    // 没带 expect.idle 也不做，原来那个 am 不被中止
    let no_idle = json!({ "repo": path, "commits": true });
    let (_, op) = write_with(&mut client, "repo.patch.apply", no_idle, &patch);
    assert_eq!(outcome(&op), "changed", "{op:?}");
    assert!(op.items[0].steps.is_empty(), "{op:?}");
    assert!(apply_dir.exists());
    std::fs::remove_dir_all(&apply_dir).unwrap();

    // 只应用改动：能撤销
    let diff = fr_core::git::run(&repo, &["diff", "HEAD~1", "HEAD"]).unwrap();
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    let ask = json!({ "repo": path, "files": ["a.txt"] });
    let (_, op) = write_with(&mut client, "repo.patch.apply", ask, &diff);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "other\n");
    let record = data(&op)["overwritten"].clone();
    let (_, op) = write(
        &mut client,
        "repo.undo.overwrite",
        json!({ "repo": path, "record": record }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "a.txt"), "1\n");

    // 恢复文件：恢复成某个提交里的样子；那个版本里没有的删掉；都能撤销
    std::fs::write(repo.join("b.txt"), "edited\n").unwrap();
    let id = head(&repo);
    let restore = json!({ "repo": path, "path": "b.txt", "commit": id, "exists": true });
    let (_, op) = write(&mut client, "repo.file.restore", restore);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "b.txt"), "1\n");
    assert!(data(&op)["overwritten"].is_object());
    std::fs::write(repo.join("new.txt"), "n\n").unwrap();
    let remove = json!({ "repo": path, "path": "new.txt", "commit": id, "exists": false });
    let (_, op) = write(&mut client, "repo.file.restore", remove);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!repo.join("new.txt").exists());
    let record = data(&op)["overwritten"].clone();
    let (_, op) = write(
        &mut client,
        "repo.undo.overwrite",
        json!({ "repo": path, "record": record }),
    );
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "new.txt"), "n\n");
}

#[test]
fn 写_获取_拉取_推送_快进_克隆() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    let arg = |path: &Path| path.to_string_lossy().to_string();
    let remote = dir.0.join("remote.git");
    git(
        &dir.0,
        &["init", "-q", "--bare", "-b", "main", &arg(&remote)],
    );
    git(&repo, &["remote", "add", "origin", &arg(&remote)]);
    let ok = |op: &Operation| assert_eq!(outcome(op), "done", "{op:?}");

    // 推送：推到同名分支、设为上游；写法不对的一个都不推
    let push = json!({ "repo": path, "to": [{
        "remote": "origin", "refs": ["refs/heads/main:refs/heads/main"], "set_upstream": true }] });
    let (_, op) = write(&mut client, "repo.push", push);
    ok(&op);
    let upstream = |rev: &str| {
        git(&repo, &["rev-parse", "--abbrev-ref", rev])
            .trim()
            .to_string()
    };
    assert_eq!(upstream("main@{upstream}"), "origin/main");
    let bad = json!({ "repo": path, "to": [{ "remote": "origin", "refs": ["main"] }] });
    let (_, op) = write(&mut client, "repo.push", bad);
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 别人推了新提交：获取以后远程分支跟上；后台的不报进度，写法里不露出 -c
    let other = dir.0.join("other");
    git(&dir.0, &["clone", "-q", &arg(&remote), &arg(&other)]);
    git(&other, &["config", "user.name", "o"]);
    git(&other, &["config", "user.email", "o@e"]);
    git(&other, &["config", "core.autocrlf", "false"]);
    let o1 = commit_on(&other, "main", "b.txt", "o1\n", "o1");
    git(&other, &["push", "-q", "origin", "main"]);
    let (_, op) = write(&mut client, "repo.remote.fetch", json!({ "repo": path }));
    ok(&op);
    assert_eq!(git(&repo, &["rev-parse", "origin/main"]).trim(), o1);
    let quiet = json!({ "repo": path, "remote": "origin", "prune": true, "background": true });
    let (_, op) = write(&mut client, "repo.remote.fetch", quiet);
    ok(&op);
    assert_eq!(
        op.items[0].steps[0].command,
        "git fetch --quiet --prune -- origin"
    );

    // 只取一个提交（别的仓库来的合并请求）：哪个分支都没有它，远程分支、FETCH_HEAD 都不动
    let far = commit_on(&other, "main", "c.txt", "far\n", "far");
    git(&other, &["push", "-q", "origin", "HEAD:refs/pull/1/head"]);
    git(&other, &["reset", "-q", "--hard", "HEAD~1"]);
    let had = std::fs::read(repo.join(".git/FETCH_HEAD")).unwrap();
    let one = json!({ "repo": path, "remote": "origin", "commit": far });
    let (_, op) = write(&mut client, "repo.remote.fetch", one);
    ok(&op);
    assert_eq!(subject(&repo, &far), "far");
    assert_eq!(git(&repo, &["rev-parse", "origin/main"]).trim(), o1);
    assert_eq!(std::fs::read(repo.join(".git/FETCH_HEAD")).unwrap(), had);

    // 拉取：照配置合并（这里是快进），`data.head` 是做完的 HEAD
    let (_, op) = write(&mut client, "repo.branch.pull", json!({ "repo": path }));
    ok(&op);
    assert_eq!(head(&repo), o1);
    assert_eq!(data(&op)["head"], o1.as_str());

    // 分叉了：只快进的不动，变基的把本地提交接到上游后面
    let o2 = commit_on(&other, "main", "b.txt", "o2\n", "o2");
    git(&other, &["push", "-q", "origin", "main"]);
    let mine = commit_on(&repo, "main", "a.txt", "mine\n", "mine");
    let ff = json!({ "repo": path, "mode": "ff_only" });
    let (_, op) = write(&mut client, "repo.branch.pull", ff);
    assert_eq!(outcome(&op), "failed");
    assert_eq!(head(&repo), mine);
    let rebase = json!({ "repo": path, "mode": "rebase" });
    let (_, op) = write(&mut client, "repo.branch.pull", rebase);
    ok(&op);
    assert_eq!(subject(&repo, "HEAD"), "mine");
    assert_eq!(git(&repo, &["rev-parse", "HEAD~1"]).trim(), o2);

    // 上游在远程上没了：FETCH_HEAD 里没有要合并的，不合并；本地留着的旧跟踪分支也不拿来变基
    git(&other, &["push", "-q", "origin", "main:gone"]);
    let (_, op) = write(&mut client, "repo.remote.fetch", json!({ "repo": path }));
    ok(&op);
    git(&other, &["push", "-q", "origin", "--delete", "gone"]);
    git(&repo, &["config", "branch.main.merge", "refs/heads/gone"]);
    let before = head(&repo);
    let (_, op) = write(&mut client, "repo.branch.pull", json!({ "repo": path }));
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].message.is_some(), "{op:?}");
    assert_eq!(head(&repo), before);
    // 变基也不照留下的旧跟踪分支做
    let rebase = json!({ "repo": path, "mode": "rebase" });
    let (_, op) = write(&mut client, "repo.branch.pull", rebase);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(op.items[0].message.is_some(), "{op:?}");
    assert_eq!(head(&repo), before);
    git(&repo, &["config", "branch.main.merge", "refs/heads/main"]);

    // 快进不是当前的分支：落后的挪过去，再来一次已是最新；本地有新提交的、检出着的不动
    git(&other, &["branch", "side", &o2]);
    git(&other, &["push", "-q", "origin", "side"]);
    git(&repo, &["branch", "side", &o1]);
    let side = json!({ "repo": path, "name": "side", "remote": "origin", "branch": "side" });
    let (_, op) = write(&mut client, "repo.branch.fast_forward", side.clone());
    ok(&op);
    assert_eq!(data(&op)["result"], "fast_forwarded");
    assert_eq!(git(&repo, &["rev-parse", "side"]).trim(), o2);
    let (_, op) = write(&mut client, "repo.branch.fast_forward", side.clone());
    assert_eq!(data(&op)["result"], "up_to_date");
    git(&repo, &["branch", "-f", "side", &mine]);
    let (_, op) = write(&mut client, "repo.branch.fast_forward", side);
    assert_eq!(outcome(&op), "failed");
    assert_eq!(git(&repo, &["rev-parse", "side"]).trim(), mine);
    let current = json!({ "repo": path, "name": "main", "remote": "origin", "branch": "main" });
    let (_, op) = write(&mut client, "repo.branch.fast_forward", current);
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());

    // 强推带租约：远程不在说好的位置时拒绝，在就推
    let o3 = commit_on(&other, "main", "b.txt", "o3\n", "o3");
    git(&other, &["push", "-q", "origin", "main"]);
    let force = |id: &str| {
        json!({ "repo": path, "to": [{ "remote": "origin",
            "refs": ["refs/heads/main:refs/heads/main"],
            "lease": { "name": "refs/heads/main", "id": id } }] })
    };
    let (_, op) = write(&mut client, "repo.push", force(&o2));
    assert_eq!(outcome(&op), "failed");
    assert_eq!(git(&remote, &["rev-parse", "main"]).trim(), o3);
    let (_, op) = write(&mut client, "repo.push", force(&o3));
    ok(&op);
    assert_eq!(git(&remote, &["rev-parse", "main"]).trim(), head(&repo));

    // 删除远程分支
    let delete =
        json!({ "repo": path, "to": [{ "remote": "origin", "refs": [":refs/heads/side"] }] });
    let (_, op) = write(&mut client, "repo.push", delete);
    ok(&op);
    assert!(
        git(&remote, &["branch", "--list", "side"])
            .trim()
            .is_empty()
    );

    // 克隆：目标不空的不做；没成的不留目录
    let clones = dir.0.join("clones");
    let clone = |name: &str, url: &str| json!({ "parent": arg(&clones), "url": url, "name": name });
    let (_, op) = write(&mut client, "repo.clone", clone("c1", &arg(&remote)));
    ok(&op);
    assert!(data(&op)["root"].as_str().unwrap().ends_with("c1"));
    assert_eq!(head(&clones.join("c1")), head(&repo));
    let (_, op) = write(&mut client, "repo.clone", clone("c1", &arg(&remote)));
    assert_eq!(outcome(&op), "failed");
    assert!(op.items[0].steps.is_empty());
    let nowhere = arg(&dir.0.join("nowhere.git"));
    let (_, op) = write(&mut client, "repo.clone", clone("c2", &nowhere));
    assert_eq!(outcome(&op), "failed");
    assert!(!clones.join("c2").exists());
    let relative = json!({ "parent": "clones", "url": arg(&remote), "name": "c3" });
    let (_, op) = write(&mut client, "repo.clone", relative);
    assert_eq!(outcome(&op), "failed");

    // 自定义命令：在仓库根目录用 sh 跑，写法是命令本身；没成的记下退出码
    let custom = json!({ "repo": path, "command": "echo hi > out.txt" });
    let (_, op) = write(&mut client, "repo.custom.run", custom);
    ok(&op);
    assert_eq!(op.items[0].steps[0].command, "echo hi > out.txt");
    assert_eq!(read(&repo, "out.txt").trim(), "hi");
    let custom = json!({ "repo": path, "command": "exit 3" });
    let (_, op) = write(&mut client, "repo.custom.run", custom);
    assert_eq!(outcome(&op), "failed");
    assert_eq!(op.items[0].steps[0].code, Some(3));
}
