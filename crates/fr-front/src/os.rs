//! 系统名认成哪一家：主机前面的标志、下面一行写的短名。标志是圆角的底、它自己的颜色，三端一样（安卓的图
//! 从 `assets/os` 生成，见 `HostMark.kt`）。

/// 一台主机是什么系统。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct OsView {
    /// 标志：`windows`、`apple`、`ubuntu`…，认不出是哪一家的 Linux 是 `linux`；不知道的是空的
    pub mark: String,
    /// 短名：`Ubuntu 24.04`、`Windows 11`
    pub name: String,
}

/// 一个系统标志。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Mark {
    pub id: &'static str,
    pub name: &'static str,
    /// 底色、图的颜色
    pub back: u32,
    pub tint: u32,
    /// 24×24 的单色 SVG
    pub svg: &'static str,
}

macro_rules! marks {
    ($($id:literal $name:literal $back:literal $tint:literal,)*) => {
        /// 全部标志，手动选时照这个先后。Windows 的自己画，别的取自 Simple Icons（CC0）。
        pub const MARKS: &[Mark] = &[$(Mark {
            id: $id,
            name: $name,
            back: $back,
            tint: $tint,
            svg: include_str!(concat!("../../../assets/os/", $id, ".svg")),
        },)*];
    };
}

marks! {
    "windows" "Windows" 0x0a74d1 0xffffff,
    "apple" "macOS" 0x6d6d72 0xffffff,
    "ubuntu" "Ubuntu" 0xe2521d 0xffffff,
    "debian" "Debian" 0xc21c4a 0xffffff,
    "centos" "CentOS" 0x6a3d9a 0xffffff,
    "rocky" "Rocky Linux" 0x0b8f63 0xffffff,
    "alma" "AlmaLinux" 0x2a5db0 0xffffff,
    "redhat" "Red Hat" 0xd61f1f 0xffffff,
    "fedora" "Fedora" 0x2f6cb0 0xffffff,
    "suse" "SUSE" 0x4b8f1f 0xffffff,
    "arch" "Arch Linux" 0x1486c4 0xffffff,
    "alpine" "Alpine" 0x14607f 0xffffff,
    "mint" "Linux Mint" 0x4b8f4a 0xffffff,
    "kali" "Kali" 0x4c6f87 0xffffff,
    "nixos" "NixOS" 0x4767b2 0xffffff,
    "raspberry" "Raspberry Pi OS" 0xb01846 0xffffff,
    "openwrt" "OpenWrt" 0x0089ad 0xffffff,
    "freebsd" "FreeBSD" 0xab2b28 0xffffff,
    "linux" "Linux" 0xf2c230 0x1c1b19,
}

pub fn mark(id: &str) -> Option<&'static Mark> {
    MARKS.iter().find(|mark| mark.id == id)
}

/// 名字里有前一个词的（全小写）是后一个标志，先写的先认。
const WORDS: [(&str, &str); 26] = [
    ("windows", "windows"),
    ("macos", "apple"),
    ("mac os", "apple"),
    ("darwin", "apple"),
    ("ubuntu", "ubuntu"),
    ("raspbian", "raspberry"),
    ("raspberry", "raspberry"),
    ("mint", "mint"),
    ("kali", "kali"),
    ("debian", "debian"),
    ("fedora", "fedora"),
    ("centos", "centos"),
    ("rocky", "rocky"),
    ("alma", "alma"),
    ("red hat", "redhat"),
    ("rhel", "redhat"),
    ("manjaro", "linux"),
    ("arch", "arch"),
    ("alpine", "alpine"),
    ("suse", "suse"),
    ("nixos", "nixos"),
    ("linux", "linux"),
    ("busybox", "linux"),
    ("wrt", "openwrt"),
    ("istoreos", "openwrt"),
    ("bsd", "freebsd"),
];

/// `os` 是主机自己报的：`Debian GNU/Linux 13 (trixie)`、`Windows 11 Pro`，或者只有 `linux`、`windows`。
pub fn os_view(os: &str) -> OsView {
    let low = os.to_lowercase();
    let known = WORDS.iter().find(|(word, _)| low.contains(word));
    let mark = match (known, os.trim().is_empty()) {
        (Some((_, mark)), _) => *mark,
        (None, true) => "",
        (None, false) => "linux",
    };
    let name = match os.trim() {
        "windows" => "Windows".to_string(),
        "macos" => "macOS".to_string(),
        "linux" => "Linux".to_string(),
        os => short(os),
    };
    OsView {
        mark: mark.to_string(),
        name,
    }
}

/// 去掉版次、代号：`Ubuntu 24.04.1 LTS` 写 `Ubuntu 24.04`。
fn short(os: &str) -> String {
    let plain = os.split('(').next().unwrap_or(os);
    let plain = plain.replace("GNU/Linux ", "").replace("Linux release", "");
    let mut words: Vec<String> = plain.split_whitespace().map(str::to_string).collect();
    // 到版本号为止，后面的是版次
    if let Some(at) =
        (words.iter()).position(|word| word.starts_with(|one: char| one.is_ascii_digit()))
    {
        words.truncate(at + 1);
        // 第三段是修订号
        if let Some(last) = words.last_mut() {
            *last = last.splitn(3, '.').take(2).collect::<Vec<_>>().join(".");
        }
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::{MARKS, WORDS, mark, os_view};

    #[test]
    fn 认得出的都有标志() {
        for (word, id) in WORDS {
            assert!(mark(id).is_some(), "{word} → {id}");
        }
        for one in MARKS {
            assert!(one.svg.contains("<path"), "{}", one.id);
        }
    }

    #[test]
    fn 认出是哪一家_名字写短() {
        let cases = [
            ("Windows 11 Pro", "windows", "Windows 11"),
            (
                "Windows Server 2022 Datacenter",
                "windows",
                "Windows Server 2022",
            ),
            ("Ubuntu 24.04.1 LTS", "ubuntu", "Ubuntu 24.04"),
            ("Debian GNU/Linux 13 (trixie)", "debian", "Debian 13"),
            (
                "Raspbian GNU/Linux 12 (bookworm)",
                "raspberry",
                "Raspbian 12",
            ),
            ("Linux Mint 22.1", "mint", "Linux Mint 22.1"),
            (
                "CentOS release 6.10 (Final)",
                "centos",
                "CentOS release 6.10",
            ),
            (
                "Red Hat Enterprise Linux 9.4 (Plow)",
                "redhat",
                "Red Hat Enterprise Linux 9.4",
            ),
            ("openSUSE Tumbleweed", "suse", "openSUSE Tumbleweed"),
            ("Arch Linux", "arch", "Arch Linux"),
            ("Alpine Linux v3.20", "alpine", "Alpine Linux v3.20"),
            ("macOS 27.1", "apple", "macOS 27.1"),
            ("OpenWrt 23.05.4", "openwrt", "OpenWrt 23.05"),
            ("ImmortalWrt 24.10.0", "openwrt", "ImmortalWrt 24.10"),
            ("FreeBSD", "freebsd", "FreeBSD"),
            ("openEuler 22.03 (LTS-SP4)", "linux", "openEuler 22.03"),
            ("Void", "linux", "Void"),
            // 只知道是哪一类的
            ("windows", "windows", "Windows"),
            ("linux", "linux", "Linux"),
            ("macos", "apple", "macOS"),
            ("", "", ""),
        ];
        for (os, mark, name) in cases {
            let got = os_view(os);
            assert_eq!((got.mark.as_str(), got.name.as_str()), (mark, name), "{os}");
        }
    }
}
