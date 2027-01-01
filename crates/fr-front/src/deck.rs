//! 会滑、会叠的一排和一列：选预设的卡片、工作区和来源的标签（[`Strip`]），选项目的列表（[`Rows`]）。
//!
//! 只算每一样画在哪、多大、多淡，和弹簧走到哪；三端照它逐帧画、把鼠标和触摸交进来，手感一样。
//! 放不下时滑到边上的几个收成一摞，越往里越小、越淡，最多看得见三层。
//!
//! 用法：换了内容、宽度先 `fit`；`step` 走一帧，回真的接着要下一帧，回假的已经停稳；系统关了动画的不走
//! `step`，每次改完调 `settle`。

/// 卡片最窄多宽
pub const CELL: f32 = 74.;
/// 横着的一摞露出多少
const EDGE: f32 = 26.;
/// 竖着的一摞露出多少
const FOLD: f32 = 13.;
/// 拖过这么远才算拖，不然是点
const SLOP: f32 = 5.;
/// 滚轮停了这么久（秒）对齐到整格
const SNAP: f32 = 0.14;
/// 新来的一行比上一行晚多少（秒），最多错开几行
const STAGGER: f32 = 0.016;
const STAGGERED: usize = 9;

/// 一样东西画在哪。
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Place {
    /// 第几个（列表里是「全部」里的第几个）
    pub index: u32,
    /// 从哪开始、多大：缩小以后的。横排是左边和宽，竖列是上边（相对看得见的那一块）和高
    pub start: f32,
    pub size: f32,
    /// 缩成几分之几；里面的字和图标照它缩
    pub scale: f32,
    /// 整个的不透明度；0 的不画、也点不到
    pub alpha: f32,
    /// 里面的字和图标另外的不透明度：叠进去的先看不清字
    pub ink: f32,
    /// 托起来多少（0～1）：底色、边线、影子照它深浅
    pub lift: f32,
    /// 谁盖着谁：大的在上
    pub z: i32,
    /// 叠在哪边：-1 前面，1 后面，0 没叠
    pub side: i32,
}

/// 弹簧：位置和速度。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Spring {
    at: f32,
    speed: f32,
}

impl Spring {
    pub(crate) fn on(at: f32) -> Spring {
        Spring { at, speed: 0. }
    }

    pub(crate) fn at(&self) -> f32 {
        self.at
    }

    /// 往 `to` 走 `dt` 秒；停稳了回真。`stiff` 硬度，`damp` 阻尼。
    pub(crate) fn step(&mut self, to: f32, dt: f32, stiff: f32, damp: f32) -> bool {
        let half = dt.clamp(0., 1. / 30.) / 2.;
        for _ in 0..2 {
            self.speed += (-stiff * (self.at - to) - damp * self.speed) * half;
            self.at += self.speed * half;
        }
        (self.at - to).abs() < 0.02 && self.speed.abs() < 0.2
    }
}

/// 一排东西各多大、看得见多长。
#[derive(Debug, Clone, Default, PartialEq)]
struct Shape {
    sizes: Vec<f32>,
    /// 各从哪开始，最后多一个总长
    from: Vec<f32>,
    width: f32,
}

impl Shape {
    fn new(sizes: Vec<f32>, width: f32) -> Shape {
        let mut from = vec![0.];
        for size in &sizes {
            from.push(from[from.len() - 1] + size);
        }
        Shape { sizes, from, width }
    }

    fn cards(count: usize, width: f32) -> Shape {
        let even = width / count.max(1) as f32;
        Shape::new(vec![even.max(CELL); count], width)
    }

    /// 最多滑多少；放得下是 0。
    fn most(&self) -> f32 {
        // 均分出来的加起来可能多出一点点零头
        match self.from.last().copied().unwrap_or_default() - self.width {
            over if over < 0.5 => 0.,
            over => over,
        }
    }

    /// 第 `at` 个（可以在两个之间）的值。
    fn mix(&self, list: &[f32], at: f32) -> f32 {
        let last = self.sizes.len().saturating_sub(1);
        let low = (at.max(0.) as usize).min(last);
        let high = (low + 1).min(last);
        let (Some(a), Some(b)) = (list.get(low), list.get(high)) else {
            return 0.;
        };
        a + (b - a) * (at - low as f32).clamp(0., 1.)
    }

    fn start(&self, at: f32) -> f32 {
        self.mix(&self.from, at)
    }

    fn size(&self, at: f32) -> f32 {
        self.mix(&self.sizes, at)
    }

    /// 滑了 `slide`、展开了 `open` 时画在哪。
    fn place(&self, at: f32, slide: f32, open: f32) -> Lay {
        let size = self.size(at);
        let most = self.most();
        let start = self.start(at) * open - slide;
        lay(start, size, self.width, slide, most, EDGE, size.min(CELL))
    }

    /// 要让第 `at` 个完整露出来、旁边再露一点，该滑到哪；现在滑到 `slide`。
    fn reveal(&self, at: usize, slide: f32) -> f32 {
        let (start, size) = (self.start(at as f32), self.size(at as f32));
        let low = start + size * 1.6 - self.width + EDGE;
        let high = start - size * 0.6 - EDGE;
        slide.max(low).min(high).min(self.most()).max(0.)
    }

    /// 松手以后停在哪：顺着速度再滑一段，对齐到最近一个的开头。
    fn rest(&self, slide: f32, speed: f32) -> f32 {
        let most = self.most();
        let to = (slide + speed * 0.16).clamp(0., most);
        (self.from.iter().copied().take(self.sizes.len()))
            .map(|from| from.min(most))
            .chain([most])
            .min_by(|a, b| (a - to).abs().total_cmp(&(b - to).abs()))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Lay {
    /// 没缩小时从哪开始
    x: f32,
    size: f32,
    scale: f32,
    alpha: f32,
    /// 叠进去多深，0 是没叠
    deep: f32,
    side: i32,
}

impl Lay {
    fn place(self, index: usize, lift: f32, z: i32) -> Place {
        // 叠在哪边就贴着哪边缩
        let lost = self.size * (1. - self.scale);
        let start = match self.side {
            -1 => self.x,
            1 => self.x + lost,
            _ => self.x + lost / 2.,
        };
        Place {
            index: index as u32,
            start,
            size: self.size * self.scale,
            scale: self.scale,
            alpha: self.alpha,
            ink: (1. - self.deep * 1.15).clamp(0., 1.),
            lift,
            z,
            side: self.side,
        }
    }
}

/// 原来从 `at` 开始、大小 `size` 的画在哪：看得见 `width` 长，滑了 `slide`，最多滑 `most`，一摞露 `edge`；
/// `unit`：滑多远算叠进去一层。
fn lay(at: f32, size: f32, width: f32, slide: f32, most: f32, edge: f32, unit: f32) -> Lay {
    let kept = |room: f32| match most > 0. {
        true => edge * (room.max(0.) / unit).min(1.),
        false => 0.,
    };
    let (left, right) = (kept(slide), kept(most - slide));
    let last = width - size - right;
    let (side, deep) = match at {
        at if at > last => (1, (at - last) / unit),
        at if at < left => (-1, (left - at) / unit),
        _ => (0, 0.),
    };
    let soft = 1. - (-deep * 1.15).exp();
    Lay {
        x: match side {
            1 => last + right * soft,
            -1 => left - left * soft,
            _ => at,
        },
        size,
        scale: 1. - 0.2 * soft,
        alpha: (1. - (deep - 2.4) * 1.6).clamp(0., 1.),
        deep,
        side,
    }
}

/// 滑过头时越拉越紧。
fn rubber(slide: f32, most: f32) -> f32 {
    if slide < 0. {
        -40. * (1. - (slide / 60.).exp())
    } else if slide > most {
        most + 40. * (1. - ((most - slide) / 60.).exp())
    } else {
        slide
    }
}

#[derive(Debug, Clone, Copy)]
struct Hold {
    /// 按下时指针在哪、滑到哪
    from: f32,
    slide: f32,
    last: f32,
    speed: f32,
}

/// 横着的一排。
#[derive(Debug, Clone, Default)]
pub struct Strip {
    shape: Shape,
    /// 卡片（放得下就均分）还是各有各的宽度
    even: bool,
    slide: Spring,
    to: f32,
    open: Spring,
    ring: Spring,
    selected: usize,
    hold: Option<Hold>,
    dragging: bool,
    /// 滚轮停下还差多久对齐
    snap: Option<f32>,
    /// 放过一次了：头一次不从别处滑过来
    placed: bool,
}

impl Strip {
    pub fn new() -> Strip {
        Strip::default()
    }

    /// `count` 张卡片放进 `width`：放得下均分，放不下每张 [`CELL`] 宽。
    pub fn fit_cards(&mut self, count: u32, width: f32) {
        self.even = true;
        self.fit(Shape::cards(count as usize, width));
    }

    /// 各照自己的宽度。
    pub fn fit_sizes(&mut self, sizes: Vec<f32>, width: f32) {
        self.even = false;
        self.fit(Shape::new(sizes, width));
    }

    fn fit(&mut self, shape: Shape) {
        if shape == self.shape {
            return;
        }
        self.shape = shape;
        self.selected = (self.selected).min(self.shape.sizes.len().saturating_sub(1));
        self.to = match self.placed {
            true => self.shape.reveal(self.selected, self.to),
            false => self.to,
        };
    }

    /// 选着第几个：让它完整露出来，框滑过去。头一次调时直接在那里，从一摞里展开。
    pub fn select(&mut self, at: u32) {
        self.selected = at as usize;
        self.to = self.shape.reveal(self.selected, self.to);
        if !self.placed {
            self.placed = true;
            self.slide = Spring::on(self.to);
            self.ring = Spring::on(at as f32);
        }
    }

    /// 放得下，不用滑。
    pub fn fits(&self) -> bool {
        self.shape.most() == 0.
    }

    /// 滚轮、触摸板滚了 `delta`；放得下的不归它管，回假。
    pub fn wheel(&mut self, delta: f32) -> bool {
        if self.fits() {
            return false;
        }
        self.to = (self.to + delta * 0.8).clamp(0., self.shape.most());
        self.snap = Some(SNAP);
        true
    }

    /// 按下。`x` 是指针的位置。
    pub fn press(&mut self, x: f32) {
        self.dragging = false;
        self.hold = Some(Hold {
            from: x,
            slide: self.slide.at,
            last: x,
            speed: 0.,
        });
    }

    /// 按着移到 `x`，离上一次 `dt` 秒；算作拖了回真。
    pub fn drag(&mut self, x: f32, dt: f32) -> bool {
        let Some(hold) = &mut self.hold else {
            return false;
        };
        if !self.dragging && (x - hold.from).abs() < SLOP {
            return false;
        }
        self.dragging = true;
        self.snap = None;
        hold.speed = 0.7 * hold.speed + 0.3 * (hold.last - x) / dt.max(0.001);
        hold.last = x;
        self.slide = Spring::on(rubber(hold.slide - (x - hold.from), self.shape.most()));
        true
    }

    /// 松手；刚才是拖的回真（不算点）。
    pub fn release(&mut self) -> bool {
        let hold = self.hold.take();
        let dragged = std::mem::take(&mut self.dragging);
        if let (true, Some(hold)) = (dragged, hold) {
            self.slide.speed = hold.speed;
            self.to = self.shape.rest(self.slide.at, hold.speed);
        }
        dragged
    }

    /// 走 `dt` 秒；还没停稳回真。
    pub fn step(&mut self, dt: f32) -> bool {
        if let Some(left) = &mut self.snap {
            *left -= dt;
            if *left <= 0. {
                self.snap = None;
                self.to = self.shape.rest(self.to, 0.);
            }
        }
        let slid = self.dragging || self.slide.step(self.to, dt, 260., 29.);
        // 展开、选中的框按格算：换成一格一格差不多的单位再判断停没停
        let opened = (self.open).step_unit(1., dt, 170., 21.);
        let ringed = (self.ring).step_unit(self.selected as f32, dt, 340., 31.);
        if slid && opened && ringed && !self.dragging && self.snap.is_none() {
            self.settle();
            return false;
        }
        true
    }

    /// 直接到位（系统关了动画、已经停稳）。
    pub fn settle(&mut self) {
        if self.snap.take().is_some() {
            self.to = self.shape.rest(self.to, 0.);
        }
        if !self.dragging {
            self.slide = Spring::on(self.to);
        }
        self.open = Spring::on(1.);
        self.ring = Spring::on(self.selected as f32);
    }

    /// 各个画在哪，照先后。
    pub fn cells(&self) -> Vec<Place> {
        let lays: Vec<Lay> = (0..self.shape.sizes.len())
            .map(|at| (self.shape).place(at as f32, self.slide.at, self.open.at))
            .collect();
        (lays.iter().enumerate())
            .map(|(at, lay)| {
                // 被旁边的盖住多少：盖着别人、被别人盖着的都托起来
                let before = at.checked_sub(1).and_then(|at| lays.get(at));
                let over = match before {
                    Some(before) if lay.side < 0 || (lay.side == 0 && before.side < 0) => {
                        1. - (lay.x - before.x) / before.size.max(1.)
                    }
                    _ => (lays.get(at + 1))
                        .map_or(0., |next| 1. - (next.x - lay.x) / lay.size.max(1.)),
                };
                let lift = over.max(lay.deep * 2.).clamp(0., 1.);
                lay.place(at, lift, 1000 - (lay.deep * 40.) as i32 - at as i32)
            })
            .collect()
    }

    /// 选中的框画在哪。
    pub fn ring(&self) -> Place {
        let lay = (self.shape).place(self.ring.at, self.slide.at, self.open.at);
        let z = 1001 - (lay.deep * 40.) as i32 - self.ring.at.round() as i32;
        lay.place(self.selected, 0., z)
    }
}

impl Spring {
    /// [`Spring::step`]，走的不是像素、是 0～1 或者第几个的：停稳的界限小得多。
    fn step_unit(&mut self, to: f32, dt: f32, stiff: f32, damp: f32) -> bool {
        self.step(to, dt, stiff, damp);
        (self.at - to).abs() < 0.002 && self.speed.abs() < 0.02
    }
}

#[derive(Debug, Clone, Default)]
struct Row {
    key: String,
    y: Spring,
    alpha: Spring,
    to: f32,
    on: bool,
    wait: f32,
}

/// 竖着的一列，每行一样高。滚动仍由系统管，滚到哪了交进来。
#[derive(Debug, Clone, Default)]
pub struct Rows {
    row: f32,
    height: f32,
    scroll: f32,
    rows: Vec<Row>,
    shown: usize,
    /// 指着第几行、选着第几行（显示着的里面的）
    hover: Option<usize>,
    picked: Option<usize>,
    plate: Spring,
    plate_alpha: Spring,
    ring: Spring,
    placed: bool,
}

impl Rows {
    pub fn new(row: f32) -> Rows {
        Rows {
            row,
            ..Rows::default()
        }
    }

    /// 看得见多高、滚到哪。
    pub fn scrolled(&mut self, height: f32, scroll: f32) {
        self.height = height;
        self.scroll = scroll.max(0.);
    }

    /// 内容一共多高。
    pub fn length(&self) -> f32 {
        self.shown as f32 * self.row
    }

    fn most(&self) -> f32 {
        (self.length() - self.height).max(0.)
    }

    /// `all`：全部的键；`show`：显示的是其中第几个，照显示的先后。还在的滑到新位置，去掉的原地淡出，新来的
    /// 依次进场。
    pub fn show(&mut self, all: &[String], show: &[u32]) {
        let first = !std::mem::replace(&mut self.placed, true);
        let mut old = std::mem::take(&mut self.rows);
        self.rows = (all.iter())
            .map(|key| match old.iter().position(|row| row.key == *key) {
                Some(at) => old.swap_remove(at),
                None => Row {
                    key: key.clone(),
                    ..Row::default()
                },
            })
            .collect();
        let was: Vec<bool> = (self.rows.iter_mut())
            .map(|row| std::mem::take(&mut row.on))
            .collect();
        let mut late = 0;
        for (place, at) in show.iter().enumerate() {
            let at = *at as usize;
            let Some(row) = self.rows.get_mut(at) else {
                continue;
            };
            row.on = true;
            row.to = place as f32 * self.row;
            if !was[at] && row.alpha.at < 0.3 {
                row.y = Spring::on(match first {
                    true => row.to * 0.5,
                    false => row.to + 16.,
                });
                row.wait = late.min(STAGGERED) as f32 * STAGGER;
                late += 1;
            }
        }
        self.shown = show.len();
        self.hover = self.hover.filter(|at| *at < self.shown);
        self.picked = self.picked.filter(|at| *at < self.shown);
    }

    /// 指着显示着的第几行。
    pub fn hover(&mut self, at: Option<u32>) {
        let at = at.map(|at| at as usize).filter(|at| *at < self.shown);
        // 从外面移进来的直接在那一行，不从上次的地方滑过来
        if let (None, Some(at)) = (self.hover, at)
            && self.plate_alpha.at < 0.05
        {
            self.plate = Spring::on(at as f32 * self.row);
        }
        self.hover = at;
    }

    /// 单选的选着显示着的第几行。
    pub fn pick(&mut self, at: Option<u32>) {
        let at = at.map(|at| at as usize).filter(|at| *at < self.shown);
        if let (None, Some(at)) = (self.picked, at) {
            self.ring = Spring::on(at as f32 * self.row);
        }
        self.picked = at;
    }

    /// 要让显示着的第 `at` 行露出来，该滚到哪。
    pub fn reveal(&self, at: u32) -> f32 {
        let top = at as f32 * self.row;
        let (low, high) = (top + self.row * 2. - self.height, top - self.row);
        self.scroll.max(low).min(high).clamp(0., self.most())
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut done = true;
        for row in &mut self.rows {
            if row.wait > 0. {
                row.wait -= dt;
                done = false;
                continue;
            }
            // 没显示、也淡完了的不用算
            if !row.on && row.alpha == Spring::default() {
                continue;
            }
            let moved = row.y.step(row.to, dt, 300., 30.);
            let faded = (row.alpha).step_unit(f32::from(u8::from(row.on)), dt, 320., 34.);
            done &= moved && faded;
        }
        let row = self.row;
        let to = |at: Option<usize>, now: f32| at.map_or(now, |at| at as f32 * row);
        let plate_to = to(self.hover, self.plate.at);
        let ring_to = to(self.picked, self.ring.at);
        done &= self.plate.step(plate_to, dt, 520., 40.);
        done &=
            (self.plate_alpha).step_unit(f32::from(u8::from(self.hover.is_some())), dt, 300., 34.);
        done &= self.ring.step(ring_to, dt, 360., 32.);
        if done {
            self.settle();
        }
        !done
    }

    pub fn settle(&mut self) {
        for row in &mut self.rows {
            row.y = Spring::on(row.to);
            row.alpha = Spring::on(f32::from(u8::from(row.on)));
            row.wait = 0.;
        }
        if let Some(at) = self.hover {
            self.plate = Spring::on(at as f32 * self.row);
        }
        self.plate_alpha = Spring::on(f32::from(u8::from(self.hover.is_some())));
        if let Some(at) = self.picked {
            self.ring = Spring::on(at as f32 * self.row);
        }
    }

    fn lay(&self, y: f32) -> Lay {
        lay(
            y - self.scroll,
            self.row,
            self.height,
            self.scroll,
            self.most(),
            FOLD,
            self.row,
        )
    }

    /// 看得见的各行画在哪，照「全部」里的先后。看不见的不给：几百个项目也只画十几行。
    pub fn cells(&self) -> Vec<Place> {
        (self.rows.iter().enumerate())
            .filter_map(|(at, row)| {
                let own = row.alpha.at.clamp(0., 1.);
                if own < 0.02 {
                    return None;
                }
                let mut lay = self.lay(row.y.at);
                lay.scale *= 0.96 + 0.04 * own;
                lay.alpha *= own;
                let gone = if row.on { 0 } else { 200 };
                (lay.alpha > 0.).then(|| {
                    let lift = (lay.deep * 2.).clamp(0., 1.);
                    lay.place(at, lift, 1000 - (lay.deep * 40.) as i32 - gone)
                })
            })
            .collect()
    }

    fn mark(&self, y: f32, alpha: f32) -> Place {
        let mut lay = self.lay(y);
        lay.alpha *= alpha.clamp(0., 1.) * (1. - lay.deep.min(1.));
        lay.place(0, 0., 1001)
    }

    /// 指着的那一行的底板。
    pub fn plate(&self) -> Place {
        self.mark(self.plate.at, self.plate_alpha.at)
    }

    /// 单选的选中的框。
    pub fn ring(&self) -> Place {
        self.mark(self.ring.at, f32::from(u8::from(self.picked.is_some())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1. / 60.;

    fn strips() -> Vec<(&'static str, Strip)> {
        let mut cards = Strip::new();
        cards.fit_cards(12, 378.);
        let mut tabs = Strip::new();
        tabs.fit_sizes(
            vec![52., 70., 58., 58., 72., 72., 88., 88., 58., 90., 104.],
            420.,
        );
        let mut all = vec![("卡片", cards), ("标签", tabs)];
        for (_, strip) in &mut all {
            strip.select(0);
            strip.settle();
        }
        all
    }

    fn at(strip: &Strip, slide: f32) -> Vec<Place> {
        let mut strip = strip.clone();
        strip.slide = Spring::on(slide);
        strip.cells()
    }

    #[test]
    fn 滑到哪都不出界_先后不乱() {
        for (name, strip) in strips() {
            let (most, width) = (strip.shape.most(), strip.shape.width);
            for slide in [0., 30., 100., most / 2., most - 20., most] {
                let cells = at(&strip, slide);
                for (n, cell) in cells.iter().enumerate() {
                    let end = cell.start + cell.size;
                    assert!(
                        cell.start >= -0.01 && end <= width + 0.01,
                        "{name} {slide} {n}"
                    );
                }
                for pair in cells.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    assert!(a.start <= b.start + 0.01 || b.side != 0, "{name} {slide}");
                    assert!(a.start + a.size <= b.start + b.size + 0.01 || a.side != 0);
                }
                // 最多看得见三层
                for side in [-1, 1] {
                    let deep = cells.iter().filter(|c| c.side == side && c.alpha > 0.);
                    assert!(deep.count() <= 4, "{name} {slide}");
                }
            }
        }
    }

    #[test]
    fn 滑一点只动一点() {
        for (name, strip) in strips() {
            let most = strip.shape.most();
            for slide in 0..most as usize {
                let (a, b) = (at(&strip, slide as f32), at(&strip, slide as f32 + 1.));
                for (a, b) in a.iter().zip(&b) {
                    assert!(
                        (a.start - b.start).abs() < 1.9,
                        "{name} {slide} {}",
                        a.index
                    );
                }
            }
        }
    }

    #[test]
    fn 选哪个哪个就完整露出来() {
        for (name, mut strip) in strips() {
            let count = strip.shape.sizes.len() as u32;
            for from in [0, count - 1] {
                for to in 0..count {
                    strip.select(from);
                    strip.settle();
                    strip.select(to);
                    strip.settle();
                    let cell = strip.cells()[to as usize];
                    assert!(cell.ink > 0.97 && cell.scale > 0.99, "{name} {from}→{to}");
                    let ring = strip.ring();
                    assert!((ring.start - cell.start).abs() < 0.01 && ring.size == cell.size);
                }
            }
        }
    }

    #[test]
    fn 放得下就均分_不滑() {
        let mut strip = Strip::new();
        strip.fit_cards(5, 378.);
        strip.select(4);
        strip.settle();
        assert!(strip.fits() && !strip.wheel(100.));
        let cells = strip.cells();
        assert!(cells.iter().all(|cell| cell.side == 0 && cell.scale == 1.));
        assert!((cells[4].start + cells[4].size - 378.).abs() < 0.1);
        // 拖一下弹回来
        strip.press(100.);
        assert!(strip.drag(200., FRAME) && strip.cells()[0].start > 0.);
        assert!(strip.release());
        while strip.step(FRAME) {}
        assert!(strip.cells()[0].start.abs() < 0.01);
    }

    #[test]
    fn 弹簧一会儿就停稳_几乎不过冲() {
        for (stiff, damp) in [
            (260., 29.),
            (170., 21.),
            (340., 31.),
            (300., 30.),
            (320., 34.),
            (520., 40.),
            (360., 32.),
        ] {
            let (mut spring, mut time, mut top) = (Spring::default(), 0., 0f32);
            while !spring.step_unit(1., FRAME, stiff, damp) {
                time += FRAME;
                top = top.max(spring.at);
                assert!(time < 0.8, "{stiff}");
            }
            assert!(top < 1.03, "{stiff} {top}");
        }
    }

    #[test]
    fn 打开时从一摞里展开_走完就不要下一帧() {
        let mut strip = Strip::new();
        strip.fit_cards(12, 378.);
        strip.select(0);
        assert!(strip.cells()[3].start < 1.);
        let mut frames = 0;
        while strip.step(FRAME) {
            frames += 1;
            assert!(frames < 60);
        }
        assert!((strip.cells()[3].start - 222.).abs() < 0.1 && frames > 5);
        assert!(!strip.step(FRAME));
    }

    #[test]
    fn 拖得动_松手对齐到整格_点一下不算拖() {
        let mut strip = strips().remove(0).1;
        strip.press(300.);
        assert!(!strip.drag(297., FRAME) && !strip.release());
        strip.press(300.);
        for n in 1..=8 {
            strip.drag(300. - n as f32 * 15., FRAME);
        }
        assert!((strip.slide.at - 120.).abs() < 0.1);
        assert!(strip.release());
        while strip.step(FRAME) {}
        let slide = strip.slide.at;
        assert!(slide > 120. && (slide % CELL < 0.01 || slide == strip.shape.most()));
        // 过头的拉不远
        strip.press(0.);
        strip.drag(5000., FRAME);
        assert!(strip.slide.at >= -40.);
    }

    #[test]
    fn 滚轮停了以后对齐() {
        let mut strip = strips().remove(0).1;
        assert!(strip.wheel(50.));
        assert!(strip.step(FRAME) && strip.to == 40.);
        while strip.step(FRAME) {}
        assert_eq!(strip.slide.at, CELL);
        // 关了动画的也对齐
        strip.wheel(50.);
        strip.settle();
        assert_eq!(strip.slide.at, CELL * 2.);
    }

    fn keys(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("p{n}")).collect()
    }

    fn list(count: usize) -> (Rows, Vec<String>) {
        let all = keys(count);
        let mut rows = Rows::new(34.);
        rows.scrolled(238., 0.);
        rows.show(&all, &(0..count as u32).collect::<Vec<_>>());
        rows.settle();
        (rows, all)
    }

    #[test]
    fn 列表滚到哪都不出界_只画看得见的() {
        let (mut rows, _) = list(400);
        for scroll in (0..rows.most() as usize).step_by(7) {
            rows.scrolled(238., scroll as f32);
            let cells = rows.cells();
            assert!(cells.len() <= 14, "{scroll} {}", cells.len());
            for cell in cells {
                assert!(
                    cell.start >= -0.01 && cell.start + cell.size <= 238.01,
                    "{scroll}"
                );
            }
        }
    }

    #[test]
    fn 筛选时留下的滑过去_去掉的淡出_新来的依次进场() {
        let (mut rows, all) = list(6);
        rows.show(&all, &[1, 4]);
        for _ in 0..4 {
            rows.step(FRAME);
        }
        let find = |rows: &Rows, index: u32| rows.cells().into_iter().find(|c| c.index == index);
        let (kept, gone) = (find(&rows, 4).unwrap(), find(&rows, 2).unwrap());
        assert!(kept.start > 34. && kept.start < 136.);
        assert!(gone.alpha < 1. && gone.z < kept.z);
        while rows.step(FRAME) {}
        assert!(find(&rows, 2).is_none() && find(&rows, 4).unwrap().start == 34.);
        rows.show(&all, &[0, 1, 2, 3, 4, 5]);
        rows.step(FRAME);
        let waits: Vec<f32> = rows.rows.iter().map(|row| row.wait).collect();
        assert!(waits[2] < waits[3] && waits[3] < waits[5] && waits[1] == 0.);
        // 项目多了、少了：键对得上的接着用
        let fewer = vec![all[4].clone(), "new".to_string()];
        rows.settle();
        rows.show(&fewer, &[0, 1]);
        assert_eq!(rows.rows[0].y.at, 136.);
    }

    #[test]
    fn 底板跟着指针_框跟着选中的() {
        let (mut rows, _) = list(6);
        rows.hover(Some(3));
        rows.pick(Some(1));
        rows.step(FRAME);
        assert_eq!((rows.plate().start, rows.ring().start), (102., 34.));
        rows.hover(Some(5));
        rows.step(FRAME);
        assert!(rows.plate().start > 102. && rows.plate().start < 170.);
        rows.hover(None);
        while rows.step(FRAME) {}
        assert_eq!(rows.plate().alpha, 0.);
        assert_eq!(rows.ring().alpha, 1.);
        // 筛掉了选中的：没有框
        rows.show(&keys(6), &[4]);
        rows.pick(None);
        assert_eq!(rows.ring().alpha, 0.);
        // 键盘移到看不见的行：滚过去
        let (rows, _) = list(40);
        assert_eq!((rows.reveal(0), rows.reveal(10)), (0., 12. * 34. - 238.));
    }
}
