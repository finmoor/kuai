//! 往主机上装的 kuaid 从哪来。
//!
//! 发起的客户端随带了各平台的（握手时给了 [`Bundle`]，桌面端都带）就用它的；没给的（只有命令行）
//! 只装得了和这台电脑同系统同架构的主机，用自己这份程序（Windows 版连同旁边的 ConPTY）。

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use fr_core::i18n::tr;
use fr_core::protocol::{ApiError, Bundle, ErrorCode};
use fr_core::tf;

use super::boot::Os;

/// 随 Windows 版 kuaid 带的新版 ConPTY：kuaid 只认它自己目录里的这两个文件。
const CONPTY_FILES: [&str; 2] = ["conpty.dll", "OpenConsole.exe"];

/// 这次连接往主机上装的那一版。
pub struct Kit {
    /// 主机上 `~/.kuai/` 下的目录名（`<版本>-<哈希>`）：启动脚本找的、装的都是它
    pub build: String,
    source: Source,
}

enum Source {
    Bundle(Bundle),
    /// 自己这份程序在哪
    Own(PathBuf),
}

impl Kit {
    /// `bundle`：发起的客户端随带的；`own`：自己装在哪个目录里（不是装出来的是空的）、程序在哪。
    pub fn pick(bundle: Option<&Bundle>, own: (&str, &Path)) -> Result<Kit> {
        if let Some(bundle) = bundle {
            // 目录名、文件名要拼进主机上执行的脚本和 tar 包
            let names =
                (bundle.kits.iter()).flat_map(|kit| kit.files.iter().map(|file| &file.name));
            if !valid_build(&bundle.build) || !names.clone().all(|name| valid_name(name)) {
                bail!(ApiError::new(ErrorCode::BadRequest, "bundle"));
            }
            return Ok(Kit {
                build: bundle.build.clone(),
                source: Source::Bundle(bundle.clone()),
            });
        }
        let (build, exe) = own;
        if !valid_build(build) {
            bail!(tr("kuaid 不是安装的版本，无法连接主机"));
        }
        Ok(Kit {
            build: build.to_string(),
            source: Source::Own(exe.to_path_buf()),
        })
    }

    /// 有没有给这种系统、这种 CPU 架构的主机装的文件（只看有没有，不读）。
    pub fn supports(&self, os: Os, arch: &str) -> bool {
        match &self.source {
            Source::Bundle(bundle) => (bundle.kits.iter())
                .any(|kit| kit.os == system(os) && kit.arch.eq_ignore_ascii_case(arch)),
            Source::Own(_) => own_platform(os, arch),
        }
    }

    /// 给这种系统、这种 CPU 架构（主机自己报的）的主机装的文件：名字、内容，程序在最前。
    pub fn files(&self, os: Os, arch: &str) -> Result<Vec<(String, Vec<u8>)>> {
        let read = |name: &str, path: &Path| -> Result<(String, Vec<u8>)> {
            let bytes = std::fs::read(path)
                .with_context(|| tf!("无法读取 {path}", path = path.display()))?;
            Ok((name.to_string(), bytes))
        };
        match &self.source {
            Source::Bundle(bundle) => {
                let mut kits = bundle.kits.iter().filter(|kit| kit.os == system(os));
                let Some(kit) = kits.clone().find(|kit| kit.arch.eq_ignore_ascii_case(arch)) else {
                    let list: Vec<&str> = kits.by_ref().map(|kit| kit.arch.as_str()).collect();
                    bail!(
                        "{}",
                        tf!(
                            "此版本不支持 {system}（{arch}）的 CPU 架构。支持：{list}。",
                            system = os.label(),
                            arch,
                            list = list.join(tr("、"))
                        )
                    );
                };
                (kit.files.iter())
                    .map(|file| read(&file.name, Path::new(&file.path)))
                    .collect()
            }
            Source::Own(exe) => {
                if !own_platform(os, arch) {
                    bail!(
                        "{}",
                        tf!(
                            "本机没有 {system}（{arch}）的 kuaid。请先用 Kuai 连接一次该主机。",
                            system = os.label(),
                            arch
                        )
                    );
                }
                let name = match os {
                    Os::Linux => "kuaid",
                    Os::Windows => "kuaid.exe",
                };
                let mut files = vec![read(name, exe)?];
                // 两个文件要齐，不齐就不带（主机上的 kuaid 用系统自带的 ConPTY）
                let extras: Vec<PathBuf> = (exe.parent().into_iter())
                    .flat_map(|dir| CONPTY_FILES.iter().map(move |name| dir.join(name)))
                    .collect();
                if os == Os::Windows && extras.iter().all(|path| path.is_file()) {
                    for (name, path) in CONPTY_FILES.iter().zip(&extras) {
                        files.push(read(name, path)?);
                    }
                }
                Ok(files)
            }
        }
    }
}

/// 目录名像不像 `<版本>-<哈希>`：数字开头（主机上清旧版本只认数字开头的目录），只有字母、数字和
/// `.`、`-`、`_`、`+`。
fn valid_build(build: &str) -> bool {
    build.starts_with(|c: char| c.is_ascii_digit())
        && build.len() <= 64
        && (build.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

/// 安装包里的文件名：不带目录，tar 的头里放得下。
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && (name.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// 安装包（[`fr_core::protocol::Kit::os`]）、`std::env::consts::OS` 里这种系统叫什么。
fn system(os: Os) -> &'static str {
    match os {
        Os::Linux => "linux",
        Os::Windows => "windows",
    }
}

/// 主机报的系统、CPU 架构和这台电脑的是不是一样。
fn own_platform(os: Os, arch: &str) -> bool {
    let arch = match arch.to_ascii_lowercase().as_str() {
        "amd64" | "x86_64" => "x86_64",
        "arm64" | "aarch64" => "aarch64",
        _ => return false,
    };
    std::env::consts::OS == system(os) && std::env::consts::ARCH == arch
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::protocol::{Kit as BundleKit, KitFile};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kuaid-kit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn 客户端带了就用它的_没带这种架构时说清支持哪些() {
        let dir = temp("bundle");
        let file = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, body).unwrap();
            path.to_string_lossy().into_owned()
        };
        let kit = |os: &str, arch: &str, files: &[(&str, String)]| BundleKit {
            os: os.into(),
            arch: arch.into(),
            files: (files.iter())
                .map(|(name, path)| KitFile {
                    name: name.to_string(),
                    path: path.clone(),
                })
                .collect(),
        };
        let bundle = Bundle {
            build: "2.2.0-0123456789ab".into(),
            kits: vec![
                kit("linux", "x86_64", &[("kuaid", file("linux-x64", "elf"))]),
                kit(
                    "windows",
                    "AMD64",
                    &[
                        ("kuaid.exe", file("win-x64", "pe")),
                        ("conpty.dll", file("conpty", "dll")),
                    ],
                ),
            ],
        };
        let own = ("9.9.9-own", Path::new("no-such-kuaid"));
        let picked = Kit::pick(Some(&bundle), own).unwrap();
        assert_eq!(picked.build, "2.2.0-0123456789ab");
        assert_eq!(
            picked.files(Os::Linux, "x86_64").unwrap(),
            [("kuaid".to_string(), b"elf".to_vec())]
        );
        // 架构不分大小写；程序在最前，带的文件跟在后面
        let windows = picked.files(Os::Windows, "amd64").unwrap();
        assert_eq!(windows[0], ("kuaid.exe".to_string(), b"pe".to_vec()));
        assert_eq!(windows[1].0, "conpty.dll");
        let missing = picked.files(Os::Linux, "aarch64").unwrap_err();
        assert!(format!("{missing:#}").contains("x86_64"), "{missing:#}");
        assert!(picked.supports(Os::Linux, "x86_64") && picked.supports(Os::Windows, "amd64"));
        assert!(!picked.supports(Os::Linux, "aarch64"));

        // 目录名、文件名要拼进主机上执行的脚本：不像样的不收
        for build in ["", "abc", "2.2.0; rm -rf ~", "2.2.0/../x"] {
            let bad = Bundle {
                build: build.into(),
                ..bundle.clone()
            };
            assert!(Kit::pick(Some(&bad), own).is_err(), "{build}");
        }
        let mut bad = bundle.clone();
        bad.kits[0].files[0].name = "../kuaid".into();
        assert!(Kit::pick(Some(&bad), own).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn 没带的只装得了同系统同架构的_用自己这份() {
        let dir = temp("own");
        let exe = dir.join("kuaid-own");
        std::fs::write(&exe, b"me").unwrap();
        // 不是装出来的（目录名不像版本）：不知道往主机上装到哪
        assert!(Kit::pick(None, ("", &exe)).is_err());
        let picked = Kit::pick(None, ("9.9.9-own", &exe)).unwrap();
        assert_eq!(picked.build, "9.9.9-own");
        let (os, arch, name) = match cfg!(windows) {
            true => (Os::Windows, "AMD64", "kuaid.exe"),
            false => (Os::Linux, "x86_64", "kuaid"),
        };
        let same = std::env::consts::ARCH == "x86_64" && cfg!(any(windows, target_os = "linux"));
        assert_eq!(picked.supports(os, arch), same);
        assert!(!picked.supports(os, "riscv64"));
        if same {
            let files = picked.files(os, arch).unwrap();
            assert_eq!(files, [(name.to_string(), b"me".to_vec())]);
            // Windows 版旁边有 ConPTY 的话一起带上
            for extra in CONPTY_FILES {
                std::fs::write(dir.join(extra), extra).unwrap();
            }
            let count = picked.files(os, arch).unwrap().len();
            assert_eq!(count, if cfg!(windows) { 3 } else { 1 });
        }
        // 别的平台：没有它的安装包
        let other = match cfg!(windows) {
            true => picked.files(Os::Linux, "x86_64"),
            false => picked.files(Os::Windows, "AMD64"),
        };
        assert!(other.is_err());
        assert!(picked.files(os, "riscv64").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
