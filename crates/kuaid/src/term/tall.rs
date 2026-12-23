//! 临时把终端改高。全屏的程序（Claude Code）没有往回翻的记录：比屏幕高的提问只画得出底下一截，屏幕很矮时
//! 连选项也收起来。它照终端的大小整屏重画，改高了就都画得出来；看完、答完改回去。
//!
//! 高着的时候对外的大小还是原来的，客户端收不到输出；改回去、程序重画好了，给它们补一份画面（见
//! [`catch_up`]）。有客户端接上来、改大小，会话要归档、kuaid 要换程序，都马上改回去。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fr_core::moment::Moment;

use super::{Session, Size, State, catch_up};
use crate::sync::LockExt as _;

/// 客户端敲了键、改了大小以后，这么久以内不改：他正在操作
const HANDS: Duration = Duration::from_millis(1500);
/// 改回去以后：输出停了这么久算重画好了；一直在输出的、一直没有输出的，各等这么久
const DRAWN: Duration = Duration::from_millis(60);
const DRAWING: Duration = Duration::from_millis(600);
const SILENT: Duration = Duration::from_millis(200);
/// 让程序重画时最多等这么久
const REDRAW: Duration = Duration::from_secs(1);

/// 正高着，或刚改回去、程序还没重画好。
pub(super) struct Tall {
    /// 原来的大小
    base: Size,
    /// 哪一次改的
    turn: u64,
    /// 改了大小以后最近一次输出
    heard: Option<Moment>,
}

impl Tall {
    pub(super) fn heard(&mut self) {
        self.heard = Some(Moment::now());
    }
}

/// 没改成高的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unstretched {
    /// 有人正在这个终端里操作，正高着：过一会儿再来
    Busy,
    /// 用不着、改不了：已经有这么高、结束了、休眠了
    Never,
}

/// 把终端临时改高的这一段；放掉时改回去。
pub(crate) struct Stretch<'a> {
    session: &'a Session,
    turn: u64,
}

impl State {
    /// 对外说的大小：临时改高的照原来的。
    pub(super) fn size(&self) -> Size {
        (self.tall.as_ref()).map_or(self.screen.size(), |tall| tall.base)
    }

    fn turn(&self, turn: u64) -> Option<&Tall> {
        self.tall.as_ref().filter(|tall| tall.turn == turn)
    }
}

impl Session {
    /// 临时改成 `rows` 行高（见模块的说明）。`asked`：人在对话里点的，有人正在终端里操作也改。
    pub(crate) fn stretch(&self, rows: u16, asked: bool) -> Result<Stretch<'_>, Unstretched> {
        static TURNS: AtomicU64 = AtomicU64::new(0);
        let mut state = self.state.locked();
        let base = state.screen.size();
        if self.asleep.is_some() || self.ssh.is_some() || state.exit.is_some() {
            return Err(Unstretched::Never);
        }
        let hands = !asked && state.touched.is_some_and(|at| at.elapsed() < HANDS);
        if hands || state.tall.is_some() {
            return Err(Unstretched::Busy);
        }
        if base.rows >= rows {
            return Err(Unstretched::Never);
        }
        let turn = TURNS.fetch_add(1, Ordering::Relaxed);
        state.tall = Some(Tall {
            base,
            turn,
            heard: None,
        });
        self.set_size(&mut state, Size { rows, ..base });
        Ok(Stretch {
            session: self,
            turn,
        })
    }

    /// 让程序把画面重画一遍：大小变一行，等它画了再变回去。只发「大小变了」的信号不够，Node 写的程序一看没变就不画。
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) fn redraw(&self) {
        let rows = self.state.locked().screen.size().rows;
        let Ok(tall) = self.stretch(rows + 1, false) else {
            return;
        };
        let start = Instant::now();
        while tall.holds()
            && tall.quiet().is_none_or(|quiet| quiet < DRAWN)
            && start.elapsed() < REDRAW
        {
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    /// 正高着的马上改回去。
    pub(super) fn lower(&self, state: &mut State) {
        if let Some(tall) = state.tall.take()
            && state.exit.is_none()
        {
            self.set_size(state, tall.base);
        }
    }

    fn set_size(&self, state: &mut State, size: Size) {
        if state.screen.size() != size {
            state.screen.resize(size);
            state.activity.resized(&state.screen, Moment::now());
            self.backend.resize(size);
        }
    }
}

impl Stretch<'_> {
    /// 还高着（没有被别人改回去）。
    pub(crate) fn holds(&self) -> bool {
        self.session.state.locked().turn(self.turn).is_some()
    }

    /// 再高一些。
    pub(crate) fn grow(&self, rows: u16) {
        let mut state = self.session.state.locked();
        let cols = state.screen.size().cols;
        if state.turn(self.turn).is_some() {
            self.resize(&mut state, Size { cols, rows });
        }
    }

    /// 改了大小以后，最近一次输出到现在多久了；还没有输出是 None。
    pub(crate) fn quiet(&self) -> Option<Duration> {
        let state = self.session.state.locked();
        state.turn(self.turn)?.heard.map(|at| at.elapsed())
    }

    fn resize(&self, state: &mut State, size: Size) {
        if let Some(tall) = state.tall.as_mut() {
            tall.heard = None;
        }
        self.session.set_size(state, size);
    }
}

impl Drop for Stretch<'_> {
    fn drop(&mut self) {
        {
            let mut state = self.session.state.locked();
            let Some(base) = state.turn(self.turn).map(|tall| tall.base) else {
                return;
            };
            self.resize(&mut state, base);
        }
        // 等程序照原来的大小画好：客户端看不到中间的样子
        let start = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(15));
            let mut state = self.session.state.locked();
            let Some(tall) = state.turn(self.turn) else {
                return;
            };
            let drawn = match tall.heard {
                Some(at) => at.elapsed() >= DRAWN,
                None => start.elapsed() >= SILENT,
            };
            if drawn || start.elapsed() >= DRAWING {
                state.tall = None;
                catch_up(&mut state);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use fr_core::protocol::TermOpen;

    use super::*;
    use crate::term::tests::{Fake, Inbox, fake_registry, mailbox};
    use crate::term::{Caller, Registry};

    struct Opened {
        registry: Registry,
        session: Arc<Session>,
        fake: Arc<Fake>,
        inbox: Inbox,
    }

    const SMALL: Size = Size { cols: 40, rows: 10 };

    fn opened() -> Opened {
        let (registry, fakes) = fake_registry();
        let (out, mut inbox) = mailbox();
        let params = TermOpen {
            key: "/repo".into(),
            cwd: "/repo".into(),
            cols: SMALL.cols,
            rows: SMALL.rows,
            ..TermOpen::default()
        };
        let caller = Caller {
            conn: 1,
            request: 10,
        };
        registry.open(&params, Vec::new(), caller, &out).unwrap();
        let session = registry.get(&inbox.opened().term).unwrap();
        let fake = fakes.locked()[0].clone();
        Opened {
            registry,
            session,
            fake,
            inbox,
        }
    }

    impl Opened {
        fn told(&self) -> Option<Size> {
            *self.fake.size.locked()
        }

        fn said(&self) -> (u16, u16) {
            let list = self.registry.list();
            (list[0].cols, list[0].rows)
        }

        fn rows(&self) -> usize {
            self.session.shot().unwrap().rows.len()
        }
    }

    #[test]
    fn 临时改高_对外还是原来的大小_客户端收不到输出_改回去补一份画面() {
        let mut one = opened();
        one.session.output(b"\x1b[?1049h\x1b[Hbottom");
        assert_eq!(one.inbox.next().1, b"\x1b[?1049h\x1b[Hbottom");
        {
            let tall = one.session.stretch(30, false).unwrap();
            assert_eq!(one.told(), Some(Size::new(40, 30)));
            assert_eq!((one.said(), one.rows()), ((40, 10), 30));
            assert_eq!(tall.quiet(), None);
            let twice = one.session.stretch(50, true).err();
            assert_eq!(twice, Some(Unstretched::Busy), "正高着的不再改一次");
            // 程序照新的大小重画，顺便问了一句终端（没有客户端替它答）
            (one.session).output(b"\x1b[2J\x1b[Htop\x1b[25;1Hbottom\x1b[6n");
            assert!(tall.quiet().is_some() && tall.holds());
            assert_eq!(*one.fake.written.locked(), b"\x1b[25;7R");
            assert_eq!(one.session.shot().unwrap().rows[24].text, "bottom");
            tall.grow(40);
            assert_eq!((one.told(), one.rows()), (Some(Size::new(40, 40)), 40));
            assert_eq!(tall.quiet(), None, "又改了大小，等它再画");
        }
        assert_eq!(one.told(), Some(SMALL));
        assert_eq!((one.said(), one.rows()), ((40, 10), 10));
        one.session.output(b"\x1b[2J\x1b[Hback");
        // 高着的时候的输出没发；先是整份画面，再是之后的输出
        let dump = one.inbox.next().1;
        assert!(dump.starts_with(crate::term::screen::RESET), "{dump:?}");
        let text = String::from_utf8_lossy(&dump);
        assert!(!text.contains("[6n"), "{text}");
        assert_eq!(one.inbox.next().1, b"\x1b[2J\x1b[Hback");
    }

    #[test]
    fn 重画一遍_大小真的变过_画了才变回去() {
        let one = opened();
        let session = one.session.clone();
        let done = std::thread::spawn(move || session.redraw());
        let since = Instant::now();
        while one.told() != Some(Size::new(40, 11)) {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(DRAWN * 2);
        assert_eq!(one.told(), Some(Size::new(40, 11)), "还没画");
        one.session.output(b"\x1b[2J\x1b[Hdrawn");
        done.join().unwrap();
        assert_eq!((one.told(), one.rows()), (Some(SMALL), 10));
        assert!(since.elapsed() < REDRAW);
    }

    #[test]
    fn 临时改高着_有人接上来_改大小_马上改回去_正在操作的不改() {
        let one = opened();
        let tall = one.session.stretch(30, false).unwrap();
        let (out, _inbox) = mailbox();
        let term = one.session.id.clone();
        let watcher = Caller {
            conn: 2,
            request: 20,
        };
        let asked = Size::new(80, 24);
        (one.registry)
            .attach(&term, asked, true, watcher, &out)
            .unwrap();
        assert!(!tall.holds(), "只看的来了也改回去");
        assert_eq!((one.told(), one.rows()), (Some(SMALL), 10));
        drop(tall);

        let tall = one.session.stretch(30, false).unwrap();
        one.session.resize(asked, None);
        assert!(!tall.holds());
        drop(tall);
        assert_eq!((one.told(), one.said()), (Some(asked), (80, 24)));

        // 刚改过大小、刚敲过键：过一会儿再来；人在对话里点的马上改
        let refused = |asked| one.session.stretch(30, asked).err();
        assert_eq!(refused(false), Some(Unstretched::Busy));
        let long_ago = || one.session.state.locked().touched = None;
        long_ago();
        one.session.fingers(b"\x1b[I");
        one.session.fingers(b"\x1b]11;rgb:00/00/00\x1b\\");
        one.session.fingers(b"\x1b[12;1R");
        assert_eq!(refused(false), None, "终端自己的应答不算");
        one.session.fingers(b"\x1b[A");
        assert_eq!(refused(false), Some(Unstretched::Busy));
        assert_eq!(refused(true), None);
        long_ago();
        assert_eq!(
            one.session.stretch(24, false).err(),
            Some(Unstretched::Never),
            "已经有这么高"
        );

        // 高着的时候程序结束：归档的是原来的大小
        let tall = one.session.stretch(30, false).unwrap();
        one.session.finish(Some(0));
        assert!(!tall.holds());
        drop(tall);
        assert_eq!(one.session.archive_view().rows, 24);
        assert_eq!(refused(false), Some(Unstretched::Never));
    }
}
