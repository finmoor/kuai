//! 照外挂那份的测试搬来，另加几处边界。

use std::io::{BufRead as _, BufReader, Write as _};

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};
use serde_json::{Value, json};

use super::*;

/// 一个临时文件，丢掉就删。
struct Temp(PathBuf);

impl Temp {
    fn new(bytes: &[u8]) -> Temp {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "kuai-archive-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        Temp(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 读好的一份。
struct Got {
    source: Temp,
    tree: Tree,
}

fn reading(bytes: &[u8]) -> Reply<Got> {
    let source = Temp::new(bytes);
    let tree = index(&source.0)?;
    Ok(Got { source, tree })
}

impl Got {
    fn names(&self, at: &str) -> Vec<&str> {
        let found = self.tree.find(at, true).unwrap();
        let Kind::Dir(children) = &self.tree.node(found).kind else {
            panic!("{at} 不是目录");
        };
        children.keys().map(String::as_str).collect()
    }

    fn bytes(&self, path: &str) -> Reply<Vec<u8>> {
        let found = self.tree.find(path, true).unwrap();
        let Kind::File { size, body } = &self.tree.node(found).kind else {
            panic!("{path} 不是文件");
        };
        let mut all = Vec::new();
        let mut input = read(&self.source.0, (*size, body), &|_, _| ())?;
        input.read_to_end(&mut all).map_err(said)?;
        Ok(all)
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(self.bytes(path).unwrap()).unwrap()
    }

    fn entry(&self, path: &str) -> FileEntry {
        entry(&self.tree, self.tree.find(path, false).unwrap())
    }
}

/// zip 里的一项。
#[derive(Default)]
struct One<'a> {
    name: &'a [u8],
    data: &'a [u8],
    stored: bool,
    flags: u16,
    mode: u32,
    extra: &'a [u8],
}

fn one<'a>(name: &'a str, data: &'a str) -> One<'a> {
    One {
        name: name.as_bytes(),
        data: data.as_bytes(),
        ..Default::default()
    }
}

fn u16s(numbers: &[usize]) -> Vec<u8> {
    let numbers = numbers.iter().map(|n| (*n as u16).to_le_bytes());
    numbers.flatten().collect()
}

fn u32s(numbers: &[usize]) -> Vec<u8> {
    let numbers = numbers.iter().map(|n| (*n as u32).to_le_bytes());
    numbers.flatten().collect()
}

fn zipped(files: &[One], comment: &str) -> Vec<u8> {
    let (mut all, mut directory) = (Vec::new(), Vec::new());
    for file in files {
        let mut packer = DeflateEncoder::new(Vec::new(), Compression::default());
        packer.write_all(file.data).unwrap();
        let body = match file.stored {
            true => file.data.to_vec(),
            false => packer.finish().unwrap(),
        };
        let at = all.len();
        let method = if file.stored { 0 } else { 8 };
        // 2020-05-06 07:08:10
        let time = [(7 << 11) | (8 << 5) | 5, (40 << 9) | (5 << 5) | 6];
        let mut sum = Crc::new();
        sum.update(file.data);
        let shared = [
            u16s(&[file.flags.into(), method, time[0], time[1]]),
            u32s(&[sum.sum() as usize, body.len(), file.data.len()]),
            u16s(&[file.name.len()]),
        ]
        .concat();
        let local = [b"PK\x03\x04", &u16s(&[20])[..], &shared, &u16s(&[0])];
        all.extend([&local.concat(), file.name, &body].concat());
        directory.extend(
            [
                b"PK\x01\x02",
                &u16s(&[20, 20])[..],
                &shared,
                &u16s(&[file.extra.len(), 0, 0, 0]),
                &u32s(&[(file.mode << 16) as usize, at]),
                file.name,
                file.extra,
            ]
            .concat(),
        );
    }
    let end = [
        b"PK\x05\x06",
        &u16s(&[0, 0, files.len(), files.len()])[..],
        &u32s(&[directory.len(), all.len()]),
        &u16s(&[comment.len()]),
        comment.as_bytes(),
    ];
    [all, directory, end.concat()].concat()
}

/// tar 里的一项的头。
fn head(name: &str, kind: u8, link: &str, size: usize) -> [u8; 512] {
    let mut block = [0; 512];
    let mut put = |at: usize, text: &[u8]| block[at..at + text.len()].copy_from_slice(text);
    put(0, name.as_bytes());
    put(100, b"0000644\0");
    put(124, format!("{size:011o}\0").as_bytes());
    put(136, format!("{:011o}\0", 1588748890).as_bytes());
    put(156, &[kind]);
    put(157, link.as_bytes());
    put(257, b"ustar\x0000");
    sealed(block)
}

/// 算好校验和。
fn sealed(mut block: [u8; 512]) -> [u8; 512] {
    block[148..156].fill(b' ');
    let sum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    block
}

/// tar 里的一项：头、内容，补齐到一块。
fn item(name: &str, kind: u8, link: &str, data: &[u8]) -> Vec<u8> {
    let mut all = head(name, kind, link, data.len()).to_vec();
    all.extend(data);
    all.resize(all.len().next_multiple_of(512), 0);
    all
}

fn file(name: &str, data: &str) -> Vec<u8> {
    item(name, b'0', "", data.as_bytes())
}

/// 末尾两块空的。
fn tarred(items: &[Vec<u8>]) -> Vec<u8> {
    [items.concat(), vec![0; 1024]].concat()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(bytes).unwrap();
    packer.finish().unwrap()
}

fn pax(key: &str, value: &str) -> String {
    let body = format!(" {key}={value}\n");
    let mut length = body.len();
    while length.to_string().len() + body.len() != length {
        length = length.to_string().len() + body.len();
    }
    format!("{length}{body}")
}

fn code<T>(reply: Reply<T>) -> i64 {
    reply.map(drop).unwrap_err().code
}

#[test]
fn zip_压过的_没压的_没单独写着的目录_注释() {
    let files = [
        one("src/main.rs", "fn main() {}"),
        One {
            stored: true,
            ..one("说明.txt", "你好")
        },
        one("empty/", ""),
    ];
    let got = reading(&zipped(&files, "a comment")).unwrap();
    assert_eq!(got.names("/"), ["empty", "src", "说明.txt"]);
    assert!(got.names("/empty").is_empty());
    assert_eq!(got.text("/src/main.rs"), "fn main() {}");
    assert_eq!(got.text("/说明.txt"), "你好");
    assert!(got.tree.find("/没有", true).is_none());
    // 写的是本地时间：差的是时区，几秒几分对得上
    let mtime = got.entry("/说明.txt").mtime as i64 / 1000;
    let wall = fr_core::schedule::Wall::new(2020, 5, 6, 7, 8);
    assert_eq!(
        mtime,
        fr_core::files::local_to_epoch(wall.minutes() * 60 + 10)
    );
    assert_eq!((mtime - 10 - wall.minutes() * 60) % 900, 0);
}

#[test]
fn zip_前面多出来一段的_照样读() {
    let bytes = [b"#!/bin/sh\n", &zipped(&[one("a", "1")], "")[..]].concat();
    assert_eq!(reading(&bytes).unwrap().text("/a"), "1");
}

#[test]
fn zip_链接跟过去_指到外面的不跟() {
    let link = |name, data| One {
        mode: 0o120777,
        ..one(name, data)
    };
    let files = [
        one("lib/a.so.1", "elf"),
        link("lib/a.so", "a.so.1"),
        link("up", "../../etc/passwd"),
        link("root", "/etc/passwd"),
        link("loop", "loop"),
        link("dir", "lib"),
    ];
    let got = reading(&zipped(&files, "")).unwrap();
    assert_eq!(got.text("/lib/a.so"), "elf");
    assert_eq!(got.names("/dir"), ["a.so", "a.so.1"]);
    for out in ["/up", "/root", "/loop"] {
        assert!(got.tree.find(out, true).is_none(), "{out}");
        let entry = got.entry(out);
        assert!(entry.link && !entry.dir && entry.size == 0, "{entry:?}");
    }
    let entry = got.entry("/dir");
    assert!(entry.link && entry.dir, "{entry:?}");
    // 太长的不是链接，当普通文件
    let long = "x".repeat(5000);
    let got = reading(&zipped(&[link("long", &long)], "")).unwrap();
    assert_eq!(got.text("/long"), long);
}

#[test]
fn 名字_走到外面的不要_国标的认得出_反斜杠当分隔() {
    let names = [
        "../evil",
        "a/../../evil",
        "/abs.txt",
        "./b.txt",
        "c\\d.txt",
        "e\n",
    ];
    let mut files: Vec<One> = names.iter().map(|name| one(name, "")).collect();
    let chinese = One {
        name: &[0xd6, 0xd0, 0xce, 0xc4],
        ..Default::default()
    };
    files.push(chinese);
    // 名字另有一份 UTF-8 的
    let named = [&[0x75, 0x70, 7, 0, 1, 0, 0, 0, 0][..], b"zz"].concat();
    files.push(One {
        extra: &named,
        ..one("old", "")
    });
    let got = reading(&zipped(&files, "")).unwrap();
    assert_eq!(got.names("/"), ["abs.txt", "b.txt", "c", "zz", "中文"]);
    assert_eq!(got.names("/c"), ["d.txt"]);
    assert_eq!(tree::text(&[0xff, b'a']), "ÿa");
}

#[test]
fn zip_加密的_不认的压缩方法读到时才报_坏的打开就报() {
    let locked = One {
        flags: 1,
        ..one("a", "1")
    };
    let mut bytes = zipped(&[locked, one("b", "1")], "");
    let got = reading(&bytes).unwrap();
    assert_eq!(got.names("/"), ["a", "b"]);
    assert_eq!(code(got.bytes("/a")), RpcError::LOCKED);
    // 目录里最后一项的压缩方法
    let last = bytes.windows(4).rposition(|four| four == b"PK\x01\x02");
    bytes[last.unwrap() + 10] = 14;
    let err = reading(&bytes).unwrap().bytes("/b").unwrap_err();
    assert_eq!(err.code, RpcError::UNSUPPORTED);
    assert_eq!(err.message, "不支持这种压缩方法（14）");
    let broken = reading(b"PK\x03\x04 nothing here at all, sorry");
    assert_eq!(code(broken), RpcError::BROKEN);
}

#[test]
fn zip64_放不下的几样写在后面_正好_65535_个的不用() {
    let whole = zipped(&[one("a", "hello")], "");
    let end = whole.len() - 22;
    let start = le(&whole[end + 16..end + 20]) as usize;
    let entry = &whole[start..end];
    // 目录里：大小、压着的大小、位置都写在附加的那一段
    let (packed, size) = (le(&entry[20..24]), le(&entry[24..28]));
    let wide: Vec<u8> = [size, packed, 0].map(u64::to_le_bytes).concat();
    let mut entry = entry.to_vec();
    entry[20..28].fill(0xff);
    entry[42..46].fill(0xff);
    entry[30] = 28;
    entry.extend([&[1, 0, 24, 0][..], &wide].concat());
    let record = [
        &b"PK\x06\x06"[..],
        &[0; 36],
        &(entry.len() as u64).to_le_bytes(),
        &(start as u64).to_le_bytes(),
    ];
    let at = (start + entry.len()) as u64;
    let locator = [&b"PK\x06\x07\0\0\0\0"[..], &at.to_le_bytes(), &[1, 0, 0, 0]];
    let end = [&b"PK\x05\x06"[..], &[0; 4], &[0xff; 12], &[0, 0]];
    let bytes = [
        &whole[..start],
        &entry,
        &record.concat(),
        &locator.concat(),
        &end.concat(),
    ]
    .concat();
    assert_eq!(reading(&bytes).unwrap().text("/a"), "hello");
    // 前面多出来一段的
    let shifted = [&b"#!/bin/sh\n"[..], &bytes].concat();
    assert_eq!(reading(&shifted).unwrap().text("/a"), "hello");
    // 写着有 zip64、又没有那一份
    let cut = [&bytes[..start + entry.len()], &end.concat()].concat();
    assert_eq!(code(reading(&cut)), RpcError::BROKEN);
    let mut full = whole;
    let end = full.len() - 22;
    full[end + 8..end + 12].fill(0xff);
    assert_eq!(reading(&full).unwrap().text("/a"), "hello");
}

#[test]
fn tar_压没压过都一样_长名字_链接_硬链接() {
    let long = format!("{}x.txt", "很长的目录/".repeat(20));
    let notes = pax("path", "a/pax.txt") + &pax("mtime", "1588748890.5");
    let bytes = tarred(&[
        item("a/", b'5', "", b""),
        file("a/1.txt", "one"),
        item("././@LongLink", b'L', "", format!("{long}\0").as_bytes()),
        file("short", "long name"),
        item("PaxHeader", b'x', "", notes.as_bytes()),
        file("other", "from pax"),
        item("a/link", b'2', "1.txt", b""),
        item("hard", b'1', "a/1.txt", b""),
        item("dev", b'3', "", b""),
    ]);
    // 分成两份压的接起来，也是一个 gzip
    let parts = [gzip(&bytes[..700]), gzip(&bytes[700..]), vec![0; 9]].concat();
    for packed in [&bytes, &gzip(&bytes), &parts] {
        let got = reading(packed).unwrap();
        assert_eq!(got.names("/"), ["a", "hard", "很长的目录"]);
        assert_eq!(got.names("/a"), ["1.txt", "link", "pax.txt"]);
        assert_eq!(got.text(&format!("/{long}")), "long name");
        assert_eq!(got.text("/a/pax.txt"), "from pax");
        assert_eq!(got.text("/a/link"), "one");
        assert_eq!(got.text("/hard"), "one");
        assert_eq!(got.entry("/a/pax.txt").mtime, 1588748890500);
        assert_eq!(got.entry("/a/1.txt").mode, 0o644);
        let hard = got.entry("/hard");
        assert!(!hard.link && hard.size == 3, "{hard:?}");
    }
}

#[test]
fn tar_二进制的数_1970_年以前的当不知道() {
    let mut block = head("a", b'0', "", 0);
    block[124..136].copy_from_slice(&[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5]);
    block[136..148].fill(0xff);
    let bytes = [&sealed(block)[..], b"hello", &[0; 507]].concat();
    let got = reading(&bytes).unwrap();
    assert_eq!(got.text("/a"), "hello");
    assert_eq!(got.entry("/a").mtime, 0);
}

/// GNU tar 1.35 压的：tar -S --hole-detection=raw -cz [--format=posix --sparse-version=…] many.bin few.bin after.txt
const SPARSE: [(&str, &str); 4] = [
    (
        "GNU 的写法",
        "H4sIAAAAAAACA+2cbW6CQBRFcSeuwPCGGWjX0RXQFFuTVhNL03b3Bf3jB68mNWjsPecPBp6Q3APEXJN5q5ffs8fFMhuRvKOMcbPtONgWZahiZslCKooY+/0hpFRk04fsAny8t/V6Os3Wq1X729yp42elc5CM7XyOw/vNmbej+cn2Y2V9zM7Vg3O24Fy9cOYLZz4689GZT858cuZLZ7505itnvhqeN8eOOXbMsWPmzDv5m5O/Ofmbk78d5z/Z9W+OB3M8mOPBHA/meOhuyp39+eANCqPy3jx3BkDZvxGDtP9ADNL+C2KQ9s+vLm3/iRik/ZfEIO2/IgZp/3fEIO3/nhiU/Rv9n7Z/+j9t//R/2v7p/7T90/9p+6f/0/ZP/6ftn/5P2z/9n7Z/+j9p/4H+T9s//Z+2f/o/bf/0f9r+6f+0/dP/afun/9P2T/+n7Z/+T9s//R/cHM3yiRDOZ958jr38x4n1P3KrUr6//oeVgfU/tgtG2N4KCX1Sf7pAf6LBL780Nc8RwD+mrRev3rF63jbrWfvVjnj9E+//fl2fg/e/xbzMphf5X/Lq7//rsvHPIwIAAAAAAAAAAAAAAAAAAAAAAAAAAHAT/ADqh0cyAHgAAA==",
    ),
    (
        "pax 0.0",
        "H4sIAAAAAAACA+2czW7aQBSFveYpeAJn5t47P16wbldVN30ApzEtagKV7aikT19DF6UuBN00WCL3fBukDCNF59OMRkfiljcf6+37pr5r2u7moV4/lberdfG6uIEosv8cGH8yxVj44Ckwi+z+7n3iVMy3xQQ8dn3dDv9KYRMK83cfPpXd97rtmrJb/WwWkby4GaXDhfXjw+395vO3bsF+Rny4tFkuu6ZfHNvx1DfdYhA7o3hkBznJ6k3iqqjeFL2IelP2FT27KR3Z5B2J0+8iylm/S5ijflfkLPpdWVifxs6wPg2iQPo0SELSpzFcPaRPg3JM+jTYJdKnwZSiPg2W7PVpcMxRnwbnyuvT2B1kfRrCzunTkOCCPg1J3unTkMoHfRrDgtOnEZhEn0YIVOnTCIlFn0ao+AW3aPTV6Qz9cFUW4JW40JNP8f7jSEnG7z+KXMzdlO+/drPpn/veufUrpWu+mH37gt/+PWIw7Z8Qg2n/jBhM+xfEYNp/QAym/UfEYNp/Qgym/WfEYNp/hRgs+/fo/2z7R/9n2z/6P9v+0f/Z9o/+z7Z/9H+2/aP/s+0f/Z9t/+j/bPtH/2faP6H/s+0f/Z9t/+j/bPtH/2fbP/o/2/7R/9n2j/7Ptn/0f7b9o/+z7R/9H7g6mvUdQvh/ysP5T8vmxyVmAZyZ/+SIw/j3/0EC5j9Nwd+jj/bzn3jnJI+GIv0ZAEUvmf+Uj03RqapweiCOYMzHFFzoyGvOv0/Bjc+/iwnzP6bg63D14xQA8Hbp69X9qbV62Tdt2W8vebede/8598/7TyTi/p+CvX8cEQAAAAAAAAAAAAAAAAAAAAAAAACAq+UXQnkODwB4AAA=",
    ),
    (
        "pax 0.1",
        "H4sIAAAAAAACA+2c227aQBCGfe2n4AGQ2ZnZky+4bXJVVar6AE7jtKgcIkxU2qev8bopcZtwEWKJzv9JCIv1IO9+7Ar9F1PMPlT767q6rbfNbFWtfxQ3i3V2XkyLt7Z7bxm+G8+UkSN2ItYePicKHLLJPhuBh2ZXbdtHyXTCbnL1/lPR3Ffbpi6axc963uqwJudwPLB+WN0sN5+/NXOhnOOToWpVz3//cnJhOh5cVfdzM23dTtnY2F1YU/ruwpO13UWkkrsLMmzT3cQc0+1kRdL95CWmAopW+PFb++9nx6mCrQupgr3nVMHRh1QhJnCqEA4+VYiNlCrER58qJJbEjw+cKqwY00/CGZcqbCCTKmxJLlW0L5MqnHA/bee4n7cL0k/cldLP3FPpDvOK+cj+i1lr62Mn691iWRftkweJ5z0JXt7/4jnYwf5vDXI2MWPu/+1ms3vpvlPjF0pTf1F79oHkn7AMqv0zlkG1f8EyqPZvsQyq/Tssg2r/Hsug2n/AMqj2H7EMqv2XWAbN/gn5n27/yP90+0f+p9s/8j/d/pH/6faP/E+3f+R/uv0j/9PtH/mfbv/I/1T7Z+R/uv0j/9PtH/mfbv/I/3T7R/6n2z/yP93+kf/p9o/8T7d/5H+6/SP/AxdHvb7FIrye4rj/x139/Q3af5zs/0Geh/0/XHs7+n+MAPu/+n/IwUnMn478aQDCw9Ygh/4f/S8nF/dM94+ydGymdvwGF+DE/v9n/4+zngQn9j8FZ4b9PyR49P8Yg6/t0Y9dAMD/y65aLJ8bq+529bbY7d/ybDv1/88YN/z/Zy3O/1Ho/GOLAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAF8UvIJ0SLwB4AAA=",
    ),
    (
        "pax 1.0",
        "H4sIAAAAAAACA+2c3W7TQBCFfe2nyBM4O7Ozfxe5LVwhJMQDGNWFVPmp7CACT4/jdasoLY2ANGo655Mir9Yeyzsn47XOxVTTj/X2fVNfN203Xdarn9WX+ao4LabHiwzHnsOjIXEFOWJnrchunihYU0y2xRn43m3qtn+UQifMk3cfPlfdXd12TbWsb9ftjMqD2fmqnzUlx/3ZVb1sZvf/mJLT/rm2qRfd/Fcz80xiygK8VqppL9unQbWr+aKpiE2w6bRvgufr3wYOclD/4vqpiTln/bfr9ea5646dv1Aslabsc1+ykTgMxCQ/DDyJDINIiYcBGZZ8NTHHfDmJtfl68jbmAIpi+eGu4/3ZcY7gXt0cwd5zjuDoQ46wJnCOsBx8jrASKUdYH32OsDERPzxwjhBrzLgIZ1yOkEAmR0gilyP6n8kRzvK4bOd4XLcLdly4S3ZcuafkduuKb+1d1jVf1e59IOtPSINq/RlpUK2/RRpU6y9Ig2r9HdKgWn+PNKjWPyANqvWPSINq/RPSoFl/gv+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f7r1h/+nW3/4f6r1Z/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/6dbf/h/uvWH/wcujmZ1jST8P9V+/5eb5scLtH/5l/4vrp9C/5cz8Ff9X8Kj/i/jP6a05sn2L3Ynb0T/l9dc/0/2fznpm+BI/XNw5rD/y+6A/i/nqP/79i8pOTalRFSrKr71Wz+yAMDbZVPPF386V99smrbabF9ybzv2/W/Mo+9/EY/9/xwM+qNEAAAAAAAAAAAAAAAAAAAAAAAAAAAAuEh+A1lKjvQAeAAA",
    ),
];

#[test]
fn tar_稀疏文件_没存的几段读出来是_0_后面的文件照样读得对() {
    let mut many = vec![0; 30 * 2048 + 700];
    for n in 0..30 {
        many[n * 2048..][..5].copy_from_slice(format!("seg{n:02}").as_bytes());
    }
    let end = many.len() - 3;
    many[end..].copy_from_slice(b"end");
    let few = [&b"head"[..], &[0; 300_000], b"tail"].concat();
    for (how, packed) in SPARSE {
        let got = reading(&fr_core::b64::decode(packed).unwrap()).unwrap();
        assert_eq!(
            got.names("/"),
            ["after.txt", "few.bin", "many.bin"],
            "{how}"
        );
        let sizes = ["/many.bin", "/few.bin"].map(|name| got.entry(name).size as usize);
        assert_eq!(sizes, [many.len(), few.len()], "{how}");
        assert!(got.bytes("/many.bin").unwrap() == many, "{how}");
        assert!(got.bytes("/few.bin").unwrap() == few, "{how}");
        assert_eq!(got.text("/after.txt"), "after", "{how}");
    }
}

#[test]
fn 链接套链接_一层翻一倍的也马上停下() {
    let mut items = vec![item("l0/", b'5', "", b""), file("l0/a", "1")];
    for n in 1..=38 {
        let link = format!("l{0}/../l{0}", n - 1);
        items.push(item(&format!("l{n}"), b'2', &link, b""));
    }
    let got = reading(&tarred(&items)).unwrap();
    assert_eq!(got.text("/l5/a"), "1");
    let since = std::time::Instant::now();
    assert!(got.tree.find("/l38/a", true).is_none());
    for name in got.names("/") {
        got.entry(&format!("/{name}"));
    }
    assert!(since.elapsed().as_secs() < 1);
}

/// 名字太长、太深的不列；一点点大的包里写出很多很多的，报放不下，不把内存吃光。
#[test]
fn 名字太长太深的不列_展开来太多的不读() {
    let named = |name: &str, data: &str| [item("L", b'L', "", name.as_bytes()), file("x", data)];
    let deep = |steps: usize| format!("{}f", "d/".repeat(steps));
    let items = [
        named(&"n".repeat(4097), "long"),
        named(&deep(256), "deep"),
        named("ok/a.txt", "a"),
        named(&deep(255), "fits"),
    ];
    let got = reading(&tarred(&items.concat())).unwrap();
    assert_eq!(got.names("/"), ["d", "ok"]);
    assert_eq!(got.text(&deep(255)), "fits");
    let zip = zipped(&[one(&"z/".repeat(3000), ""), one("b", "b")], "");
    assert_eq!(reading(&zip).unwrap().names("/"), ["b"]);

    // 一条附加的管着后面每一项：每项一块，展开来各有几万段
    let spans = pax("GNU.sparse.map", &vec!["0"; 100_000].join(","));
    let shared = item("g", b'g', "", spans.as_bytes());
    let sized = pax("GNU.sparse.size", "0");
    let many = |count: usize| {
        let mut all = vec![shared.clone(), item("g", b'g', "", sized.as_bytes())];
        all.extend((0..count).map(|at| file(&format!("f{at}"), "")));
        gzip(&tarred(&all))
    };
    assert_eq!(reading(&many(3)).unwrap().names("/"), ["f0", "f1", "f2"]);
    let bomb = many(100);
    assert!(bomb.len() < 10_000, "{}", bomb.len());
    assert_eq!(code(reading(&bomb)), RpcError::TOO_BIG);
}

#[test]
fn tar_不是_tar_的_截断的报坏了() {
    assert_eq!(code(reading(&[b'x'; 600])), RpcError::BROKEN);
    assert_eq!(code(reading(b"")), RpcError::BROKEN);
    let bytes = tarred(&[file("a", &"1".repeat(9000))]);
    let packed = gzip(&bytes);
    assert_eq!(code(reading(&packed[..60])), RpcError::BROKEN);
    // 没压过的：缺了的那个文件取的时候才知道
    let archive = Archive::default();
    let source = Temp::new(&bytes[..5000]);
    let to = Temp::new(b"");
    let path = |temp: &Temp| temp.0.to_string_lossy().into_owned();
    let open = FilesOpen {
        key: "k".into(),
        source: path(&source),
        ..Default::default()
    };
    archive.files_open(open).unwrap();
    let mut get = FilesGet {
        key: "k".into(),
        path: "/a".into(),
        to: path(&to),
        limit: 9000,
        ..Default::default()
    };
    let err = archive.files_get(get.clone()).unwrap_err();
    assert_eq!((err.code, &*err.message), (RpcError::BROKEN, "内容不全"));
    // 只要前面一截的
    get.limit = 100;
    archive.files_get(get.clone()).unwrap();
    assert_eq!(std::fs::read(&to.0).unwrap(), [b'1'; 100]);
    // 目录、没有的、没打开的
    get.path = "/".into();
    assert_eq!(code(archive.files_get(get.clone())), RpcError::MISSING);
    get.path = "/b".into();
    assert_eq!(code(archive.files_get(get)), RpcError::MISSING);
    archive.files_close(FilesClose { key: "k".into() });
    let at = FilesAt {
        key: "k".into(),
        path: "/".into(),
    };
    assert_eq!(code(archive.files_list(at)), RpcError::STALE);
}

/// 在另一个线程里服务的插件，照协议一行一行说。
struct Served {
    to: std::io::PipeWriter,
    from: BufReader<std::io::PipeReader>,
    last: u64,
}

impl Served {
    fn new() -> Served {
        let (read, to) = std::io::pipe().unwrap();
        let (from, out) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            fr_plugin::serve::serve_on(Arc::new(Archive::default()), BufReader::new(read), out)
        });
        let from = BufReader::new(from);
        let mut one = Served { to, from, last: 0 };
        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            ..Default::default()
        };
        one.call("initialize", json!(init));
        one
    }

    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.last += 1;
        let ask = json!({ "id": self.last, "method": method, "params": params });
        writeln!(self.to, "{ask}").unwrap();
        self.last
    }

    /// 等到 `check` 认的那一条。
    fn next(&mut self, check: impl Fn(&Value) -> bool) -> Value {
        loop {
            let mut line = String::new();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "没了");
            let message: Value = serde_json::from_str(&line).unwrap();
            if check(&message) {
                return message;
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        let mut answer = self.next(|message| message["id"] == id && message["method"].is_null());
        assert!(answer["error"].is_null(), "{method}：{answer}");
        answer["result"].take()
    }
}

#[test]
fn 经插件打开_自解压的_zip_末尾是_zip_的_tar_各认各的_大包报解到哪了_能停() {
    let mut one = Served::new();
    let out = Temp::new(b"");
    let inner = zipped(&[self::one("in.txt", "里面的")], "");
    let script = [&b"#!/bin/sh\nexit\n"[..], &inner].concat();
    let outer = tarred(&[item("last.zip", b'0', "", &inner)]);
    // 前面有一个大的，解过去要一会儿
    let big = 160 << 20;
    let mut packer = GzEncoder::new(Vec::new(), Compression::fast());
    packer.write_all(&head("big", b'0', "", big)).unwrap();
    for _ in 0..160 {
        packer.write_all(&vec![0; 1 << 20]).unwrap();
    }
    packer.write_all(&tarred(&[file("small", "小")])).unwrap();
    let packed = packer.finish().unwrap();
    let all = [
        ("run.sh", script, &["in.txt"][..]),
        ("outer.tar", outer, &["last.zip"]),
        ("big.tgz", packed, &["big", "small"]),
    ];
    let mut kept = Vec::new();
    for (key, bytes, names) in all {
        let source = Temp::new(&bytes);
        let ask = json!({ "key": key, "files": "archive", "source": source.0 });
        let opened = one.call("files.open", ask);
        assert_eq!(opened, json!({ "root": "/", "can": [] }), "{key}");
        let listed = one.call("files.list", json!({ "key": key, "path": "/" }));
        let found = listed["entries"].as_array().unwrap().iter();
        let found: Vec<&str> = found.map(|one| one["name"].as_str().unwrap()).collect();
        assert_eq!(found, names, "{key}");
        kept.push(source);
    }
    let get = |key: &str, path: &str, limit: u64, ask: &str| {
        let by = json!({ "lang": "zh-CN", "ask": ask });
        json!({ "key": key, "path": path, "to": out.0, "limit": limit, "by": by })
    };
    one.call("files.get", get("run.sh", "/in.txt", 9, "k0"));
    assert_eq!(std::fs::read_to_string(&out.0).unwrap(), "里面的");

    // 没压的里坏了一个字节：解的时候看不出来，照写着的校验认。只取开头的对不了
    let whole = One {
        stored: true,
        ..self::one("in.txt", "里面的")
    };
    let mut bad = zipped(&[whole], "");
    let at = (bad.windows(9)).position(|part| part == "里面的".as_bytes());
    bad[at.unwrap()] ^= 1;
    let source = Temp::new(&bad);
    let ask = json!({ "key": "bad", "files": "archive", "source": source.0 });
    one.call("files.open", ask);
    let id = one.send("files.get", get("bad", "/in.txt", 9, ""));
    let failed = one.next(|message| message["id"] == id);
    assert_eq!(failed["error"]["code"], RpcError::BROKEN, "{failed}");
    one.call("files.get", get("bad", "/in.txt", 3, ""));

    let id = one.send("files.get", get("big.tgz", "/small", 3, "k1"));
    let progress =
        |ask| move |one: &Value| one["method"] == "host.progress" && one["params"]["ask"] == ask;
    let told = one.next(progress("k1"));
    assert_eq!(told["params"]["total"], big + 1024, "{told}");
    assert!(told["params"]["done"].as_u64().unwrap() >= 32 << 20);
    let done = one.next(|message| message["id"] == id);
    assert!(done["error"].is_null(), "{done}");
    assert_eq!(std::fs::read_to_string(&out.0).unwrap(), "小");

    let id = one.send("files.get", get("big.tgz", "/small", 3, "k2"));
    one.next(progress("k2"));
    writeln!(
        one.to,
        "{}",
        json!({ "method": "cancel", "params": { "id": id } })
    )
    .unwrap();
    let stopped = one.next(|message| message["id"] == id);
    assert_eq!(stopped["error"]["code"], RpcError::CANCELLED);
}

#[test]
fn 整个解开_有链接的_太大的不要() {
    let dir = std::env::temp_dir().join(format!("kuai-unpack-{}", std::process::id()));
    let into = dir.join("into");
    let run = |bytes: &[u8], most: u64| {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&into).unwrap();
        std::fs::write(dir.join("a"), bytes).unwrap();
        unpack(&dir.join("a"), &into, most)
    };
    let packed = gzip(&tarred(&[
        file("SKILL.md", "text"),
        file("scripts/a.py", "print(1)"),
    ]));
    run(&packed, 100).unwrap();
    let read = |path: &str| std::fs::read_to_string(into.join(path)).unwrap();
    assert_eq!(
        (read("SKILL.md").as_str(), read("scripts/a.py").as_str()),
        ("text", "print(1)")
    );
    assert!(run(&packed, 11).is_err(), "解开一共 12 个字节");
    let linked = tarred(&[file("SKILL.md", "text"), item("out", b'2', "/etc", b"")]);
    assert!(run(&linked, 100).is_err());
    // 走到外面的名字不会写到外面
    let _ = run(&tarred(&[file("../b", "x")]), 100);
    assert!(!dir.join("b").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
