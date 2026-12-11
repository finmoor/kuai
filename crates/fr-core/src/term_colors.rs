//! 终端的 16 个基本色（深浅各一套）和 256 色表，电脑版、手机版共用。颜色都是 0xRRGGBB。

/// 深色界面用的 16 色（黑、红、绿、黄、蓝、紫、青、白，再加亮的八个）。
pub const DARK: [u32; 16] = [
    0x3f4451, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xd7dae0, 0x5a6374,
    0xff7b86, 0xb1e18b, 0xefcb85, 0x74baff, 0xdd8cf2, 0x67d3e0, 0xffffff,
];

/// 浅色界面用的 16 色。
pub const LIGHT: [u32; 16] = [
    0x383a42, 0xd43d30, 0x3d8a3c, 0xa87000, 0x0b6fb8, 0xa626a4, 0x08809a, 0xb8bcc4, 0x6a6e7a,
    0xe45649, 0x50a14f, 0xc18401, 0x2f8be0, 0xc050c8, 0x0997b3, 0x8a8f99,
];

/// 256 色表：前 16 个是基本色（`base`），接着 6×6×6 的色块，最后 24 级灰。
pub fn indexed(base: &[u32; 16], index: u8) -> u32 {
    let rgb = |r: u8, g: u8, b: u8| u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    match index {
        0..=15 => base[index as usize],
        16..=231 => {
            let index = index - 16;
            let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            rgb(level(index / 36), level(index / 6 % 6), level(index % 6))
        }
        _ => {
            let gray = 8 + 10 * (index - 232);
            rgb(gray, gray, gray)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DARK, indexed};

    #[test]
    fn 颜色表的几个点() {
        assert_eq!(indexed(&DARK, 1), 0xe06c75);
        // 色块的两头和灰阶的两头
        assert_eq!(indexed(&DARK, 16), 0x000000);
        assert_eq!(indexed(&DARK, 231), 0xffffff);
        assert_eq!(indexed(&DARK, 232), 0x080808);
        assert_eq!(indexed(&DARK, 255), 0xeeeeee);
    }
}
