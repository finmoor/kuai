//! 同一个目录里开着几个 Codex：各认各的对话。替身照它占写锁、换对话，见 kuaid 的 `native::fake_codex`。

use super::*;

struct Desk {
    home: Home,
    code: String,
    /// 替身是不占锁的早先的版本
    old: bool,
}

impl Desk {
    fn new(old: bool) -> Option<Desk> {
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

    fn open(&self, name: &str) -> String {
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
