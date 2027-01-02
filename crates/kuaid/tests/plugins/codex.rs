//! 同一个目录里开着几个 Codex：各认各的对话。替身照它占写锁、换对话，见 kuaid 的 `native::fake_codex`。

use super::*;

pub(super) struct Desk {
    pub(super) home: Home,
    pub(super) code: String,
    /// 替身是不占锁的早先的版本
    old: bool,
}

impl Desk {
    pub(super) fn new(old: bool) -> Option<Desk> {
        let mut home = Home::new()?;
        let exe = stand_in(&mut home, "codex").with_extension(std::env::consts::EXE_EXTENSION);
        let dir = |name: &str| {
            let dir = home.dir.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            dir.to_string_lossy().into_owned()
        };
        let (config, code) = (dir("codex-home"), dir("code"));
        let version = if old { " old" } else { "" };
        let command = format!("\"{}\" fake-threads{version}", exe.display());
        let add = ["preset", "add", "--name", "替身", "--program", "codex"];
        home.kuai(&[&add[..], &["--home", &config, "--command", &command]].concat());
        Some(Desk { home, code, old })
    }

    pub(super) fn open(&self, name: &str) -> String {
        let new = ["session", "new", "-q", "--chat", "替身", "--name", name];
        let term = self.home.kuai(&[&new[..], &["--cwd", &self.code]].concat());
        self.home.talking(&term, "idle");
        term
    }

    /// 说一句，等它回答。
    fn say(&self, term: &str, text: &str) {
        self.home.kuai(&["session", "send", term, text]);
        self.heard(term, text);
    }

    /// 这个终端连着的对话里有这句的回答。
    fn heard(&self, term: &str, text: &str) {
        let answer = format!("收到：{text}");
        let said = || self.home.kuai(&["session", "capture", term, "-n", "20"]);
        let state = || self.home.kuai(&["api", "talk.inspect", "{}"]);
        let heard = || said().contains(&answer).then_some(());
        self.home
            .wait_or(text, heard, || format!("{}\n{}", said(), state()));
    }

    /// 在终端里敲一条命令。
    fn run(&self, term: &str, command: &str) {
        self.home
            .kuai(&["session", "send", term, command, "--enter"]);
    }

    /// 认出的会话号，有没有把握。
    fn conversation(&self, term: &str) -> (String, bool) {
        let all: Value =
            serde_json::from_str(&self.home.kuai(&["api", "talk.inspect", "{}"])).unwrap();
        let mut all = all.as_array().unwrap().iter();
        let found = all
            .find(|one| one["term"] == term)
            .cloned()
            .unwrap_or_default();
        let id = found["conversation"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        (id, found["sure"] == true)
    }

    /// 每个终端都再认过一遍以后，各连着哪个。
    fn settled(&self, terms: &[&String]) -> Vec<String> {
        std::thread::sleep(Duration::from_millis(3_500));
        terms.iter().map(|term| self.conversation(term).0).collect()
    }

    /// 三个终端各说一句，中间那个另开一个对话，再休眠、恢复：别的两个一直是自己的。
    fn apart(&self) -> [String; 3] {
        let names = ["甲", "乙", "丙"];
        let terms = match self.old {
            // 都开着、都没说过话时，先开的说了也分不清是谁的
            true => names.map(|name| {
                let term = self.open(name);
                self.say(&term, &format!("{name}一"));
                term
            }),
            false => {
                let terms = names.map(|name| self.open(name));
                for (term, name) in terms.iter().zip(names) {
                    self.say(term, &format!("{name}一"));
                }
                terms
            }
        };
        let [a, b, c] = &terms;
        let first = self.settled(&[a, b, c]);
        assert!(first[0] != first[1] && first[1] != first[2] && first[0] != first[2]);

        if self.old {
            // 照谁刚按过回车认：别的两个要好一会儿没按过
            std::thread::sleep(Duration::from_secs(4));
        }
        self.run(b, "/new");
        // 屏幕正在换的时候不让发话
        let screen = || (self.home).kuai(&["session", "capture", b, "--area", "screen"]);
        (self.home).wait("换成新对话", || {
            (!screen().contains("乙一")).then_some(())
        });
        self.say(b, "乙另开");
        let second = self.settled(&[a, b, c]);
        assert!(second[1] != first[1], "换成了新开的");
        assert_eq!([&second[0], &second[2]], [&first[0], &first[2]]);

        self.home.kuai(&["session", "sleep", b]);
        assert_eq!(self.settled(&[a, c]), [&first[0][..], &first[2]]);
        self.home.kuai(&["session", "wake", b]);
        self.home.talking(b, "idle");
        self.say(b, "乙又说");
        assert_eq!(self.settled(&[a, b, c]), second);
        terms
    }
}

/// 电脑忙时 Codex 会把回车当成内容里的换行：看到多出空行就再按，只发出去一遍；一直这样的写明没发成。
#[test]
fn 回车被当成换行的再按一次_只发一遍() {
    let Some(desk) = Desk::new(false) else { return };
    let term = desk.open("忙");
    let breaks = desk.home.dir.join("codex-home/breaks");
    std::fs::write(&breaks, "2").unwrap();
    desk.say(&term, "看看改了什么");
    assert_eq!(std::fs::read_to_string(&breaks).unwrap(), "0");
    let said = desk.home.kuai(&["session", "capture", &term, "-n", "20"]);
    assert_eq!(said.matches("收到：").count(), 1, "{said}");

    std::fs::write(&breaks, "9").unwrap();
    let told = desk.home.fails(&["session", "send", &term, "再看看"]);
    assert!(told.contains("未能确认已发送"), "{told}");
    assert_eq!(std::fs::read_to_string(&breaks).unwrap(), "5");
}

#[test]
fn 同一个目录里的几个_codex_各认各的对话() {
    let Some(desk) = Desk::new(false) else { return };
    let [a, b, c] = &desk.apart();
    let ids = [a, b, c].map(|term| desk.conversation(term));
    assert!(ids.iter().all(|(_, sure)| *sure), "{ids:?}");
    let [(of_a, _), (of_b, _), (of_c, _)] = ids;

    // 在程序里换到以前的对话：不用等说话就跟过去，看得到以前说的
    desk.home.kuai(&["session", "close", b, "--yes"]);
    desk.run(a, &format!("/resume {of_b}"));
    desk.heard(a, "乙另开");
    assert_eq!(desk.settled(&[a, c]), [&of_b[..], &of_c]);

    // 一个程序里同时开着几个：照底下写着的名字认
    desk.run(c, "/more");
    desk.say(c, "丙又开");
    assert_ne!(desk.settled(&[c]), [&of_c[..]]);
    assert!(desk.conversation(c).1);
    desk.run(c, &format!("/show {of_c}"));
    desk.heard(c, "丙一");
    desk.settled(&[c]);
    assert_eq!(desk.conversation(c), (of_c, true));
    assert_ne!(of_a, of_b);
}

/// 早先的版本不占锁，照目录和时刻认：别的终端认过的不抢。
#[test]
fn 不占锁的_codex_不抢别的终端用过的对话() {
    let Some(desk) = Desk::new(true) else { return };
    desk.apart();
}

/// 问了接着干活的几题：会话照常在干活，能只答几题；在终端里跳过的收掉；一轮做完以后答的当一句话发。
#[test]
fn 问了不等的几题_只答几题_终端里跳过_做完以后再答() {
    let Some(desk) = Desk::new(false) else { return };
    let home = &desk.home;
    let term = desk.open("备份");
    let events = Events::new(home, &term);
    let asked = |count: usize| {
        events.until("提问", |event| {
            let listed = event["questions"].as_array().map_or(0, Vec::len);
            event["ev"] == "ask" && event["later"] == true && listed == count
        })
    };
    let answer = |ask: &Value, answers: Value| {
        let ask = json!({ "id": term, "ask": ask["id"], "choice": "", "message": "", "answers": answers });
        home.api("chat.answer", ask);
    };
    let screen = || home.kuai(&["session", "capture", &term, "--area", "screen"]);
    let said = || -> Vec<String> {
        let found = home.api(
            "chat.history",
            json!({ "id": term, "before": 1000, "limit": 1000 }),
        );
        let items = found["items"].as_array().cloned().unwrap_or_default();
        (items.iter().filter(|item| item["kind"] == "user"))
            .map(|item| item["text"].as_str().unwrap_or_default().to_string())
            .collect()
    };

    desk.run(&term, "/ask");
    let ask = asked(3);
    assert_eq!(ask["questions"][0]["options"][1]["label"], "网络硬盘");
    home.talking(&term, "waiting");
    answer(&ask, json!([["网络硬盘"], [], ["七天"]]));
    let rest = asked(1);
    assert_eq!(rest["questions"][0]["text"], "每天几点备份？");
    let both = || {
        let said = said();
        let last = said.get(said.len().checked_sub(2)?..)?;
        (last
            == [
                "备份存到哪里？现在的磁盘快满了。\n网络硬盘",
                "保留几天？\n七天",
            ])
        .then_some(())
    };
    home.wait_or("题目和回答", both, || {
        format!("{:?}\n{}", said(), screen())
    });
    assert!(
        screen().contains("? 1 question"),
        "退回了输入框：{}",
        screen()
    );

    // 终端里开着一题：发话先退回去，卡片还在
    home.kuai(&["session", "keys", &term, "shift+left"]);
    home.wait("打开", || screen().contains("enter submit").then_some(()));
    desk.say(&term, "先别删旧的");
    assert!(screen().contains("? 1 question"), "{}", screen());
    // 在终端里跳过：记录里没有，照屏幕收掉
    home.kuai(&["session", "keys", &term, "shift+left", "ctrl+]"]);
    events.until("收掉", |event| {
        event["ev"] == "answered" && event["id"] == rest["id"]
    });
    // 紧接着的一轮又问：算新的，不照刚才的收掉
    desk.run(&term, "/again");
    let ask = asked(3);

    // 一轮做完了：卡片还在，答的当一句话发
    desk.run(&term, "/over");
    events.info("status", "idle");
    home.talking(&term, "waiting");
    answer(&ask, json!([[], ["中午"], []]));
    desk.heard(&term, "每天几点备份？");
    home.talking(&term, "idle");

    // 全跳过：终端里也跳过
    desk.run(&term, "/ask");
    let ask = asked(3);
    answer(&ask, json!([]));
    events.until("跳过", |event| {
        event["ev"] == "answered" && event["id"] == ask["id"]
    });
    let clear = || (!screen().contains("question")).then_some(());
    home.wait_or("终端里也没了", clear, screen);
}

/// 答提问要打开几页：这一轮没断过，计时接着数；做完了又开的一轮从头算。
#[test]
fn 答着提问_这一轮的计时不断() {
    let Some(desk) = Desk::new(false) else { return };
    let home = &desk.home;
    let term = desk.open("备份");
    let events = Events::new(home, &term);
    desk.run(&term, "/ask");
    let mut last = Value::Null;
    for round in 0..6 {
        let ask = events.until("提问", |event| {
            event["ev"] == "ask" && event["questions"].as_array().is_some_and(|q| q.len() == 3)
        });
        std::thread::sleep(std::time::Duration::from_secs(3));
        let now = Events::new(home, &term);
        let start = now.until("现在", |event| event["ev"] == "snapshot")["info"]["turn"].clone();
        assert_ne!(start, last, "第 {round} 轮");
        let answers = match round % 2 {
            0 => json!([["网络硬盘"], ["中午"], ["七天"]]),
            _ => json!([]),
        };
        home.api("chat.answer", json!({ "id": term, "ask": ask["id"], "choice": "", "message": "", "answers": answers }));
        let seen = std::cell::RefCell::new(Vec::new());
        now.until("收掉", |event| {
            if event["ev"] == "info" {
                seen.borrow_mut()
                    .push((event["status"].clone(), event["turn"].clone()));
            }
            event["ev"] == "answered"
        });
        events.until("收掉", |event| event["ev"] == "answered");
        desk.run(&term, "/again");
        for (status, turn) in seen.into_inner() {
            assert_eq!(status, "running", "第 {round} 轮");
            assert_eq!(turn, start, "第 {round} 轮");
        }
        last = start;
    }
}

/// 在对话里换速度：替人开关 `/fast`，已经是要的那档不再按（再按就关掉了）；人在终端里换的也看得出。
#[test]
fn 在对话里换速度_干活时也行() {
    let Some(desk) = Desk::new(false) else { return };
    let home = &desk.home;
    let term = desk.open("速度");
    let events = Events::new(home, &term);
    let set = |tier: &str| home.api("chat.set", json!({ "id": term, "tier": tier }));
    let shows = |tier: &str| {
        events.until(tier, |event| event["ev"] == "info" && event["tier"] == tier);
    };
    let fast = || {
        home.kuai(&["session", "capture", &term, "--area", "screen"])
            .contains("medium fast")
    };
    set("fast");
    shows("fast");
    set("fast");
    assert!(fast());
    set("default");
    shows("default");
    assert!(!fast());
    desk.run(&term, "/fast");
    shows("fast");
    // 一轮开着
    desk.run(&term, "/ask");
    events.until("提问", |event| event["ev"] == "ask");
    set("default");
    shows("default");
    assert!(!fast());
    desk.say(&term, "还在吗");
}
