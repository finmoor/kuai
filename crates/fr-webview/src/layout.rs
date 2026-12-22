//! 放网页的子窗口摆在哪、什么形状：看得见的那一块，挖掉被浮层盖住的地方。
//!
//! 界面上算的是逻辑像素（窗口左上角为原点），交给系统的是物理像素（[`Rect`]）。

use fr_ui::floating::Float;
use gpui_kit::{Bounds, Corners, Edges, Pixels, Point, point, px, size};

/// 每隔这么远问一个点：再小的浮层认不出来（菜单最矮三十几）
const STEP: f32 = 32.;
/// 离边这么近的不问：分栏的拖动条会伸进来几个像素，不算盖住
const EDGE: f32 = 6.;
/// 盖住的边找到这么准
const FINE: f32 = 1. / 16.;

/// 物理像素的矩形，右、下不含在内。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rect {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl Rect {
    /// 逻辑像素换成物理像素，四边各自取整：挨着的两块换完还是挨着。
    pub(crate) fn of(bounds: Bounds<Pixels>, scale: f32) -> Self {
        let at = |value: Pixels| (f32::from(value) * scale).round() as i32;
        Self {
            left: at(bounds.left()),
            top: at(bounds.top()),
            right: at(bounds.right()),
            bottom: at(bounds.bottom()),
        }
    }

    pub(crate) fn width(self) -> i32 {
        self.right - self.left
    }

    pub(crate) fn height(self) -> i32 {
        self.bottom - self.top
    }

    pub(crate) fn is_empty(self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    /// 换成以 `origin` 的左上角为原点。
    fn within(self, origin: Rect) -> Self {
        Self {
            left: self.left - origin.left,
            top: self.top - origin.top,
            right: self.right - origin.left,
            bottom: self.bottom - origin.top,
        }
    }
}

/// 子窗口上的一个洞。位置以子窗口左上角为原点，可以伸到外面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hole {
    pub(crate) rect: Rect,
    /// 圆角半径
    pub(crate) radius: i32,
}

/// 子窗口的位置和形状。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Frame {
    /// 子窗口在主窗口里的位置：网页看得见的那一块
    pub(crate) area: Rect,
    /// 整个网页在子窗口里的位置：上、左边滚出去的是负的
    pub(crate) page: Rect,
    pub(crate) holes: Vec<Hole>,
    /// 四个角的圆角半径：左上、右上、右下、左下
    pub(crate) corners: [i32; 4],
}

impl Frame {
    /// 网页占 `bounds`，只有 `mask` 里的看得见，被 `floats` 盖着。一点都看不见时是 None。
    pub(crate) fn new(
        bounds: Bounds<Pixels>,
        mask: Bounds<Pixels>,
        floats: &[Float],
        corners: Corners<Pixels>,
        scale: f32,
    ) -> Option<Self> {
        let page = Rect::of(bounds, scale);
        let area = Rect::of(bounds.intersect(&mask), scale);
        if area.is_empty() {
            return None;
        }
        let radius = |radius: Pixels| (f32::from(radius) * scale).round() as i32;
        // 滚出去、裁掉了的角不用圆
        let corner = |shown: bool, value: Pixels| match shown {
            true => radius(value),
            false => 0,
        };
        let (left, top) = (area.left == page.left, area.top == page.top);
        let (right, bottom) = (area.right == page.right, area.bottom == page.bottom);
        let holes = floats
            .iter()
            .map(|float| Hole {
                rect: Rect::of(float.bounds, scale).within(area),
                radius: radius(float.radius),
            })
            .filter(|hole| {
                let Rect {
                    left,
                    top,
                    right,
                    bottom,
                } = hole.rect;
                left < area.width() && top < area.height() && right > 0 && bottom > 0
            })
            .collect();
        Some(Self {
            area,
            page: page.within(area),
            holes,
            corners: [
                corner(left && top, corners.top_left),
                corner(right && top, corners.top_right),
                corner(right && bottom, corners.bottom_right),
                corner(left && bottom, corners.bottom_left),
            ],
        })
    }

    /// 主窗口里的这一点上露着的是网页。
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn shows(&self, x: i32, y: i32) -> bool {
        let inside = |rect: Rect, x: i32, y: i32| {
            (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
        };
        let (left, top) = (x - self.area.left, y - self.area.top);
        inside(self.area, x, y) && !(self.holes.iter()).any(|hole| inside(hole.rect, left, top))
    }
}

/// 网页被浮层盖住的地方。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cover {
    /// 盖住几块（没盖住时是空的）
    Parts(Vec<Bounds<Pixels>>),
    /// 整块盖住：对话框、命令面板底下铺满窗口的那层
    Whole,
}

/// 问 `area` 里的点盖没盖住，拼成矩形。浮层挡鼠标的范围都是矩形，所以一行行问：每行找出盖住的几段，
/// 相邻两行不一样时再找从哪里变的。
pub(crate) fn cover(area: Bounds<Pixels>, covered: impl Fn(Point<Pixels>) -> bool) -> Cover {
    let (left, right) = (f32::from(area.left()), f32::from(area.right()));
    let (top, bottom) = (f32::from(area.top()), f32::from(area.bottom()));
    let columns = marks(left, right);
    let row = |y: f32| {
        let hidden = |x: f32| covered(point(px(x), px(y)));
        let mut runs: Vec<(f32, f32)> = Vec::new();
        let mut start = None;
        let mut before = None;
        for &x in &columns {
            match (hidden(x), start) {
                (true, None) => {
                    start = Some(match before {
                        Some(out) => edge(out, x, hidden),
                        None => reach(left, x, hidden),
                    });
                }
                (false, Some(from)) => {
                    runs.push((from, before.map_or(x, |inside| edge(x, inside, hidden))));
                    start = None;
                }
                _ => {}
            }
            before = Some(x);
        }
        let last = before.unwrap_or(left);
        runs.extend(start.map(|from| (from, reach(right, last, hidden))));
        runs
    };
    let rows = marks(top, bottom);
    let mut parts = Vec::new();
    let mut whole = true;
    // 从哪一行到哪一行；头一行上面、末一行下面还有一条没问过（空着的），各段自己找
    let mut close = |from: Option<f32>, to: Option<f32>, runs: &[(f32, f32)]| {
        whole &= matches!(runs, [(a, b)] if *a <= left && *b >= right);
        for &(a, b) in runs {
            let hidden = |y: f32| covered(point(px((a + b) / 2.), px(y)));
            let first = from.unwrap_or_else(|| reach(top, rows[0], hidden));
            let last = to.unwrap_or_else(|| reach(bottom, rows[rows.len() - 1], hidden));
            whole &= (from.is_some() || first <= top) && (to.is_some() || last >= bottom);
            let origin = point(px(a), px(first));
            parts.push(Bounds::new(origin, size(px(b - a), px(last - first))));
        }
    };
    let mut from = None;
    let mut runs = row(rows[0]);
    for pair in rows.windows(2) {
        let next = row(pair[1]);
        if alike(&next, &runs) {
            continue;
        }
        let at = edge(pair[0], pair[1], |y| !alike(&row(y), &runs));
        close(from, Some(at), &runs);
        (from, runs) = (Some(at), next);
    }
    close(from, None, &runs);
    match whole {
        true => Cover::Whole,
        false => Cover::Parts(parts),
    }
}

/// 照盖住的几块 `parts`（见 [`cover`]）和记下的浮层 `noted`（见 [`fr_ui::floating`]）挖洞。没记下的
/// 是组件库的菜单、弹层：圆角是 `radius`，边线画在外面一像素。
pub(crate) fn floats(
    area: Bounds<Pixels>,
    parts: &[Bounds<Pixels>],
    noted: Vec<Float>,
    radius: Pixels,
) -> Vec<Float> {
    let line = px(1.);
    let own: Vec<Bounds<Pixels>> = (parts.iter())
        .filter(|part| {
            let known = |float: &Float| part.is_contained_within(&float.bounds.dilate(line));
            !noted.iter().any(known)
        })
        .copied()
        .collect();
    let mut floats = noted;
    for (ix, part) in own.iter().enumerate() {
        // 挨着的几块是同一个浮层、或菜单带着子菜单切成的，中间的角不圆
        let touches = (own.iter().enumerate())
            .any(|(other, bounds)| other != ix && bounds.dilate(line).intersects(part));
        let radius = match touches {
            true => px(0.),
            false => radius + line,
        };
        // 伸出网页的那一边接着往外伸：角在外面，不在边上咬掉一块
        let past = |edge: Pixels, border: Pixels| match (edge - border).abs() <= px(0.5) {
            true => radius + line,
            false => line,
        };
        floats.push(Float {
            bounds: part.extend(Edges {
                top: past(part.top(), area.top()),
                right: past(part.right(), area.right()),
                bottom: past(part.bottom(), area.bottom()),
                left: past(part.left(), area.left()),
            }),
            radius,
        });
    }
    floats
}

/// 从 `inside`（盖住的）往边 `border` 去，盖到哪为止。
fn reach(border: f32, inside: f32, within: impl Fn(f32) -> bool) -> f32 {
    let outermost = border + (inside - border).signum() * FINE;
    match within(outermost) {
        true => border,
        false => edge(outermost, inside, within),
    }
}

/// 从 `from` 到 `to` 每隔 [`STEP`] 以内问一个点，两头离边 [`EDGE`]。
fn marks(from: f32, to: f32) -> Vec<f32> {
    let (first, last) = (from + EDGE, to - EDGE);
    if last <= first {
        return vec![(from + to) / 2.];
    }
    let count = ((last - first) / STEP).ceil().max(1.);
    (0..=count as usize)
        .map(|ix| first + (last - first) * ix as f32 / count)
        .collect()
}

/// `outside` 在外面、`inside` 在里面（`within` 为真），找两者之间的边。
fn edge(mut outside: f32, mut inside: f32, within: impl Fn(f32) -> bool) -> f32 {
    while (inside - outside).abs() > FINE {
        let middle = (inside + outside) / 2.;
        match within(middle) {
            true => inside = middle,
            false => outside = middle,
        }
    }
    (inside + outside) / 2.
}

fn alike(a: &[(f32, f32)], b: &[(f32, f32)]) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() <= FINE * 2.;
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| near(a.0, b.0) && near(a.1, b.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    /// 这几块浮层盖住了 `area` 的哪几处（按 2 倍缩放换成物理像素）。
    fn parts(area: Bounds<Pixels>, floats: &[Bounds<Pixels>]) -> Vec<Rect> {
        let covered = |at: Point<Pixels>| floats.iter().any(|float| float.contains(&at));
        match cover(area, covered) {
            Cover::Parts(parts) => parts.iter().map(|part| Rect::of(*part, 2.)).collect(),
            Cover::Whole => panic!("没有整块盖住"),
        }
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn 没有浮层时没盖住() {
        assert!(parts(at(0., 0., 800., 600.), &[]).is_empty());
        // 只碰到边上几个像素的拖动条不算
        assert!(parts(at(100., 0., 800., 600.), &[at(96., 0., 8., 600.)]).is_empty());
    }

    #[test]
    fn 菜单盖住的地方正好一块() {
        let area = at(100., 100., 800., 600.);
        assert_eq!(
            parts(area, &[at(240.5, 180., 200., 90.5)]),
            [rect(481, 360, 881, 541)]
        );
        // 伸出去的只算盖住的那部分
        assert_eq!(
            parts(area, &[at(20., 40., 300., 200.)]),
            [rect(200, 200, 640, 480)]
        );
        // 一行的菜单
        assert_eq!(
            parts(area, &[at(300., 300., 150., 36.)]),
            [rect(600, 600, 900, 672)]
        );
    }

    #[test]
    fn 离边很近的浮层不连到边上() {
        let area = at(0., 0., 800., 600.);
        // 右下角的通知
        assert_eq!(
            parts(area, &[at(596., 540., 200., 56.)]),
            [rect(1192, 1080, 1592, 1192)]
        );
        assert_eq!(
            parts(area, &[at(4., 3., 200., 100.)]),
            [rect(8, 6, 408, 206)]
        );
        // 高矮不同的两块，各到各的底
        assert_eq!(
            parts(area, &[at(20., 500., 100., 98.), at(400., 500., 100., 97.)]),
            [rect(40, 1000, 240, 1196), rect(800, 1000, 1000, 1194)]
        );
        // 四周只留一条缝的不算整块盖住
        assert_eq!(
            parts(area, &[at(2., 2., 796., 596.)]),
            [rect(4, 4, 1596, 1196)]
        );
    }

    #[test]
    fn 菜单加子菜单() {
        let area = at(0., 0., 800., 600.);
        let got = parts(
            area,
            &[at(100., 100., 200., 300.), at(300., 200., 180., 100.)],
        );
        assert_eq!(
            got,
            [
                rect(200, 200, 600, 400),
                rect(200, 400, 960, 600),
                rect(200, 600, 600, 800),
            ]
        );
    }

    #[test]
    fn 两处浮层各一块() {
        let area = at(0., 0., 800., 600.);
        let got = parts(
            area,
            &[at(20., 100., 100., 100.), at(500., 100., 200., 100.)],
        );
        assert_eq!(got, [rect(40, 200, 240, 400), rect(1000, 200, 1400, 400)]);
    }

    #[test]
    fn 铺满窗口的那层算整块盖住() {
        let area = at(200., 100., 640., 480.);
        assert_eq!(cover(area, |_| true), Cover::Whole);
        // 只露出一条的不算
        let nearly = |at: Point<Pixels>| at.y > px(140.);
        assert_ne!(cover(area, nearly), Cover::Whole);
        // 很小的一块
        assert_eq!(cover(at(0., 0., 8., 8.), |_| true), Cover::Whole);
        assert_eq!(cover(at(0., 0., 8., 8.), |_| false), Cover::Parts(vec![]));
    }

    #[test]
    fn 滚动裁掉一部分时子窗口只占看得见的() {
        let bounds = at(100., -50., 400., 300.);
        let mask = at(0., 40., 1000., 160.);
        let frame = Frame::new(bounds, mask, &[], Corners::all(px(8.)), 1.5).unwrap();
        assert_eq!(frame.area, rect(150, 60, 750, 300));
        assert_eq!(frame.page, rect(0, -135, 600, 315));
        // 四个角都在外面
        assert_eq!(frame.corners, [0; 4]);
    }

    #[test]
    fn 露着的角才圆() {
        let bounds = at(10., 10., 200., 100.);
        let mask = at(0., 0., 1000., 60.);
        let frame = Frame::new(bounds, mask, &[], Corners::all(px(8.)), 2.).unwrap();
        assert_eq!(frame.corners, [16, 16, 0, 0]);
    }

    #[test]
    fn 洞的位置跟着子窗口() {
        let bounds = at(100., 100., 400., 300.);
        let mask = at(0., 0., 1000., 1000.);
        let floats = [at(60., 150., 100., 40.), at(700., 0., 50., 50.)].map(|bounds| Float {
            bounds,
            radius: px(6.),
        });
        let frame = Frame::new(bounds, mask, &floats, Corners::default(), 2.).unwrap();
        // 伸出去的照留着（角在外面），没碰到网页的不要
        let hole = Hole {
            rect: rect(-80, 100, 120, 180),
            radius: 12,
        };
        assert_eq!(frame.holes, [hole]);
    }

    #[test]
    fn 露着网页的地方() {
        let bounds = at(100., 100., 400., 300.);
        let mask = at(0., 0., 1000., 300.);
        let menu = Float {
            bounds: at(450., 90., 100., 60.),
            radius: px(6.),
        };
        let frame = Frame::new(bounds, mask, &[menu], Corners::default(), 2.).unwrap();
        assert!(frame.shows(200, 200) && frame.shows(999, 599));
        // 外面、裁掉的
        assert!(!frame.shows(199, 200) && !frame.shows(200, 600));
        // 菜单上，和紧挨着它的
        assert!(!frame.shows(900, 299));
        assert!(frame.shows(899, 299) && frame.shows(900, 300));
    }

    #[test]
    fn 单独一块浮层按圆角挖() {
        let area = at(0., 0., 800., 600.);
        let part = at(100., 100., 200., 90.);
        let got = floats(area, &[part], Vec::new(), px(6.));
        assert_eq!(
            got,
            [Float {
                bounds: at(99., 99., 202., 92.),
                radius: px(7.)
            }]
        );
        // 从左边伸进来的：左边的角在外面
        let got = floats(area, &[at(0., 100., 200., 90.)], Vec::new(), px(6.));
        assert_eq!(got[0].bounds, at(-8., 99., 209., 92.));
    }

    #[test]
    fn 菜单带着子菜单时中间的角不圆() {
        let area = at(0., 0., 800., 600.);
        let slices = [at(100., 100., 200., 50.), at(100., 150., 380., 80.)];
        let got = floats(area, &slices, Vec::new(), px(6.));
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|float| float.radius == px(0.)));
    }

    #[test]
    fn 记下的浮层按自己的圆角() {
        let area = at(0., 0., 800., 600.);
        let card = Float {
            bounds: at(500., 2., 280., 300.),
            radius: px(16.),
        };
        // 命中判断认出来的就是它自己：不再多挖一个方的
        let part = at(500.1, 2.1, 279.9, 299.8);
        assert_eq!(floats(area, &[part], vec![card], px(6.)), [card]);
        // 另外的菜单照样挖
        let menu = at(20., 20., 100., 100.);
        assert_eq!(floats(area, &[part, menu], vec![card], px(6.)).len(), 2);
    }

    #[test]
    fn 全滚出去了就没有() {
        let mask = at(0., 0., 1000., 100.);
        let gone = at(0., 100., 400., 300.);
        assert_eq!(Frame::new(gone, mask, &[], Corners::default(), 1.), None);
    }
}
