//! 打开着的网页（[`Page`]）和界面（[`crate::view`]）之间的约定：打开时给什么，它报什么。

// Windows 以外不嵌网页，这些只写不用
#![cfg_attr(not(windows), allow(dead_code))]

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::{Pixels, Point, Rgba};

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "elsewhere.rs")]
mod imp;

pub(crate) use imp::{Page, installed, tabbing};

/// 焦点在网页里时仍归 Kuai 的键（统一的写法，见 [`fr_ui::keymap::web_keeps`]）。变了就地换。
pub(crate) type Keys = Rc<RefCell<HashSet<String>>>;

/// 打开网页时的设定。
pub(crate) struct Setup {
    /// 浏览器放数据的目录
    pub(crate) data: PathBuf,
    /// 界面语言（`zh-CN`、`en`）
    pub(crate) language: String,
    /// 名字一样的共用 Cookie、存储
    pub(crate) space: String,
    pub(crate) keys: Keys,
    /// 网页没写底色时的底色
    pub(crate) ground: Rgba,
}

/// 网页报的事。
#[derive(Debug)]
pub(crate) enum Event {
    Load(Load),
    /// 网页的进程没了
    Crashed,
    /// 要交给系统浏览器的地址
    Open(String),
    /// 按了归 Kuai 的键
    Key(String),
    /// 网页里按下了鼠标，在主窗口里的这个位置
    Pressed(Point<Pixels>),
    /// 焦点进了网页
    Focused,
    /// Tab 走出了头（`forward` 为假是 Shift+Tab）
    TabbedOut {
        forward: bool,
    },
    /// 滚到问的那几个元素里的第几个了（还没到头一个是 None），滚下去多远
    Reached {
        at: Option<usize>,
        top: f32,
    },
}

/// 载入到哪了。
#[derive(Debug)]
pub(crate) enum Load {
    /// 有内容了
    Started,
    /// 整份读完、排好了，图片这些可能还在下
    Parsed,
    Done,
    /// 没打开，附原因
    Failed(String),
}

/// 焦点怎么进网页的。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Enter {
    /// 停在原来那处
    Program,
    /// Tab 走进来的：停在头一个能停的地方
    Forward,
    /// Shift+Tab 走进来的：停在最后一个
    Backward,
}
