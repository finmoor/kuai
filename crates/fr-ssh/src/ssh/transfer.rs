//! 传文件。文件在哪一处由「哪台电脑的 kuaid 管着」定（[`Site`]）：两头归同一个 kuaid 的交给它直接传
//! （`sftp.copy`，数据不经过这里）；不归同一个的（本机的文件传到另一台主机保存的主机上）由这边在
//! 中间一块块传（`sftp.open`、`sftp.read`、`sftp.write`）。
//!
//! 传输放在后台跑，进度从 [`start`] 给的流里来。取消是丢掉 [`Stopper`]：后台那边自己收尾（关上打开的
//! 文件，传了一半的删掉）。
//!
//! 由哪台的 kuaid 传（[`Way`]）：SSH 主机在各台之间同步，哪台的 kuaid 都能连。一头是某台电脑自己的
//! 文件时就由它传（它直连那台主机是「直传」）；两头都是 SSH 主机时，由两边都能直连的那台中转（先看
//! 终端走的那台，见 [`pick_relay`]），没有就经本机。两台在同一内网（同一跳板机后）的，请中转的那台
//! 让来源直接传给目标（[`SftpCopy::direct`]），做不了它照常中转。

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use fr_channel::{Connection, CopyItem};
use fr_core::i18n::tr;
use fr_core::protocol::method as m;
use fr_core::protocol::{Place, SftpAsk, SftpCopy, SftpEntry, SftpProgress};
use fr_core::transfer::Unsent;
use futures::channel::{mpsc, oneshot};
use futures::future::Shared;
use futures::{FutureExt as _, StreamExt as _};
use gpui_kit::BackgroundExecutor;

/// 文件在哪一处：管着它的 kuaid 在哪台电脑（`via`，键同主机列表），是那台电脑保存的哪台主机上的
/// （`host`；None 是那台电脑自己的）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Site {
    pub(crate) via: String,
    pub(crate) host: Option<String>,
}

/// 从一台电脑连一台 SSH 主机走哪条：固定的，没固定的看上次连通的。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Direct,
    /// 经这台（机器标识）
    Via(String),
    /// 没固定、也没连通过
    Unknown,
}

/// 一次传输由哪台的 kuaid 做、队列里怎么写。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Way {
    /// 做这次传输的电脑（键同主机列表），两头都交给它（`sftp.copy`）；None 是两头各归各的 kuaid，
    /// 这边在中间一块块传
    pub(crate) runner: Option<String>,
    /// 「直传」「经 X」
    pub(crate) label: gpui_kit::SharedString,
    /// 不经第三台
    pub(crate) direct: bool,
    /// 两台 SSH 主机在同一内网：请 `runner` 让来源直接传给目标
    pub(crate) pair: bool,
}

/// 能中转的一台：电脑（键同主机列表）、它连两头各走哪条。它的列表里得两头都有。
pub(crate) struct Relay {
    pub(crate) key: String,
    pub(crate) from: Reach,
    pub(crate) to: Reach,
}

/// 两台 SSH 主机之间由哪台中转：两头都不经别的电脑的，直连的越多越好，一样多的取排在前面的（终端
/// 走的那台排第一）。都不行是 None（经本机）。
pub(crate) fn pick_relay(relays: &[Relay]) -> Option<&str> {
    let score = |relay: &Relay| match (&relay.from, &relay.to) {
        (Reach::Via(_), _) | (_, Reach::Via(_)) => None,
        (from, to) => Some((*from == Reach::Direct) as u8 + (*to == Reach::Direct) as u8),
    };
    let mut best: Option<(u8, &str)> = None;
    for relay in relays {
        if let Some(score) = score(relay)
            && best.is_none_or(|(top, _)| score > top)
        {
            best = Some((score, relay.key.as_str()));
        }
    }
    best.map(|(_, key)| key)
}

/// 传输的一头。
pub(crate) struct Spot {
    pub(crate) conn: Arc<Connection>,
    pub(crate) host: Option<String>,
    /// 完整的路径
    pub(crate) path: String,
}

impl Spot {
    fn ask(&self, path: &str) -> SftpAsk {
        SftpAsk {
            place: Place {
                host: self.host.clone(),
                path: path.to_string(),
            },
            ..Default::default()
        }
    }
}

pub(crate) enum Step {
    Progress(SftpProgress),
    Done { files: u32, bytes: u64 },
    Failed(String),
}

/// 丢掉就是取消。
pub(crate) struct Stopper {
    _stop: oneshot::Sender<()>,
}

type Stop = Shared<oneshot::Receiver<()>>;

/// 路径后面接一段。
pub(crate) fn join(dir: &str, name: &str) -> String {
    match (dir.is_empty(), dir.ends_with('/')) {
        (true, _) => name.to_string(),
        (false, true) => format!("{dir}{name}"),
        (false, false) => format!("{dir}/{name}"),
    }
}

/// 等 `work`；取消了就不等了。
async fn or_stop<T>(stop: &Stop, work: impl Future<Output = Result<T>>) -> Result<T> {
    let work = work.fuse();
    futures::pin_mut!(work);
    let mut stop = stop.clone();
    futures::select_biased! {
        _ = stop => bail!(tr("已取消")),
        out = work => out,
    }
}

/// 取消了就报错。
async fn check(stop: &Stop) -> Result<()> {
    or_stop(stop, async { Ok(()) }).await
}

/// 把 `from` 传到 `to`（完整的目标路径）：文件，或者目录连同里面的全部内容。`one`：两头归同一个
/// kuaid；`pair`：请它让来源直接传给目标（[`Way::pair`]）。目标已有时，`overwrite` 是文件换掉、目录
/// 合并，不然报错。
pub(crate) fn start(
    from: Spot,
    to: Spot,
    (one, pair): (bool, bool),
    overwrite: bool,
    executor: &BackgroundExecutor,
) -> (mpsc::UnboundedReceiver<Step>, Stopper) {
    let (tx, rx) = mpsc::unbounded();
    let (stopper, stopped) = oneshot::channel::<()>();
    let stop = stopped.shared();
    executor
        .spawn(async move {
            let mut report = |step: SftpProgress| {
                let _ = tx.unbounded_send(Step::Progress(step));
            };
            let outcome = match one {
                true => copy(from, to, (overwrite, pair), &stop, &mut report).await,
                false => relay(&from, &to, overwrite, &stop, &mut report).await,
            };
            let last = match outcome {
                Ok((files, bytes)) => Step::Done { files, bytes },
                Err(err) => Step::Failed(format!("{err:#}")),
            };
            let _ = tx.unbounded_send(last);
        })
        .detach();
    (rx, Stopper { _stop: stopper })
}

/// 两头归同一个 kuaid：交给它。
async fn copy(
    from: Spot,
    to: Spot,
    (overwrite, direct): (bool, bool),
    stop: &Stop,
    report: &mut (dyn FnMut(SftpProgress) + Send),
) -> Result<(u32, u64)> {
    let ask = SftpCopy {
        from: Place {
            host: from.host,
            path: from.path,
        },
        to: Place {
            host: to.host,
            path: to.path,
        },
        overwrite,
        secrets: BTreeMap::new(),
        direct,
    };
    // 取消时丢掉这个流，kuaid 那边跟着停下
    let mut stream = from.conn.sftp_copy(ask);
    loop {
        let item = or_stop(stop, async { Ok(stream.next().await) }).await?;
        match item.context(tr("连接已断开"))?? {
            CopyItem::Progress(step) => report(step),
            CopyItem::Done { files, bytes } => return Ok((files, bytes)),
        }
    }
}

/// 两头不归同一个 kuaid：这边在中间传。做法同 kuaid 的 `sftp.copy`。
async fn relay(
    from: &Spot,
    to: &Spot,
    overwrite: bool,
    stop: &Stop,
    report: &mut (dyn FnMut(SftpProgress) + Send),
) -> Result<(u32, u64)> {
    let root = or_stop(stop, from.conn.sftp_stat(from.ask(&from.path)))
        .await?
        .context(tr("文件或目录不存在"))?;
    let target = or_stop(stop, to.conn.sftp_stat(to.ask(&to.path))).await?;
    match (&target, root.dir) {
        (Some(_), _) if !overwrite => bail!(tr("目标已存在")),
        (Some(target), true) if !target.dir => bail!(tr("目标已存在同名文件")),
        (Some(target), false) if target.dir => bail!(tr("目标已存在同名目录")),
        _ => {}
    }
    if !root.dir {
        let mut bytes = 0;
        let total = root.size;
        report(SftpProgress {
            total,
            ..Default::default()
        });
        let mut moved = |len: u64| {
            bytes += len;
            report(SftpProgress {
                done: bytes,
                total: total.max(bytes),
                ..Default::default()
            });
        };
        relay_file((from, &from.path), (to, &to.path), stop, &mut moved).await?;
        return Ok((1, bytes));
    }
    // 要传的：目录排在它里面的东西前面。指向目录的符号链接不跟（可能绕回来）
    let mut unsent = Unsent::new(&to.path);
    let mut items: Vec<(String, SftpEntry)> = Vec::new();
    let mut dirs = vec![String::new()];
    while let Some(rel) = dirs.pop() {
        let dir = join(&from.path, &rel);
        let entries = match or_stop(stop, from.conn.sftp_list(from.ask(&dir))).await {
            Ok(listing) => listing.entries,
            Err(err) if rel.is_empty() || lost(from, to, stop).await => return Err(err),
            Err(err) => {
                unsent.add(&rel, &format!("{err:#}"));
                continue;
            }
        };
        for entry in entries {
            // 名字要拼到目标目录下面，主机回的不可信（旧版 kuaid 不查）：带分隔符、`..`、控制字符的
            // 拼出来会走出目标目录
            let child = join(&rel, &entry.name);
            if !unsent.name_ok(&child, &entry.name) {
                continue;
            }
            match (entry.dir, entry.link) {
                (true, true) => {}
                (true, false) => {
                    dirs.push(child.clone());
                    items.push((child, entry));
                }
                (false, _) => items.push((child, entry)),
            }
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    if target.is_none() {
        or_stop(stop, to.conn.sftp_do(m::SFTP_MKDIR, to.ask(&to.path))).await?;
    }
    let total: u64 = (items.iter().filter(|(_, entry)| !entry.dir))
        .map(|(_, entry)| entry.size)
        .sum();
    let (mut files, mut bytes) = (0u32, 0u64);
    report(SftpProgress {
        total,
        ..Default::default()
    });
    for (rel, entry) in &items {
        check(stop).await?;
        let (source, dest) = (join(&from.path, rel), join(&to.path, rel));
        if entry.dir {
            if unsent.within_closed(rel) {
                continue;
            }
            if let Err(err) = or_stop(stop, ensure_dir(to, &dest)).await {
                if lost(from, to, stop).await {
                    return Err(err);
                }
                unsent.close(rel, &format!("{err:#}"));
            }
            continue;
        }
        if !unsent.begin(rel) {
            continue;
        }
        let mut moved = |len: u64| {
            bytes += len;
            report(SftpProgress {
                file: rel.clone(),
                done: bytes,
                total: total.max(bytes),
                files,
                ..Default::default()
            });
        };
        if let Err(err) = relay_file((from, &source), (to, &dest), stop, &mut moved).await {
            if lost(from, to, stop).await {
                return Err(err);
            }
            unsent.add(rel, &format!("{err:#}"));
            continue;
        }
        files += 1;
        report(SftpProgress {
            file: rel.clone(),
            done: bytes,
            total: total.max(bytes),
            files,
            ..Default::default()
        });
    }
    unsent.outcome(files, bytes)
}

/// 目录 `path` 有了就用它，没有就建。
async fn ensure_dir(to: &Spot, path: &str) -> Result<()> {
    match to.conn.sftp_stat(to.ask(path)).await? {
        Some(there) if there.dir => Ok(()),
        Some(_) => bail!(tr("目标已存在同名文件")),
        None => to.conn.sftp_do(m::SFTP_MKDIR, to.ask(path)).await,
    }
}

/// 有一项没传成：是两头有一头连不上了（或者取消了），后面的也不用传。
async fn lost(from: &Spot, to: &Spot, stop: &Stop) -> bool {
    for spot in [from, to] {
        if (or_stop(stop, spot.conn.sftp_stat(spot.ask(&spot.path))).await).is_err() {
            return true;
        }
    }
    false
}

/// 传一个文件：这边读一块、那边写一块。`moved` 每写完一块调用一次（这一块的字节数）。
async fn relay_file(
    (from, source): (&Spot, &str),
    (to, dest): (&Spot, &str),
    stop: &Stop,
    moved: &mut (dyn FnMut(u64) + Send),
) -> Result<()> {
    // 打开不能半路丢下不等：那边开成了、这边不知道句柄，就关不掉了
    let (reader, entry) = from.conn.sftp_open(from.ask(source)).await?;
    let opened = to.conn.sftp_open(SftpAsk {
        write: true,
        ..to.ask(dest)
    });
    let writer = match opened.await {
        Ok((writer, _)) => writer,
        Err(err) => {
            let _ = from.conn.sftp_close(reader, None).await;
            return Err(err);
        }
    };
    let pumped = async {
        check(stop).await?;
        let mut reading = from.conn.sftp_read(reader);
        loop {
            let block = or_stop(stop, reading).await?;
            if block.is_empty() {
                return Ok(());
            }
            // 下一块先要着，和这一块的写同时进行
            reading = from.conn.sftp_read(reader);
            let len = block.len() as u64;
            or_stop(stop, to.conn.sftp_write(writer, block)).await?;
            moved(len);
        }
    }
    .await;
    let _ = from.conn.sftp_close(reader, None).await;
    match pumped {
        Ok(()) => {
            to.conn
                .sftp_close(writer, Some(entry.unwrap_or_default()))
                .await
        }
        Err(err) => {
            let _ = to.conn.sftp_close(writer, None).await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Reach, Relay, join, pick_relay};

    fn relay(key: &str, from: Reach, to: Reach) -> Relay {
        Relay {
            key: key.to_string(),
            from,
            to,
        }
    }

    #[test]
    fn 中转选两头都直连的_一样时取终端走的() {
        use Reach::*;
        let via = || Via("m".to_string());
        // 终端走的 atlas 两头都直连，排第一：选它
        let relays = [
            relay("atlas", Direct, Direct),
            relay("devops", Direct, Direct),
        ];
        assert_eq!(pick_relay(&relays), Some("atlas"));
        // 它连来源要经别的：跳过
        let relays = [
            relay("atlas", via(), Direct),
            relay("devops", Direct, Direct),
        ];
        assert_eq!(pick_relay(&relays), Some("devops"));
        // 没连过的算可能直连，比不上确定直连的
        let relays = [
            relay("atlas", Unknown, Direct),
            relay("devops", Direct, Direct),
        ];
        assert_eq!(pick_relay(&relays), Some("devops"));
        let relays = [
            relay("atlas", Unknown, Direct),
            relay("devops", Unknown, Unknown),
        ];
        assert_eq!(pick_relay(&relays), Some("atlas"));
        // 都要经别的：经本机
        let relays = [
            relay("atlas", via(), Direct),
            relay("devops", Direct, via()),
        ];
        assert_eq!(pick_relay(&relays), None);
        assert_eq!(pick_relay(&[]), None);
    }

    #[test]
    fn 路径后面接一段() {
        assert_eq!(join("", "a"), "a");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/srv", "a/b"), "/srv/a/b");
        assert_eq!(join("C:/", "Users"), "C:/Users");
    }
}
