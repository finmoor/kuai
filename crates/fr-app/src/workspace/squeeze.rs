//! 标题栏放不下时怎么收：快满的占用不写字 → 插件的页面只留图标、收进「更多页面」 → 更新小牌只留图标 → 各页、主机的连接只留
//! 图标（正看着的留字） → 能关的标签也只留图标。时间一直在。宽都照字量出来的算，和现在收成什么样无关：来回改窗口不会抖。

use std::iter::once;

/// 带字的、只留图标的各多宽，连同它前面的空隙。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Wide {
    pub full: f32,
    pub bare: f32,
}

/// 标题栏上有什么。没有的是空的、0。
#[derive(Debug, Clone, Default)]
pub(super) struct Parts {
    /// 标题栏放东西的那一块
    pub whole: f32,
    /// 左边一段（侧栏按钮、主机、后退前进），右边不会收的，中间至少空着的
    pub fixed: f32,
    /// 快满的占用写的字
    pub hot: f32,
    pub pill: Wide,
    /// 各页，和正看着的是第几个
    pub pages: Vec<Wide>,
    pub on: Option<usize>,
    /// 主机的连接，和正看着的是第几个
    pub links: Vec<Wide>,
    pub link: Option<usize>,
    /// 插件的页面都收着时多宽（「更多页面」按钮），全写着字多宽
    pub plugins: Wide,
    pub admin: Wide,
}

/// 收成什么样。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub hot: bool,
    pub pill: bool,
    /// 各页、主机的连接写着字
    pub names: bool,
    pub admin: bool,
    /// 插件的页面能占多宽
    pub room: f32,
}

impl Shape {
    /// 都写着字。
    pub(super) fn open() -> Self {
        Shape {
            hot: true,
            pill: true,
            names: true,
            admin: true,
            room: f32::MAX,
        }
    }
}

fn row(all: &[Wide], names: bool, on: Option<usize>) -> f32 {
    let one = |(at, wide): (usize, &Wide)| match names || on == Some(at) {
        true => wide.full,
        false => wide.bare,
    };
    all.iter().enumerate().map(one).sum()
}

impl Parts {
    /// 除了插件的页面占多宽。
    fn used(&self, shape: &Shape) -> f32 {
        let pick = |wide: &Wide, full: bool| if full { wide.full } else { wide.bare };
        self.fixed
            + if shape.hot { self.hot } else { 0. }
            + pick(&self.pill, shape.pill)
            + row(&self.pages, shape.names, self.on)
            + row(&self.links, shape.names, self.link)
            + pick(&self.admin, shape.admin)
    }

    pub(super) fn fit(&self) -> Shape {
        let all = Shape::open();
        // 插件的页面写着字、收进「更多页面」，各要多宽
        let (open, shut) = (self.plugins.full, self.plugins.bare);
        let quiet = Shape { hot: false, ..all };
        let pill = Shape {
            pill: false,
            ..quiet
        };
        let names = Shape {
            names: false,
            ..pill
        };
        let steps = once((all, open)).chain([(quiet, shut), (pill, shut), (names, shut)]);
        let last = Shape {
            admin: false,
            ..names
        };
        let fits = |(shape, plugins): &(Shape, f32)| self.used(shape) + plugins <= self.whole;
        let shape = steps
            .into_iter()
            .find(fits)
            .map_or(last, |(shape, _)| shape);
        Shape {
            room: self.whole - self.used(&shape),
            ..shape
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(whole: f32) -> Parts {
        let wide = |full, bare| Wide { full, bare };
        Parts {
            whole,
            fixed: 400.,
            hot: 70.,
            pill: wide(90., 32.),
            pages: vec![wide(80., 36.); 4],
            on: Some(1),
            links: Vec::new(),
            link: None,
            plugins: wide(200., 34.),
            admin: wide(90., 60.),
        }
    }

    #[std::prelude::v1::test]
    fn 窄一点收一样_正看着的那页留字() {
        let shape = |whole: f32| {
            let got = parts(whole).fit();
            (got.hot, got.pill, got.names, got.admin, got.room)
        };
        // 全写着：400 + 70 + 90 + 320 + 200 + 90
        assert_eq!(shape(1170.), (true, true, true, true, 200.));
        // 快满的先不写字，插件的页面用剩下的
        assert_eq!(shape(1169.), (false, true, true, true, 269.));
        assert_eq!(shape(934.), (false, true, true, true, 34.));
        assert_eq!(shape(933.), (false, false, true, true, 91.));
        assert_eq!(shape(875.), (false, false, false, true, 165.));
        // 400 + 32 + (80 + 36 × 3) + 34 + 90 = 744
        assert_eq!(shape(743.), (false, false, false, false, 63.));
    }

    #[std::prelude::v1::test]
    fn 没有插件页面的不留更多页面() {
        let mut parts = parts(900.);
        parts.plugins = Wide::default();
        assert!(parts.fit().names);
        parts.whole = 899.;
        assert_eq!((parts.fit().pill, parts.fit().names), (false, true));
    }
}
