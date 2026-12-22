//! 会话列表（[`fr_front::board`]，和手机共用）。网页另有的页面（管理此主机、SSH 页、仓库标签行……）
//! 在各自的文件里给 [`Board`] 加方法，所以这里套一层，用起来和共用的那个一样。

use std::ops::{Deref, DerefMut};

pub use fr_front::board::*;

/// 一台主机的会话列表：[`fr_front::board::Board`] 加上网页各页的方法。
#[derive(Default)]
pub struct Board(fr_front::board::Board);

impl Board {
    pub fn new(windows: bool) -> Board {
        Board(fr_front::board::Board::new(windows))
    }
}

impl Deref for Board {
    type Target = fr_front::board::Board;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Board {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
