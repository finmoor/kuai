//! 往主机传要发给程序的文件（终端、对话、新建会话共用）：kuaid 放在 `~/.kuai/drop/` 下，给回主机上的路径。

use fr_channel::{UploadItem, UploadSource};
use fr_core::agent::NewImage;
use fr_core::i18n::tr;
use fr_core::tf;
use fr_front::chat::ImageInput;
use futures::{Stream, StreamExt as _};
use tokio::sync::watch;

/// 要发给程序的一个文件：名字和内容。
#[derive(Debug, Clone, uniffi::Record)]
pub struct SendFile {
    pub name: String,
    pub source: SendSource,
}

/// 要发的文件的内容从哪来。
#[derive(Debug, Clone, uniffi::Enum)]
pub enum SendSource {
    /// 已经在内存里的（拍的、从相册选的图片，界面转好了格式）
    Bytes { data: Vec<u8> },
    /// 系统给的文件句柄（文件选择器选的，只给句柄不给路径），边读边传。交过来就归核心：发完、
    /// 没发成都由核心关，界面不要再关
    Fd { fd: i32 },
}

impl SendSource {
    /// 变成上传用的来源。句柄在这里就接过来：后面不管传没传，放下时都会关上。
    fn open(self) -> anyhow::Result<UploadSource> {
        match self {
            SendSource::Bytes { data } => Ok(UploadSource::Bytes(data)),
            #[cfg(unix)]
            SendSource::Fd { fd } => {
                use std::os::fd::FromRawFd as _;
                if fd < 0 {
                    anyhow::bail!(tr("读取文件失败"));
                }
                // SAFETY：界面交过来的是它刚从系统拿到、已经放手的句柄（`detachFd`），只有这里拿着
                Ok(UploadSource::Open(unsafe {
                    std::fs::File::from_raw_fd(fd)
                }))
            }
            #[cfg(not(unix))]
            SendSource::Fd { .. } => anyhow::bail!(tr("读取文件失败")),
        }
    }
}

/// 发文件的进度（在 Rust 的线程上调）。
#[uniffi::export(with_foreign)]
pub trait SendListener: Send + Sync {
    /// 第 `index` 个（从 0 起）传了多少字节、一共多少。新建会话时 `index` 等于个数是传完了，不能再取消
    fn progress(&self, index: u32, sent: u64, total: u64);
}

/// 随话发的图片，照协议写。
pub(crate) fn images(images: Vec<ImageInput>) -> Vec<NewImage> {
    (images.into_iter())
        .map(|image| NewImage {
            mime: image.mime,
            data: fr_core::b64::encode(&image.data),
            name: image.name,
        })
        .collect()
}

/// 接过来、等着传的：名字和来源。
pub(crate) type Opened = Vec<(String, anyhow::Result<UploadSource>)>;

/// 先把句柄都接过来：后面哪一步不往下走了，没传的也会关上。
pub(crate) fn open(files: Vec<SendFile>) -> Opened {
    (files.into_iter())
        .map(|file| (file.name, file.source.open()))
        .collect()
}

/// 逐个传，给回传上去了的在主机上的路径。中途有一个没传上去就停，第二项写是哪个、为什么。
/// `progress`：第几个、传了多少、一共多少。中途放下它（取消了）：上传的线程发现没人等了就停，让 kuaid
/// 删掉收到的那一半。
pub(crate) async fn put<S>(
    files: Opened,
    upload: impl Fn(&str, UploadSource) -> S,
    progress: impl Fn(u32, u64, u64),
) -> (Vec<String>, Option<String>)
where
    S: Stream<Item = anyhow::Result<UploadItem>> + Unpin,
{
    let mut paths = Vec::new();
    for (index, (name, source)) in files.into_iter().enumerate() {
        let failed = |err: anyhow::Error| {
            let err = format!("{err:#}");
            tf!("{name} 上传失败：{err}", name, err)
        };
        let source = match source {
            Ok(source) => source,
            Err(err) => return (paths, Some(failed(err))),
        };
        // 上传在它自己的线程上做，这里只是等它报进度
        let mut stream = upload(&name, source);
        let mut path = None;
        while let Some(item) = stream.next().await {
            match item {
                Ok(UploadItem::Progress { sent, total }) => progress(index as u32, sent, total),
                Ok(UploadItem::Done(remote)) => path = Some(remote),
                Err(err) => return (paths, Some(failed(err))),
            }
        }
        match path {
            Some(path) => paths.push(path),
            None => return (paths, Some(tf!("{name} 上传失败：主机连接中断", name))),
        }
    }
    (paths, None)
}

/// 「取消」：点了以后正在等的马上停。
#[derive(uniffi::Object)]
pub struct SendStop(watch::Sender<bool>);

#[uniffi::export]
impl SendStop {
    /// 新建会话的由界面先建好：文件还在打开时就能点
    #[uniffi::constructor]
    pub fn new() -> Self {
        Self::default()
    }

    /// 不传了。已经传完的不管。
    pub fn stop(&self) {
        self.0.send_replace(true);
    }
}

impl Default for SendStop {
    fn default() -> Self {
        SendStop(watch::Sender::new(false))
    }
}

impl SendStop {
    pub(crate) fn stopped(&self) -> bool {
        *self.0.borrow()
    }

    /// 做 `work`；先点了取消的是 None，`work` 做到一半放下。
    pub(crate) async fn unless<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut seen = self.0.subscribe();
        tokio::select! {
            biased;
            Ok(_) = seen.wait_for(|on| *on) => None,
            done = work => Some(done),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::stream;

    fn bytes(names: &[&str]) -> Opened {
        (names.iter())
            .map(|name| (name.to_string(), Ok(UploadSource::Bytes(Vec::new()))))
            .collect()
    }

    #[test]
    fn 有一个没传上去就停_写明是哪个() {
        let upload = |name: &str, _| {
            stream::iter(match name {
                "a.txt" => vec![
                    Ok(UploadItem::Progress { sent: 1, total: 2 }),
                    Ok(UploadItem::Done("/drop/a.txt".into())),
                ],
                "b.txt" => vec![Err(anyhow::anyhow!("磁盘已满"))],
                // 流断了，没说传完
                _ => vec![],
            })
        };
        let seen = std::cell::RefCell::new(Vec::new());
        let put = |names: &[&str]| {
            let progress = |index, sent, total| seen.borrow_mut().push((index, sent, total));
            futures::executor::block_on(put(bytes(names), upload, progress))
        };
        assert_eq!(put(&["a.txt"]), (vec!["/drop/a.txt".into()], None));
        assert_eq!(
            put(&["a.txt", "b.txt", "a.txt"]),
            (
                vec!["/drop/a.txt".into()],
                Some("b.txt 上传失败：磁盘已满".into())
            )
        );
        assert_eq!(*seen.borrow(), [(0, 1, 2), (0, 1, 2)], "停了，后面的没传");
        assert_eq!(
            put(&["c.txt"]),
            (vec![], Some("c.txt 上传失败：主机连接中断".into()))
        );
    }

    #[test]
    fn 点了取消_等着的马上停() {
        let stop = SendStop::default();
        assert_eq!(
            futures::executor::block_on(stop.unless(async { 1 })),
            Some(1)
        );
        let waiting = stop.unless(std::future::pending::<()>());
        let (gone, ()) = futures::executor::block_on(futures::future::join(waiting, async {
            stop.stop();
        }));
        assert!(gone.is_none() && stop.stopped());
    }
}
