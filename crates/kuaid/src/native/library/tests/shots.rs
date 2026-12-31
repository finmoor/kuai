//! 配图：索引怎么读、图怎么取、写得不对的怎样。

use fr_core::library::{SHOT_BYTES, SHOT_SIDE, SHOTS_MAX};

use super::*;

/// 一张 PNG：开头是对的，后面垫到 `size` 字节。
fn png(width: u32, size: usize) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    out.extend(width.to_be_bytes());
    out.extend(800u32.to_be_bytes());
    // 有 CRLF 也照原样
    out.extend(b"\r\n\0\n");
    out.resize(size.max(out.len()), width as u8);
    out
}

fn entry(file: &str, more: &str) -> String {
    format!("[[shot]]\nfile = \"{file}\"\n{more}\n")
}

impl Hub {
    fn picture(&self, name: &str, file: &str, bytes: &[u8]) {
        let path = self.0.join(SHOTS).join(name).join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn index(&self, name: &str, text: &str) {
        self.write(&format!("{SHOTS}/{name}/{INDEX}"), text);
    }

    /// 插件 `name`，和它的一张封面。
    fn pictured(&self, name: &str, bytes: &[u8]) {
        self.plugin(name, "1.0.0", HELLO, "\n");
        self.picture(name, "a.png", bytes);
        self.index(name, &entry("a.png", "text = \"封面\""));
    }

    /// 不经工作区，直接把一项记进去。
    fn put(&self, mode: &str, id: &str, path: &str) {
        let info = format!("{mode},{id},{path}");
        self.git(&["update-index", "--add", "--cacheinfo", &info]);
    }
}

fn shots(all: &Listing, name: &str) -> Vec<Shot> {
    let named = all.plugins.iter().find(|one| one.item.name == name);
    named.unwrap().item.shots.clone()
}

/// 取 `source` 里编号是 `id` 的那张。
fn take(library: &Library, source: &str, id: &str) -> Result<(ShotInfo, Vec<u8>), String> {
    library.shot(&ShotAsk {
        source: source.to_string(),
        id: id.to_string(),
    })
}

/// 存着几张。
fn kept(home: &Path, url: &str) -> usize {
    let dir = home.join("plugin-library").join(place(url)).join(SHOTS);
    std::fs::read_dir(dir).map_or(0, |dir| dir.count())
}

#[test]
fn 列出来带着_有人看才取_取过的离线重启都有() {
    for (at, (crlf, partial)) in [(false, true), (true, false)].into_iter().enumerate() {
        let dir = scratch(&format!("shots-{at}"));
        let home = dir.0.join("home");
        let hub = Hub::with(dir.0.join("hub"), crlf, partial);
        let url = hub.url();
        hub.release("1.0.0");
        let library = open(&home, &url);
        let before = listed(&library, "", false).plugins.remove(0).item;
        assert!(before.shots.is_empty());

        let (zh, en, more) = (png(1280, 5000), png(1000, 6000), png(640, 90));
        for (file, bytes) in [("a.png", &zh), ("a.en.png", &en), ("b.png", &more)] {
            hub.picture("hello", file, bytes);
        }
        let first = "file_en = \"a.en.png\"\ntext = \"列表\"\ntext_en = \"List\"\n\
                     size = [1280, 800]\nsize_en = [1000, 800]\n";
        hub.index("hello", &(entry("a.png", first) + &entry("b.png", "")));
        hub.commit();
        let all = listed(&library, "", true);
        // 装着的不会因此提示有新版
        assert_eq!(all.plugins[0].item.tree, before.tree);
        let shots = shots(&all, "hello");
        assert_eq!(shots.len(), 2);
        let (image, english) = (&shots[0].image, shots[0].en.as_ref().unwrap());
        assert_eq!(
            (image.width, image.height, english.width),
            (1280, 800, 1000)
        );
        assert_eq!(
            (shots[0].text.as_str(), shots[0].text_en.as_str()),
            ("列表", "List")
        );
        assert_eq!(kept(&home, &url), 0, "没人看的不取");

        let (info, bytes) = take(&library, &url, &image.id).unwrap();
        assert_eq!(
            (info.mime.as_str(), info.width, info.height),
            ("image/png", 1280, 800)
        );
        assert!(bytes == zh);
        assert!(take(&library, &url, &english.id).unwrap().1 == en);
        assert_eq!(kept(&home, &url), 2);

        // 仓库访问不了：取过的照样有，没取过的说原因；内容换过、重启过也一样
        hub.write("别处.txt", "x");
        hub.commit();
        listed(&library, "", true);
        std::fs::rename(&hub.0, dir.0.join("away")).unwrap();
        assert!(take(&library, &url, &image.id).unwrap().1 == zh);
        if partial {
            assert!(take(&library, &url, &shots[1].image.id).is_err());
        }
        drop(library);
        let library = open(&home, &url);
        assert!(take(&library, &url, &image.id).unwrap().1 == zh);
        std::fs::rename(dir.0.join("away"), &hub.0).unwrap();

        // 不列了的删掉，不再给
        hub.index("hello", &entry("b.png", ""));
        hub.commit();
        listed(&library, "", true);
        assert_eq!(kept(&home, &url), 0);
        assert!(take(&library, &url, &image.id).is_err());
        assert!(take(&library, &url, &shots[1].image.id).unwrap().1 == more);
    }
}

#[test]
fn 没有同名插件的配图_官方源里的另列() {
    let dir = scratch("shots-spare");
    let hub = Hub::new(dir.0.join("hub"));
    hub.pictured("hello", &png(4, 90));
    hub.picture("office", "a.png", &png(5, 90));
    hub.index("office", &entry("a.png", "text = \"表格\""));
    // 没有索引的不算
    hub.picture("bare", "a.png", &png(6, 90));
    hub.commit();
    let library = open(&dir.0.join("home"), &hub.url());
    let all = listed(&library, "", false);
    assert_eq!(all.plugins.len(), 1);
    let [spare] = &all.spare[..] else {
        panic!("{:?}", all.spare)
    };
    assert_eq!(
        (spare.name.as_str(), spare.source.as_str()),
        ("office", &*hub.url())
    );
    assert_eq!(spare.shots[0].text, "表格");
    let id = &spare.shots[0].image.id;
    assert!(take(&library, &hub.url(), id).unwrap().1 == png(5, 90));
}

#[test]
fn 没读过的源没有图_只给列着的() {
    let dir = scratch("shots-only");
    let hub = Hub::new(dir.0.join("hub"));
    hub.pictured("hello", &png(4, 90));
    hub.commit();
    let library = open(&dir.0.join("home"), &hub.url());
    let ask = ListAsk {
        kept: true,
        ..ListAsk::default()
    };
    assert!(library.list(&ask).0.plugins.is_empty());
    let main = hub.git(&["rev-parse", "HEAD:plugins/hello/main.js"]);
    let cover = hub.git(&["rev-parse", "HEAD:shots/hello/a.png"]);
    assert!(take(&library, &hub.url(), &cover).is_err());
    listed(&library, "", false);
    assert!(take(&library, &hub.url(), &cover).is_ok());
    // 仓库里别的文件、存图的目录外面的、没加过的源
    for id in [main.as_str(), "", "..", "../note.json", &cover[..10]] {
        assert!(take(&library, &hub.url(), id).is_err(), "{id}");
    }
    let err = take(&library, "https://github.com/a/b", &cover).unwrap_err();
    assert_eq!(err, "未添加来源「a/b」");
}

#[test]
fn 写得不对的图不列_插件照列() {
    let dir = scratch("shots-bad");
    let hub = Hub::new(dir.0.join("hub"));
    let good = png(4, 90);
    for name in ["fine", "torn", "typed", "empty", "many", "paths", "links"] {
        hub.pictured(name, &good);
    }
    hub.index("torn", "[[shot]\nfile = ");
    hub.index("typed", "[[shot]]\nfile = 3\n");
    hub.index("empty", "");
    hub.index("many", &entry("a.png", "").repeat(SHOTS_MAX + 3));
    hub.write(&format!("{SHOTS}/paths/sub/b.png"), "x");
    hub.picture("paths", "c.svg", b"<svg/>");
    let paths = [
        "../fine/a.png",
        "../../plugins/fine/main.js",
        "sub/b.png",
        "./a.png",
        "/a.png",
        "c.svg",
        "gone.png",
        "a.png",
    ];
    let paths: String = paths.iter().map(|path| entry(path, "")).collect();
    hub.index("paths", &paths);
    hub.index(
        "links",
        &(entry("link.png", "") + &entry("a.png", "file_en = \"link.png\"")),
    );
    // 没有这个插件的
    hub.picture("nobody", "a.png", &good);
    hub.index("nobody", &entry("a.png", ""));
    hub.commit();
    // 工作区里不一定写得出来的：图是链接，整个目录是链接，索引是链接
    let to = |text: &str| hub.feed(&["hash-object", "-w", "--stdin"], Some(text));
    hub.put("120000", &to("a.png"), "shots/links/link.png");
    for name in ["whole", "index"] {
        hub.plugin(name, "1.0.0", HELLO, "\n");
    }
    hub.git(&["add", PLUGINS]);
    hub.put("120000", &to("fine"), "shots/whole");
    hub.put(
        "120000",
        &to("../fine/shots.toml"),
        "shots/index/shots.toml",
    );
    hub.git(&["commit", "--quiet", "-m", "x"]);

    let library = open(&dir.0.join("home"), &hub.url());
    let all = listed(&library, "", false);
    assert_eq!((all.plugins.len(), all.sources[0].error.as_str()), (9, ""));
    let counts: Vec<(&str, usize)> = (all.plugins.iter())
        .map(|one| (one.item.name.as_str(), one.item.shots.len()))
        .collect();
    assert_eq!(
        counts,
        [
            ("empty", 0),
            ("fine", 1),
            ("index", 0),
            ("links", 1),
            ("many", SHOTS_MAX),
            ("paths", 1),
            ("torn", 0),
            ("typed", 0),
            ("whole", 0),
        ]
    );
    assert!(shots(&all, "links")[0].en.is_none());
    // 那个目录不是目录：当没有
    let odd = Hub::new(dir.0.join("odd"));
    odd.plugin("hello", "1.0.0", HELLO, "\n");
    odd.write(SHOTS, "x");
    odd.commit();
    let library = open(&dir.0.join("home-odd"), &odd.url());
    assert_eq!(names(&listed(&library, "", false)), ["hello"]);
}

#[test]
fn 内容不对的_太大的不给_不连累一起取的() {
    let dir = scratch("shots-odd");
    let hub = Hub::new(dir.0.join("hub"));
    let limit = SHOT_BYTES as usize;
    hub.pictured("fine", &png(4, 90));
    hub.pictured("edge", &png(5, limit));
    hub.pictured("over", &png(6, limit + 1));
    // 几张加起来都装不下它
    hub.pictured("huge", &png(7, 8 * limit));
    hub.pictured("wide", &png(SHOT_SIDE + 1, 90));
    hub.pictured("fake", b"<svg onload=\"x\"/>");
    hub.pictured("jpeg", &png(8, 90));
    hub.picture("jpeg", "a.jpg", &png(9, 90));
    hub.index("jpeg", &entry("a.jpg", ""));
    hub.commit();
    let library = open(&dir.0.join("home"), &hub.url());
    let all = listed(&library, "", false);
    let source = library.at(&hub.url()).unwrap();
    // 都等着，凑成一批
    let holding = source.album.hold();
    let got: BTreeMap<String, Result<ShotInfo, String>> = std::thread::scope(|scope| {
        let asked: Vec<_> = (all.plugins.iter())
            .map(|one| {
                let (name, id) = (one.item.name.clone(), one.item.shots[0].image.id.clone());
                let (library, url) = (&library, hub.url());
                scope.spawn(move || (name, take(library, &url, &id).map(|(info, _)| info)))
            })
            .collect();
        while source.album.waiting() < all.plugins.len() {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(holding);
        asked.into_iter().map(|one| one.join().unwrap()).collect()
    });
    for (name, why) in [
        ("fine", None),
        ("edge", None),
        ("over", Some("图片超过 2 MB")),
        ("huge", Some("图片超过 2 MB")),
        ("wide", Some("图片的宽或高超过 4096 像素")),
        ("fake", Some("不支持的图片格式")),
        ("jpeg", Some("图片内容与扩展名不符")),
    ] {
        match (&got[name], why) {
            (Ok(_), None) => {}
            (Err(err), Some(why)) => assert!(err.starts_with(why), "{name}：{err}"),
            (got, _) => panic!("{name}：{got:?}"),
        }
    }
    assert_eq!(kept(&dir.0.join("home"), &hub.url()), 2, "用不了的不留");
}

#[test]
fn 一起要的一次取齐() {
    let dir = scratch("shots-batch");
    let hub = Hub::new(dir.0.join("hub"));
    for at in 0..20 {
        hub.pictured(&format!("p{at}"), &png(at + 1, 90));
    }
    hub.commit();
    let library = open(&dir.0.join("home"), &hub.url());
    let all = listed(&library, "", false);
    let source = library.at(&hub.url()).unwrap();
    let packs = || {
        let shelf = source.kept().0.unwrap();
        let packs = std::fs::read_dir(shelf.dir.join("git/objects/pack")).unwrap();
        let ends = |name: &std::ffi::OsStr| name.to_string_lossy().ends_with(".pack");
        packs.flatten().filter(|one| ends(&one.file_name())).count()
    };
    let before = packs();
    let holding = source.album.hold();
    std::thread::scope(|scope| {
        let asked: Vec<_> = (all.plugins.iter())
            .map(|one| {
                let id = one.item.shots[0].image.id.clone();
                let (library, url) = (&library, hub.url());
                scope.spawn(move || take(library, &url, &id).unwrap())
            })
            .collect();
        while source.album.waiting() < 20 {
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(holding);
        asked.into_iter().for_each(|one| drop(one.join().unwrap()));
    });
    assert_eq!(packs() - before, 1);
}

#[test]
fn 几个源里同名的_各是各的图() {
    let dir = scratch("shots-same");
    let hub = |name: &str, side: u32| {
        let hub = Hub::new(dir.0.join(name));
        hub.pictured("hello", &png(side, 90));
        hub.commit();
        hub
    };
    let (official, other) = (hub("official", 4), hub("other", 5));
    let library = open(&dir.0.join("home"), &official.url());
    add_as(&library, &other.url(), "").unwrap();
    let all = listed(&library, "", false);
    let sides: Vec<u32> = (all.plugins.iter())
        .map(|one| {
            let id = &one.item.shots[0].image.id;
            // 拿到别的源去问是没有的
            let elsewhere = match one.official {
                true => other.url(),
                false => official.url(),
            };
            assert!(take(&library, &elsewhere, id).is_err());
            take(&library, &one.source, id).unwrap().0.width
        })
        .collect();
    assert_eq!(sides, [4, 5]);
    // 移除了的源，存着的一起删
    let home = dir.0.join("home");
    library.remove(&other.url()).unwrap();
    assert!(
        !home
            .join("plugin-library")
            .join(place(&other.url()))
            .exists()
    );
    assert_eq!(kept(&home, &official.url()), 1);
}
