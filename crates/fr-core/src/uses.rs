//! 插件的作者在清单里声明会用到什么（`[uses]`）：启用前给人看，不拦。

use serde::{Deserialize, Serialize};

use crate::i18n::tr;
use crate::tf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Uses {
    /// 会连的地址：主机名，`*` 是任意
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub net: Vec<String>,
    /// 会运行的程序。带目录的是同名程序的另一处，有一处就算有
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run: Vec<String>,
    /// 插件目录、数据目录以外会读写的
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// 会读的环境变量
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

/// 要用户给的权限（`[grant]`）：和 [`Uses`] 不同，没写的真的用不了。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grant {
    /// 项目记忆（`host.memory.*`）
    pub memory: Access,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    None,
    Read,
    /// 读和写
    Write,
}

impl Grant {
    pub fn is_none(&self) -> bool {
        *self == Grant::default()
    }

    /// 没有比 `old` 多要。
    pub fn within(&self, old: &Grant) -> bool {
        self.memory <= old.memory
    }

    /// 启用前的确认里说的一句。
    pub fn said(&self) -> Option<&'static str> {
        match self.memory {
            Access::None => None,
            Access::Read => Some(tr("可读取已开启的项目记忆。")),
            Access::Write => Some(tr("可读取、添加和归档已开启的项目记忆。")),
        }
    }
}

/// 程序叫什么：去掉目录、Windows 上的扩展名。别的系统的路径也认。
pub fn program(text: &str) -> &str {
    let name = text.rsplit(['/', '\\']).next().unwrap_or(text);
    match name.rsplit_once('.') {
        Some((stem, end))
            if ["exe", "cmd", "bat", "com"]
                .iter()
                .any(|one| end.eq_ignore_ascii_case(one)) =>
        {
            stem
        }
        _ => name,
    }
}

impl Uses {
    /// 会运行的各个程序：名字、写了哪几处。
    pub fn programs(&self) -> Vec<(&str, Vec<&str>)> {
        let mut all: Vec<(&str, Vec<&str>)> = Vec::new();
        for text in &self.run {
            let name = program(text);
            match (all.iter_mut()).find(|(one, _)| one.eq_ignore_ascii_case(name)) {
                Some((_, places)) => places.push(text),
                None => all.push((name, vec![text])),
            }
        }
        all
    }

    /// 连 `host` 声明过没有：`*.example.com` 是它下面的各个。
    pub fn connects(&self, host: &str) -> bool {
        self.net.iter().any(|one| {
            // 端口不比：写了端口的只是写得细
            let one = one.split_once(':').map_or(one.as_str(), |(host, _)| host);
            match one.strip_prefix('*') {
                Some("") => true,
                Some(tail) => host.len() > tail.len() && host.ends_with(tail),
                None => one.eq_ignore_ascii_case(host),
            }
        })
    }

    /// 写错了的一样。
    pub fn check(&self) -> Result<(), String> {
        let blank = [&self.net, &self.run, &self.files, &self.env];
        if blank.into_iter().flatten().any(|one| one.trim().is_empty()) {
            return Err(tr("[uses] 中有空的项").to_string());
        }
        match (self.net.iter()).find(|one| one.contains(['/', ' '])) {
            Some(one) => Err(tf!("[uses] 的 net 只能写主机名或 *：{one}", one)),
            None => Ok(()),
        }
    }

    /// 「作者声明会用到：连接 api.github.com；运行 git、docker。……」
    fn shown(&self) -> String {
        let list = |all: Vec<&str>| all.join(tr("、"));
        let net = (self.net.iter())
            .map(|one| match one.as_str() {
                "*" => tr("任意地址"),
                one => one,
            })
            .collect();
        let names = self.programs().into_iter().map(|(name, _)| name).collect();
        let texts = |all: &'_ [String]| list(all.iter().map(String::as_str).collect());
        let parts: Vec<String> = [
            (!self.net.is_empty()).then(|| tf!("连接 {hosts}", hosts = list(net))),
            (!self.run.is_empty()).then(|| tf!("运行 {programs}", programs = list(names))),
            (!self.files.is_empty()).then(|| tf!("读写 {files}", files = texts(&self.files))),
            (!self.env.is_empty()).then(|| tf!("读取环境变量 {names}", names = texts(&self.env))),
        ]
        .into_iter()
        .flatten()
        .collect();
        match parts.is_empty() {
            true => tr("作者声明不连接网络、不运行其他程序、不读写其他文件。未声明的不会被阻止。")
                .to_string(),
            false => tf!(
                "作者声明会用到：{parts}。未声明的不会被阻止。",
                parts = parts.join(tr("；"))
            ),
        }
    }
}

/// 启用前的确认、介绍里说用到什么的那一两行。`missing` 是声明了、主机上没有的程序。
pub fn lines(uses: Option<&Uses>, missing: &[String]) -> Vec<String> {
    let said = match uses {
        Some(uses) => uses.shown(),
        None => tr("作者未声明会用到哪些网址、程序和文件。").to_string(),
    };
    std::iter::once(said).chain(absent(missing)).collect()
}

/// 「未找到 docker」；都有的是 None。
pub fn absent(missing: &[String]) -> Option<String> {
    (!missing.is_empty()).then(|| tf!("未找到 {programs}。", programs = missing.join(tr("、"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uses(net: &[&str], run: &[&str]) -> Uses {
        let list = |all: &[&str]| all.iter().map(|one| one.to_string()).collect();
        Uses {
            net: list(net),
            run: list(run),
            ..Uses::default()
        }
    }

    #[test]
    fn 写成给人看的() {
        let _zh = crate::i18n::scoped(Some(crate::i18n::Lang::Zh));
        let mut one = uses(&["api.github.com", "*"], &["git", "docker"]);
        one.files = vec!["~/.ssh/config".into()];
        one.env = vec!["GITHUB_TOKEN".into()];
        assert_eq!(
            lines(Some(&one), &["docker".into()]),
            [
                "作者声明会用到：连接 api.github.com、任意地址；运行 git、docker；读写 ~/.ssh/config；\
                 读取环境变量 GITHUB_TOKEN。未声明的不会被阻止。",
                "未找到 docker。"
            ]
        );
        assert!(lines(None, &[])[0].starts_with("作者未声明"));
        assert!(lines(Some(&Uses::default()), &[])[0].starts_with("作者声明不连接网络"));
    }

    #[test]
    fn 带目录的是同名程序的另一处() {
        let places = [
            "keepassxc-cli",
            r"C:\Program Files\KeePassXC\keepassxc-cli.exe",
            "/Applications/Tailscale.app/Contents/MacOS/Tailscale",
            "wsl.exe",
        ];
        let one = uses(&[], &places);
        let all = one.programs();
        assert_eq!(all[0], ("keepassxc-cli", places[..2].to_vec()));
        assert_eq!((all[1].0, all[2].0, all.len()), ("Tailscale", "wsl", 3));
    }

    #[test]
    fn 声明过的主机_网址不算主机名() {
        let one = uses(&["api.github.com", "*.example.com:8443"], &[]);
        assert!(one.connects("api.github.com") && one.connects("a.example.com"));
        assert!(!one.connects("example.com") && !one.connects("github.com"));
        assert!(uses(&["*"], &[]).connects("a.b"));
        assert!(one.check().is_ok());
        assert!(uses(&["https://a.b/c"], &[]).check().is_err());
        assert!(uses(&[], &[" "]).check().is_err());
    }
}
