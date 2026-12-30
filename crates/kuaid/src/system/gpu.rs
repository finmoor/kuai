//! 显卡：有 `nvidia-smi` 才有。它起来一次要不少时间，另起一个一直开着的，隔两秒报一轮。

use crate::sync::LockExt as _;
use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use fr_core::exec::{Killer, Tree};
use fr_core::ssh::no_window;
use fr_core::system::Gpu;

/// 问哪几样：编号、型号、占用、显存用了多少和一共多少（MiB）、温度
pub const QUERY: &str = "--query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits";

/// 开着的 `nvidia-smi`；丢掉就结束它，kuaid 没了也是。
pub struct Gpus {
    latest: Arc<Mutex<BTreeMap<u32, Gpu>>>,
    killer: Killer,
}

impl Gpus {
    /// 没有 `nvidia-smi` 的是 None。
    pub fn start() -> Option<Gpus> {
        let mut cmd = Command::new("nvidia-smi");
        cmd.args(QUERY.split(' '))
            .args(["-l", "2"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        Self::run(&mut cmd)
    }

    fn run(cmd: &mut Command) -> Option<Gpus> {
        let (tree, pipes) = Tree::spawn_tied(cmd).ok()?;
        let killer = tree.killer();
        let latest = Arc::new(Mutex::new(BTreeMap::new()));
        let sink = latest.clone();
        let stdout = pipes.stdout?;
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some((index, gpu)) = parse(&line) {
                    sink.locked().insert(index, gpu);
                }
            }
            // 它结束了（驱动出错、卡拔了）：不留着旧的数
            sink.locked().clear();
            let _ = tree.wait();
        });
        Some(Gpus { latest, killer })
    }

    pub fn latest(&self) -> Vec<Gpu> {
        self.latest.locked().values().cloned().collect()
    }
}

impl Drop for Gpus {
    fn drop(&mut self) {
        self.killer.kill();
    }
}

/// 一行一块卡。读不到的写着 `[N/A]`、`[Not Supported]`。
pub fn parse(line: &str) -> Option<(u32, Gpu)> {
    let mut parts = line.split(',').map(str::trim);
    let index = parts.next()?.parse().ok()?;
    let name = parts.next().filter(|name| !name.is_empty())?.to_string();
    let mut number = || parts.next().and_then(|part| part.parse::<u64>().ok());
    let (percent, used, total, temp) = (number(), number(), number(), number());
    let gpu = Gpu {
        name,
        percent: percent.map(|percent| percent as u32),
        used: used.unwrap_or(0) << 20,
        total: total.unwrap_or(0) << 20,
        temp: temp.map(|temp| temp as u32),
    };
    Some((index, gpu))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 读_nvidia_smi_的一行() {
        let (index, gpu) = parse("1, NVIDIA GeForce RTX 4070, 37, 2048, 12282, 51").unwrap();
        assert_eq!((index, gpu.name.as_str()), (1, "NVIDIA GeForce RTX 4070"));
        assert_eq!((gpu.percent, gpu.temp), (Some(37), Some(51)));
        assert_eq!((gpu.used, gpu.total), (2048 << 20, 12282 << 20));
        let (_, gpu) = parse("0, Tesla T4, [N/A], [N/A], 15360, [N/A]").unwrap();
        assert_eq!((gpu.percent, gpu.used, gpu.temp), (None, 0, None));
        assert!(parse("NVIDIA-SMI has failed because it couldn't communicate").is_none());
        assert!(parse("").is_none());
    }
}
