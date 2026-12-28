//! 提交的改动连着往下滚时，左边的清单跟着选中现在看着的那个文件。
//!
//! 组件库的改动视图不给滚动位置，只能从画出来的认：看得到文件头时，碰到顶边的那个（没有就是第一个
//! 看得到的前面那个）；一个都看不到时整屏是同一个文件，照它从哪边滚出去的认，鼠标扫过一行再对一遍。
//! 「上一处、下一处改动」自己算落在哪（[`Group`]），落点在哪个文件也就知道了。

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::prelude::*;
use gpui_kit::*;

use super::RepoView;

/// 看得到的一个文件头：第几个文件，离顶边多远。
type Head = (usize, i32);

/// 文件头碰到顶边：里面的字离它自己的上边有几个像素
const AT_TOP: i32 = 9;

/// 一处改动（挨着的增删算一处）从哪一行起。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Group {
    file: usize,
    /// 旧的一侧、新的一侧各是第几行
    old: usize,
    new: usize,
    /// 第一行是删除的
    removed: bool,
}

impl Group {
    fn line(&self, side: DiffSide) -> usize {
        match side {
            DiffSide::Original => self.old,
            DiffSide::Modified => self.new,
        }
    }
}

/// 补丁里的每一处改动，从前到后。
pub(super) fn groups(patch: &str) -> Vec<Group> {
    let mut out = Vec::new();
    let mut files = 0usize;
    let (mut old, mut new) = (0usize, 0usize);
    let (mut in_hunk, mut in_group) = (false, false);
    for line in patch.split('\n') {
        if line.starts_with("diff --git ") {
            files += 1;
            in_hunk = false;
            continue;
        }
        if let Some(range) = line.strip_prefix("@@ -") {
            let start = |text: &str| {
                let end = text.find([',', ' ']).unwrap_or(text.len());
                text[..end].parse::<usize>().unwrap_or(0)
            };
            old = start(range);
            new = range.split_once(" +").map_or(0, |(_, rest)| start(rest));
            (in_hunk, in_group) = (true, false);
            continue;
        }
        if !in_hunk {
            continue;
        }
        let changed = matches!(line.as_bytes().first(), Some(b'+' | b'-'));
        let removed = line.starts_with('-');
        if changed && !in_group && files > 0 {
            out.push(Group {
                file: files - 1,
                old,
                new,
                removed,
            });
        }
        match line.as_bytes().first() {
            Some(b'-') => old += 1,
            Some(b'+') => new += 1,
            Some(b' ') => (old, new) = (old + 1, new + 1),
            _ => continue,
        }
        in_group = changed;
    }
    out
}

/// 右边停在哪。
#[derive(Clone, Debug, PartialEq)]
enum Spot {
    /// 这个文件的头上
    Head(usize),
    /// 第几处改动
    Group(usize),
    /// 顶上附近的一行（鼠标扫过的）
    Line(usize, DiffSide, usize),
}

/// 跳到哪里以后，在用户再滚之前，选中的不动：后面的内容不够一屏时滚不到顶上。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Rest {
    #[default]
    No,
    /// 刚跳，等画稳：滚不到顶时头一帧还没收回来，连着两帧一样才算
    Jumped,
    Still,
}

#[derive(Default)]
pub(super) struct Follow {
    /// 左边选中的是第几个文件
    pub(super) at: Option<usize>,
    spot: Option<Spot>,
    rest: Rest,
    /// 跳过几次：跳以前画的那一帧不算数
    turn: usize,
    /// 上次画出来的文件头，和那时改动区多高
    heads: Vec<Head>,
    high: i32,
    groups: Arc<Vec<Group>>,
    /// 路径是第几个文件
    index: Rc<HashMap<SharedString, usize>>,
}

impl Follow {
    /// 换了一份改动：从头看起。
    pub(super) fn reset(
        &mut self,
        groups: Arc<Vec<Group>>,
        paths: impl Iterator<Item = SharedString>,
    ) {
        let index: HashMap<_, _> = paths.enumerate().map(|(ix, path)| (path, ix)).collect();
        let first = (!index.is_empty()).then_some(0);
        *self = Follow {
            at: first,
            spot: first.map(Spot::Head),
            rest: Rest::Jumped,
            turn: self.turn + 1,
            groups,
            index: Rc::new(index),
            ..Follow::default()
        };
    }

    /// 没有改动可看了。
    pub(super) fn clear(&mut self) {
        self.reset(Arc::default(), std::iter::empty());
    }

    /// 跳到了第几个文件。
    pub(super) fn jumped(&mut self, file: usize) {
        self.at = Some(file);
        self.spot = Some(Spot::Head(file));
        self.rest = Rest::Jumped;
        self.turn += 1;
    }

    /// 跳到了一行（搜索）。
    pub(super) fn jumped_to(&mut self, file: usize, side: DiffSide, line: usize) {
        self.jumped(file);
        self.spot = Some(Spot::Line(file, side, line));
    }

    /// 顶上正好是选中的那个文件的文件头。
    pub(super) fn at_head(&self) -> Option<usize> {
        let top = |(file, y): &Head| Some(*file) == self.at && (0..=AT_TOP).contains(y);
        self.at.filter(|_| self.heads.iter().any(top))
    }

    /// 用户滚了：停在哪不知道了。
    fn scrolled(&mut self) {
        self.spot = None;
        self.rest = Rest::No;
    }

    /// 这一帧画出来的文件头。选中的变了返回 true。
    fn drawn(&mut self, heads: Vec<Head>, high: i32) -> bool {
        if heads == self.heads && high == self.high {
            if self.rest == Rest::Jumped {
                self.rest = Rest::Still;
            }
            return false;
        }
        let resized = high != self.high;
        let before = std::mem::replace(&mut self.heads, heads);
        self.high = high;
        if self.rest == Rest::Jumped || (self.rest == Rest::Still && resized) {
            return false;
        }
        self.scrolled();
        let next = at_top(&self.heads, &before, self.at, high);
        let changed = next != self.at;
        self.at = next;
        changed
    }

    /// 鼠标扫过一行。选中的变了返回 true。
    fn hovered(&mut self, line: &DiffLinePosition) -> bool {
        if self.rest != Rest::No {
            return false;
        }
        let Some(file) = self.index.get(line.path()).copied() else {
            return false;
        };
        self.spot = Some(Spot::Line(file, line.side(), line.line()));
        // 看得到文件头时照文件头认：扫过的可能是下面那个文件的
        if !self.heads.is_empty() || self.at == Some(file) {
            return false;
        }
        self.at = Some(file);
        true
    }

    /// 从停着的地方往前、往后的一处改动；不知道停在哪、没有改动时没有。`open`：这个文件没收起。
    fn step(&self, forward: bool, open: impl Fn(usize) -> bool) -> Option<usize> {
        let spot = self.spot.as_ref()?;
        // 这一处在停着的地方之后、之前
        let after = |ix: usize, group: &Group| match spot {
            Spot::Head(file) => group.file >= *file,
            Spot::Group(at) => ix > *at,
            Spot::Line(file, side, line) => {
                group.file > *file || (group.file == *file && group.line(*side) > *line)
            }
        };
        let before = |ix: usize, group: &Group| match spot {
            Spot::Head(file) => group.file < *file,
            Spot::Group(at) => ix < *at,
            Spot::Line(file, side, line) => {
                group.file < *file || (group.file == *file && group.line(*side) < *line)
            }
        };
        let all = || {
            let groups = self.groups.iter().enumerate();
            groups.filter(|(_, group)| open(group.file))
        };
        let found = match forward {
            true => all()
                .find(|(ix, group)| after(*ix, group))
                .or_else(|| all().next()),
            false => all()
                .rfind(|(ix, group)| before(*ix, group))
                .or_else(|| all().next_back()),
        };
        found.map(|(ix, _)| ix)
    }
}

/// 顶上是哪个文件。`before` 是上次画出来的文件头，`was` 是上次认出来的。
fn at_top(heads: &[Head], before: &[Head], was: Option<usize>, high: i32) -> Option<usize> {
    if let Some((file, _)) = heads.iter().rev().find(|(_, y)| *y <= AT_TOP) {
        return Some(*file);
    }
    if let Some((file, _)) = heads.first() {
        return Some(file.saturating_sub(1));
    }
    // 都滚出去了：往上出去的，是最后那个文件；往下出去的，是第一个的前一个
    let (Some((first, top)), Some((last, _))) = (before.first(), before.last()) else {
        return was;
    };
    match *top < high / 2 {
        true => Some(*last),
        false => Some(first.saturating_sub(1)),
    }
}

/// 每一帧收着画出来的文件头。
#[derive(Clone, Default)]
pub(super) struct Heads(Rc<RefCell<Vec<(usize, Pixels)>>>);

impl Heads {
    /// 放在文件头里：画到它时记下在哪。
    fn mark(&self, file: usize) -> impl IntoElement + use<> {
        let heads = self.0.clone();
        canvas(
            move |bounds, _, _| heads.borrow_mut().push((file, bounds.top())),
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

impl RepoView {
    /// 全部改动那块视图包上一层：认出现在看着哪个文件。
    pub(super) fn follow_diff(
        &self,
        heads: Heads,
        diff: impl IntoElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let view = cx.entity().downgrade();
        let start = heads.0.clone();
        let wheel = view.clone();
        div()
            .size_full()
            .relative()
            .child(
                canvas(move |_, _, _| start.borrow_mut().clear(), |_, _, _, _| {})
                    .absolute()
                    .size_0(),
            )
            .child(diff)
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let Some(this) = view.upgrade() else {
                            return;
                        };
                        let follow = &this.read(cx).history.follow;
                        let turn = follow.turn;
                        // 刚跳过：再画一帧，看画稳了没有
                        if follow.rest == Rest::Jumped {
                            window.request_animation_frame();
                        }
                        let mut seen: Vec<Head> = (heads.0.borrow().iter())
                            .map(|(file, top)| (*file, f32::from(*top - bounds.top()) as i32))
                            .collect();
                        seen.sort_unstable();
                        seen.dedup_by_key(|head| head.0);
                        let high = f32::from(bounds.size.height) as i32;
                        let view = view.clone();
                        cx.defer(move |cx| {
                            view.update(cx, |this, cx| {
                                let follow = &mut this.history.follow;
                                if follow.turn == turn && follow.drawn(seen, high) {
                                    this.reveal_followed();
                                    cx.notify();
                                }
                            })
                            .ok();
                        });
                    },
                    move |bounds, _, window, _| {
                        window.on_mouse_event(move |event: &ScrollEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && bounds.contains(&event.position) {
                                (wheel.update(cx, |this, _| this.history.follow.scrolled())).ok();
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
    }

    /// 文件头里加一个记位置的；鼠标扫过一行时对一遍。
    pub(super) fn follow_mark(
        &self,
        heads: &Heads,
    ) -> impl Fn(&SharedString) -> Option<AnyElement> + 'static + use<> {
        let (heads, index) = (heads.clone(), self.history.follow.index.clone());
        move |path| {
            let file = index.get(path)?;
            Some(heads.mark(*file).into_any_element())
        }
    }

    pub(super) fn follow_hover(
        &self,
        cx: &mut Context<Self>,
    ) -> impl Fn(Option<&DiffLinePosition>, &mut Window, &mut App) + 'static + use<> {
        let view = cx.entity().downgrade();
        move |line, _, cx| {
            let Some(line) = line else {
                return;
            };
            view.update(cx, |this, cx| {
                if this.history.follow.hovered(line) {
                    this.reveal_followed();
                    cx.notify();
                }
            })
            .ok();
        }
    }

    /// 在改动中搜索跳到了一处：清单跟过去。单看一个文件时清单本来就停在它上面。
    pub(in crate::repo) fn follow_hit(&mut self, file: usize, line: &DiffLinePosition) {
        if self.history.single.is_none() {
            (self.history.follow).jumped_to(file, line.side(), line.line());
            self.reveal_followed();
        }
    }

    /// 全部改动里的上一处、下一处改动。
    pub(super) fn step_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let diff = self.history_diff_state();
        if self.history.single.is_none() {
            let state = diff.read(cx);
            let next = (self.history.follow).step(forward, |file| {
                (self.history.files.get(file))
                    .is_some_and(|file| !state.is_file_collapsed(&file.path))
            });
            if let Some(ix) = next {
                let group = self.history.follow.groups[ix];
                let side = match group.removed {
                    true => DiffSide::Original,
                    false => DiffSide::Modified,
                };
                let path = self.history.files[group.file].path.clone();
                let line = DiffLinePosition::new(path, side, group.line(side));
                diff.update(cx, |state, cx| state.scroll_to_line(line, cx));
                self.history.follow.jumped(group.file);
                self.history.follow.spot = Some(Spot::Group(ix));
                self.reveal_followed();
                cx.notify();
                return;
            }
        }
        diff.update(cx, |state, cx| match forward {
            true => state.next_change(cx),
            false => state.previous_change(cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Follow, Group, Rest, Spot, at_top, groups};
    use gpui_kit::SharedString;
    use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
    use std::sync::Arc;

    const PATCH: &str = "diff --git a/a.rs b/a.rs
--- a/a.rs
+++ b/a.rs
@@ -3,6 +3,7 @@ fn x
 一
-二
--- 三
+贰
 四
+五
 六
@@ -40 +41 @@
-末
+尾
\\ No newline at end of file
diff --git a/pic.png b/pic.png
Binary files a/pic.png and b/pic.png differ
diff --git a/new.rs b/new.rs
--- /dev/null
+++ b/new.rs
@@ -0,0 +1,2 @@
+a
+b
";

    fn follow() -> Follow {
        let mut follow = Follow::default();
        let paths = ["a.rs", "pic.png", "new.rs"].map(SharedString::from);
        follow.reset(Arc::new(groups(PATCH)), paths.into_iter());
        follow
    }

    #[test]
    fn 补丁里的每一处改动_挨着的算一处() {
        let group = |file, old, new, removed| Group {
            file,
            old,
            new,
            removed,
        };
        assert_eq!(
            groups(PATCH),
            [
                group(0, 4, 4, true),
                group(0, 7, 6, false),
                group(0, 40, 41, true),
                group(2, 0, 1, false),
            ]
        );
    }

    #[test]
    fn 顶上是哪个文件() {
        // 碰到顶边的那个；没有就是第一个看得到的前面那个
        assert_eq!(at_top(&[(2, 0), (3, 80)], &[], None, 500), Some(2));
        assert_eq!(at_top(&[(2, -12), (3, 6)], &[], None, 500), Some(3));
        assert_eq!(at_top(&[(3, 80)], &[], None, 500), Some(2));
        assert_eq!(at_top(&[(0, 30)], &[], None, 500), Some(0));
        // 一个都看不到：从哪边滚出去的
        assert_eq!(at_top(&[], &[(3, 40)], Some(2), 500), Some(3));
        assert_eq!(at_top(&[], &[(3, 470)], Some(2), 500), Some(2));
        // 一直看不到：还是原来那个
        assert_eq!(at_top(&[], &[], Some(5), 500), Some(5));
    }

    #[test]
    fn 点了一个文件_滚不到顶上也选中它_再滚才跟着走() {
        let mut f = follow();
        assert_eq!(f.at, Some(0));
        assert!(!f.drawn(vec![(0, 5), (1, 300)], 500));
        // 点最后一个：后面不够一屏，头一帧在顶上，下一帧收回到中间
        f.jumped(2);
        assert!(!f.drawn(vec![(2, 5)], 500));
        assert!(!f.drawn(vec![(1, 100), (2, 200)], 500));
        assert!(!f.drawn(vec![(1, 100), (2, 200)], 500));
        assert_eq!((f.at, f.rest), (Some(2), Rest::Still));
        // 拉高了一点：不算滚
        assert!(!f.drawn(vec![(1, 150), (2, 250)], 550));
        assert_eq!(f.at, Some(2));
        assert!(f.drawn(vec![(1, 180), (2, 280)], 550));
        assert_eq!(f.at, Some(0));
        assert_eq!(f.spot, None);
    }

    #[test]
    fn 看不到文件头时_鼠标扫过一行就对上() {
        let mut f = follow();
        f.drawn(vec![(0, 5)], 500);
        // 拖滚动条一下到了后面的大文件里
        f.scrolled();
        assert!(!f.drawn(vec![], 500));
        assert_eq!(f.at, Some(0));
        let line = |path: &str| DiffLinePosition::new(path.to_string(), DiffSide::Modified, 9);
        assert!(f.hovered(&line("new.rs")));
        assert_eq!(f.at, Some(2));
        assert!(!f.hovered(&line("没有这个")));
        // 看得到文件头时照文件头：扫过的可能是下面那个文件的
        f.drawn(vec![(2, 200)], 500);
        assert_eq!(f.at, Some(1));
        assert!(!f.hovered(&line("new.rs")));
        assert_eq!(f.at, Some(1));
    }

    #[test]
    fn 上一处下一处_收起的文件跳过_到头绕回() {
        let mut f = follow();
        let open = |_: usize| true;
        assert_eq!(f.step(true, open), Some(0));
        f.spot = Some(Spot::Group(0));
        assert_eq!(f.step(true, open), Some(1));
        assert_eq!(f.step(false, open), Some(3));
        f.spot = Some(Spot::Group(2));
        assert_eq!(f.step(true, open), Some(3));
        assert_eq!(f.step(true, |file| file != 2), Some(0));
        // 停在一行上
        f.spot = Some(Spot::Line(0, DiffSide::Modified, 6));
        assert_eq!(
            (f.step(true, open), f.step(false, open)),
            (Some(2), Some(0))
        );
        // 停在后面文件的头上：往回是前一个文件的最后一处
        f.spot = Some(Spot::Head(1));
        assert_eq!(
            (f.step(true, open), f.step(false, open)),
            (Some(3), Some(2))
        );
        // 用户滚过了，不知道停在哪
        f.scrolled();
        assert_eq!(f.step(true, open), None);
    }
}
