use fr_core::agent::{Ask, Choice, EditOp, FileEdit, Question, QuestionOption};
use fr_core::rules::Retry;

use super::*;

/// 临时目录，用完删掉。
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("kuaid-mind-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rule(on: On, pattern: &str, r#do: Do, text: &str) -> Rule {
    Rule {
        on,
        r#match: pattern.into(),
        r#do,
        text: text.into(),
    }
}

fn approve(kinds: &[ChoiceKind]) -> AskKind {
    AskKind::Approve {
        title: "Bash command".into(),
        detail: String::new(),
        choices: (kinds.iter())
            .map(|kind| Choice::new(format!("{kind:?}"), *kind, ""))
            .collect(),
        custom: false,
        terminal: false,
        code: false,
        row: false,
    }
}

fn asked(kind: AskKind, what: Wanted) -> Asked {
    Asked {
        ask: Ask {
            id: "q1".into(),
            item: String::new(),
            what: None,
            later: false,
            screen: None,
            kind,
        },
        what,
        title: String::new(),
    }
}

fn line(text: &str) -> Wanted {
    Wanted::Command {
        line: text.into(),
        cwd: String::new(),
    }
}

/// 照规则判断：答什么（选的、附的话、照的规则），等人的是 None。
fn said(answers: Vec<Rule>, root: &Path, asked: &Asked) -> Option<Said> {
    let rules = Rules {
        answers,
        ..Rules::default()
    };
    match judge(&rules, &root.to_string_lossy(), asked) {
        Verdict::Say(said) => Some(*said),
        Verdict::Unclear | Verdict::Human => None,
    }
}

const ALL: [ChoiceKind; 4] = [
    ChoiceKind::Always,
    ChoiceKind::Session,
    ChoiceKind::Allow,
    ChoiceKind::Deny,
];

#[test]
fn 命令_只选允许这一次_拒绝的附一句话() {
    let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
    let dir = Dir::new("command");
    let rules = vec![
        rule(On::Command, "npm publish*", Do::Deny, ""),
        rule(On::Command, "git push*", Do::Deny, "不要推送"),
        rule(On::Command, "npm *", Do::Allow, ""),
    ];
    let judged = |text: &str| said(rules.clone(), dir.path(), &asked(approve(&ALL), line(text)));

    let one = judged("npm test && npm run build").unwrap();
    assert_eq!((one.choice.as_str(), one.message.as_str()), ("Allow", ""));
    assert_eq!(one.note.r#do, Do::Allow);
    assert_eq!(one.note.asked, "npm test && npm run build");
    assert_eq!(one.note.rules, [rules[2].clone()]);

    let one = judged("npm test && npm publish").unwrap();
    assert_eq!(one.choice, "Deny");
    assert_eq!(one.message, rules::refusal());
    assert_eq!(judged("git push origin").unwrap().message, "不要推送");

    // 有一段没写明的等人；没有「允许这一次」的也等人
    assert!(judged("npm test && make").is_none());
    let only = asked(approve(&[ChoiceKind::Always]), line("npm test"));
    assert!(said(rules.clone(), dir.path(), &only).is_none());

    // 在别的目录里运行的等人
    std::fs::create_dir(dir.path().join("web")).unwrap();
    let there = |cwd: &Path| {
        let what = Wanted::Command {
            line: "npm test".into(),
            cwd: cwd.to_string_lossy().into(),
        };
        said(rules.clone(), dir.path(), &asked(approve(&ALL), what)).is_some()
    };
    assert!(there(dir.path()) && there(&dir.path().join("web")));
    assert!(!there(&dir.path().join("..")));

    // 看不清的、计划一律等人
    let plan = AskKind::Plan {
        text: String::new(),
        choices: Vec::new(),
    };
    assert!(said(rules.clone(), dir.path(), &asked(plan, Wanted::Unclear)).is_none());
}

#[test]
fn 文件_一次改几个的每个都要有规则() {
    let dir = Dir::new("edit");
    let rules = vec![
        rule(On::Edit, "docs/*", Do::Allow, ""),
        rule(On::Edit, "*.lock", Do::Deny, ""),
    ];
    let judged = |files: Vec<FileEdit>| {
        let one = asked(approve(&ALL), Wanted::Edit(files));
        said(rules.clone(), dir.path(), &one).map(|said| (said.choice, said.note.asked))
    };
    let edit = |path: &str| FileEdit::new(path, EditOp::Update, Vec::new());
    let full = dir.path().join("docs").join("a.md");
    assert_eq!(
        judged(vec![edit("docs/b.md"), edit(&full.to_string_lossy())]).map(|one| one.0),
        Some("Allow".into())
    );
    assert_eq!(
        judged(vec![edit("docs/b.md"), edit("Cargo.lock")]),
        Some(("Deny".into(), "docs/b.md\nCargo.lock".into()))
    );
    assert_eq!(judged(vec![edit("docs/b.md"), edit("src/a.rs")]), None);
    // 改名改到别处去的
    let mut moved = edit("docs/b.md");
    moved.to = "src/b.md".into();
    assert_eq!(judged(vec![moved]), None);
    assert_eq!(judged(vec![edit("docs/../../b.md")]), None);
}

#[test]
fn 提问_每个问题都有规则才答() {
    let dir = Dir::new("question");
    let question = |text: &str, options: &[&str], other: bool| Question {
        text: text.into(),
        options: (options.iter())
            .map(|label| QuestionOption {
                label: label.to_string(),
                ..Default::default()
            })
            .collect(),
        other,
        ..Default::default()
    };
    let rules = vec![
        rule(On::Question, "是否提交", Do::Reply, "不提交"),
        rule(On::Question, "用哪个", Do::First, ""),
    ];
    let judged = |questions: Vec<Question>| {
        let one = asked(AskKind::Question { questions }, Wanted::Question);
        said(rules.clone(), dir.path(), &one)
    };
    let commit = question("改完了，是否提交？", &["提交", "不提交"], false);
    let which = question("用哪个端口？", &["80", "8080"], true);
    let one = judged(vec![commit.clone(), which.clone()]).unwrap();
    assert_eq!(one.answers, [vec!["不提交".to_string()], vec!["80".into()]]);
    assert_eq!(one.note.asked, "改完了，是否提交？\n用哪个端口？");
    assert_eq!(one.note.text, "不提交\n80");
    assert_eq!(one.note.rules, rules);
    // 有一个没写明的
    assert!(judged(vec![commit, question("删掉吗？", &["删"], true)]).is_none());
    // 没有这一项的，能自己写才写
    assert!(judged(vec![question("是否提交", &["提交"], false)]).is_none());
    let one = judged(vec![question("是否提交", &["提交"], true)]).unwrap();
    assert_eq!(one.answers, [vec!["不提交".to_string()]]);
}

#[test]
fn 重置以后晚一点再接着跑() {
    let dir = Dir::new("due");
    let tasks = Tasks::new(dir.path().join("tasks.json"));
    assert_eq!(tasks.due(1000, 100), 1030);
    // 早就重置了的也等一会儿，不马上再撞上去
    assert_eq!(tasks.due(0, 100), 160);
}

#[test]
fn 重置时刻已经过了的_马上接着跑_又说用完了的不再照它() {
    let mut mind = Mind::default();
    assert_eq!(mind.believe(None, 1000), None);
    assert_eq!(mind.believe(Some(1200), 1000), Some(1200));
    assert_eq!(mind.believe(Some(990), 1000), Some(990));
    assert_eq!(mind.believe(Some(990), 1100), None);
    assert_eq!(mind.believe(Some(1100), 1100), None);
    // 还没到的照等
    assert_eq!(mind.believe(Some(9000), 1100), Some(9000));
    assert_eq!(mind.believe(Some(990), 1000 + HOURLY), Some(990));
}

#[test]
fn 等着重试的_到点才启动_取消了的不启动() {
    let dir = Dir::new("retry");
    let tasks = Tasks::new(dir.path().join("tasks.json"));
    let id = {
        let mut file = tasks.file.locked();
        let mut task = super::super::tests::sample("t", Schedule::Manual, Missed::Skip);
        task.rules.retry = Some(Retry { times: 1, every: 9 });
        let owner = task.id.clone();
        file.tasks.push(task);
        let id = file.add_run(Run {
            task: owner,
            outcome: Outcome::Failed,
            ..Default::default()
        });
        assert!(file.owe(&id, now_secs()));
        id
    };
    tasks.cancel(&id).unwrap();
    assert!(tasks.file.locked().owed.is_empty());
    assert!(tasks.cancel(&id).is_err());
}
