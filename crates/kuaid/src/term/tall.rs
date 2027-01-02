//! 临时把终端改高。全屏的程序（Claude Code）没有往回翻的记录：比屏幕高的提问只画得出底下一截，屏幕很矮时
//! 连选项也收起来。它照终端的大小整屏重画，改高了就都画得出来；看完、答完改回去。
//!
//! 高着的时候对外的大小还是原来的，客户端收不到输出；改回去、程序重画好了，给它们补一份画面（见
//! [`catch_up`]）。有客户端接上来、改大小，会话要归档、kuaid 要换程序，都马上改回去。
//!
//! 状态行窄得没写全的（Antigravity 的权限模式），要看着它换的时候临时改宽，同一套办法。
//!
//! 程序可能正忙着，过好一阵才重画，来回改了两次它也可能只看到最后那个大小。所以改回去时先放回原来的那一屏，
//! 相邻两次改的高度也不一样。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Grid;
use alacritty_terminal::term::cell::Cell;
use fr_core::moment::Moment;

use super::{Screen, Session, Size, State, catch_up};
use crate::sync::LockExt as _;

/// 客户端敲了键、改了大小以后，这么久以内不改：他正在操作
const HANDS: Duration = Duration::from_millis(1500);
/// 改了大小以后：输出停了这么久算重画好了；一直在输出的、一直没有输出的，各等这么久
const DRAWN: Duration = Duration::from_millis(60);
const DRAWING: Duration = Duration::from_millis(600);
const SILENT: Duration = Duration::from_millis(200);
/// 全屏的程序总会重画，没有输出是它忙着、电脑忙着：等这么久
const BUSY: Duration = Duration::from_secs(2);
/// 让程序重画时最多等这么久
const REDRAW: Duration = Duration::from_secs(1);

/// 正高着，或刚改回去、程序还没重画好。
pub(super) struct Tall {
    /// 原来的大小
    base: Size,
    /// 原来的那一屏（备用屏的才有）：改回去时放回，不然是高的那一屏裁剩下的。高着的时候往程序里写过的不留：
    /// 画面该变了
    kept: Option<Grid<Cell>>,
    /// 哪一次改的
    turn: u64,
}

impl Sized {
    /// 程序来了一块输出，`digest` 是改大小时那一屏的摘要，`asks`：里面有问终端的话。只问了话、屏幕没动的不算画：
    /// Windows 的 ConPTY 改了大小先问光标在哪，客户端答了（网络慢的要几百毫秒）程序才画。
    pub(super) fn output(&mut self, screen: &Screen, digest: u64, asks: bool, now: Moment) {
        if self.heard.is_none() && asks && screen.digest() == digest {
            self.asked = true;
        } else {
            self.heard = Some(now);
        }
    }
}

impl Tall {
    /// 往程序里写了字。
    pub(super) fn typed(&mut self) {
        self.kept = None;
    }
}

/// 改高到至少 `rows` 行，照 `odd` 取单数、双数。相邻两次一单一双：改回去又改高、程序还没顾上看的，两次一样高它
/// 就当没变过，不重画。
fn height(rows: u16, odd: bool) -> u16 {
    rows + u16::from(rows % 2 != u16::from(odd))
}

/// 大小最近一次是什么时候变的，那以后程序最近一次输出。
pub(super) struct Sized {
    at: Moment,
    heard: Option<Moment>,
    /// 那以后问过终端光标在哪，还没画
    asked: bool,
    /// 照新的大小画好了：之后的输出是别的
    drawn: bool,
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

    /// 这么久以内有人在客户端里敲过键
    fn handled(&self, within: Duration) -> bool {
        self.touched.is_some_and(|at| at.elapsed() < within)
    }

    fn turn(&self, turn: u64) -> Option<&Tall> {
        self.tall.as_ref().filter(|tall| tall.turn == turn)
    }

    /// 屏幕改成 `size`，放回 `kept`；程序那头由调用的改。
    pub(super) fn set_size(&mut self, size: Size, kept: Option<Grid<Cell>>, now: Moment) {
        self.screen.resize(size);
        if let Some(kept) = kept {
            self.screen.put_back(kept);
        }
        self.activity.resized(&self.screen, now);
        self.sized = Some(Sized {
            at: now,
            heard: None,
            asked: false,
            drawn: false,
        });
    }

    /// 程序照现在的大小画好了：刚变过大小，屏幕上是原来那一屏裁剩下的。
    pub(super) fn drawn(&mut self) -> bool {
        let Some(sized) = &mut self.sized else {
            return true;
        };
        sized.drawn |= match sized.heard {
            Some(at) => at.elapsed() >= DRAWN || sized.at.elapsed() >= DRAWING,
            None if sized.asked || self.screen.full_screen() => sized.at.elapsed() >= BUSY,
            None => sized.at.elapsed() >= SILENT,
        };
        sized.drawn
    }
}

impl Session {
    /// 临时改成 `rows` 行高（见模块的说明）。`asked`：人在对话里点的，有人正在终端里操作也改。
    pub(crate) fn stretch(&self, rows: u16, asked: bool) -> Result<Stretch<'_>, Unstretched> {
        self.enlarge(rows, 0, asked)
    }

    /// 临时改成 `cols` 列宽，别的同 [`Self::stretch`]。
    pub(crate) fn widen(&self, cols: u16, asked: bool) -> Result<Stretch<'_>, Unstretched> {
        self.enlarge(0, cols, asked)
    }

    fn enlarge(&self, rows: u16, cols: u16, asked: bool) -> Result<Stretch<'_>, Unstretched> {
        static TURNS: AtomicU64 = AtomicU64::new(0);
        let mut state = self.state.locked();
        let base = state.screen.size();
        if self.asleep.is_some() || self.ssh.is_some() || state.exit.is_some() {
            return Err(Unstretched::Never);
        }
        if !asked && state.handled(HANDS) || state.tall.is_some() {
            return Err(Unstretched::Busy);
        }
        if base.rows >= rows && base.cols >= cols {
            return Err(Unstretched::Never);
        }
        let turn = TURNS.fetch_add(1, Ordering::Relaxed);
        let kept = state.screen.keep();
        state.tall = Some(Tall { base, kept, turn });
        let rows = match base.rows < rows {
            true => height(rows, state.odd),
            false => base.rows,
        };
        state.odd = !state.odd;
        let cols = base.cols.max(cols);
        self.set_size(&mut state, Size { cols, rows }, None);
        Ok(Stretch {
            session: self,
            turn,
        })
    }

    /// 让程序把画面重画一遍：大小变一行，等它画了再变回去。只发「大小变了」的信号不够，Node 写的程序一看没变就不画。
    pub(crate) fn redraw(&self) {
        let rows = self.state.locked().screen.size().rows;
        let Ok(tall) = self.stretch(rows + 1, false) else {
            return;
        };
        tall.drawn();
    }

    /// 这么久以内有人在客户端里敲过键、改过大小
    pub(crate) fn handled(&self, within: Duration) -> bool {
        self.state.locked().handled(within)
    }

    /// 正高着的马上改回去。
    pub(super) fn lower(&self, state: &mut State) {
        if let Some(tall) = state.tall.take()
            && state.exit.is_none()
        {
            self.set_size(state, tall.base, tall.kept);
        }
    }

    fn set_size(&self, state: &mut State, size: Size, kept: Option<Grid<Cell>>) {
        if state.screen.size() != size {
            state.set_size(size, kept, Moment::now());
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
        let Size { cols, rows: now } = state.screen.size();
        let rows = height(rows, now % 2 == 1);
        if state.turn(self.turn).is_some() {
            self.session.set_size(&mut state, Size { cols, rows }, None);
        }
    }

    /// 改了大小以后，最近一次输出到现在多久了；还没有输出是 None。
    pub(crate) fn quiet(&self) -> Option<Duration> {
        let state = self.session.state.locked();
        state.turn(self.turn)?;
        (state.sized.as_ref()?.heard).map(|at| at.elapsed())
    }

    /// 等程序照新的大小画好（最多 [`REDRAW`]）。
    pub(crate) fn drawn(&self) {
        let start = Instant::now();
        while self.holds()
            && self.quiet().is_none_or(|quiet| quiet < DRAWN)
            && start.elapsed() < REDRAW
        {
            std::thread::sleep(Duration::from_millis(15));
        }
        self.session.state.locked().drawn();
    }
}

impl Drop for Stretch<'_> {
    fn drop(&mut self) {
        {
            let mut state = self.session.state.locked();
            let Some(tall) = (state.tall.as_mut()).filter(|tall| tall.turn == self.turn) else {
                return;
            };
            let (base, kept) = (tall.base, tall.kept.take());
            self.session.set_size(&mut state, base, kept);
        }
        // 等程序照原来的大小画好：客户端看不到中间的样子
        loop {
            std::thread::sleep(Duration::from_millis(15));
            let mut state = self.session.state.locked();
            if state.turn(self.turn).is_none() {
                return;
            }
            if state.drawn() {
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
        let top = || one.session.shot().unwrap().rows[0].text.clone();
        assert_eq!(top(), "bottom", "程序还没重画，先放回原来那一屏");
        one.session.output(b"\x1b[2J\x1b[Hback");
        // 高着的时候的输出没发；先是整份画面，再是之后的输出
        let dump = one.inbox.next().1;
        assert!(dump.starts_with(crate::term::screen::RESET), "{dump:?}");
        let text = String::from_utf8_lossy(&dump);
        assert!(!text.contains("[6n"), "{text}");
        assert_eq!(one.inbox.next().1, b"\x1b[2J\x1b[Hback");

        // 高着的时候往里敲过键：画面该变了，不放回
        let tall = one.session.stretch(30, true).unwrap();
        one.session.input(b"1".to_vec());
        one.session.output(b"\x1b[2J\x1b[Hdone");
        drop(tall);
        assert_eq!(top(), "done");
    }

    #[test]
    fn 改了大小_只问了光标位置的不算画好_接上来改的也等它画() {
        let one = opened();
        let drawn = || one.session.seen().unwrap().drawn;
        one.session.output(b"\x1b[Hsome words");
        for full in [false, true] {
            if full {
                one.session.output(b"\x1b[?1049h\x1b[Hsome words");
            }
            one.session.resize(Size::new(30, 10), None);
            one.session.output(b"\x1b[6n");
            std::thread::sleep(SILENT + DRAWN);
            assert!(!drawn(), "问了还没画，{full}");
            // 画得和原来一样也算画了
            one.session.output(b"\x1b[H\x1b[2Jsome words");
            std::thread::sleep(DRAWN * 2);
            assert!(drawn(), "{full}");
            // 之后再问的不算又没画
            one.session.output(b"\x1b[6n");
            assert!(drawn(), "{full}");

            let (out, _inbox) = mailbox();
            let caller = Caller {
                conn: 2,
                request: 20,
            };
            (one.registry)
                .attach(&one.session.id, SMALL, false, caller, &out)
                .unwrap();
            one.session.output(b"\x1b[6n");
            assert!(!drawn(), "接上来的时候改了大小，{full}");
            one.session.output(b"\x1b[H\x1b[2Jsome words");
            std::thread::sleep(DRAWN * 2);
            assert!(drawn(), "{full}");
        }
    }

    #[test]
    fn 重画一遍_大小真的变过_画了才变回去() {
        let one = opened();
        let session = one.session.clone();
        let done = std::thread::spawn(move || session.redraw());
        let since = Instant::now();
        let tall = Some(Size::new(40, height(11, false)));
        while one.told() != tall {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(DRAWN * 2);
        assert_eq!(one.told(), tall, "还没画");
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

        // 和上一次不一样高：程序忙着没看到改回去过，也知道又变了
        let tall = one.session.stretch(30, false).unwrap();
        assert_eq!(one.told(), Some(Size::new(40, 31)));
        tall.grow(40);
        assert_eq!(one.told(), Some(Size::new(40, 41)));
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
