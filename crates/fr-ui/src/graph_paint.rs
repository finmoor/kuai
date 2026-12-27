//! 把 fr-core 算好的提交图布局画到一行里：一条分支一个颜色，当前分支沿第一父提交的那一条是筷子色；当前分支上
//! 有的提交是实心的，别的是空心的。
//!
//! 竖线直接画成细矩形；只有换泳道的斜线才用路径（贝塞尔曲线），路径要三角化，开销大一些。

use fr_core::graph::{Graph, Segment, SegmentKind};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// 每条泳道的宽度
const LANE_WIDTH: f32 = 14.;
/// 图两边留的
const PAD: f32 = 4.;
/// 提交图那一列最多画多少条泳道，再多的往右截掉（截掉的线段 fr-core 不存，见那边的说明）
pub const MAX_LANES: u16 = fr_core::graph::MAX_LANES;
const LINE_WIDTH: f32 = 1.6;
const NODE_LINE: f32 = 1.8;
const NODE_RADIUS: f32 = 4.;

/// `max_lanes` 条泳道、最多 `room` 宽时画前几条。
pub fn lanes_in(max_lanes: u16, room: f32) -> u16 {
    let fit = ((room - PAD * 2.) / LANE_WIDTH).floor().max(1.) as u16;
    max_lanes.clamp(1, MAX_LANES).min(fit)
}

/// 颜色编号对应的颜色。
pub fn lane_color(color: u8, lanes: &[Hsla]) -> Hsla {
    lanes[color as usize % lanes.len()]
}

/// 画 `lanes` 条泳道的那一列多宽。
pub fn column_width(lanes: u16) -> Pixels {
    px(LANE_WIDTH * lanes as f32 + PAD * 2.)
}

/// 当前分支在提交图里的样子。
#[derive(Default)]
pub struct Trunk {
    /// 各行：从上面进到这一行时，当前分支沿第一父提交的那条线在哪条泳道
    enter: Vec<Option<u16>>,
    /// 各行：提交在那条线上
    on: Vec<bool>,
    /// 各行：提交在当前分支上（从 HEAD 走得到）
    mine: Vec<bool>,
}

impl Trunk {
    /// `head` 是 HEAD 那一行；`parents` 给一行的父提交在哪几行（不在列表里的给 `graph` 以外的）。
    pub fn new<'a>(graph: &Graph, head: usize, parents: impl Fn(usize) -> &'a [u32]) -> Trunk {
        let count = graph.rows.len();
        let mut trunk = Trunk {
            enter: vec![None; count],
            on: vec![false; count],
            mine: vec![false; count],
        };
        if head >= count {
            return trunk;
        }
        trunk.mine[head] = true;
        for row in head..count {
            if trunk.mine[row] {
                for parent in parents(row).iter().map(|&at| at as usize) {
                    if parent < count {
                        trunk.mine[parent] = true;
                    }
                }
            }
        }
        let mut at = head;
        loop {
            trunk.on[at] = true;
            let Some(next) = parents(at).first().map(|&next| next as usize) else {
                return trunk;
            };
            // 父提交总在后面；没取到的，线一直通到底
            let end = next.min(count.saturating_sub(1));
            for row in at + 1..=end {
                trunk.enter[row] = Some(graph.rows[at].lane);
            }
            if next >= count || next <= at {
                return trunk;
            }
            at = next;
        }
    }

    /// 这一行的提交在不在当前分支沿第一父提交的那条线上（画成筷子色）。
    pub fn is_on(&self, row: usize) -> bool {
        self.on.get(row).copied().unwrap_or(false)
    }

    /// 这一行的提交在不在当前分支上。
    pub fn is_mine(&self, row: usize) -> bool {
        self.mine.get(row).copied().unwrap_or(false)
    }
}

/// 一行提交图。
pub struct Cell {
    segments: Vec<Segment>,
    lane: u16,
    color: u8,
    clipped: bool,
    /// 贮藏：节点画成方的
    square: bool,
    enter: Option<u16>,
    on: bool,
    mine: bool,
    /// 画前几条泳道
    lanes: u16,
}

impl Cell {
    pub fn new(graph: &Graph, trunk: &Trunk, row: usize, square: bool, lanes: u16) -> Cell {
        Cell {
            segments: graph.segments(row).to_vec(),
            lane: graph.rows[row].lane,
            color: graph.rows[row].color,
            clipped: graph.rows[row].clipped,
            square,
            enter: trunk.enter.get(row).copied().flatten(),
            on: trunk.is_on(row),
            mine: trunk.is_mine(row),
            lanes,
        }
    }

    pub fn render(self, cx: &App) -> impl IntoElement + use<> {
        let tones = crate::ui::tones(cx);
        let ink = Ink {
            lanes: tones.lanes,
            trunk: tones.stick_dark,
            mark: tones.dim,
            face: cx.theme().background,
        };
        let width = column_width(self.lanes);
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| self.paint(bounds, ink, window),
        )
        .w(width)
        .flex_none()
        .h_full()
    }

    /// 这一段是不是当前分支的那条线。
    fn is_trunk(&self, segment: &Segment) -> bool {
        match segment.kind {
            SegmentKind::Through | SegmentKind::ToNode => self.enter == Some(segment.from),
            // 第一父提交沿用节点的泳道
            SegmentKind::FromNode => self.on && segment.to == self.lane,
        }
    }

    fn paint(&self, bounds: Bounds<Pixels>, ink: Ink, window: &mut Window) {
        let x = |lane: u16| bounds.origin.x + px(LANE_WIDTH * (lane as f32 + 0.5) + PAD);
        let top = bounds.origin.y;
        let mid = top + bounds.size.height / 2.;
        let bottom = top + bounds.size.height;

        // 泳道太多、右边画不下时，在这一行的右边点三个点，免得看着像历史断了
        let mut clipped = self.clipped || self.lane >= self.lanes;
        // 当前分支的那条最后画，在别的线上面
        let mut segments: Vec<&Segment> = self.segments.iter().collect();
        segments.sort_by_key(|segment| self.is_trunk(segment));
        for s in segments {
            if s.from >= self.lanes || s.to >= self.lanes {
                clipped = true;
                continue;
            }
            let c = match self.is_trunk(s) {
                true => ink.trunk,
                false => lane_color(s.color, &ink.lanes),
            };
            match s.kind {
                SegmentKind::Through => vline(window, x(s.from), top, bottom, c),
                SegmentKind::ToNode if s.from == s.to => vline(window, x(s.from), top, mid, c),
                // 从上方别的泳道弯进节点：竖着出发，横着进入
                SegmentKind::ToNode => curve(
                    window,
                    point(x(s.from), top),
                    point(x(s.to), mid),
                    point(x(s.from), mid),
                    c,
                ),
                SegmentKind::FromNode if s.from == s.to => vline(window, x(s.from), mid, bottom, c),
                // 从节点弯到下方别的泳道：横着出发，竖着到达
                SegmentKind::FromNode => curve(
                    window,
                    point(x(s.from), mid),
                    point(x(s.to), bottom),
                    point(x(s.to), mid),
                    c,
                ),
            }
        }

        if self.lane < self.lanes {
            let r = px(NODE_RADIUS);
            let center = point(x(self.lane), mid);
            let color = match self.on {
                true => ink.trunk,
                false => lane_color(self.color, &ink.lanes),
            };
            window.paint_quad(quad(
                Bounds {
                    origin: point(center.x - r, center.y - r),
                    size: size(r * 2., r * 2.),
                },
                if self.square { px(1.5) } else { r },
                if self.mine { color } else { ink.face },
                px(NODE_LINE),
                color,
                BorderStyle::Solid,
            ));
        }
        if clipped {
            overflow_mark(window, bounds, mid, ink.mark);
        }
    }
}

/// 画线用的颜色。
#[derive(Clone, Copy)]
struct Ink {
    lanes: [Hsla; 5],
    trunk: Hsla,
    /// 画不下时的三个点
    mark: Hsla,
    /// 空心的节点里面
    face: Hsla,
}

fn overflow_mark(window: &mut Window, bounds: Bounds<Pixels>, mid: Pixels, color: Hsla) {
    let right = bounds.origin.x + bounds.size.width;
    for i in 0..3 {
        let r = px(1.5);
        let x = right - px(3. + 5. * i as f32);
        window.paint_quad(fill(
            Bounds {
                origin: point(x - r, mid - r),
                size: size(r * 2., r * 2.),
            },
            color,
        ));
    }
}

fn vline(window: &mut Window, x: Pixels, y0: Pixels, y1: Pixels, color: Hsla) {
    window.paint_quad(fill(
        Bounds {
            origin: point(x - px(LINE_WIDTH / 2.), y0),
            size: size(px(LINE_WIDTH), y1 - y0),
        },
        color,
    ));
}

fn curve(
    window: &mut Window,
    from: Point<Pixels>,
    to: Point<Pixels>,
    ctrl: Point<Pixels>,
    color: Hsla,
) {
    let mut builder = PathBuilder::stroke(px(LINE_WIDTH));
    builder.move_to(from);
    builder.curve_to(to, ctrl);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use fr_core::graph::{Builder, Graph, SegmentKind};
    use fr_core::repo::GraphRow;

    use super::{Cell, Trunk, column_width, lanes_in};

    /// 各行的父提交 → 布局。
    fn laid(parents: &[Vec<u32>]) -> Graph {
        let mut builder = Builder::default();
        let rows: Vec<GraphRow> = (parents.iter().enumerate())
            .map(|(at, parents)| {
                let mut segments = Vec::new();
                let node = builder.push(at as u32, parents, &mut segments);
                GraphRow::new(node, &segments)
            })
            .collect();
        Graph::from_rows(&rows, builder.max_lanes())
    }

    #[test]
    fn 当前分支沿第一父提交的一条线_走得到的都算它上面的() {
        // 0 别的分支的最新提交（父 3），1 HEAD（合并，父 2、3），2（父 4），3（父 4），4（父不在列表里）
        let parents = vec![vec![3], vec![2, 3], vec![4], vec![4], vec![9]];
        let graph = laid(&parents);
        let trunk = Trunk::new(&graph, 1, |row| &parents[row]);
        let mine: Vec<bool> = (0..5).map(|row| trunk.is_mine(row)).collect();
        assert_eq!(mine, [false, true, true, true, true]);
        assert_eq!(trunk.on, [false, true, true, false, true]);
        let lane = graph.rows[1].lane;
        assert_ne!(lane, 0, "最左边的是别的分支");
        assert_eq!(trunk.enter[..3], [None, None, Some(lane)]);

        // 合并那一行：只有接到第一父提交的那一段是当前分支的
        let cell = Cell::new(&graph, &trunk, 1, false, 9);
        let out = cell
            .segments
            .iter()
            .filter(|s| s.kind == SegmentKind::FromNode);
        let colored: Vec<bool> = out.map(|s| cell.is_trunk(s)).collect();
        assert_eq!(colored, [true, false]);
        // 别的分支直通过来的线不是
        assert!(
            !cell
                .segments
                .iter()
                .any(|s| s.from == 0 && cell.is_trunk(s))
        );
        // 父提交没取到：线照样通到底
        let last = Cell::new(&graph, &trunk, 4, false, 9);
        assert!(last.segments.iter().any(|s| last.is_trunk(s)));
    }

    #[test]
    fn head_不在列表里时没有筷子色的线() {
        let parents = vec![vec![1], vec![]];
        let graph = laid(&parents);
        let trunk = Trunk::new(&graph, 7, |row| &parents[row]);
        assert!(!trunk.is_mine(0) && trunk.enter == [None, None]);
    }

    #[test]
    fn 地方窄时少画几条泳道() {
        assert_eq!(lanes_in(3, 500.), 3);
        assert_eq!(lanes_in(12, 100.), 6);
        assert_eq!(lanes_in(0, 10.), 1);
        assert!(f32::from(column_width(lanes_in(12, 100.))) <= 100.);
    }
}
