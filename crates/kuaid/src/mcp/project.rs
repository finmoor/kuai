//! 目录在哪个项目里（[`fr_core::project`]）：读 `.git/config` 的远端，不起 git。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use fr_core::mcp;
use fr_core::project::{self, Project};

use crate::sync::LockExt as _;

/// 仓库的键和主仓库的目录：按 `.git/config` 改动的时间记着。
#[derive(Default)]
pub struct Projects(Mutex<HashMap<PathBuf, (Option<SystemTime>, Project, String)>>);

impl Projects {
    /// `dir` 所在的项目；不在仓库里的是 None。
    pub fn of(&self, machine: &str, dir: &str) -> Option<Project> {
        self.found(machine, dir).map(|(project, _)| project)
    }

    /// 同 [`Self::of`]，带上主仓库的目录。
    fn found(&self, machine: &str, dir: &str) -> Option<(Project, String)> {
        let dir = Path::new(dir);
        let root = dir.ancestors().find(|dir| dir.join(".git").exists())?;
        // 几个工作树是同一个项目
        let main = crate::about::main_repo(root).unwrap_or_else(|| root.to_path_buf());
        let config = main.join(".git").join("config");
        let at = config.metadata().and_then(|meta| meta.modified()).ok();
        if let Some((of, project, here)) = self.0.locked().get(&main)
            && *of == at
        {
            return Some((project.clone(), here.clone()));
        }
        let text = std::fs::read_to_string(&config).unwrap_or_default();
        let here = crate::dirs::shown(&main.to_string_lossy());
        let local = project::local_key(machine, &here);
        let remote = project::pick(&remotes(&text)).and_then(project::remote_key);
        let project = match remote {
            // 没有远端的时候选过它的，也算
            Some(key) => Project {
                name: project::name_of(&key).to_string(),
                key,
                was: vec![local],
            },
            None => Project {
                name: project::name_of(&here).to_string(),
                key: local,
                was: Vec::new(),
            },
        };
        let made = (at, project.clone(), here.clone());
        self.0.locked().insert(main, made);
        Some((project, here))
    }

    /// 仓库清单里的项目，照清单的先后。
    pub fn known(&self, machine: &str, dirs: &[String]) -> Vec<mcp::Project> {
        let mut made: Vec<mcp::Project> = Vec::new();
        for dir in dirs {
            if let Some((Project { key, name, .. }, dir)) = self.found(machine, dir)
                && !made.iter().any(|one| one.key == key)
            {
                made.push(mcp::Project { key, name, dir });
            }
        }
        made
    }
}

/// `.git/config` 里的远端：名字、地址。
fn remotes(text: &str) -> Vec<(String, String)> {
    let mut made = Vec::new();
    let mut name = None;
    for line in text.lines().map(str::trim) {
        if let Some(head) = line.strip_prefix('[') {
            name = (head.strip_prefix("remote \""))
                .and_then(|rest| rest.split_once("\"]"))
                .map(|(name, _)| name.to_string());
        } else if let (Some(name), Some((key, url))) = (&name, line.split_once('='))
            && key.trim() == "url"
        {
            made.push((name.clone(), url.trim().trim_matches('"').to_string()));
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 读远端_工作树算主仓库的() {
        let root = std::env::temp_dir().join(format!("kuai-project-{}", std::process::id()));
        let (main, tree) = (root.join("main"), root.join("tree"));
        std::fs::create_dir_all(main.join(".git/worktrees/tree")).unwrap();
        std::fs::create_dir_all(tree.join("src")).unwrap();
        let config = "[core]\n\tbare = false\n[remote \"fork\"]\n\turl = https://x.com/a/b\n\
            [remote \"origin\"]\n\turl = git@github.com:Owner/Repo.git\n[branch \"main\"]\n\turl = no\n";
        std::fs::write(main.join(".git/config"), config).unwrap();
        let link = format!("gitdir: {}", main.join(".git/worktrees/tree").display());
        std::fs::write(tree.join(".git"), link).unwrap();
        let projects = Projects::default();
        let of = |dir: &Path| projects.of("m1", &dir.to_string_lossy());
        let found = of(&main).unwrap();
        assert_eq!(found.key, "remote:github.com/owner/repo");
        assert!(found.was[0].starts_with("local:m1:"));
        assert_eq!(of(&tree.join("src")), Some(found.clone()));
        let dirs = [&main, &tree].map(|dir| dir.to_string_lossy().into_owned());
        let known = projects.known("m1", &dirs);
        assert_eq!(known.len(), 1);
        assert!(known[0].dir.ends_with("main"), "{}", known[0].dir);
        // 没有远端的
        std::fs::remove_file(main.join(".git/config")).unwrap();
        assert!(of(&main).unwrap().key.starts_with("local:m1:"));
        assert_eq!(of(&main).unwrap().name, "main");
        let _ = std::fs::remove_dir_all(&root);
    }
}
