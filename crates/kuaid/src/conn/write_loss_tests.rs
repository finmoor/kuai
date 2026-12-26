//! 写仓库时不能悄悄弄丢东西：贮藏、没跟踪的文件、目录联接指向的目录、别处找不到的提交。

use super::tests::Client;
use super::write_tests::{
    commit_on, data, git, head, outcome, read, setup, stash_list, subject, write, write_with,
};
use crate::files::tests::TempDir;
use crate::junction::tests::link;
use fr_core::operation::Operation;
use serde_json::{Value, json};
use std::path::Path;

fn message(op: &Operation) -> &str {
    op.items[0].message.as_deref().unwrap_or_default()
}

/// 仓库外面的目录，里面有一个文件。
fn outside(dir: &TempDir) -> std::path::PathBuf {
    let out = dir.0.join("outside");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("keep.txt"), "keep").unwrap();
    out
}

fn kept(out: &Path) -> bool {
    std::fs::read_to_string(out.join("keep.txt")).is_ok_and(|text| text == "keep")
}

#[test]
fn 写_贮藏改名_别的几条都在() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    let stash = |n: usize| {
        std::fs::write(repo.join("a.txt"), format!("s{n}\n")).unwrap();
        git(&repo, &["stash", "push", "-q", "-m", &format!("s{n}")]);
    };
    let rename = |client: &mut _, n: usize, to: &str| {
        let ask = json!({ "repo": path, "stash": format!("stash@{{{n}}}"), "message": to });
        let (_, op) = write(client, "repo.stash.rename", ask);
        assert_eq!(outcome(&op), "done", "{op:?}");
    };
    // 只有一条
    stash(1);
    rename(&mut client, 0, "one");
    assert_eq!(stash_list(&repo), ["one"]);
    stash(2);
    stash(3);
    // 最前面那条
    rename(&mut client, 0, "three");
    assert_eq!(stash_list(&repo), ["three", "On main: s2", "one"]);
    // 后面的：放到最前面
    rename(&mut client, 2, "first");
    assert_eq!(stash_list(&repo), ["first", "three", "On main: s2"]);
    git(&repo, &["stash", "pop", "-q"]);
    assert_eq!(read(&repo, "a.txt"), "s1\n");
}

/// Windows 上有没跟踪的文件正被别的程序占着（读得了、删不了）：贮藏清到一半停下，都放回原样。
#[cfg(windows)]
#[test]
fn 写_贮藏时有文件被占着_放回原样() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n"), ("b.txt", "1\n")]);
    git(&repo, &["branch", "other"]);
    std::fs::write(repo.join("a.txt"), "staged\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    std::fs::write(repo.join("b.txt"), "changed\n").unwrap();
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    for file in ["aaa.txt", "open.log", "sub/note.md"] {
        std::fs::write(repo.join(file), file).unwrap();
    }
    let before = git(&repo, &["status", "--porcelain"]);
    // FILE_SHARE_READ | FILE_SHARE_WRITE：不让删
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(repo.join("open.log"))
        .unwrap();
    for (method, ask) in [
        (
            "repo.branch.checkout",
            json!({ "repo": path, "target": "other", "stash": true }),
        ),
        (
            "repo.stash.push",
            json!({ "repo": path, "include_untracked": true }),
        ),
    ] {
        let (_, op) = write(&mut client, method, ask);
        assert_eq!(outcome(&op), "failed", "{op:?}");
        assert!(message(&op).contains("改动已恢复到工作区"), "{op:?}");
        assert_eq!(git(&repo, &["status", "--porcelain"]), before);
        assert_eq!(read(&repo, "sub/note.md"), "sub/note.md");
        assert_eq!(read(&repo, "aaa.txt"), "aaa.txt");
        assert!(stash_list(&repo).is_empty());
    }
    drop(held);
    let ask = json!({ "repo": path, "target": "other", "stash": true });
    let (_, op) = write(&mut client, "repo.branch.checkout", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);
}

/// 已跟踪的文件换成了目录、目录联接，或者上级目录换成了文件：写回去会把占着位置的删掉，不做。
#[test]
fn 写_位置被别的东西占着的不写回() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n"), ("cur", "1\n")]);
    std::fs::create_dir_all(repo.join("conf")).unwrap();
    let base = commit_on(&repo, "main", "conf/x", "1\n", "2");
    let discard = |client: &mut _, tracked: Value, untracked: Value| {
        let ask = json!({ "repo": path, "tracked": tracked, "untracked": untracked });
        write(client, "repo.index.discard", ask).1
    };
    let hard = json!({ "repo": path, "target": base, "mode": "hard" });

    // 换成了目录，里面有没跟踪的文件
    std::fs::remove_file(repo.join("cur")).unwrap();
    std::fs::create_dir_all(repo.join("cur")).unwrap();
    std::fs::write(repo.join("cur").join("new.txt"), "new").unwrap();
    let op = discard(&mut client, json!(["cur"]), json!([]));
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(message(&op).contains("cur/"), "{op:?}");
    let (_, op) = write(&mut client, "repo.reset", hard.clone());
    assert_eq!(outcome(&op), "failed", "{op:?}");
    let restore = json!({ "repo": path, "commit": base, "path": "cur", "exists": true });
    let (_, op) = write(&mut client, "repo.file.restore", restore);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    // 不带没跟踪的贮藏：目录里的存不下来
    let (_, op) = write(&mut client, "repo.stash.push", json!({ "repo": path }));
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert_eq!(read(&repo, "cur/new.txt"), "new");
    // 带上的存得下来
    let all = json!({ "repo": path, "include_untracked": true });
    let (_, op) = write(&mut client, "repo.stash.push", all.clone());
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "cur"), "1\n");
    git(&repo, &["stash", "drop", "-q"]);

    // 空目录没有东西会丢
    std::fs::remove_file(repo.join("cur")).unwrap();
    std::fs::create_dir_all(repo.join("cur")).unwrap();
    let op = discard(&mut client, json!(["cur"]), json!([]));
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "cur"), "1\n");

    // 上级目录换成了文件：只丢弃里面的不做；那个文件也一起丢弃的，内容存下了，能撤销
    std::fs::remove_dir_all(repo.join("conf")).unwrap();
    std::fs::write(repo.join("conf"), "file").unwrap();
    let op = discard(&mut client, json!(["conf/x"]), json!([]));
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert_eq!(read(&repo, "conf"), "file");
    let op = discard(&mut client, json!(["conf/x"]), json!(["conf"]));
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "conf/x"), "1\n");
    assert!(data(&op)["overwritten"]["before"][1].is_string(), "{op:?}");

    // 目录联接：git 会走进去清空它指向的目录
    let out = outside(&dir);
    std::fs::remove_file(repo.join("cur")).unwrap();
    link(&repo.join("cur"), &out);
    if cfg!(windows) {
        let op = discard(&mut client, json!(["cur"]), json!([]));
        assert_eq!(outcome(&op), "failed", "{op:?}");
        for (method, ask) in [("repo.reset", hard), ("repo.stash.push", all)] {
            let (_, op) = write(&mut client, method, ask);
            assert_eq!(outcome(&op), "failed", "{op:?}");
        }
    }
    assert!(kept(&out) && repo.join("cur").join("keep.txt").is_file());
}

/// 里面是另一个仓库的目录，`git clean` 跳过不删：说清楚，不当成做完了。
#[test]
fn 写_丢弃里面是另一个仓库的目录() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    let inner = repo.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    std::fs::write(inner.join("x"), "x").unwrap();
    let ask = json!({ "repo": path, "untracked": ["inner/"] });
    let (_, op) = write(&mut client, "repo.index.discard", ask);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(message(&op).contains("inner"), "{op:?}");
    assert!(inner.join("x").is_file());
}

#[test]
fn 写_移除工作树_目录联接指向的不动_会丢东西的不删() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[(".gitignore", "node_modules\n")]);
    let out = outside(&dir);
    // 用户设了不列没跟踪的文件，也不能当没有
    git(&repo, &["config", "status.showUntrackedFiles", "no"]);
    let add = |name: &str| {
        let tree = dir.0.join(name);
        git(&repo, &["worktree", "add", "-q", &tree.to_string_lossy()]);
        tree
    };
    let mut remove = |tree: &Path, force: bool| {
        let ask = json!({ "repo": path, "path": tree.to_string_lossy(), "force": force });
        write(&mut client, "repo.worktree.delete", ask).1
    };

    let tree = add("one");
    link(&tree.join("node_modules"), &out);
    std::fs::write(tree.join("new.rs"), "new").unwrap();
    let op = remove(&tree, false);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(tree.join("new.rs").is_file() && tree.join("node_modules").join("keep.txt").is_file());
    std::fs::remove_file(tree.join("new.rs")).unwrap();
    let op = remove(&tree, false);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!tree.exists() && kept(&out));

    // 锁定的 git 不让删：挪开的联接放回去
    let tree = add("two");
    link(&tree.join("node_modules"), &out);
    git(&repo, &["worktree", "lock", &tree.to_string_lossy()]);
    let op = remove(&tree, true);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(tree.join("node_modules").join("keep.txt").is_file());
    git(&repo, &["worktree", "unlock", &tree.to_string_lossy()]);
    // 不在任何分支上的提交：不强制的不删
    git(&tree, &["checkout", "-q", "--detach"]);
    git(&tree, &["commit", "-q", "--allow-empty", "-m", "loose"]);
    let op = remove(&tree, false);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(message(&op).contains("1 个提交"), "{op:?}");
    let op = remove(&tree, true);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(!tree.exists() && kept(&out));
    let left: Vec<_> = (std::fs::read_dir(&dir.0).unwrap().flatten())
        .map(|item| item.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("links"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// 用户的 git 设置不改变读出来的改动、导出的补丁；补丁再应用成提交，标题不变。
#[test]
fn 读写_不受用户的_git_设置影响() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n2\n3\n4\n5\n6\n7\n8\n")]);
    let first = head(&repo);
    let second = commit_on(&repo, "main", "b.txt", "1\n", "[ABC-12] 加 b");
    // 子模块指向的提交变了
    let point = |id: &str, subject: &str| {
        let entry = format!("160000,{id},mod");
        git(&repo, &["update-index", "--add", "--cacheinfo", &entry]);
        git(&repo, &["commit", "-q", "-m", subject]);
    };
    point(&first, "mod");
    std::fs::write(repo.join("a.txt"), "1\n2\n3\n4\nx\n6\n7\n8\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    point(&second, "mod 2");
    let mut call = |method: &str, params: Value| {
        client.send(method, params, &[]);
        let (response, bytes) = client.next();
        assert_eq!(response.error, None, "{method}");
        (
            response.result,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    };
    let ends = json!({ "from": { "commit": "HEAD~1" }, "to": { "commit": "HEAD" } });
    let mut look = || {
        let mut diff = ends.clone();
        diff["repo"] = json!(path);
        let mut range = ends.clone();
        range["kind"] = json!("range");
        let export = json!({ "repo": path, "source": range });
        let contains = json!({ "repo": path, "commit": second });
        (
            call("repo.diff", diff).1,
            call("repo.patch.export", export).1,
            call("repo.branch.contains", contains).0,
        )
    };
    git(&repo, &["branch", "topic"]);
    let plain = look();
    assert!(
        plain.0.contains(&format!("+Subproject commit {second}")),
        "{}",
        plain.0
    );
    for (key, value) in [
        ("diff.submodule", "log"),
        ("diff.context", "0"),
        ("column.ui", "always"),
        ("log.decorate", "full"),
    ] {
        git(&repo, &["config", key, value]);
    }
    assert_eq!(look(), plain);

    // 导出的提交再应用回去：标题开头的方括号留着
    let export = json!({ "repo": path, "source": { "kind": "commits", "ids": [second] } });
    let (_, patch) = call("repo.patch.export", export);
    git(&repo, &["checkout", "-q", "-b", "fresh", &first]);
    let ask = json!({ "repo": path, "commits": true });
    let (_, op) = write_with(&mut client, "repo.patch.apply", ask, patch.as_bytes());
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(subject(&repo, "HEAD"), "[ABC-12] 加 b");
}

/// 没有上下文的补丁对不准位置：不照它按行暂存。
#[test]
fn 写_没有上下文的改动不按行做() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n2\n3\n4\n5\n6\n")]);
    std::fs::write(repo.join("a.txt"), "1\n2\n3\nnew\n4\n5\n6\n").unwrap();
    let mut ask = json!({ "repo": path, "to": "worktree", "paths": ["a.txt"], "context": 0 });
    client.send("repo.diff", ask.clone(), &[]);
    ask["rev"] = client.next().0.result.unwrap()["rev"].clone();
    ask["action"] = json!("stage");
    ask["hunk"] = json!(0);
    let (_, op) = write(&mut client, "repo.index.apply", ask);
    assert_eq!(outcome(&op), "changed", "{op:?}");
    assert_eq!(git(&repo, &["show", ":a.txt"]), "1\n2\n3\n4\n5\n6\n");
}

/// 几百个长路径写在一条命令行上，Windows 就起不来了：指纹、丢弃、撤销、按文件贮藏都要做得到。
#[test]
fn 写_选中的文件很多_照样做得了() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "1\n")]);
    let name = |kind: &str, n: usize| format!("{kind}/{n:0>60}.txt");
    let some = |kind: &str| (0..700).map(|n| name(kind, n)).collect::<Vec<_>>();
    let (tracked, untracked) = (some("old"), some("new"));
    let put = |files: &[String], text: &str| {
        for file in files {
            std::fs::create_dir_all(repo.join(file).parent().unwrap()).unwrap();
            std::fs::write(repo.join(file), text).unwrap();
        }
    };
    put(&tracked, "1\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "many"]);
    put(&tracked, "2\n");
    put(&untracked, "new\n");
    let same = |files: &[String], text: &str| {
        (files.iter()).all(|file| std::fs::read_to_string(repo.join(file)).is_ok_and(|t| t == text))
    };

    let gone = |files: &[String]| files.iter().all(|file| !repo.join(file).exists());
    let both = json!({ "repo": path, "tracked": tracked, "untracked": untracked });
    let before = client.call("repo.fingerprint", both.clone());
    std::fs::write(repo.join(&untracked[699]), "newer\n").unwrap();
    assert_ne!(client.call("repo.fingerprint", both.clone()), before);
    std::fs::write(repo.join(&untracked[699]), "new\n").unwrap();

    let (_, op) = write(&mut client, "repo.index.discard", both);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(same(&tracked, "1\n"));
    assert!(gone(&untracked));
    let undo = json!({ "repo": path, "record": data(&op)["overwritten"] });
    let (_, op) = write(&mut client, "repo.undo.overwrite", undo);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(same(&tracked, "2\n") && same(&untracked, "new\n"));

    std::fs::write(repo.join("a.txt"), "2\n").unwrap();
    let all = [tracked.clone(), untracked.clone()].concat();
    #[cfg(windows)]
    {
        // 每个目录都有没选的，只能一个个写：放不下，什么也没动
        let ask = json!({ "repo": path, "paths": all[1..1399], "include_untracked": true });
        let (_, op) = write(&mut client, "repo.stash.push", ask);
        assert_eq!(outcome(&op), "failed", "{op:?}");
        assert!(message(&op).starts_with("所选文件过多"), "{op:?}");
        assert!(stash_list(&repo).is_empty() && same(&tracked, "2\n"));
    }
    let ask = json!({ "repo": path, "paths": all, "include_untracked": true });
    let (_, op) = write(&mut client, "repo.stash.push", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert!(same(&tracked, "1\n"));
    assert!(gone(&untracked));
    assert_eq!(read(&repo, "a.txt"), "2\n", "没选的留着");
    git(&repo, &["stash", "pop", "-q"]);
    assert!(same(&tracked, "2\n") && same(&untracked, "new\n"));
}

/// 硬重置到目录还是同名文件的提交：里面都是跟踪着的，git 自己会换；有没跟踪的才拦。
#[test]
fn 写_硬重置跨过目录换成文件的提交() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("lib", "file\n")]);
    let file = head(&repo);
    std::fs::remove_file(repo.join("lib")).unwrap();
    std::fs::create_dir_all(repo.join("lib").join("sub")).unwrap();
    std::fs::write(repo.join("lib/sub/a.txt"), "1\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "dir"]);
    let tree = head(&repo);
    let to = |target: &str| json!({ "repo": path, "target": target, "mode": "hard" });
    let (_, op) = write(&mut client, "repo.reset", to(&file));
    assert_eq!(outcome(&op), "done", "{op:?}");
    assert_eq!(read(&repo, "lib"), "file\n");
    let (_, op) = write(&mut client, "repo.reset", to(&tree));
    assert_eq!(outcome(&op), "done", "{op:?}");
    // 里面有没跟踪的：拦下，都还在
    std::fs::write(repo.join("lib/sub/new.txt"), "new\n").unwrap();
    let (_, op) = write(&mut client, "repo.reset", to(&file));
    assert_eq!(outcome(&op), "failed", "{op:?}");
    assert!(message(&op).contains("lib"), "{op:?}");
    assert_eq!(read(&repo, "lib/sub/new.txt"), "new\n");
}

/// 停下解决冲突后继续，提交说明一行不少：`#` 开头的（小标题、工单号）不是注释，git 自己加的「Conflicts」
/// 那段才是。
#[test]
fn 写_解决冲突后继续_说明一行不少() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "0\n")]);
    let said = "#34 改\n\n## 小节\n- 一\n#12 顺带修了";
    let last = |repo: &Path, at: &str| {
        let text = git(repo, &["log", "-1", "--format=%an%n%B", at]);
        text.trim_end().to_string()
    };
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        git(&repo, &["add", "-A"]);
        let author = "--author=别人 <other@example.com>";
        let args = [
            "commit",
            "-q",
            "--cleanup=whitespace",
            author,
            "-m",
            message,
        ];
        git(&repo, &args);
        head(&repo)
    };
    let settle = |client: &mut Client, op: &str| {
        std::fs::write(repo.join("a.txt"), format!("{op} {}\n", head(&repo))).unwrap();
        git(&repo, &["add", "-A"]);
        let (_, op) = write(
            client,
            "repo.op.continue",
            json!({ "repo": path, "op": op }),
        );
        assert_eq!(outcome(&op), "done", "{op:?}");
    };
    git(&repo, &["checkout", "-q", "-b", "topic"]);
    let first = commit("a.txt", "topic\n", said);
    let only = commit("b.txt", "b\n", "# 只有一行");
    commit_on(&repo, "main", "a.txt", "main\n", "main");

    // 挑拣两个，头一个有冲突：作者照原来的，后一个接着做
    let ask = json!({ "repo": path, "ids": [first, only] });
    let (_, op) = write(&mut client, "repo.cherry_pick", ask);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    settle(&mut client, "cherry_pick");
    assert_eq!(last(&repo, "HEAD~1"), format!("别人\n{said}"));
    assert_eq!(last(&repo, "HEAD"), "别人\n# 只有一行");
    assert!(!repo.join(".git/sequencer").exists() && !repo.join(".git/CHERRY_PICK_HEAD").exists());

    // 只挑一个，说明只有 `#` 开头的一行
    git(&repo, &["reset", "-q", "--hard", "HEAD~2"]);
    git(&repo, &["checkout", "-q", "-b", "one", "topic~2"]);
    let one = commit("a.txt", "one\n", "#7 一行");
    git(&repo, &["checkout", "-q", "main"]);
    let (_, op) = write(
        &mut client,
        "repo.cherry_pick",
        json!({ "repo": path, "ids": [one] }),
    );
    assert_eq!(outcome(&op), "failed", "{op:?}");
    settle(&mut client, "cherry_pick");
    assert_eq!(last(&repo, "HEAD"), "别人\n#7 一行");

    // 变基
    git(&repo, &["checkout", "-q", "topic"]);
    let onto = json!({ "repo": path, "onto": "refs/heads/main" });
    let (_, op) = write(&mut client, "repo.rebase", onto);
    assert_eq!(outcome(&op), "failed", "{op:?}");
    settle(&mut client, "rebase");
    assert_eq!(last(&repo, "HEAD~1"), format!("别人\n{said}"));
    assert_eq!(last(&repo, "HEAD"), "别人\n# 只有一行");
    // git 做完变基不删 REBASE_HEAD：不当是还停着
    let status = client.call("repo.status", json!({ "repos": [path] }));
    assert!(status["items"][0]["head"].is_object(), "{status}");
    assert!(status["items"][0]["head"].get("op").is_none(), "{status}");

    // 终端里起的变基：至少不把「Conflicts」那段留在说明里
    git(&repo, &["checkout", "-q", "-B", "term", "main~1"]);
    commit("a.txt", "term\n", "标题\n\n正文");
    assert!(fr_core::git::run(&repo, &["rebase", "main"]).is_err());
    settle(&mut client, "rebase");
    assert_eq!(last(&repo, "HEAD"), "别人\n标题\n\n正文");

    // 合并，不另给说明
    git(&repo, &["checkout", "-q", "-B", "side", "main~1"]);
    commit("a.txt", "side\n", "side");
    let (_, op) = write(
        &mut client,
        "repo.merge",
        json!({ "repo": path, "rev": "main" }),
    );
    assert_eq!(outcome(&op), "failed", "{op:?}");
    let ready = client.call("repo.op.message", json!({ "repo": path }));
    assert_eq!(ready, json!({ "message": "Merge branch 'main' into side" }));
    settle(&mut client, "merge");
    assert_eq!(last(&repo, "HEAD"), "t\nMerge branch 'main' into side");
}

/// 「整理提交」里并入：两边的说明都留着。
#[test]
fn 写_整理提交_并入的说明一行不少() {
    let dir = TempDir::new();
    let (repo, path, _shared, mut client) = setup(&dir, &[("a.txt", "0\n")]);
    let base = head(&repo);
    let commit = |file: &str, message: &str| {
        std::fs::write(repo.join(file), "1\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(
            &repo,
            &["commit", "-q", "--cleanup=whitespace", "-m", message],
        );
        head(&repo)
    };
    let one = commit("b.txt", "一\n\n## 小节");
    let two = commit("c.txt", "#12 二");
    let items = json!([{ "id": one, "action": "pick" }, { "id": two, "action": "squash" }]);
    let ask = json!({ "repo": path, "base": base, "items": items, "original": [two, one] });
    let (_, op) = write(&mut client, "repo.rebase.curate", ask);
    assert_eq!(outcome(&op), "done", "{op:?}");
    let text = git(&repo, &["log", "-1", "--format=%B"]);
    assert_eq!(text.trim_end(), "一\n\n## 小节\n\n#12 二");
    assert_eq!(git(&repo, &["rev-parse", "HEAD~1"]).trim(), base);
}
