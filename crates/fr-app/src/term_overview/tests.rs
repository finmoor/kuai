//! 会话页的单元测试。

// 不整个引进来：界面库里也有一个叫 test 的属性宏，会顶掉标准的 #[test]
use super::{RepoEntry, Row, TermId, TermSlot};
use super::{on_machine, ordered, rearrange, started_with};

#[test]
fn 设为定时任务_认出开会话的预设和加的模型() {
    let preset = |id: &str, name: &str, command: &str| fr_core::preset::Preset {
        id: id.into(),
        name: name.into(),
        command: command.into(),
        resume: String::new(),
        icon: String::new(),
        hue: None,
        shown: true,
        span: Default::default(),
        places: Vec::new(),
        menu_only: false,
        lack: None,
        background: false,
        program: String::new(),
        home: String::new(),
        runner: None,
    };
    let all = [
        preset("a", "Claude Code", "claude"),
        preset("b", "Claude 设置", "claude --settings x.json"),
    ];
    let start = |name: &str, command: &str| super::presets::Start {
        name: name.into(),
        command: command.into(),
        ..Default::default()
    };
    let got = |name: &str, command: &str| started_with(&all, &start(name, command));
    assert_eq!(
        got(
            "Claude 设置",
            "claude --settings x.json --model opus --effort high"
        ),
        Some(("b".into(), "opus".into(), "high".into()))
    );
    assert_eq!(
        got("Claude Code", "claude"),
        Some(("a".into(), String::new(), String::new()))
    );
    assert_eq!(
        got("Claude Code", "claude --verbose"),
        Some(("a".into(), String::new(), String::new())),
        "预设的命令改过：按名字认"
    );
    assert_eq!(got("别的", "vim"), None);
}

fn row(number: u32) -> Row {
    let id = TermId {
        machine: String::new(),
        term: number.to_string(),
    };
    let entry = RepoEntry {
        server: None,
        path: "/repo".into(),
    };
    fr_term::term_board::testing::plain_row(id, entry, number)
}

#[test]
fn 左栏能选的行_等待处理的在前_收起的不算() {
    use super::{Pick, Side, SideRepo, TermOverview};
    let entry = RepoEntry {
        server: None,
        path: "/repo".into(),
    };
    let side = Side {
        waiting: vec![row(3)],
        pinned: Vec::new(),
        repos: vec![SideRepo {
            entry: entry.clone(),
            listed: vec![row(1), row(2)],
            hidden: vec![row(4)],
            collapsed: false,
            pinned: false,
        }],
        temp: Vec::new(),
        temp_collapsed: false,
    };
    let picks = TermOverview::picks(&side);
    let all = [
        Pick::Term(row(3).slot()),
        Pick::Repo(entry),
        Pick::Term(row(1).slot()),
        Pick::Term(row(2).slot()),
    ];
    assert!(picks == all);
}

#[test]
fn 归档页按仓库分组_最近归档的组在前_临时会话合成一组放最后() {
    use super::archive::{Place, SideArchive, grouped};
    let entry = |path: &str| RepoEntry {
        server: None,
        path: path.into(),
    };
    let archived = |id: &str, path: &str| SideArchive {
        machine: String::new(),
        entry: entry(path),
        info: fr_core::protocol::Archived {
            id: id.into(),
            ..Default::default()
        },
    };
    // 交进来时已经是最近结束的在前
    let list = vec![
        archived("b1", "C:/work/b"),
        archived("t1", "C:/Users/me/.kuai/sessions/one"),
        archived("a1", "/work/a"),
        // Windows 上同一个目录的另一种写法：还是那一组
        archived("b2", "c:\\work\\B"),
        archived("t2", "C:/Users/me/.kuai/sessions/two"),
        archived("a2", "/work/A"),
    ];
    let shape: Vec<(Place, Vec<String>)> = grouped(list)
        .into_iter()
        .map(|(place, items)| {
            let ids = items.into_iter().map(|item| item.info.id).collect();
            (place, ids)
        })
        .collect();
    let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        shape,
        [
            (Place::Repo(entry("C:/work/b")), ids(&["b1", "b2"])),
            (Place::Repo(entry("/work/a")), ids(&["a1"])),
            // Linux 上分大小写：是另一个目录
            (Place::Repo(entry("/work/A")), ids(&["a2"])),
            (Place::Temp, ids(&["t1", "t2"])),
        ]
    );
}

#[test]
fn 归档页的搜索_每个词都要有_不分大小写() {
    use super::archive::matches;
    let texts = ["修复登录超时", "Tests passed", "web-app"];
    assert!(matches("", &texts), "没输入：都算");
    assert!(matches("  ", &texts));
    assert!(matches("登录", &texts));
    assert!(matches("WEB", &texts));
    assert!(matches("登录 passed", &texts), "两个词在不同的地方也算");
    assert!(!matches("登录 failed", &texts), "有一个词没有就不算");
    assert!(!matches("注册", &texts));
}

#[test]
fn 仓库里的终端_固定的在前_别的仓库的固定不算() {
    let rows = [row(1), row(2), row(3)];
    let numbers = |rows: Vec<Row>| rows.iter().map(|row| row.number).collect::<Vec<_>>();
    let other = TermSlot {
        entry: RepoEntry {
            server: None,
            path: "/other".into(),
        },
        number: 1,
    };
    // 按固定的先后排，不是按序号；别的仓库里固定着的「终端 1」不影响这个仓库
    let pins = [rows[2].slot(), other, rows[1].slot()];
    let (pinned, own) = ordered(&rows, &pins, &[]);
    assert_eq!(numbers(pinned), [3, 2]);
    assert_eq!(numbers(own), [1]);
    // 固定的终端不在了（列表里没有它）：不出现
    let (pinned, own) = ordered(&rows[..1], &pins, &[]);
    assert!(pinned.is_empty());
    assert_eq!(numbers(own), [1]);
}

#[test]
fn 拖动排过的按排的先后_新开的跟在后面() {
    let rows = [row(1), row(2), row(3), row(4)];
    let numbers = |rows: Vec<Row>| rows.iter().map(|row| row.number).collect::<Vec<_>>();
    // 排过 3、1；4 是后来新开的，没排过；2 固定着，排序里有它也不管
    let order = [rows[2].slot(), rows[1].slot(), rows[0].slot()];
    let (pinned, own) = ordered(&rows, &[rows[1].slot()], &order);
    assert_eq!(numbers(pinned), [2]);
    assert_eq!(numbers(own), [3, 1, 4]);
}

#[test]
fn 拖动排序_同组里换位置_拖过分隔线就固定或取消固定() {
    let slot = |number: u32| row(number).slot();
    let (s1, s2, s3, s4) = (slot(1), slot(2), slot(3), slot(4));
    let pins = vec![s1.clone()];
    let own = vec![s2.clone(), s3.clone(), s4.clone()];
    // 4 放到 2 前面：这个仓库没固定的整段写进排序
    let (new_pins, order) = rearrange(&pins, &[], &own, &s4, &s2, false, false).unwrap();
    assert_eq!(new_pins, pins);
    assert_eq!(order, [s4.clone(), s2.clone(), s3.clone()]);
    // 放回原处、放在自己身上：不算
    assert!(rearrange(&pins, &[], &own, &s2, &s3, false, false).is_none());
    assert!(rearrange(&pins, &[], &own, &s3, &s3, false, true).is_none());
    // 3 放到固定的 1 后面：固定，排在 1 后面
    let (new_pins, order) = rearrange(&pins, &[], &own, &s3, &s1, true, true).unwrap();
    assert_eq!(new_pins, [s1.clone(), s3.clone()]);
    assert!(order.is_empty());
    // 固定的 1 放到 3 后面：取消固定，排在 3 后面
    let (new_pins, order) = rearrange(&pins, &[], &own, &s1, &s3, false, true).unwrap();
    assert!(new_pins.is_empty());
    assert_eq!(order, [s2.clone(), s3.clone(), s1.clone(), s4.clone()]);
}

#[test]
fn 拖动排序_别的仓库的只在固定的里排_别的仓库排过的不动() {
    let slot = |number: u32| row(number).slot();
    let (s1, s2, s3, s4) = (slot(1), slot(2), slot(3), slot(4));
    let other = TermSlot {
        entry: RepoEntry {
            server: None,
            path: "/other".into(),
        },
        number: 1,
    };
    let own = vec![s2.clone(), s3.clone(), s4.clone()];
    assert!(rearrange(&[], &[], &own, &other, &s2, false, false).is_none());
    let pins = vec![s1.clone(), other.clone()];
    let (new_pins, _) = rearrange(&pins, &[], &own, &other, &s1, true, false).unwrap();
    assert_eq!(new_pins, [other.clone(), s1.clone()]);
    // 排序里已有别的仓库的、这个仓库的 3：只换这个仓库的那一段
    let order = vec![other.clone(), s3.clone()];
    let own = vec![s3.clone(), s2.clone(), s4.clone()];
    let (_, order) = rearrange(&[], &order, &own, &s4, &s2, false, false).unwrap();
    assert_eq!(order, [other, s3, s4, s2]);
}
#[test]
fn 不在工作区里的仓库_按它自己在哪台电脑算() {
    let entry = |server: Option<&str>| RepoEntry {
        server: server.map(str::to_string),
        path: "/repo".into(),
    };
    assert!(on_machine("", &entry(None)));
    assert!(!on_machine("", &entry(Some("s1"))));
    assert!(on_machine("s1", &entry(Some("s1"))));
    // 经 s1 连的 s2 上的仓库：算 s1 的，不算本机配置的 s2 的
    assert!(on_machine("s1", &entry(Some("s1>s2"))));
    assert!(!on_machine("s2", &entry(Some("s1>s2"))));
}

#[test]
fn 并排放大着别的格时换焦点_改放大这一格() {
    let cell = |number: u32| super::Cell {
        slot: TermSlot {
            entry: RepoEntry {
                server: None,
                path: "C:/repo".into(),
            },
            number,
        },
        peek: None,
    };
    let mut split = super::Split {
        cells: vec![cell(1), cell(2), cell(3)],
        focus: 0,
        zoom: Some(0),
    };
    split.focus_on(2);
    assert_eq!(
        (split.focus, split.zoom),
        (2, Some(2)),
        "输入只进看得见的格子"
    );
    split.zoom = None;
    split.focus_on(1);
    assert_eq!((split.focus, split.zoom), (1, None), "没放大的照旧");
}
