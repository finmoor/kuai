//! 会话开在哪个工作树里（[`fr_core::protocol::TermInfo::tree`]）。
//!
//! 认它要读盘：目录在断开的网络盘上时一次要等二十来秒。列表、别的终端不等它：在另外的线程里认，认到了
//! 随下一次列表报出去；目录读不到的过一阵再认，不当成「不在工作树里」。

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::sync::LockExt as _;
use fr_core::moment::Moment;

/// 目录读不到的，隔这么久再认一次
const AGAIN: Duration = Duration::from_secs(60);

#[derive(Default)]
enum State {
    #[default]
    Unknown,
    Finding,
    /// 目录读不到，那时的时刻
    Missed(Moment),
    /// 工作树的根；不在工作树里是空的
    Known(String),
}

#[derive(Default, Clone)]
pub struct Tree(Arc<Mutex<State>>);

impl Tree {
    /// 不会在工作树里（SSH 会话）。
    pub fn none() -> Tree {
        Tree(Arc::new(Mutex::new(State::Known(String::new()))))
    }

    /// 目录刚读过（刚在里面开了终端）：当场认。
    pub fn at(cwd: &str) -> Tree {
        Tree(Arc::new(Mutex::new(find(cwd))))
    }

    /// 现在就去认，不等。
    pub fn find(cwd: &str) -> Tree {
        let tree = Tree::default();
        tree.get(cwd);
        tree
    }

    /// 认到了的；还没认的去认，这次先回空的。
    pub fn get(&self, cwd: &str) -> String {
        let mut state = self.0.locked();
        match &*state {
            State::Known(tree) => return tree.clone(),
            State::Finding => return String::new(),
            State::Missed(at) if Moment::now().since(*at) < AGAIN => return String::new(),
            State::Missed(_) | State::Unknown => {}
        }
        *state = State::Finding;
        drop(state);
        let (tree, cwd) = (self.0.clone(), cwd.to_string());
        let spawned = std::thread::Builder::new()
            .name("kuaid-tree".into())
            .spawn(move || {
                let found = find(&cwd);
                *tree.locked() = found;
            });
        if spawned.is_err() {
            *self.0.locked() = State::Missed(Moment::now());
        }
        String::new()
    }
}

fn find(cwd: &str) -> State {
    let dir = Path::new(cwd);
    match fr_core::files::worktree_root(dir) {
        Some(root) => State::Known(fr_core::dir::show(root)),
        None if dir.is_dir() => State::Known(String::new()),
        None => State::Missed(Moment::now()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::TempDir;
    use std::time::Instant;

    /// 认到为止，最多等 5 秒。
    fn wait(tree: &Tree, cwd: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let found = tree.get(cwd);
            if !found.is_empty() || Instant::now() > deadline {
                return found;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn 在另外的线程里认_目录读不到的过一阵再认() {
        let dir = TempDir::new();
        let (repo, linked) = (dir.0.join("repo"), dir.0.join("tree"));
        std::fs::create_dir_all(repo.join(".git/worktrees/tree")).unwrap();
        std::fs::write(repo.join(".git/worktrees/tree/commondir"), "../..").unwrap();
        std::fs::create_dir_all(linked.join("sub")).unwrap();
        let gitdir = repo.join(".git/worktrees/tree");
        std::fs::write(
            linked.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        let root = fr_core::dir::show(&linked);
        let sub = linked.join("sub").to_string_lossy().into_owned();
        let tree = Tree::default();
        assert_eq!(tree.get(&sub), "", "头一次不等");
        assert_eq!(wait(&tree, &sub), root);
        assert_eq!(Tree::at(&sub).get(&sub), root);
        // 主仓库、别的目录：不在工作树里，记下
        for plain in [&repo, &dir.0] {
            let plain = plain.to_string_lossy();
            assert!(matches!(&*Tree::at(&plain).0.locked(), State::Known(tree) if tree.is_empty()));
        }
        // 读不到的：过一阵再认就认到了
        let later = dir.0.join("later").to_string_lossy().into_owned();
        let tree = Tree::at(&later);
        assert!(matches!(&*tree.0.locked(), State::Missed(_)));
        std::fs::rename(&linked, &later).unwrap();
        assert_eq!(tree.get(&later), "");
        *tree.0.locked() = State::Missed(Moment::now() - AGAIN);
        assert!(wait(&tree, &later).ends_with("later"));
        assert_eq!(Tree::none().get(&later), "");
    }
}
