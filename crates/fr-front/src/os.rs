//! 系统名认成哪一家：主机前面的标志、下面一行写的短名。

/// 一台主机是什么系统。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct OsView {
    /// 标志：`windows`、`apple`、`ubuntu`…，认不出是哪一家的 Linux 是 `linux`；不知道的是空的
    pub mark: String,
    /// 短名：`Ubuntu 24.04`、`Windows 11`
    pub name: String,
}

/// 名字里有前一个词的（全小写）是后一个标志，先写的先认。
const MARKS: [(&str, &str); 24] = [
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
    ("wrt", "linux"),
];

/// `os` 是主机自己报的：`Debian GNU/Linux 13 (trixie)`、`Windows 11 Pro`，或者只有 `linux`、`windows`。
pub fn os_view(os: &str) -> OsView {
    let low = os.to_lowercase();
    let known = MARKS.iter().find(|(word, _)| low.contains(word));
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
    use super::os_view;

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
            ("OpenWrt 23.05.4", "linux", "OpenWrt 23.05"),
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
