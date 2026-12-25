//! 容器和主机共用主目录时各用各的一套。
//!
//! distrobox、toolbox、`docker run -v ~:/root` 的容器里看到的 `~/.kuai` 就是主机的：照常连的话，接上的是
//! 主机的常驻进程，终端都开在主机上。所以容器里的 kuaid 一启动先看这个主目录是不是别处在用（[`settle`]），
//! 是就改用 `~/.kuai/in/<容器>`，之后和另起主目录的一样（`FR_KUAID_HOME`，见 [`crate::dirs::isolated`]）。
//! 主机的从不挪。
//!
//! 怎么认：在跑的常驻进程和自己不在同一个根目录下；没有在跑的、看不出的，看用过它的留下的记号（[`FILE`]）。

use std::os::fd::AsRawFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::daemon::{Paths, Stream, dial};

/// `~/.kuai` 里记着是谁在用它：主机（[`HOST`]），或者哪个容器（[`container`]）。
const FILE: &str = "place";
/// 容器的名字里不会有 `@`
const HOST: &str = "@host";

/// 共用着别处主目录的容器，之后都用自己的那一套。在开别的线程以前调。
///
/// Kuai 开的终端里不看：开它的那个用的是哪一套，环境变量里写着，没写就是 `~/.kuai`。里面的程序可能套着
/// 沙箱（Codex 用 bubblewrap），根目录和常驻进程的本来就不同。
pub fn settle() {
    if crate::dirs::isolated() || std::env::var_os("KUAI_TERM").is_some() {
        return;
    }
    let Some(me) = container() else {
        return;
    };
    let running = Paths::new().ok().and_then(|paths| dial(&paths).ok());
    let found = Found {
        running: running.is_some(),
        apart: running.as_ref().and_then(elsewhere),
    };
    if let Some(home) = pick(&crate::dirs::kuai_root(), &me, found) {
        // SAFETY: 刚启动，还没有别的线程
        unsafe { std::env::set_var("FR_KUAID_HOME", home) };
    }
}

/// 常驻进程起来时记下这个 `~/.kuai` 是谁在用。
pub fn mark() {
    if crate::dirs::isolated() {
        return;
    }
    let me = container().unwrap_or_else(|| HOST.into());
    let at = crate::dirs::kuai_root().join(FILE);
    if !std::fs::read_to_string(&at).is_ok_and(|mark| mark.trim() == me) {
        let _ = std::fs::write(at, me);
    }
}

/// `~/.kuai` 里的常驻进程：在不在跑，是不是在别处（看不出的是 None）。
#[derive(Clone, Copy)]
struct Found {
    running: bool,
    apart: Option<bool>,
}

/// 容器 `me` 另用的主目录；用 `root`（`~/.kuai`）的是 None。
fn pick(root: &Path, me: &str, found: Found) -> Option<PathBuf> {
    let own = root.join("in").join(me);
    let marked = || match std::fs::read_to_string(root.join(FILE)) {
        // 两个都没有名字的分不出是另一个还是重建过，当成重建过，接着用
        Ok(mark) => mark.trim() != me && !(mark.starts_with('_') && me.starts_with('_')),
        Err(_) => found.running,
    };
    (own.is_dir() || found.apart.unwrap_or_else(marked)).then_some(own)
}

/// 在容器里的话，这个容器的编号，能当目录名；不在容器里是 None。有名字的用名字（重建同名的不变），没有的
/// 是 `_` 开头的一串，重建就变。
fn container() -> Option<String> {
    let podman = std::fs::read_to_string("/run/.containerenv").ok();
    if podman.is_none() && !Path::new("/.dockerenv").exists() {
        return None;
    }
    if let Some(name) = podman.as_deref().and_then(name_in) {
        return Some(name);
    }
    let read = |at: &str| std::fs::read_to_string(at).unwrap_or_default();
    let from =
        origin(&read("/proc/self/mountinfo")).unwrap_or_else(|| read("/proc/sys/kernel/hostname"));
    let digest = fr_core::repo::digest([from.trim().as_bytes()]);
    Some(format!("_{}", &digest[..12]))
}

/// `/run/.containerenv` 里的 `name="…"`。podman 只给带特权的容器写（toolbox、distrobox 的都是），别的是空文件。
fn name_in(text: &str) -> Option<String> {
    let name = (text.lines()).find_map(|line| line.strip_prefix("name="))?;
    let name = name.trim().trim_matches('"');
    let plain = |c: char| c.is_ascii_alphanumeric() || "_.-".contains(c);
    let first = name.starts_with(|c: char| c.is_ascii_alphanumeric());
    (first && name.len() <= 64 && name.chars().all(plain)).then(|| name.to_string())
}

/// 各个容器都不一样的一段：根目录从哪来（overlay 的上层目录、btrfs 和 zfs 的子卷），看不出的
/// （fuse-overlayfs）看引擎挂进来的文件，路径里有容器的编号。
fn origin(mountinfo: &str) -> Option<String> {
    let mounted = |at: &str| (mountinfo.lines()).find(|line| line.split(' ').nth(4) == Some(at));
    let source = |line: &str| line.split(' ').nth(3).map(str::to_string);
    let root = mounted("/")?;
    let options = root.rsplit(' ').next()?;
    let upper = (options.split(',')).find_map(|one| one.strip_prefix("upperdir="));
    (upper.map(str::to_string))
        .or_else(|| source(root).filter(|from| from != "/"))
        .or_else(|| {
            ["/run/.containerenv", "/etc/hostname"]
                .iter()
                .find_map(|at| source(mounted(at)?))
        })
}

/// 接电话的常驻进程和自己不在同一个根目录下；看不出的是 None。
fn elsewhere(stream: &Stream) -> Option<bool> {
    // SAFETY: 全零的 ucred 是合法的值
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: 描述符开着，`peer`、`len` 是有效的地址，大小对得上
    let got = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut len,
        )
    };
    if got != 0 {
        return None;
    }
    // 看不见它的进程号：在外面的进程空间里
    if peer.pid <= 0 {
        return Some(true);
    }
    let root = |pid: &str| {
        let root = std::fs::metadata(format!("/proc/{pid}/root/")).ok()?;
        Some((root.dev(), root.ino()))
    };
    Some(root("self")? != root(&peer.pid.to_string())?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 容器的编号_有名字的用名字_没有的看根目录从哪来() {
        let podman = "engine=\"podman-5.2.3\"\nname=\"fedora-toolbox-40\"\nid=\"3f2a\"\n";
        assert_eq!(name_in(podman).as_deref(), Some("fedora-toolbox-40"));
        for text in [
            "",
            "id=\"3f2a\"",
            "name=\"\"",
            "name=\"../x\"",
            "name=\"a/b\"",
            "name=\"_0123456789ab\"",
            "name=\"@host\"",
        ] {
            assert_eq!(name_in(text), None, "{text}");
        }
        let docker = "612 480 0:52 / / rw,relatime master:180 - overlay overlay rw,lowerdir=/l/A:/l/B,upperdir=/var/lib/docker/overlay2/ab12/diff,workdir=/w\n613 612 0:55 / /proc rw - proc proc rw\n";
        assert_eq!(
            origin(docker).as_deref(),
            Some("/var/lib/docker/overlay2/ab12/diff")
        );
        let btrfs =
            "612 480 0:52 /var/lib/docker/btrfs/subvolumes/cd34 / rw - btrfs /dev/sda2 rw\n";
        assert_eq!(
            origin(btrfs).as_deref(),
            Some("/var/lib/docker/btrfs/subvolumes/cd34")
        );
        let fuse = "612 480 0:52 / / rw - fuse.fuse-overlayfs fuse-overlayfs rw,user_id=0\n";
        assert_eq!(origin(fuse), None);
        let named = format!(
            "{fuse}700 612 0:40 /containers/overlay-containers/ef56/userdata/.containerenv /run/.containerenv rw - tmpfs tmpfs rw\n"
        );
        assert_eq!(
            origin(&named).as_deref(),
            Some("/containers/overlay-containers/ef56/userdata/.containerenv")
        );
    }

    #[test]
    fn 共用别处主目录的容器用自己的一套_独有的照旧() {
        let dir = crate::files::tests::TempDir::new();
        let root = dir.0.join(".kuai");
        std::fs::create_dir_all(&root).unwrap();
        let mark = |text: &str| std::fs::write(root.join(FILE), text).unwrap();
        let none = Found {
            running: false,
            apart: None,
        };
        let running = |apart| Found {
            running: true,
            apart,
        };
        let own = |me: &str| Some(root.join("in").join(me));
        // 没人留过记号：没有在跑的就用它，在跑的看是不是自己这边的，看不出的当成别处的
        assert_eq!(pick(&root, "box", none), None);
        assert_eq!(pick(&root, "box", running(Some(false))), None);
        assert_eq!(pick(&root, "box", running(Some(true))), own("box"));
        assert_eq!(pick(&root, "box", running(None)), own("box"));
        // 主机用过
        mark("@host\n");
        assert_eq!(pick(&root, "box", none), own("box"));
        assert_eq!(pick(&root, "_1", running(None)), own("_1"));
        // 自己用过；另一个有名字的用过；没名字的重建过
        mark("box");
        assert_eq!(pick(&root, "box", none), None);
        assert_eq!(pick(&root, "box", running(None)), None);
        assert_eq!(pick(&root, "other", none), own("other"));
        assert_eq!(pick(&root, "_1", none), own("_1"));
        mark("_0");
        assert_eq!(pick(&root, "_1", none), None);
        assert_eq!(pick(&root, "box", none), own("box"));
        // 有自己那一套的一直用它
        std::fs::create_dir_all(root.join("in/_1")).unwrap();
        assert_eq!(pick(&root, "_1", none), own("_1"));
        assert_eq!(pick(&root, "_1", running(Some(false))), own("_1"));
    }

    #[test]
    fn 同一处的常驻进程不算别处() {
        let (one, _other) = Stream::pair().unwrap();
        assert_eq!(elsewhere(&one), Some(false));
    }
}
