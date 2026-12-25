//! 连接这台电脑上的 WSL 发行版：`wsl.exe --exec` 就是管子，装 kuaid、开会话都由 Kuai 在里面做。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use fr_core::form::Values;
use fr_core::plugins::{OptionItem, Options};
use fr_plugin::program::{self, How, Why};
use fr_plugin::proto::{
    FieldAsk, HostUp, HostsAsk, HostsListed, ListedHost, ListedWay, ReachAsk, ReachCommand, ReachOs,
};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::{Agent, Builtin, Reply};
use serde_json::{Value, json};

/// 编进 kuaid 的。
pub const PLUGINS: &[Builtin] = &[Builtin {
    manifest: include_str!("../plugin.toml"),
    icons: &[("icon.svg", include_str!("../icons/icon.svg"))],
    agent: || Arc::new(Wsl),
    shelf: true,
}];

const WSL: &str = "wsl.exe";
/// 它说的话用 UTF-8
const UTF8: (&str, &str) = ("WSL_UTF8", "1");
/// 别的程序建的、不给人用的发行版，名字这样开头
const HIDDEN: [&str; 3] = ["docker-desktop", "rancher-desktop", "podman-machine"];

struct Wsl;

impl Agent for Wsl {
    fn reach_command(&self, ask: ReachAsk) -> Reply<ReachCommand> {
        let text = |id: &str| (ask.values.get(id).and_then(Value::as_str)).unwrap_or_default();
        let all = distros(false)?.ok_or_else(missing)?;
        // 第一个是默认的
        let wanted = match text("distro") {
            "" => all.first().map_or("", String::as_str),
            distro => distro,
        };
        if wanted.is_empty() {
            return Err(RpcError::new(RpcError::MISSING, "未安装 WSL 发行版")
                .en("No WSL distribution is installed"));
        }
        let same = |name: &&String| name.to_lowercase() == wanted.to_lowercase();
        let distro = all.iter().find(same).ok_or_else(|| {
            RpcError::new(RpcError::MISSING, format!("未找到发行版 {wanted}"))
                .en(format!("Distribution {wanted} was not found"))
        })?;
        // 运行 wsl.exe 就会把它开起来
        if !ask.wake && !distros(true)?.unwrap_or_default().contains(distro) {
            return Err(RpcError::other(format!("发行版 {distro} 未运行"))
                .en(format!("Distribution {distro} is not running")));
        }
        Ok(ReachCommand {
            prefix: prefix(distro, text("user")),
            env: [(UTF8.0.into(), UTF8.1.into())].into(),
            os: Some(ReachOs::Linux),
            keep: true,
            ..ReachCommand::default()
        })
    }

    fn hosts_list(&self, _: HostsAsk) -> Reply<HostsListed> {
        // 没装 WSL 的就是没有主机，不是出错：到时候就列一次，不能每次都报
        let hosts = match distros(false)? {
            Some(all) if !all.is_empty() => hosts(all, &distros(true)?.unwrap_or_default()),
            _ => Vec::new(),
        };
        Ok(HostsListed { hosts })
    }

    /// 「发行版」那一格有哪些可选。
    fn field_options(&self, ask: FieldAsk) -> Reply<Options> {
        let all = distros(false)?.ok_or_else(missing)?;
        Ok(options(all, &ask.query))
    }
}

fn missing() -> RpcError {
    RpcError::other("未安装 WSL").en("WSL is not installed")
}

/// 有哪些；`running`：只要开着的。没有 wsl.exe 的是 None。
fn distros(running: bool) -> Reply<Option<Vec<String>>> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    // 系统自带的那个在没装 WSL 时也在，运行它会问要不要安装、等人按键
    if program::find(WSL, &path).is_some_and(|file| bundled(&file)) && !registered() {
        return Ok(Some(Vec::new()));
    }
    let mut args = vec!["--list", "--quiet"];
    args.extend(running.then_some("--running"));
    let how = How {
        env: &[UTF8],
        limit: Duration::from_secs(40),
        ..How::default()
    };
    let ran = match program::run(WSL, &args, how) {
        Err(failed) if failed.why == Why::Missing => return Ok(None),
        ran => ran?,
    };
    let said = decode(&ran.stdout);
    match said.trim() {
        said if ran.code == 0 => Ok(Some(names(said))),
        // 旧版一个都没有时退出码也不是 0；带错误码的才是出错
        said if coded(said) => Err(RpcError::other(said)),
        _ => Ok(Some(Vec::new())),
    }
}

/// 是不是系统目录里的那个。
fn bundled(file: &Path) -> bool {
    let system = std::env::var_os("SystemRoot").map(|root| Path::new(&root).join("System32"));
    (file.parent().zip(system.as_deref()))
        .is_some_and(|(dir, system)| dir.as_os_str().eq_ignore_ascii_case(system.as_os_str()))
}

/// 这个用户装过发行版没有：一个发行版是注册表里的一个子键。
fn registered() -> bool {
    fr_core::registry::children(r"Software\Microsoft\Windows\CurrentVersion\Lxss") > 0
}

/// wsl.exe 说的话：旧版不认 `WSL_UTF8`，写的是 UTF-16。
fn decode(bytes: &[u8]) -> String {
    let text = match bytes.contains(&0) {
        true => {
            let units = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]));
            String::from_utf16_lossy(&units.collect::<Vec<_>>())
        }
        false => String::from_utf8_lossy(bytes).into_owned(),
    };
    text.trim_start_matches('\u{feff}').to_string()
}

/// 带着错误码：`Wsl/Service/…`、`0x80070422`。
fn coded(said: &str) -> bool {
    let said = said.to_ascii_lowercase();
    let hex = |code: &str| (code.bytes().take_while(u8::is_ascii_hexdigit)).count() >= 8;
    said.contains("wsl/") || said.split("0x").skip(1).any(hex)
}

/// `wsl --list --quiet` 的输出：一行一个名字。
fn names(text: &str) -> Vec<String> {
    (text.lines().map(str::trim))
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

/// 怎么进到发行版里。`--exec` 不经登录 shell，后面的参数原样给。
fn prefix(distro: &str, user: &str) -> Vec<String> {
    let mut args = vec![WSL, "--distribution", distro];
    if !user.is_empty() {
        args.extend(["--user", user]);
    }
    args.push("--exec");
    args.into_iter().map(str::to_string).collect()
}

fn hidden(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    HIDDEN.iter().any(|start| name.starts_with(start))
}

/// 名字写成主机的编号：别的字符写成 `_` 加编码。
fn id(name: &str) -> String {
    let plain = |c: char| match c {
        'A'..='Z' | 'a'..='z' | '0'..='9' | '.' | '-' => c.to_string(),
        _ => format!("_{:x}", u32::from(c)),
    };
    name.chars().map(plain).collect()
}

/// `running` 是开着的那几个。
fn hosts(all: Vec<String>, running: &[String]) -> Vec<ListedHost> {
    let host = |name: String| ListedHost {
        id: id(&name),
        state: match running.contains(&name) {
            true => HostUp::On,
            false => HostUp::Off,
        },
        reach: Some(ListedWay {
            id: "wsl".into(),
            values: Values::from([("distro".into(), json!(name))]),
        }),
        name,
        ..ListedHost::default()
    };
    (all.into_iter().filter(|name| !hidden(name)))
        .map(host)
        .collect()
}

/// 名字里有 `query` 的，写成「发行版」那一格的选项。
fn options(all: Vec<String>, query: &str) -> Options {
    let query = query.to_lowercase();
    let options = (all.into_iter())
        .filter(|name| !hidden(name) && name.to_lowercase().contains(&query))
        .map(|value| OptionItem {
            value,
            ..OptionItem::default()
        });
    Options {
        options: options.collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn 怎么进去() {
        assert_eq!(
            prefix("Ubuntu", "").join(" "),
            "wsl.exe --distribution Ubuntu --exec"
        );
        let args = [
            "wsl.exe",
            "--distribution",
            "Ubuntu",
            "--user",
            "me",
            "--exec",
        ];
        assert_eq!(prefix("Ubuntu", "me"), args);
    }

    #[test]
    fn 新旧两种编码的名单() {
        let text = "Ubuntu\r\nDebian\r\n";
        let wide: Vec<u8> = (format!("\u{feff}{text}").encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        for bytes in [text.as_bytes(), &wide] {
            assert_eq!(names(&decode(bytes)), ["Ubuntu", "Debian"]);
        }
    }

    #[test]
    fn docker_desktop_这类建的不列_编号只有认得的字符() {
        let all = list(&["Ubuntu", "Debian", "docker-desktop"]);
        let found = options(all, "u").options;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].value, "Ubuntu");
        let all = list(&["Ubuntu-24.04", "Docker-Desktop-data", "我的 发行版"]);
        let listed = json!(hosts(all, &list(&["Ubuntu-24.04"])));
        let said = |at: usize| {
            let one = &listed[at];
            json!([one["id"], one["name"], one["state"], one["reach"]])
        };
        let way = |name: &str| json!({ "id": "wsl", "values": { "distro": name } });
        assert_eq!(listed.as_array().unwrap().len(), 2);
        assert_eq!(
            said(0),
            json!(["Ubuntu-24.04", "Ubuntu-24.04", "on", way("Ubuntu-24.04")])
        );
        assert_eq!(
            said(1),
            json!([
                "_6211_7684_20_53d1_884c_7248",
                "我的 发行版",
                "off",
                way("我的 发行版")
            ])
        );
    }

    #[test]
    fn 哪些算出错() {
        for said in ["错误代码: Wsl/Service/0x80070422", "Error: 0x8007019E"] {
            assert!(coded(said), "{said}");
        }
        for said in [
            "",
            "未安装，见 https://aka.ms/wslinstall",
            "0x80",
            "80070422",
        ] {
            assert!(!coded(said), "{said}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn 认得系统自带的() {
        let root = std::env::var("SystemRoot").unwrap();
        assert!(bundled(Path::new(&format!(r"{root}\system32\wsl.exe"))));
        assert!(!bundled(Path::new(r"C:\bin\wsl.exe")));
    }
}
