//! 新建会话选仓库的转台：K 用两根筷子夹着选中的那个，别的排在两边，越往外越小、越淡。
//!
//! 只算每一样画在哪、多大、多淡，和弹簧走到哪；三端照它逐帧画、把点、拖、滚轮、方向键交进来，手感一样
//! （同 [`crate::deck`]：`step` 走一帧，回真的接着要下一帧；系统关了动画的不走 `step`，每次改完调 `settle`）。
//!
//! 仓库排成一圈，没有头尾；只有一两个的不成圈。换的时候筷子松开、抬起来，转过去，再夹住提起来。
//! 有哪些、什么先后、什么颜色由 [`tiles`] 定。

use fr_core::i18n::tr;

use crate::board::RepoView;
use crate::deck::Spring;

/// 离中间 0～5 格的：横着多远、多大、多淡；`up` 是夹起来抬高多少，`sticks` 是两根筷子多长。
struct Shape {
    x: [f32; 6],
    size: [f32; 6],
    alpha: [f32; 6],
    up: f32,
    /// 名称最宽是方块的几倍：越往外挨得越近，挨着的两个不碰
    label: f32,
}

const WIDE: Shape = Shape {
    x: [0., 116., 206., 284., 351., 404.],
    size: [112., 72., 62., 52., 44., 38.],
    alpha: [1., 1., 0.92, 0.66, 0.34, 0.],
    up: 10.,
    label: 1.2,
};
/// 手机上：露出五个
const SLIM: Shape = Shape {
    x: [0., 97., 160., 206., 236., 250.],
    size: [100., 62., 50., 40., 34., 30.],
    alpha: [1., 1., 0.62, 0., 0., 0.],
    up: 9.,
    label: 1.,
};

/// 拖过这么远才算拖，不然是点
const SLOP: f32 = 6.;
/// 滚轮攒够这么多换一个，两次之间至少隔这么久（秒）
const NOTCH: f32 = 50.;
const PAUSE: f32 = 0.09;
/// 筷子离中间多远、夹着时斜多少度、松开时多斜多少度、松开时抬多高
const STICK_X: f32 = 11.;
const STICK_SHUT: f32 = 6.;
const STICK_OPEN: f32 = -11.;
const STICK_LIFT: f32 = 24.;

/// 转台上的一块。
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Spot {
    /// 第几个
    pub index: u32,
    /// 中心离转台中间多远（往右是正）
    pub x: f32,
    /// 抬高多少
    pub up: f32,
    /// 方块的边长
    pub size: f32,
    /// 名称最宽多少
    pub label: f32,
    /// 0 的不画、也点不到
    pub alpha: f32,
    /// 离正中间多近（1 是正中间）：名称、影子照它深浅
    pub near: f32,
    /// 谁盖着谁：大的在上
    pub z: i32,
}

/// 一根筷子：上端在 K 后面，绕上端转。
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Stick {
    /// 上端离转台中间多远
    pub x: f32,
    /// 沿着筷子的方向缩上去多少（负的往上）
    pub y: f32,
    /// 斜多少度（正的往左摆，同网页的 `rotate`）
    pub turn: f32,
}

fn mix(list: &[f32; 6], at: f32) -> f32 {
    let low = (at.floor() as usize).min(4);
    list[low] + (list[low + 1] - list[low]) * (at - low as f32)
}

/// 第 `index` 个离 `at` 几格，走近的那一边。只有一两个的不成圈。
fn off(index: f32, at: f32, count: u32) -> f32 {
    if count < 3 {
        return index - at;
    }
    let count = count as f32;
    let gap = (index - at).rem_euclid(count);
    match gap > (count / 2.).floor() + 0.5 {
        true => gap - count,
        false => gap,
    }
}

/// 从一头绕到另一头的那一下看不见。
fn seam(gap: f32, count: u32) -> f32 {
    if count < 3 {
        return 1.;
    }
    let count = count as f32;
    let half = (count / 2.).floor() + 0.5;
    (2. * (half - gap).min(gap + count - half)).clamp(0., 1.)
}

#[derive(Debug, Clone, Copy)]
struct Hold {
    /// 按下的地方、那时转到哪、上一次的地方
    from: f32,
    spin: f32,
    last: f32,
    speed: f32,
    dragging: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Belt {
    count: u32,
    width: f32,
    slim: bool,
    /// 停到哪（没有头尾，可以一直加）
    to: f32,
    spin: Spring,
    /// 从中间展开
    open: Spring,
    /// 夹着（1）、松开（0）
    grip: Spring,
    hold: Option<Hold>,
    wheel: f32,
    /// 上次滚轮换了一个以后过了多久
    since: f32,
}

impl Belt {
    /// `slim`：手机上小一号的。
    pub fn new(slim: bool) -> Belt {
        Belt {
            slim,
            since: PAUSE,
            ..Belt::default()
        }
    }

    fn shape(&self) -> &'static Shape {
        match self.slim {
            true => &SLIM,
            false => &WIDE,
        }
    }

    /// 换了一批（打开、换了工作区）：选着第 `at` 个，从中间展开。
    pub fn fill(&mut self, count: u32, at: u32) {
        self.count = count;
        self.to = at as f32;
        self.spin = Spring::on(self.to);
        (self.open, self.grip) = (Spring::on(0.), Spring::on(0.));
        self.hold = None;
    }

    pub fn resize(&mut self, width: f32) {
        self.width = width;
    }

    /// 选着第几个。
    pub fn at(&self) -> u32 {
        match self.count {
            0 => 0,
            count => (self.to as i64).rem_euclid(i64::from(count)) as u32,
        }
    }

    /// 选第 `at` 个：点的、别处选的。走近的那一边转过去。
    pub fn select(&mut self, at: u32) {
        if self.at() != at && at < self.count {
            let spin = self.spin.at();
            self.to = (spin + off(at as f32, spin, self.count)).round();
        }
    }

    /// 往右（`by` 正的）、往左换几个；返回选中了第几个。
    pub fn turn(&mut self, by: i32) -> u32 {
        self.to += by as f32;
        if self.count < 3 {
            self.to = self.to.clamp(0., self.count.saturating_sub(1) as f32);
        }
        self.at()
    }

    /// 滚轮：攒够一格换一个。换了的返回第几个。
    pub fn wheel(&mut self, delta: f32) -> Option<u32> {
        self.wheel += delta;
        if self.wheel.abs() < NOTCH {
            return None;
        }
        let by = self.wheel.signum() as i32;
        self.wheel = 0.;
        if self.since < PAUSE {
            return None;
        }
        self.since = 0.;
        let was = self.at();
        Some(self.turn(by)).filter(|at| *at != was)
    }

    pub fn press(&mut self, x: f32) {
        self.hold = (self.count > 1).then(|| Hold {
            from: x,
            spin: self.spin.at(),
            last: x,
            speed: 0.,
            dragging: false,
        });
    }

    /// 按着移到 `x`，离上一次 `dt` 秒。真的在拖了回真。
    pub fn drag(&mut self, x: f32, dt: f32) -> bool {
        // 拖过两格的一半换一个
        let step = self.shape().x[2] / 2.;
        let count = self.count;
        let Some(hold) = &mut self.hold else {
            return false;
        };
        if !hold.dragging && (x - hold.from).abs() < SLOP {
            return false;
        }
        hold.dragging = true;
        hold.speed = 0.7 * hold.speed + 0.3 * (hold.last - x) / (dt * 1000.).max(1.) * 10.;
        hold.last = x;
        let mut spin = hold.spin - (x - hold.from) / step;
        if count < 3 {
            spin = spin.clamp(-0.3, count as f32 - 0.7);
        }
        self.spin = Spring::on(spin);
        true
    }

    /// 松手：拖过的停到最近的一个（甩得快多走一两个），返回第几个；没拖过的是一次点击。
    pub fn release(&mut self) -> Option<u32> {
        let hold = self.hold.take().filter(|hold| hold.dragging)?;
        let throw = (hold.speed * 0.9).clamp(-2., 2.);
        self.to = (self.spin.at() + throw).round();
        Some(self.turn(0))
    }

    /// 走一帧。
    pub fn step(&mut self, dt: f32) -> bool {
        self.since += dt;
        let dragging = self.hold.is_some_and(|hold| hold.dragging);
        // 一格一百多点宽：差得很小了才算到
        let turned = dragging
            || self.spin.step(self.to, dt, 170., 22.) && (self.spin.at() - self.to).abs() < 0.002;
        let opened = self.open.step(1., dt, 150., 21.);
        // 转到跟前才夹；松开比夹住快
        let near = !dragging && (self.spin.at() - self.to).abs() < 0.07 && self.open.at() > 0.6;
        let held = match near {
            true => self.grip.step(1., dt, 520., 27.),
            false => self.grip.step(0., dt, 900., 52.),
        };
        if turned && opened && held && near {
            self.settle();
            return false;
        }
        true
    }

    /// 直接到位；正拖着的照旧跟着手。
    pub fn settle(&mut self) {
        if !self.hold.is_some_and(|hold| hold.dragging) {
            self.spin = Spring::on(self.to);
        }
        (self.open, self.grip) = (Spring::on(1.), Spring::on(1.));
        // 不逐帧走的也不记时间：不放开的话，滚过一次就再也滚不动
        self.since = PAUSE;
    }

    /// 各块画在哪，照先后。
    pub fn spots(&self) -> Vec<Spot> {
        let shape = self.shape();
        (0..self.count)
            .map(|index| {
                let gap = off(index as f32, self.spin.at(), self.count);
                let far = gap.abs().min(5.);
                let near = (1. - gap.abs()).max(0.);
                let (x, size) = (
                    mix(&shape.x, far) * gap.signum() * self.open.at(),
                    mix(&shape.size, far),
                );
                // 窗口窄的，快出边的淡掉
                let edge = ((self.width / 2. + 16. - x.abs() - size / 2.) / 26.).clamp(0., 1.);
                let alpha =
                    mix(&shape.alpha, far) * seam(gap, self.count) * near.max(self.open.at());
                let alpha = (alpha * edge).clamp(0., 1.);
                Spot {
                    index,
                    x,
                    up: shape.up * near * self.grip.at(),
                    size,
                    label: size * shape.label,
                    alpha: if alpha < 0.03 { 0. } else { alpha },
                    near,
                    z: 20 - (gap.abs() * 2.).round() as i32,
                }
            })
            .collect()
    }

    /// 两根筷子：左边的、右边的。
    pub fn sticks(&self) -> Vec<Stick> {
        let grip = self.grip.at();
        [-1., 1.]
            .map(|side| Stick {
                x: side * STICK_X,
                y: (grip - 1.) * STICK_LIFT,
                turn: side * (STICK_OPEN + (STICK_SHUT - STICK_OPEN) * grip),
            })
            .to_vec()
    }
}

/// 转台、列表里的一个仓库（目录），或者临时会话。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Tile {
    /// 临时会话是空的
    pub path: String,
    pub name: String,
    /// 方块上的字；空的画对话的图标
    pub mono: String,
    /// 方块上面、下面的颜色（`#rrggbb`）；临时会话是空的，用底色
    pub top: String,
    pub bottom: String,
    /// 是一个项目：后面露出来的别的目录的颜色，最多两个
    pub more: Vec<Tint>,
}

/// 一块方块上面、下面的颜色。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Tint {
    pub top: String,
    pub bottom: String,
}

/// 方块上的字：头两个词的首字母，中文这些取头一个字。
pub fn mono(name: &str) -> String {
    let name = name.trim();
    let Some(first) = name.chars().next() else {
        return String::new();
    };
    if !first.is_ascii() && first.is_alphabetic() && first.to_uppercase().eq([first]) {
        return first.to_string();
    }
    let mut words: Vec<char> = Vec::new();
    let mut before = ' ';
    for c in name.chars() {
        let starts = c.is_alphanumeric()
            && (!before.is_alphanumeric() || (c.is_uppercase() && !before.is_uppercase()));
        if starts {
            words.push(c);
        }
        before = c;
    }
    match words.is_empty() {
        true => first.to_string(),
        false => words
            .iter()
            .take(2)
            .flat_map(|c| c.to_uppercase())
            .collect(),
    }
}

/// 十种颜色：明度、彩度一样，只换色相，深浅两套界面同一份。
const TINTS: [(&str, &str); 10] = [
    ("#a592f0", "#7558c6"),
    ("#66a5f6", "#196fcd"),
    ("#e68753", "#b15008"),
    ("#13bbae", "#0d8178"),
    ("#e17eaf", "#b23d7d"),
    ("#cf982a", "#91680d"),
    ("#5dba75", "#04873d"),
    ("#eb7e80", "#bd3c46"),
    ("#09b4dd", "#117c98"),
    ("#ca85d5", "#9b48a8"),
];

/// 各个名称的颜色：按名称定，不用选；照先后，和前九个重了的往后挪一种。
fn tints<'a>(names: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
    let mut got: Vec<(&str, usize)> = Vec::new();
    for name in names {
        if got.iter().any(|(one, _)| *one == name) {
            continue;
        }
        let hash = (name.chars()).fold(11u32, |hash, c| {
            hash.wrapping_mul(31).wrapping_add(c as u32)
        });
        let mut at = hash as usize % TINTS.len();
        while got
            .iter()
            .rev()
            .take(TINTS.len() - 1)
            .any(|one| one.1 == at)
        {
            at = (at + 1) % TINTS.len();
        }
        got.push((name, at));
    }
    got
}

fn base_name(path: &str) -> &str {
    (path.rsplit(['/', '\\']).find(|part| !part.is_empty())).unwrap_or(path)
}

/// 每个仓库（目录）的方块；`more` 是不在名单里的目录（「其他目录…」选的、带着进来的）。起始目录的写项目的名称，颜色还是
/// 它自己的。
pub fn faces(repos: &[RepoView], more: &[String]) -> Vec<Tile> {
    let known = repos
        .iter()
        .map(|repo| (repo.path.clone(), repo.name.clone()));
    let more = (more.iter())
        .filter(|path| !path.is_empty() && !repos.iter().any(|repo| repo.path == **path))
        .map(|path| (path.clone(), base_name(path).to_string()));
    let all: Vec<(String, String)> = known.chain(more).collect();
    let mut tiles = faces_of(&all);
    let tint = |name: &String| {
        let tile = tiles_named(&all, name);
        tile.unwrap_or_else(|| tint_of(name))
    };
    let piles: Vec<(usize, Tile)> = (repos.iter().enumerate())
        .filter(|(_, repo)| !repo.stand.project.is_empty())
        .map(|(at, repo)| {
            let tile = Tile {
                name: repo.stand.title.clone(),
                mono: mono(&repo.stand.title),
                more: repo.stand.mates.iter().map(tint).collect(),
                ..tiles[at].clone()
            };
            (at, tile)
        })
        .collect();
    for (at, tile) in piles {
        tiles[at] = tile;
    }
    tiles
}

/// 名单 `all` 里叫 `name` 的是什么颜色。
fn tiles_named(all: &[(String, String)], name: &str) -> Option<Tint> {
    let colors = tints(all.iter().map(|(_, name)| name.as_str()));
    let (_, at) = colors.into_iter().find(|one| one.0 == name)?;
    Some(tint_at(at))
}

/// 不在名单里的（项目里的普通目录）。
fn tint_of(name: &str) -> Tint {
    tint_at(tints(std::iter::once(name))[0].1)
}

fn tint_at(at: usize) -> Tint {
    Tint {
        top: TINTS[at].0.to_string(),
        bottom: TINTS[at].1.to_string(),
    }
}

/// 每个目录（路径、名称）自己的方块。
pub(crate) fn faces_of(all: &[(String, String)]) -> Vec<Tile> {
    let colors = tints(all.iter().map(|(_, name)| name.as_str()));
    (all.iter())
        .map(|(path, name)| {
            let at = (colors.iter().find(|one| one.0 == name)).map_or(0, |one| one.1);
            let Tint { top, bottom } = tint_at(at);
            Tile {
                path: path.clone(),
                name: name.clone(),
                mono: mono(name),
                top,
                bottom,
                more: Vec::new(),
            }
        })
        .collect()
}

/// 临时会话。
pub fn scratch() -> Tile {
    Tile {
        name: tr("临时会话").to_string(),
        ..Tile::default()
    }
}

/// 转台上有哪些、什么先后：`first`（打开页面时选着的）在正中间，其余照最近用过的（`recent`，近的在前）
/// 右一个、左一个地排开，离中间越近越是刚用过的；临时会话排在最近三个后面。`space` 是照哪一组列
/// （[`RepoView::spaces`]，空的是全部），`more` 是名单外的目录，总在里面。收在项目里的目录不摆，选着的、从列表里单独选过的
/// （也在 `more` 里）除外。
pub fn tiles(
    repos: &[RepoView],
    recent: &[String],
    space: &str,
    first: &str,
    more: &[String],
) -> Vec<Tile> {
    let faces = faces(repos, more);
    let inside = |tile: &&Tile| {
        let repo = repos.iter().find(|repo| repo.path == tile.path);
        repo.is_none_or(|repo| {
            let here = space.is_empty() || repo.spaces.iter().any(|one| one == space);
            let alone = repo.path == first || more.contains(&repo.path);
            let here = here && (!repo.stand.tucked() || alone);
            // 名单外的目录：最近用过的才摆
            here && (repo.listed || repo.path == first || recent.contains(&repo.path))
        })
    };
    let mut line: Vec<&Tile> = faces.iter().filter(inside).collect();
    line.sort_by_key(|tile| {
        let used = recent.iter().position(|path| *path == tile.path);
        (tile.path != first, used.unwrap_or(usize::MAX))
    });
    let mut line: Vec<Tile> = line.into_iter().cloned().collect();
    // 打开时选着的是临时会话：它在正中间
    let at = match first.is_empty() {
        true => 0,
        false => line.len().min(3),
    };
    line.insert(at, scratch());
    let mut around = line.drain(1..).enumerate();
    let (mut right, mut left) = (Vec::new(), Vec::new());
    around.by_ref().for_each(|(at, tile)| match at % 2 {
        0 => right.push(tile),
        _ => left.push(tile),
    });
    drop(around);
    line.extend(right);
    line.extend(left.into_iter().rev());
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::projects::Stand;

    fn repo(name: &str, spaces: &[&str]) -> RepoView {
        RepoView {
            path: format!("/src/{name}"),
            name: name.to_string(),
            spaces: spaces.iter().map(|one| one.to_string()).collect(),
            listed: true,
            stand: Stand::default(),
        }
    }

    fn names(tiles: &[Tile]) -> Vec<&str> {
        tiles.iter().map(|tile| tile.name.as_str()).collect()
    }

    /// 走到停稳，返回走了几帧。
    fn run(belt: &mut Belt) -> usize {
        (1..2000).find(|_| !belt.step(1. / 60.)).expect("停不下来")
    }

    #[test]
    fn 先后_选着的在中间_最近用过的挨着_临时会话第四个() {
        let _zh = fr_core::i18n::scoped(Some(fr_core::i18n::Lang::Zh));
        let repos: Vec<RepoView> = ["a", "b", "c", "d", "e", "f"]
            .map(|name| repo(name, &["w"]))
            .to_vec();
        let recent = ["/src/d", "/src/b"].map(str::to_string);
        let line = tiles(&repos, &recent, "", "/src/d", &[]);
        // 中间 d，右边 b、临时会话、e，左边 a、c、f（从一圈的末尾往回数）
        assert_eq!(names(&line), ["d", "b", "临时会话", "e", "f", "c", "a"]);
        assert_eq!(names(&tiles(&repos, &[], "", "", &[]))[0], "临时会话");
        assert_eq!(names(&tiles(&[], &[], "", "", &[])), ["临时会话"]);
        // 名单外的目录：带着进来的摆在中间，开过会话没用过的不摆
        let mut dirs = repos.clone();
        dirs[5].listed = false;
        let line = tiles(&dirs, &[], "", "/tmp/x", &["/tmp/x".to_string()]);
        assert_eq!(line[0].name, "x");
        assert!(!names(&line).contains(&"f"));
        // 换一组：只摆那一组的
        let two = [repo("a", &["w"]), repo("b", &["v"])];
        assert_eq!(
            names(&tiles(&two, &[], "v", "/src/b", &[])),
            ["b", "临时会话"]
        );
    }

    #[test]
    fn 项目占一格_里面别的目录收起来() {
        let mut repos = ["docs", "server", "blog"]
            .map(|name| repo(name, &[]))
            .to_vec();
        repos[0].stand = Stand {
            project: "m".into(),
            title: "Mochi".into(),
            dirs: 3,
            mates: vec!["server".into(), "old".into()],
            ..Stand::default()
        };
        repos[1].stand.inside = "m".into();
        let line = tiles(&repos, &[], "", "/src/docs", &[]);
        assert_eq!(names(&line)[0], "Mochi");
        assert!(!names(&line).contains(&"server"));
        let own = faces(&repos, &[]);
        let plain = |name: &str| own.iter().find(|tile| tile.name == name).unwrap();
        let first = &plain("Mochi").more[0];
        assert_eq!(plain("Mochi").more.len(), 2, "不在仓库列表里的目录也有颜色");
        assert_eq!(
            (&first.top, &first.bottom),
            (&plain("server").top, &plain("server").bottom)
        );
        assert_eq!(plain("Mochi").mono, "M");
        // 从列表里单独选过的摆着
        let server = "/src/server".to_string();
        assert_eq!(names(&tiles(&repos, &[], "", &server, &[]))[0], "server");
        let line = tiles(&repos, &[], "", "/src/docs", &[server]);
        assert!(names(&line).contains(&"server"));
    }

    #[test]
    fn 方块上的字和颜色() {
        for (name, want) in [
            ("mochi-web", "MW"),
            ("docsSite", "DS"),
            ("notes", "N"),
            ("旧官网", "旧"),
            ("2048-game", "2G"),
            ("", ""),
            ("...", "."),
        ] {
            assert_eq!(mono(name), want, "{name}");
        }
        let many: Vec<RepoView> = (0..24).map(|n| repo(&format!("r{n}"), &[])).collect();
        let faces = faces(&many, &[]);
        for ten in faces.windows(10) {
            let mut colors: Vec<&str> = ten.iter().map(|tile| tile.top.as_str()).collect();
            colors.sort();
            colors.dedup();
            assert_eq!(colors.len(), 10, "挨着的十个不重样");
        }
    }

    #[test]
    fn 走近的一边_转完夹住_中途能接着换() {
        let mut belt = Belt::new(false);
        belt.resize(900.);
        belt.fill(9, 0);
        assert!(belt.spots().iter().skip(1).all(|spot| spot.alpha == 0.));
        run(&mut belt);
        assert_eq!(belt.sticks()[0].turn, -6.);
        belt.select(8);
        belt.step(1. / 60.);
        assert!(
            belt.spots()[8].x < 0. && belt.spots()[0].x > 0.,
            "从左边转过来"
        );
        assert_eq!(belt.turn(-1), 7);
        run(&mut belt);
        let spots = belt.spots();
        assert_eq!((spots[7].x, spots[7].size, spots[7].near), (0., 112., 1.));
        assert_eq!(spots.iter().filter(|spot| spot.alpha > 0.).count(), 9);
        assert_eq!(belt.at(), 7);
        // 一直往一边转不会乱
        for _ in 0..50 {
            belt.turn(1);
        }
        run(&mut belt);
        assert_eq!(belt.at(), 57 % 9);
    }

    #[test]
    fn 挨着的名称不碰到() {
        for slim in [false, true] {
            let mut belt = Belt::new(slim);
            belt.resize(900.);
            belt.fill(11, 0);
            belt.settle();
            let spots = belt.spots();
            for pair in spots[1..6].windows(2).filter(|pair| pair[1].alpha > 0.) {
                let room = pair[1].x - pair[0].x - (pair[0].label + pair[1].label) / 2.;
                assert!(
                    room >= 5.,
                    "slim {slim} 第 {} 个后面只剩 {room}",
                    pair[0].index
                );
            }
        }
    }

    #[test]
    fn 拖和滚轮_没拖开的是点击_一两个的到头就停() {
        let mut belt = Belt::new(false);
        belt.resize(900.);
        belt.fill(5, 0);
        belt.settle();
        belt.press(400.);
        assert!(!belt.drag(396., 0.016));
        assert_eq!(belt.release(), None);
        belt.press(400.);
        assert!(belt.drag(300., 0.5));
        // 停住再松手：停到最近的；甩出去的多走一格
        (0..9).for_each(|_| assert!(belt.drag(300., 0.05)));
        assert_eq!(belt.release(), Some(1));
        run(&mut belt);
        belt.press(400.);
        belt.drag(300., 0.1);
        assert_eq!(belt.release(), Some(4));
        belt.select(1);
        run(&mut belt);
        assert_eq!(belt.wheel(30.), None);
        assert_eq!(belt.wheel(30.), Some(2));
        assert_eq!(belt.wheel(120.), None, "滚得太快的不连着跳");
        let mut two = Belt::new(true);
        two.resize(390.);
        two.fill(2, 0);
        assert_eq!((two.turn(-1), two.turn(5)), (0, 1));
        two.fill(1, 0);
        two.press(0.);
        assert!(!two.drag(100., 0.1), "只有一个的拖不动");
        assert_eq!(two.spots().len(), 1);
    }
}
