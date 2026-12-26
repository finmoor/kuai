//! 「记录输出」：SSH 终端的输出去掉控制序列，写成纯文本文件。
//!
//! 文件在 kuaid 目录的 `logs` 下（[`dir`]），每次开记录新起一个，名字是主机名加开始的时间，只有自己
//! 能读。记的是程序的输出（敲的字靠回显进来），从光标所在的那一行记起（[`Seed`]）。行内的编辑（回车
//! 回到行首、退格、清到行尾、插入删除几格）照着做，一行到换行才写出去：进度条只留最后的样子，改过的
//! 命令是改完的样子。全屏程序（vim、htop）的画面不是一行一行的，记下来是乱的。

use fr_core::tf;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use unicode_width::UnicodeWidthChar as _;

/// 一行攒到这么多字就先写出去（没有换行的输出不能一直攒）
const LINE_MAX: usize = 16 << 10;

/// 开始记的时候光标所在的那一行：已经写着的字（折了行的连起来）、光标在第几个字上。提示符在开始记
/// 之前就出来了，不垫上的话这一行折行、重画时位置对不上。
pub type Seed = (Vec<char>, usize);

/// 放记录的目录。
pub fn dir() -> PathBuf {
    crate::dirs::kuai_root().join("logs")
}

/// 文件名里不能有的字换成 `_`。
fn file_stem(name: &str) -> String {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() || c.is_whitespace() => '_',
            c => c,
        })
        .take(60)
        .collect();
    match clean.trim_matches(['.', '_']).is_empty() {
        true => "ssh".to_string(),
        false => clean,
    }
}

/// 现在的本地时间，`20261205-093015`。
fn stamp() -> String {
    let now = crate::clock::now();
    let wall = now.wall;
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        wall.year, wall.month, wall.day, wall.hour, wall.minute, now.clock.second
    )
}

/// 正在记的一个文件。
pub struct Recorder {
    path: PathBuf,
    file: File,
    plain: Plain,
}

impl Recorder {
    /// 在 `dir` 里新起一个文件，名字是 `name`（主机名）加现在的时间。同一秒开始的各用各的：文件
    /// 当场独占地建（[`create_new`]），已经有了换下一个序号。
    pub fn start(dir: &Path, name: &str, cols: usize, seed: Option<Seed>) -> Result<Recorder> {
        std::fs::create_dir_all(dir)
            .with_context(|| tf!("无法创建 {path}", path = dir.display()))?;
        let stem = format!("{}-{}", file_stem(name), stamp());
        let mut next = 1;
        let (path, file) = loop {
            let path = match next {
                1 => dir.join(format!("{stem}.log")),
                n => dir.join(format!("{stem}-{n}.log")),
            };
            match create_new(&path) {
                Ok(file) => break (path, file),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && next < 1000 => {
                    next += 1
                }
                Err(err) => {
                    return Err(err).with_context(|| tf!("无法写入 {path}", path = path.display()));
                }
            }
        };
        Ok(Recorder {
            path,
            file,
            plain: Plain::seeded(cols, seed),
        })
    }

    /// 升级换程序后接着往原来的文件里记（正写到一半的那一行在 `seed` 里）。
    pub fn resume(path: PathBuf, cols: usize, seed: Option<Seed>) -> Result<Recorder> {
        let file = super::open_log(&path, false)
            .with_context(|| format!("无法写入 {}", path.display()))?;
        Ok(Recorder {
            path,
            file,
            plain: Plain::seeded(cols, seed),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 程序的一块输出。写不进去（磁盘满了）返回错误，调用的一方停掉记录。
    pub fn feed(&mut self, bytes: &[u8], cols: usize) -> std::io::Result<()> {
        self.plain.cols = cols.max(1);
        let mut out = String::new();
        self.plain.feed(bytes, &mut out);
        match out.is_empty() {
            true => Ok(()),
            false => self.file.write_all(out.as_bytes()),
        }
    }

    /// 停下：还没换行的那一行也写出去。写不进去（磁盘满了）是错误，记录的末尾不全。
    pub fn finish(mut self) -> Result<PathBuf> {
        let mut out = String::new();
        self.plain.flush(&mut out);
        (self.file.write_all(out.as_bytes()))
            .and_then(|()| self.file.flush())
            .with_context(|| tf!("无法写入 {path}", path = self.path.display()))?;
        Ok(self.path)
    }
}

/// 新建一个只有自己能读的文件；已经有了是错误（`AlreadyExists`）。
fn create_new(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// 控制序列读到哪了。
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Escape {
    #[default]
    None,
    /// 刚读到 ESC
    Start,
    /// `ESC [` 之后：参数，等结尾的那个字母
    Csi,
    /// `ESC ]`、`ESC P` 之类一整串：到 BEL 或者 `ESC \` 为止
    Text,
    /// 一整串里读到了 ESC
    TextEnd,
    /// 还要再吞一个字（`ESC ( B` 之类）
    One,
}

/// 宽字（汉字）的后半格
const HALF: char = '\0';
/// 占着位置、不算字的：制表符后面跳过的几格、行尾放不下宽字时空出来的一格
const GAP: char = '\u{1}';

/// 屏幕上的一格。
#[derive(Clone)]
struct Cell {
    c: char,
    /// 叠在上面的附加字符（声调、变体选择符）
    marks: String,
}

impl Cell {
    fn new(c: char) -> Cell {
        Cell {
            c,
            marks: String::new(),
        }
    }

    fn filler(&self) -> bool {
        matches!(self.c, HALF | GAP)
    }
}

/// 把终端的输出变成一行一行的字。位置都按格算，同终端：光标的移动说的是第几列，宽字占两列。
struct Plain {
    /// 正在写的这一行，一格一项
    line: Vec<Cell>,
    /// 光标在这一行的第几格上
    at: usize,
    cols: usize,
    escape: Escape,
    /// `ESC [` 之后的参数
    params: String,
    /// 没凑齐的 UTF-8
    partial: Vec<u8>,
}

impl Plain {
    fn new(cols: usize) -> Plain {
        Plain {
            line: Vec::new(),
            at: 0,
            cols: cols.max(1),
            escape: Escape::None,
            params: String::new(),
            partial: Vec::new(),
        }
    }

    /// 从半行开始。
    fn seeded(cols: usize, seed: Option<Seed>) -> Plain {
        let mut plain = Plain::new(cols);
        if let Some((line, at)) = seed {
            let mut cursor = None;
            for (index, c) in line.into_iter().take(LINE_MAX - 1).enumerate() {
                if index == at {
                    cursor = Some(plain.at);
                }
                plain.write(c);
            }
            plain.at = cursor.unwrap_or(plain.at);
        }
        plain
    }

    fn feed(&mut self, bytes: &[u8], out: &mut String) {
        let mut buffer = std::mem::take(&mut self.partial);
        buffer.extend_from_slice(bytes);
        let mut rest = buffer.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    text.chars().for_each(|c| self.put(c, out));
                    break;
                }
                Err(err) => {
                    let (good, bad) = rest.split_at(err.valid_up_to());
                    // 前面这一段是好的
                    if let Ok(text) = std::str::from_utf8(good) {
                        text.chars().for_each(|c| self.put(c, out));
                    }
                    match err.error_len() {
                        // 不是 UTF-8 的字节：跳过
                        Some(len) => rest = &bad[len..],
                        // 一个字只来了一半：留到下一块
                        None => {
                            self.partial = bad.to_vec();
                            break;
                        }
                    }
                }
            }
        }
    }

    fn flush(&mut self, out: &mut String) {
        let end = (self.line.iter())
            .rposition(|cell| !cell.filler() && !cell.c.is_whitespace())
            .map_or(0, |at| at + 1);
        for cell in self.line[..end].iter().filter(|cell| !cell.filler()) {
            out.push(cell.c);
            out.push_str(&cell.marks);
        }
        out.push('\n');
        self.line.clear();
        self.at = 0;
    }

    fn put(&mut self, c: char, out: &mut String) {
        match self.escape {
            Escape::None => self.plain(c, out),
            Escape::Start => {
                self.escape = match c {
                    '[' => {
                        self.params.clear();
                        Escape::Csi
                    }
                    ']' | 'P' | '_' | '^' | 'X' => Escape::Text,
                    '(' | ')' | '*' | '+' | '#' | '%' | ' ' => Escape::One,
                    _ => Escape::None,
                }
            }
            Escape::Csi => match c {
                '\u{40}'..='\u{7e}' => {
                    self.escape = Escape::None;
                    self.control(c);
                }
                // 序列中间的控制字符照常起作用
                '\n' | '\r' | '\u{8}' => self.plain(c, out),
                _ if self.params.len() < 32 => self.params.push(c),
                _ => {}
            },
            Escape::Text => match c {
                '\u{7}' => self.escape = Escape::None,
                '\u{1b}' => self.escape = Escape::TextEnd,
                _ => {}
            },
            Escape::TextEnd | Escape::One => self.escape = Escape::None,
        }
    }

    /// 平常的一个字。
    fn plain(&mut self, c: char, out: &mut String) {
        match c {
            '\u{1b}' => self.escape = Escape::Start,
            '\n' => self.flush(out),
            // 回到这一行（折了行的是折出来的那一行）的开头
            '\r' => {
                let pending =
                    self.at > 0 && self.at == self.line.len() && self.at.is_multiple_of(self.cols);
                let at = self.at - usize::from(pending);
                self.at = at / self.cols * self.cols;
            }
            '\u{8}' => self.at = self.at.saturating_sub(1),
            '\t' => self.tab(),
            c if c.is_control() => {}
            c => self.write(c),
        }
        if self.line.len() >= LINE_MAX {
            self.flush(out);
        }
    }

    fn write(&mut self, c: char) {
        let width = c.width().unwrap_or(1);
        if width == 0 {
            // 叠到光标前面那个字上
            let end = self.at.min(self.line.len());
            let before = &mut self.line[..end];
            if let Some(cell) = before.iter_mut().rfind(|cell| !cell.filler()) {
                cell.marks.push(c);
            }
            return;
        }
        // 这一行只剩一格，放不下宽字：空着，写到下一行
        if width == 2 && self.cols > 1 && self.at % self.cols == self.cols - 1 {
            self.set(GAP);
        }
        self.split(self.at + width);
        self.set(c);
        if width == 2 {
            self.set(HALF);
        }
    }

    /// 跳到下一个制表位。后面已经有字的只是移动光标。
    fn tab(&mut self) {
        let col = self.at % self.cols;
        let next = ((col / 8 + 1) * 8).min(self.cols - 1).max(col + 1);
        let end = self.at + next - col;
        if self.at < self.line.len() {
            self.at = end;
            return;
        }
        self.set('\t');
        while self.at < end {
            self.set(GAP);
        }
    }

    /// 光标那一格写成 `c`，光标右移一格。
    fn set(&mut self, c: char) {
        while self.line.len() < self.at {
            self.line.push(Cell::new(' '));
        }
        if c != HALF {
            self.split(self.at);
        }
        match self.line.get_mut(self.at) {
            Some(cell) => *cell = Cell::new(c),
            None => self.line.push(Cell::new(c)),
        }
        self.at += 1;
    }

    /// 要从第 `at` 格断开：正好在一个宽字中间的，那个字没了，两格都空着（同终端）。
    fn split(&mut self, at: usize) {
        if at > 0 && self.line.get(at).is_some_and(|cell| cell.c == HALF) {
            self.line[at - 1] = Cell::new(' ');
            self.line[at] = Cell::new(' ');
        }
    }

    /// `ESC [ 参数 字母`：只做行内的那几样，别的（颜色、整屏的移动）不管。
    fn control(&mut self, kind: char) {
        let first = (self.params.split(';').next())
            .and_then(|text| text.parse::<usize>().ok())
            .unwrap_or(0);
        let count = first.clamp(1, 4096);
        match kind {
            // 清到行尾、清整行
            'K' => match first {
                0 => {
                    self.split(self.at);
                    self.line.truncate(self.at);
                }
                2 => {
                    self.line.clear();
                    self.at = 0;
                }
                _ => {}
            },
            // 右移、左移
            'C' => self.at = (self.at + count).min(LINE_MAX),
            'D' => self.at = self.at.saturating_sub(count),
            // 到第几列
            'G' => self.at = self.at / self.cols * self.cols + (count - 1).min(self.cols - 1),
            // 删掉几格
            'P' => {
                let end = (self.at + count).min(self.line.len());
                if self.at < end {
                    self.split(self.at);
                    self.split(end);
                    self.line.drain(self.at..end);
                }
            }
            // 插进几个空格
            '@' if self.at <= self.line.len() => {
                self.split(self.at);
                let blanks = std::iter::repeat_n(Cell::new(' '), count);
                self.line.splice(self.at..self.at, blanks);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(cols: usize, chunks: &[&[u8]]) -> String {
        let mut plain = Plain::new(cols);
        let mut out = String::new();
        for chunk in chunks {
            plain.feed(chunk, &mut out);
        }
        plain.flush(&mut out);
        out
    }

    #[test]
    fn 颜色和标题去掉_字留下() {
        let text = b"\x1b]0;dev@web: ~\x07\x1b[01;32mdev@web\x1b[00m:\x1b[01;34m~\x1b[00m$ ls\r\n";
        assert_eq!(plain(80, &[text]), "dev@web:~$ ls\n\n");
        // 序列、一个汉字都可能断在两块中间
        let (a, b) = "\x1b[31m红\x1b[0m字\r\n".as_bytes().split_at(7);
        assert_eq!(plain(80, &[a, b]), "红字\n\n");
        assert_eq!(plain(80, &[b"a\x1b(Bb\x1b=c\xff\r\n"]), "abc\n\n");
    }

    #[test]
    fn 进度条只留最后的样子_行内改过的是改完的样子() {
        assert_eq!(
            plain(80, &[b" 10%\r 50%\r100%\r\ndone\r\n"]),
            "100%\ndone\n\n"
        );
        // 退格再清到行尾
        assert_eq!(plain(80, &[b"$ lss\x08\x1b[K -l\r\n"]), "$ ls -l\n\n");
        // 光标左移四格，插进一个字；再删掉一个
        assert_eq!(plain(80, &[b"$ gt st\x1b[4D\x1b[1@i\r\n"]), "$ git st\n\n");
        assert_eq!(plain(80, &[b"$ giit\x1b[3D\x1b[P\r\n"]), "$ git\n\n");
        // 整行重画：回到行首、清掉、再写
        assert_eq!(plain(80, &[b"$ old\r\x1b[K$ new\r\n"]), "$ new\n\n");
    }

    #[test]
    fn 折了行的命令_回车只回到折出来的那一行() {
        // 写满 10 列以后 readline 补一个空格和回车，把光标挪到下一行
        assert_eq!(plain(10, &[b"$ echo 123 \r456\r\n"]), "$ echo 123456\n\n");
        // 刚好写满、还没折过去时回车：回到这一行的开头
        assert_eq!(plain(4, &[b"abcd\rxy\r\n"]), "xycd\n\n");
    }

    /// 光标的移动说的是第几列，汉字占两列。
    #[test]
    fn 有汉字的行_退格_折行都记得对() {
        let typed = |cols, text: &str| plain(cols, &[text.as_bytes()]);
        // readline 退一个汉字：两个退格，再清到行尾
        assert_eq!(typed(80, "$ echo 你好\x08\x08\x1b[K\r\n"), "$ echo 你\n\n");
        // 左移过一个汉字，在它前面插进一个：先空出两格再写
        assert_eq!(typed(80, "$ 你好\x1b[2D\x1b[2@们\r\n"), "$ 你们好\n\n");
        assert_eq!(typed(80, "$ 你们好\x1b[4D\x1b[2P\r\n"), "$ 你好\n\n");
        // 写满 10 列，补一个空格和回车到下一行，接着写
        assert_eq!(typed(10, "$ 一二三四 \r五六\r\n"), "$ 一二三四五六\n\n");
        // 行尾只剩一格，放不下：空着，字写到下一行，回车只回到那一行的开头
        assert_eq!(typed(9, "$ 一二三四\r肆五\r\n"), "$ 一二三肆五\n\n");
        // 盖掉宽字的一半，另一半也没了
        assert_eq!(typed(80, "你好\x1b[3Dx\r\n"), " x好\n\n");
        // 附加字符不占列
        assert_eq!(typed(80, "e\u{301}a\x08b\r\n"), "e\u{301}b\n\n");
        // 制表符原样留着，后面的列照它跳到的位置算
        assert_eq!(typed(80, "a\tbc\x1b[10Gd\r\n"), "a\tbd\n\n");
    }

    #[test]
    fn 从半行开始记_垫上已经写着的字() {
        // 垫底的是一个个字，光标说的也是第几个字
        let line: Vec<char> = "目录 $ 看看".chars().collect();
        let mut plain = Plain::seeded(80, Some((line, 7)));
        let mut out = String::new();
        plain.feed("\x08\x08\x1b[K下\r\n".as_bytes(), &mut out);
        assert_eq!(out, "目录 $ 看下\n");
        // 提示符在开始记之前就出来了；命令写满 20 列折了行
        let seed: Vec<char> = "dev@web:~$ ".chars().collect();
        let mut plain = Plain::seeded(20, Some((seed.clone(), seed.len())));
        let mut out = String::new();
        plain.feed(b"echo 1234 \r56\r\n", &mut out);
        assert_eq!(out, "dev@web:~$ echo 123456\n");
        // 光标在一行中间：后面的字留着
        let line: Vec<char> = "$ git stauts".chars().collect();
        let mut plain = Plain::seeded(80, Some((line, 9)));
        let mut out = String::new();
        plain.feed(b"\x1b[Ktus\r\n", &mut out);
        assert_eq!(out, "$ git status\n");
    }

    #[test]
    fn 同时开始的记录各用各的文件_停下时写出最后一行() {
        let dir = std::env::temp_dir().join(format!("kuai-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut one = Recorder::start(&dir, "web", 80, None).unwrap();
        let two = Recorder::start(&dir, "web", 80, None).unwrap();
        assert_ne!(one.path(), two.path());
        one.feed(b"last line", 80).unwrap();
        let path = one.finish().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "last line\n");
        assert!(two.finish().unwrap().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn 文件名里不能有的字换掉() {
        assert_eq!(file_stem("web 01/a:b"), "web_01_a_b");
        assert_eq!(file_stem(" .. "), "ssh");
        assert_eq!(file_stem("生产-数据库"), "生产-数据库");
    }
}
