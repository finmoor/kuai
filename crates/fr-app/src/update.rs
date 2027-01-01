//! 检查更新、点一下升级。
//!
//! 版本发在 GitHub Releases 上（仓库 [`REPO`]）。启动后过一会儿、之后每 2 小时问一次
//! `releases/latest`（设置里能关，「设置 → 关于」里能手动问；它给的不是电脑版的发布，比如
//! 单独发的安卓版，就翻最近的发布取版本号最大的，见 [`fetch_latest`]），比自己新就在标题栏上提示
//! （没问成的过一会儿再试，见 [`wait_before_next`]；再次启动时也问，见
//! [`Updater::window_shown`]）
//! （`update_view.rs`）。设置里选了预览通道的，标成 Pre-release 的预览版（`2.25.0-preview.3`）也算；换回
//! 正式通道不降级，等版本号更大的正式版（[`Updater::channel_changed`]）。问到的版本不死守：点「升级」时先重新问一遍，下的是那时最新的；下好了
//! 没重启时照样问，又出了更新的就丢掉下好的、提示更新的（见 [`after_check`]）。
//! 点「升级」才下载，下到 `%LOCALAPPDATA%\kuai\update\`（Linux 上是
//! `~/.cache/kuai/update/`）里这一份 Kuai 自己的子目录（装法、装在哪不一样的各用各的，见
//! [`own_dir`]），和 GitHub 给附件记的
//! SHA-256（API 里的 `digest`）对一遍，放进暂存目录。下哪个、怎么换看这份 Kuai 是怎么装的（[`Kind`]）：
//! - 安装版（`tools/installer/kuai.iss` 装的）：下新的安装程序。点「重启完成升级」时在后台跑它
//!   （不弹向导），它等这个进程退出后装上、打开新的 Kuai。这样「设置 → 应用」里的版本号也跟着变。
//! - 解压版：下 zip 解压。点「重启完成升级」时别的文件逐个换上（原来的先挪开，哪个没成就都换回去，
//!   见 [`swap_in`]），kuai.exe 用 self-replace 换（运行中的 exe 只能改名、不能删），再拉起新的
//!   Kuai、自己退出。
//! - Linux 的解压版：下 tar.gz（`kuai-<版本>-linux-x64.tar.gz`），换法和解压版一样，程序叫 `kuai`。
//! - .deb 装的（`/opt/kuai`，见 `packaging.rs`）：下新的 .deb（`kuai_<版本>_amd64.deb`）。点「重启完成
//!   升级」时经 pkexec 交给 apt 装（弹系统的管理员认证；提权以后先把包拷到只有 root 能写的地方、
//!   对过 GitHub 记的校验值再装，见 [`DEB_SCRIPT`]），装好了再问一下（没保存的文件、在跑的本机
//!   终端），重启成新的 Kuai；不重启也行，下次启动就是新的。没授权就照旧运行，告诉人。等认证时
//!   界面照常（在后台线程上等）。启动时不装（要弹认证），下好的留着，问到这个版本时接着用。
//! - AppImage：下新的 AppImage（`kuai-<版本>-linux-x64.AppImage`），换掉启动的那个 .AppImage 文件
//!   （先写在它旁边再改名），拉起它。
//!
//! 下好了没点重启就退出的，下次启动时先换上再开（[`apply_staged_at_startup`]）。
//!
//! 服务器上的 kuaid 不用管：新版客户端连上时，常驻进程原地换成新程序（见 docs/架构.md 第 4 节）。
//! 只有打好的包（程序叫 kuai.exe，Linux 上叫 kuai，见 [`EXE`]）会换程序；开发时的 fr-app 只检查、不换。
//!
//! 测试用的环境变量：`FR_UPDATE_API` 换掉 `https://api.github.com`（指到本机的假服务），
//! `FR_UPDATE_DIR` 换掉下载和暂存的目录。

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, anyhow, bail};
use fr_core::i18n::{Lang, lang, tr};
use fr_core::tf;
use fr_ui::app_state::AppState;
use fr_ui::settings::UpdateChannel;
use futures::channel::oneshot;
use gpui_kit::prelude::*;
use gpui_kit::*;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// 发版的 GitHub 仓库。
pub const REPO: &str = "finmoor/kuai";
/// 启动后多久问第一次：别和打开仓库、连服务器抢
const FIRST_CHECK: Duration = Duration::from_secs(3);
/// 之后多久问一次。原来 6 小时，一天发好几版时提示的常常是几版以前的（2.10.0 发了还在提示
/// 2.7.0）。每次一个请求，离 GitHub 不登录每小时 60 次的上限很远
const CHECK_EVERY: Duration = Duration::from_secs(2 * 60 * 60);
/// 自动问没问成（开机自启时网络还没通、GitHub 限流）过多久再试：一次比一次久，之后每小时一次
const RETRY_AFTER: [Duration; 4] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
    Duration::from_secs(60 * 60),
];
/// 多久看一眼该不该问了
const TICK: Duration = Duration::from_secs(30);
/// 窗口被叫回来（再次启动）时，离上次问成超过这么久就再问一次。
/// 一直开着的 Kuai 很少真的重启，对用户来说这就是「启动」
const RECHECK_ON_SHOW: Duration = Duration::from_secs(30 * 60);
/// 发布说明里最多取几条要点
const MAX_NOTES: usize = 6;
/// 打好的包里客户端程序的名字（开发时编出来的叫 fr-app，不换）
pub(crate) const EXE: &str = if cfg!(windows) { "kuai.exe" } else { "kuai" };
/// 这个平台的发布包：名字是 `kuai-<版本>` 加上这个
const PACKAGE_SUFFIX: &str = if cfg!(windows) {
    "-windows-x64.zip"
} else {
    "-linux-x64.tar.gz"
};
/// 暂存目录里的这个文件表示解压完了
const READY_MARK: &str = ".kuai-update-ready";
/// 换上新版本时写下原来的版本号，新的 Kuai 启动时读到就提示「已升到 …」。
/// 读到的和自己的版本一样，说明没换上（安装程序出错了）
const DONE_MARK: &str = "just-updated";
/// 安装版：下好的安装程序在暂存目录里叫这个
const SETUP_EXE: &str = "kuai-setup.exe";
/// .deb 装的：下好的包在暂存目录里叫这个
const DEB_FILE: &str = "kuai.deb";
/// AppImage：下好的新版本在暂存目录里叫这个
const APPIMAGE_FILE: &str = "kuai.AppImage";
/// 安装版：后台跑安装程序时它写的记录
const SETUP_LOG: &str = "setup.log";
/// 启动时换上暂存的新版本没成：记下哪个版本、为什么，界面起来以后告诉人（[`Updater::new`]）
const STARTUP_FAILED: &str = "startup-failed";
/// 每次下载自己的工作目录的前缀（见 [`fetch_and_stage`]）
const WORK_PREFIX: &str = "download-";
/// 解压版换文件时，原来的文件先挪进程序文件夹里的这个文件夹（后面接进程号），见 [`Swap`]
const OLD_PREFIX: &str = ".kuai-update-old-";
/// 还原没成时留下的原文件（[`Swap::undo`]）：启动时不清理，等人自己处理
const KEPT_PREFIX: &str = ".kuai-update-kept";

/// 每次下载的编号：取消以后马上重下，新的一次用新的工作目录，旧线程还在写也碰不到它。
static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(0);
/// 「放进暂存目录」和「取消」互斥：取消了的那次不会再放进去（下次启动会把它换上）。
static PUBLISH: Mutex<()> = Mutex::new(());

/// 正在运行的版本。
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml 里的版本号")
}

/// 源代码的地址。
pub fn repo_url() -> String {
    format!("https://github.com/{REPO}")
}

/// 更新记录，照界面的语言。
pub fn changelog_url() -> String {
    let file = match lang() {
        Lang::Zh | Lang::ZhHant => "CHANGELOG.zh-CN.md",
        _ => "CHANGELOG.md",
    };
    format!("{}/blob/main/{file}", repo_url())
}

/// GitHub 上的一个版本。
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    /// 发布日期 YYYY-MM-DD
    pub date: Option<String>,
    /// 发布说明里的要点
    pub notes: Vec<String>,
    /// 中文的发布说明在哪（附件 [`CHINESE_NOTES`]），3.6.0 起有
    pub chinese: Option<String>,
    pub asset: Asset,
}

impl Release {
    /// 发布页：完整的更新说明，也是手动下载的地方。按版本号自己拼，不用 API 给的网址。
    pub fn page(&self) -> String {
        format!("{}/releases/tag/v{}", repo_url(), self.version)
    }
}

/// 发布包。
#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// GitHub 给附件算的 SHA-256（小写十六进制）；2025 年 6 月以前发的附件没有
    pub sha256: Option<String>,
}

/// 这份 Kuai 是怎么装的，决定升级时下哪个文件、怎么换。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// 用安装程序装的（文件夹里有 Inno Setup 的卸载程序 `unins000.exe`）
    Installed,
    /// 解压版
    Portable,
    /// Linux：.deb 装的
    Deb,
    /// Linux：AppImage
    AppImage,
}

/// 开发版不检查更新：开发版会被当成解压版，问到的正式版会把它换掉。测升级时设 `FR_UPDATE_API`
/// 指到假服务，照样问。
pub fn disabled() -> bool {
    fr_core::profile::is_dev() && std::env::var_os("FR_UPDATE_API").is_none()
}

/// 按启动时的程序路径认（`fr_core::exe`）：.deb 装好新版本以后、重启以前，现取的路径带着
/// 「(deleted)」，原来认成解压版，升级的目录、刚升级完的记号都找错了地方。
fn kind() -> Kind {
    if fr_ui::packaging::appimage().is_some() {
        return Kind::AppImage;
    }
    if fr_ui::packaging::deb() {
        return Kind::Deb;
    }
    let installed = fr_core::exe::path()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("unins000.exe").is_file()))
        .unwrap_or(false);
    if installed {
        Kind::Installed
    } else {
        Kind::Portable
    }
}

/// 升级走到哪一步。
pub enum Stage {
    /// 没问过，或者问过、已是最新
    Idle,
    Available(Release),
    Downloading {
        release: Release,
        got: Arc<AtomicU64>,
        cancel: Arc<AtomicBool>,
        /// 下载线程已经把这次的结果放进了暂存目录（在 [`PUBLISH`] 锁里设）
        published: Arc<AtomicBool>,
    },
    /// 下好、对过校验值、放进了暂存目录，等重启
    Ready(Release),
    Failed {
        release: Option<Release>,
        problem: Problem,
    },
}

/// 没成的原因。
#[derive(Clone, Debug, PartialEq)]
pub enum Problem {
    /// 问 GitHub 没问成（只有手动检查时才显示）
    Check(String),
    /// 没下完
    Download(String),
    /// 下下来的和 GitHub 上记的校验值对不上
    Digest,
    /// 程序所在的文件夹不能写
    NotWritable(PathBuf),
    /// 开发时的程序（不是打好的包），不换
    DevBuild,
    /// 解压或者换的时候出错
    Install(String),
}

pub enum UpdateEvent {
    /// 点了「重启完成升级」：工作区窗口先问一下（没保存的文件、本机终端），再调
    /// [`Updater::install_and_relaunch`]
    Restart,
    /// .deb 的新版本在后台装好了：工作区窗口问一下，重启成新的（不重启也行，下次启动就是新的）
    Installed,
}

pub struct Updater {
    app: Entity<AppState>,
    pub stage: Stage,
    /// 正在问 GitHub
    pub checking: bool,
    /// 上次问成的时候。记墙上的时间：`Instant` 在 Linux 上不算睡眠的时间，合盖过夜的笔记本
    /// 醒来以后「6 小时」可能好几天都到不了
    pub checked_at: Option<SystemTime>,
    /// 上次开始问的时候（成不成都记）
    tried_at: Option<SystemTime>,
    /// 连着几次没问成
    failures: usize,
    /// 这次启动是从哪个版本升上来的
    pub updated_from: Option<String>,
    /// .deb：正在等管理员认证、apt 装
    pub installing: bool,
    /// .deb：新版本已经装好了（跑着的还是旧的，重启就是新的）
    pub installed: bool,
    _work: Option<Task<()>>,
    /// 「更新」「重试」先重新问一遍 GitHub；单放一处，问完开始下载时要换掉 `_work`
    _refetch: Option<Task<()>>,
    _schedule: Task<()>,
}

impl EventEmitter<UpdateEvent> for Updater {}

impl Updater {
    pub fn new(app: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let schedule = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let alive = this.update(cx, |this, cx| {
                    let due = this
                        .tried_at
                        .is_none_or(|at| since(at) >= wait_before_next(this.failures));
                    if due && this.app.read(cx).settings.check_updates {
                        this.check(false, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(TICK).await;
            }
        });
        let mut stage = Stage::Idle;
        let updated_from = match take_done_mark() {
            // 上次在后台跑的安装程序没装上：不再自动重试（不然每次启动都先跑一遍它），告诉人
            Some(from) if from == env!("CARGO_PKG_VERSION") => {
                discard_staged();
                // 只有安装版是退出以后由安装程序换的、有它写的记录；别的装法是换好了才写记号
                let problem = match kind() {
                    Kind::Installed => {
                        let log = own_dir().join(SETUP_LOG);
                        Problem::Install(tf!("安装失败，日志：{path}", path = log.display()))
                    }
                    _ => Problem::Install(tr("上次更新未完成，请重新下载").into()),
                };
                stage = Stage::Failed {
                    release: None,
                    problem,
                };
                None
            }
            other => other,
        };
        if updated_from.is_some() {
            #[cfg(windows)]
            fr_ui::shell::refresh_icons();
            clean_old_downloads();
            remove_obsolete_files();
        }
        // 启动时换上暂存的新版本没成：那一份已经删了，不再自动重试；告诉人，重新下载就是重试
        if let Some((version, err)) = take_startup_failure() {
            let text = tf!("启动时安装 {version} 失败：{err}", version, err);
            stage = Stage::Failed {
                release: None,
                problem: Problem::Install(text),
            };
        }
        Self {
            app,
            stage,
            checking: false,
            checked_at: None,
            tried_at: None,
            failures: 0,
            updated_from,
            installing: false,
            installed: false,
            _work: None,
            _refetch: None,
            _schedule: schedule,
        }
    }

    /// 标题栏上要不要显示小牌：有新版本（没跳过）、正在下、下好了、下载或换的时候出了错。
    pub fn needs_attention(&self, cx: &App) -> bool {
        match &self.stage {
            Stage::Idle
            | Stage::Failed {
                problem: Problem::Check(_),
                ..
            } => false,
            Stage::Available(release) => !self.skipped(release, cx),
            _ => true,
        }
    }

    /// 这一版点过「跳过」。
    pub fn skipped(&self, release: &Release, cx: &App) -> bool {
        let skipped = &self.app.read(cx).settings.skipped_version;
        skipped.as_deref() == Some(release.version.to_string().as_str())
    }

    /// 窗口被叫回来了（再次启动 Kuai）：离上次问成有一阵了就再问一次。
    pub fn window_shown(&mut self, cx: &mut Context<Self>) {
        let stale = self
            .checked_at
            .is_none_or(|at| since(at) >= RECHECK_ON_SHOW);
        // 刚问过没成的不在这里追着问，照 `wait_before_next` 的间隔来
        let just_tried = self.tried_at.is_some_and(|at| since(at) < RETRY_AFTER[0]);
        if stale && !just_tried && self.app.read(cx).settings.check_updates {
            self.check(false, cx);
        }
    }

    /// 问 GitHub 有没有新版本。`manual`：在关于页点的，问不成要显示出来。下好了等重启的也问
    /// （原来不问，下好 2.7.0 以后就一直提示重启升到 2.7.0）；.deb 正在装、已经装好的不问。
    pub fn check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if disabled()
            || self.checking
            || self.installing
            || self.installed
            || matches!(self.stage, Stage::Downloading { .. })
        {
            return;
        }
        self.checking = true;
        self.tried_at = Some(SystemTime::now());
        cx.notify();
        // 问到的新版本已经下好了（.deb 的启动时不装，重开 Kuai 以后接着用它）：对的是 GitHub 这次
        // 给的校验值，不是暂存目录里记的
        let channel = self.channel(cx);
        let task = cx.background_executor().spawn(async move {
            let release = fetch_latest(channel)?;
            let staged = release
                .as_ref()
                .is_some_and(|r| r.version > current_version() && staged_matches(r));
            anyhow::Ok((release, staged))
        });
        self._work = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.checking = false;
                match result {
                    Ok((release, staged)) => {
                        this.checked_at = Some(SystemTime::now());
                        this.failures = 0;
                        // 问的时候开始装 .deb 了：别动
                        if this.installing || this.installed {
                            cx.notify();
                            return;
                        }
                        let newer = release.filter(|r| r.version > current_version());
                        if let Some(old) = after_check(&mut this.stage, newer, staged, manual) {
                            // 下好的那一版过时了：删掉，不然下次启动照样先换上它
                            let dir = staging_dir(&old);
                            cx.background_executor()
                                .spawn(async move {
                                    let _ = fs::remove_dir_all(dir);
                                })
                                .detach();
                        }
                    }
                    Err(err) => {
                        log::warn!("Update check failed: {err:#}");
                        this.failures += 1;
                        if manual {
                            let problem = Problem::Check(format!("{err:#}"));
                            this.stage = Stage::Failed {
                                release: None,
                                problem,
                            };
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn channel(&self, cx: &App) -> UpdateChannel {
        self.app.read(cx).settings.update_channel()
    }

    /// 设置里换了更新通道：照原来的通道找到的不再提，下好的也删掉（不然下次启动照样换上），马上照新的问一遍。
    /// .deb 正在装、已经装好的不动。
    pub fn channel_changed(&mut self, cx: &mut Context<Self>) {
        if self.installing || self.installed {
            return;
        }
        self.cancel(cx);
        if matches!(self.stage, Stage::Ready(_)) {
            discard_staged();
        }
        self.stage = Stage::Idle;
        // 正在问的那次照的是原来的通道
        (self._work, self._refetch, self.checking) = (None, None, false);
        self.check(true, cx);
    }

    /// 「跳过这一版」：标题栏上不再提示它，有更新的版本再提示；关于页里照样能升级。
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        if let Stage::Available(release) = &self.stage {
            let version = release.version.to_string();
            self.app.update(cx, |app, cx| {
                app.update_settings(cx, |s| s.skipped_version = Some(version))
            });
            cx.notify();
        }
    }

    /// 点「更新」：先重新问一遍 GitHub，下那时最新的。原来下的是上次问到时记下的那一版，
    /// 提示挂了几个小时、中间又发了几版的，点了还是下旧的。
    pub fn download(&mut self, cx: &mut Context<Self>) {
        if self.checking || !matches!(self.stage, Stage::Available(_)) {
            return;
        }
        self.refetch_then_download(cx);
    }

    /// 下载或换的时候出了错，点「重试」：先重新问一遍 GitHub 再下载。发布后附件可能重新传过，
    /// 拿着第一次记下的校验值和地址重下会一直对不上。
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        if self.checking || !matches!(self.stage, Stage::Failed { .. }) {
            return;
        }
        self.refetch_then_download(cx);
    }

    /// 重新问一遍 GitHub，再下问到的；问不成就照原来记下的下。
    fn refetch_then_download(&mut self, cx: &mut Context<Self>) {
        self.checking = true;
        cx.notify();
        let channel = self.channel(cx);
        let task = cx
            .background_executor()
            .spawn(async move { fetch_latest(channel) });
        self._refetch = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.checking = false;
                match result {
                    Ok(Some(release)) if release.version > current_version() => {
                        this.checked_at = Some(SystemTime::now());
                        this.stage = Stage::Available(release);
                    }
                    Ok(_) => {
                        // 新版本撤掉了
                        this.checked_at = Some(SystemTime::now());
                        this.stage = Stage::Idle;
                        cx.notify();
                        return;
                    }
                    Err(err) => log::warn!("Update check before download failed: {err:#}"),
                }
                // 点了「取消」或别的：不下了
                if matches!(this.stage, Stage::Available(_) | Stage::Failed { .. }) {
                    this.start_download(cx);
                }
            })
            .ok();
        }));
    }

    /// 下载、核对、解压到暂存目录。下载在自己的线程里，这边每 150 毫秒看一眼进度。
    fn start_download(&mut self, cx: &mut Context<Self>) {
        let release = match &self.stage {
            Stage::Available(release)
            | Stage::Failed {
                release: Some(release),
                ..
            } => release.clone(),
            _ => return,
        };
        if let Err(problem) = install_dir() {
            self.stage = Stage::Failed {
                release: Some(release),
                problem,
            };
            cx.notify();
            return;
        }
        let got = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let published = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = oneshot::channel();
        let spawned = {
            let (release, got, cancel, published) = (
                release.clone(),
                got.clone(),
                cancel.clone(),
                published.clone(),
            );
            std::thread::Builder::new()
                .name("kuai-update".into())
                .spawn(move || {
                    let _ = tx.send(fetch_and_stage(&release, &got, &cancel, &published));
                })
        };
        if let Err(err) = spawned {
            let problem = Problem::Download(err.to_string());
            self.stage = Stage::Failed {
                release: Some(release),
                problem,
            };
            cx.notify();
            return;
        }
        self.checking = false;
        self.stage = Stage::Downloading {
            release: release.clone(),
            got,
            cancel,
            published,
        };
        cx.notify();
        self._work = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let finished = match rx.try_recv() {
                    Ok(None) => None,
                    Ok(Some(result)) => Some(result),
                    Err(_) => Some(Err(Problem::Download(tr("下载已中断").into()))),
                };
                let keep_going = this
                    .update(cx, |this, cx| {
                        // 点了取消：不再管它
                        if !matches!(this.stage, Stage::Downloading { .. }) {
                            return false;
                        }
                        cx.notify();
                        let Some(result) = finished else {
                            return true;
                        };
                        let release = release.clone();
                        this.stage = match result {
                            Ok(()) => Stage::Ready(release),
                            Err(problem) => Stage::Failed {
                                release: Some(release),
                                problem,
                            },
                        };
                        false
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    /// 不下了。
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Stage::Downloading {
            release,
            cancel,
            published,
            ..
        } = &self.stage
        {
            // 和放进暂存目录互斥：取消以后那个线程不会再把它放进去
            let publishing = PUBLISH.lock();
            cancel.store(true, Ordering::Relaxed);
            // 线程已经放进去了、界面还没轮询到：撤掉这次放进去的，不然下次启动照样换上。
            // 撤不掉就如实显示已下好
            let kept = published.load(Ordering::Relaxed)
                && fs::remove_dir_all(staging_dir(&release.version)).is_err();
            drop(publishing);
            self.stage = if kept {
                Stage::Ready(release.clone())
            } else {
                Stage::Available(release.clone())
            };
            self._work = None;
            cx.notify();
        }
    }

    /// 「重启完成升级」：交给工作区窗口去问、去退出。
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        if matches!(self.stage, Stage::Ready(_)) {
            cx.emit(UpdateEvent::Restart);
        }
    }

    /// .deb 的还没装：「重启完成升级」先在后台装（等管理员认证），装好了（[`UpdateEvent::Installed`]）
    /// 再问要不要重启。装的时候不丢东西，不用先问。
    pub fn installs_first(&self) -> bool {
        match &self.stage {
            Stage::Ready(release) => {
                !self.installed && staging_dir(&release.version).join(DEB_FILE).is_file()
            }
            _ => false,
        }
    }

    /// 换上下好的新版本，拉起新的 Kuai。返回 true 时调用方马上退出程序。.deb 的在后台装（要等
    /// 人在系统的认证框里授权），这里返回 false，装好以后发 [`UpdateEvent::Installed`]；装好了的
    /// 再调就是拉起新的。
    pub fn install_and_relaunch(&mut self, cx: &mut Context<Self>) -> bool {
        let Stage::Ready(release) = &self.stage else {
            return false;
        };
        let release = release.clone();
        if self.installed {
            return match relaunch(Path::new(fr_ui::packaging::DEB_EXE), false) {
                Ok(()) => true,
                Err(err) => {
                    self.installed = false;
                    self.stage = Stage::Failed {
                        release: Some(release),
                        problem: Problem::Install(format!("{err:#}")),
                    };
                    cx.notify();
                    false
                }
            };
        }
        let staging = staging_dir(&release.version);
        if staging.join(DEB_FILE).is_file() {
            self.install_deb_in_background(release, staging, cx);
            return false;
        }
        match install_and_launch(&staging, &Carry::default()) {
            Ok(()) => true,
            Err(err) => {
                let problem = Problem::Install(format!("{err:#}"));
                self.stage = Stage::Failed {
                    release: Some(release),
                    problem,
                };
                cx.notify();
                false
            }
        }
    }
}

impl Updater {
    /// .deb：在后台线程上经 pkexec 让 apt 装（[`install_deb`]），装好了发 [`UpdateEvent::Installed`]，
    /// 由工作区窗口问过再重启；没装成（没授权、apt 出错）回到「出错」，暂存的留着，「重试」会重新
    /// 下载。
    fn install_deb_in_background(
        &mut self,
        release: Release,
        staging: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.installing {
            return;
        }
        self.installing = true;
        cx.notify();
        // 提权那一边对的是 GitHub 给的校验值（下载时核对过的），不是暂存目录里记的
        let digest = release.asset.sha256.clone();
        let task = cx.background_executor().spawn(async move {
            verify_staged(&staging)?;
            let digest = digest.context(tr("GitHub 未提供文件校验值"))?;
            install_deb(&staging.join(DEB_FILE), &digest)?;
            // 装好了才写：原来装之前就写，等认证时退出了 Kuai，下次启动当成「装了没换上」
            let _ = fs::write(own_dir().join(DONE_MARK), env!("CARGO_PKG_VERSION"));
            let _ = fs::remove_dir_all(&staging);
            anyhow::Ok(())
        });
        self._work = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.installing = false;
                match result {
                    Ok(()) => {
                        this.installed = true;
                        cx.emit(UpdateEvent::Installed);
                    }
                    Err(err) => {
                        log::warn!("Failed to install .deb: {err:#}");
                        this.stage = Stage::Failed {
                            release: Some(release),
                            problem: Problem::Install(format!("{err:#}")),
                        };
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }
}

/// 启动时（画任何界面之前）：上次下好了新版本、没点重启就退出了，先换上，再拉起新版本。
/// 返回 true 表示新版本已经拉起来了，这个进程该退出了。.deb 的不在这时装：要弹管理员认证，
/// 还没开窗口就弹会让人摸不着头脑。`minimized`、`open` 是这次启动带的（开机自启的最小化、
/// 要打开的目录），拉起的新版本照样带上。
pub fn apply_staged_at_startup(minimized: bool, open: Option<&str>) -> bool {
    if install_dir().is_err() {
        return false;
    }
    let Some(version) = newest_staged().filter(|v| *v > current_version()) else {
        return false;
    };
    if staging_dir(&version).join(DEB_FILE).is_file() {
        return false;
    }
    // 上次在后台跑的安装程序没装上：别再试了，等界面起来告诉人（`Updater::new`）
    if peek_done_mark().as_deref() == Some(env!("CARGO_PKG_VERSION")) {
        return false;
    }
    let carry = Carry {
        minimized,
        open: open.map(str::to_string),
    };
    match install_and_launch(&staging_dir(&version), &carry) {
        Ok(()) => true,
        Err(err) => {
            // 原来只记日志、暂存的留着，每次启动都再试一遍同一个版本，界面上什么都看不到。
            // 记下原因、删掉暂存的，界面起来以后告诉人，要重试就重新下载
            log::warn!("Could not apply update at startup: {err:#}");
            let text = format!("{version}\n{err:#}");
            let _ = fs::write(own_dir().join(STARTUP_FAILED), text);
            discard_staged();
            false
        }
    }
}

/// 启动时换新版本没成时记下的（版本、原因），读完删掉。
fn take_startup_failure() -> Option<(String, String)> {
    let path = own_dir().join(STARTUP_FAILED);
    let text = fs::read_to_string(&path).ok()?;
    let _ = fs::remove_file(&path);
    let (version, err) = text.split_once('\n').unwrap_or((text.as_str(), ""));
    Some((version.trim().to_string(), err.trim().to_string()))
}

// ---------- 问 GitHub ----------

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn api_base() -> String {
    std::env::var("FR_UPDATE_API").unwrap_or_else(|_| "https://api.github.com".into())
}

/// 自动问过一次以后，隔多久再问：问成了等 [`CHECK_EVERY`]；连着 `failures` 次没问成的，
/// 按 [`RETRY_AFTER`] 一次比一次久。
/// 从 `at` 到现在过了多久（墙上的时间）。时钟往回调过、`at` 跑到了以后的，当作过了很久：
/// 宁可多问一次，也别因为调了钟就再也不问。
fn since(at: SystemTime) -> Duration {
    at.elapsed().unwrap_or(Duration::MAX)
}

/// 问到了：`newer` 是比正在运行的新的那一版（没有就是 None），`staged` 表示它已经下好了。
/// 改 `stage`；原来下好的那一版因此过时、该删掉暂存的，返回它的版本号。
///
/// - 下好了等重启的：又出了更新的，丢掉下好的、提示更新的（它也下好了就直接等重启）；没有更新的
///   （同一版、或者问到的没它新、撤掉了）照旧等重启，暂存的还在，下次启动照样换上。
/// - 上次没装上的：自动检查别盖掉原因，把版本补上，「重试」「去下载页」用得上。
/// - 别的：有新的就提示，没有就是最新。
fn after_check(
    stage: &mut Stage,
    newer: Option<Release>,
    staged: bool,
    manual: bool,
) -> Option<Version> {
    match (&mut *stage, newer) {
        (Stage::Ready(ready), Some(release)) if release.version > ready.version => {
            let old = ready.version.clone();
            *stage = if staged {
                Stage::Ready(release)
            } else {
                Stage::Available(release)
            };
            Some(old)
        }
        (Stage::Ready(_), _) => None,
        (
            Stage::Failed {
                release: slot,
                problem: Problem::Install(_),
            },
            Some(release),
        ) if !manual => {
            *slot = Some(release);
            None
        }
        (stage, Some(release)) if staged => {
            *stage = Stage::Ready(release);
            None
        }
        (stage, Some(release)) => {
            *stage = Stage::Available(release);
            None
        }
        (stage, None) => {
            *stage = Stage::Idle;
            None
        }
    }
}

fn wait_before_next(failures: usize) -> Duration {
    match failures {
        0 => CHECK_EVERY,
        n => RETRY_AFTER[(n - 1).min(RETRY_AFTER.len() - 1)],
    }
}

fn agent(body_timeout: Duration) -> ureq::Agent {
    fr_ui::http::agent(|config| {
        config
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(body_timeout))
    })
}

/// 中文的发布说明：发布时另传的附件，和正文里的英文逐条对应。
const CHINESE_NOTES: &str = "release-notes.zh-CN.md";

/// 同 [`find_latest`]；比正在运行的新、界面是中文的，要点换成中文的，取不到照旧用英文的。
fn fetch_latest(channel: UpdateChannel) -> Result<Option<Release>> {
    let mut found = find_latest(channel)?;
    if let Some(release) = found.as_mut().filter(|one| one.version > current_version())
        && matches!(lang(), Lang::Zh | Lang::ZhHant)
        && let Some(url) = &release.chinese
    {
        match get_text(url) {
            Ok(text) => in_chinese(release, &text),
            Err(err) => log::warn!("Could not read the Chinese release notes: {err:#}"),
        }
    }
    Ok(found)
}

fn in_chinese(release: &mut Release, text: &str) {
    let chinese = notes(text);
    if !chinese.is_empty() {
        release.notes = chinese;
    }
}

fn get_text(url: &str) -> Result<String> {
    let mut response = agent(Duration::from_secs(15)).get(url).call()?;
    Ok(response.body_mut().read_to_string()?)
}

/// GitHub 上这条通道最新的版本。还没发过版（404）、没有 Windows 的发布包，都当作没有。
fn find_latest(channel: UpdateChannel) -> Result<Option<Release>> {
    let kind = kind();
    // GitHub 的「最新」不算预览版
    if channel == UpdateChannel::Stable {
        let Some(latest) = get_json::<GhRelease>("releases/latest")? else {
            return Ok(None);
        };
        if let Some(release) = parse_release(latest, kind, channel) {
            return Ok(Some(release));
        }
    }
    // GitHub 认的「最新」是最后发布的那一个，不看是不是电脑版：2.9.0 发完以后单独发的
    // android-v0.1.0 一度就是「最新」，那时问到的都当成没有新版本。翻最近的几十个发布取版本号最大的
    let list = get_json::<Vec<GhRelease>>("releases?per_page=30")?.unwrap_or_default();
    Ok(newest(list, kind, channel))
}

/// 问 `https://api.github.com/repos/<REPO>/<path>`，解析成 JSON。404 是 None。
fn get_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<Option<T>> {
    let url = format!("{}/repos/{REPO}/{path}", api_base());
    let response = agent(Duration::from_secs(30))
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call();
    let mut response = match response {
        Err(ureq::Error::StatusCode(404)) => return Ok(None),
        other => other.with_context(|| tf!("无法连接 {host}", host = host_of(&url)))?,
    };
    let value = response
        .body_mut()
        .read_json()
        .context(tr("无法解析 GitHub 响应"))?;
    Ok(Some(value))
}

/// 一串发布里这份 Kuai 能用的、版本号最大的（按语义化版本比，2.10.0 比 2.9.0 新，2.25.0 比 2.25.0-preview.3
/// 新）。
fn newest(releases: Vec<GhRelease>, kind: Kind, channel: UpdateChannel) -> Option<Release> {
    releases
        .into_iter()
        .filter_map(|release| parse_release(release, kind, channel))
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// 认出版本号和要下的附件：安装版要安装程序（没有就退回 zip，照解压版的办法换），解压版要 zip。预览版只有预览通道
/// 要；版本号写着预览、发布时漏标了的也不给正式通道。
fn parse_release(mut release: GhRelease, kind: Kind, channel: UpdateChannel) -> Option<Release> {
    let version = Version::parse(release.tag_name.trim_start_matches('v')).ok()?;
    let preview = release.prerelease || !version.pre.is_empty();
    if release.draft || preview && channel == UpdateChannel::Stable {
        return None;
    }
    let find = |want: fn(&str) -> bool| release.assets.iter().position(|a| want(&a.name));
    let index = match kind {
        Kind::Installed => find(is_setup).or_else(|| find(is_package)),
        Kind::Portable => find(is_package),
        Kind::Deb => find(is_deb),
        Kind::AppImage => find(is_appimage),
    }?;
    let chinese = (release.assets.iter())
        .find(|asset| asset.name == CHINESE_NOTES)
        .map(|asset| asset.browser_download_url.clone());
    let asset = release.assets.swap_remove(index);
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(|hex| hex.to_ascii_lowercase());
    Some(Release {
        version,
        date: release.published_at.map(|d| d.chars().take(10).collect()),
        notes: notes(release.body.as_deref().unwrap_or("")),
        chinese,
        asset: Asset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
            sha256,
        },
    })
}

/// 这个平台的发布包的名字：`kuai-<版本>-windows-x64.zip`、`kuai-<版本>-linux-x64.tar.gz`。
fn is_package(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("kuai-") && name.ends_with(PACKAGE_SUFFIX)
}

/// 安装程序的名字：`kuai-<版本>-windows-x64-setup.exe`。
fn is_setup(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("kuai-") && name.ends_with("-windows-x64-setup.exe")
}

/// .deb 的名字：`kuai_<版本>_amd64.deb`（Debian 的写法）。
fn is_deb(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("kuai_") && name.ends_with("_amd64.deb")
}

/// AppImage 的名字：`kuai-<版本>-linux-x64.AppImage`。
fn is_appimage(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("kuai-") && name.ends_with("-linux-x64.appimage")
}

/// 发布说明（Markdown）里最外层的要点：`- `、`* ` 开头的行，去掉加粗、代码、链接的记号。
fn notes(body: &str) -> Vec<String> {
    body.lines()
        .filter_map(|line| line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")))
        .map(plain)
        .filter(|line| !line.is_empty())
        .take(MAX_NOTES)
        .collect()
}

/// `[文字](链接)` 只留文字，去掉 `**` 和反引号。
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        let tail = &rest[start..];
        let (Some(mid), Some(end)) = (tail.find("]("), tail.find(')')) else {
            break;
        };
        if end < mid {
            break;
        }
        out.push_str(&rest[..start]);
        out.push_str(&tail[1..mid]);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "").trim().to_string()
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest)
}

// ---------- 下载、核对、解压 ----------

/// 下载和暂存的目录。
fn update_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FR_UPDATE_DIR") {
        return dir.into();
    }
    // Windows 是 %LOCALAPPDATA%，Linux 是 $XDG_CACHE_HOME（没设就是 ~/.cache）
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let base = match cfg!(windows) {
        true => env("LOCALAPPDATA"),
        false => env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|home| home.join(".cache"))),
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("kuai")
        .join("update")
}

/// 这一份 Kuai 自己的目录：装法（安装版、解压版、.deb、AppImage）、装在哪不一样的各用各的，暂存的
/// 新版本、记号互不相干。原来都直接放在 [`update_dir`] 里、同一个版本共用一个暂存目录：同一台
/// 电脑上换着用 AppImage 和解压版，会捡到另一种装法下好的包。
fn own_dir() -> PathBuf {
    update_dir().join(install_tag(kind()))
}

/// [`own_dir`] 的名字：装法，加上装在哪（程序所在的文件夹、AppImage 文件）的 SHA-256 的前 8 位。
fn install_tag(kind: Kind) -> String {
    let exe_dir = || {
        let exe = fr_core::exe::path().ok()?;
        exe.parent().map(Path::to_path_buf)
    };
    let (name, place) = match kind {
        Kind::Deb => return "deb".into(),
        Kind::AppImage => (
            "appimage",
            fr_ui::packaging::appimage().map(Path::to_path_buf),
        ),
        Kind::Installed => ("setup", exe_dir()),
        Kind::Portable => ("portable", exe_dir()),
    };
    let place = place.map_or_else(String::new, |place| place.to_string_lossy().into_owned());
    // Windows 上的路径不分大小写，斜杠有两种写法
    let place = match cfg!(windows) {
        true => place.to_lowercase().replace('/', "\\"),
        false => place,
    };
    let digest = Sha256::digest(place.as_bytes());
    let short: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{name}-{short}")
}

fn staging_dir(version: &Version) -> PathBuf {
    own_dir().join(version.to_string())
}

/// 能升级的话返回程序所在的文件夹：得是打好的包（[`EXE`]），文件夹得能写。.deb 装的由 apt 换
/// （`/opt/kuai`，不用这个用户能写）；AppImage 看那个 .AppImage 文件所在的文件夹能不能写。
fn install_dir() -> Result<PathBuf, Problem> {
    match kind() {
        Kind::Deb => return Ok(PathBuf::from(fr_ui::packaging::DEB_EXE).with_file_name("")),
        Kind::AppImage => {
            let dir = fr_ui::packaging::appimage()
                .and_then(Path::parent)
                .ok_or_else(|| Problem::Install(tr("未找到程序目录").into()))?;
            return writable(dir);
        }
        Kind::Installed | Kind::Portable => {}
    }
    let exe = fr_core::exe::path().map_err(|err| Problem::Install(err.to_string()))?;
    let packaged = exe.file_name().is_some_and(|name| match cfg!(windows) {
        true => name.eq_ignore_ascii_case(EXE),
        false => name == EXE,
    });
    if !packaged {
        return Err(Problem::DevBuild);
    }
    let dir = exe
        .parent()
        .ok_or_else(|| Problem::Install(tr("未找到程序目录").into()))?;
    writable(dir)
}

/// 这个文件夹能写就返回它。试写的文件名每次不一样、只新建：不会截断已有的同名文件，也不会跟着
/// 同名的链接写到别处。
fn writable(dir: &Path) -> Result<PathBuf, Problem> {
    let probe = dir.join(unique_name(".kuai-write-test"));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(dir.to_path_buf())
        }
        Err(_) => Err(Problem::NotWritable(dir.to_path_buf())),
    }
}

/// `prefix` 后面接进程号、编号、纳秒：临时文件用，不和已有的撞名。
fn unique_name(prefix: &str) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{n}-{nanos}", std::process::id())
}

/// Unix 上给新写的程序加上可执行权限（AppImage）。
fn executable(file: &File) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = file;
    Ok(())
}

/// 把 `from` 拷成新文件 `to`（只新建，见 [`writable`]），写完落盘。返回打开着的 `to`，调用方再设权限。
fn write_new(from: &Path, to: &Path) -> Result<File> {
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    io::copy(&mut File::open(from)?, &mut out)?;
    out.sync_all()?;
    Ok(out)
}

/// 在下载线程里跑：下载、核对校验值、放进暂存目录（安装程序直接放，发布包解压）。
fn fetch_and_stage(
    release: &Release,
    got: &AtomicU64,
    cancel: &AtomicBool,
    published: &AtomicBool,
) -> Result<(), Problem> {
    let Some(expected) = &release.asset.sha256 else {
        return Err(Problem::Download(tr("GitHub 未提供文件校验值").into()));
    };
    // 这一次自己的工作目录：下载、核对、解压都在里面，做完整个目录一次改名放进暂存目录。原来
    // 几次下载共用同一个 .part、发布包和暂存目录，取消以后马上重下，旧线程还在写、删、解压同一份
    let n = NEXT_DOWNLOAD.fetch_add(1, Ordering::Relaxed);
    let work = own_dir().join(format!("{WORK_PREFIX}{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).map_err(|err| Problem::Install(err.to_string()))?;
    let staged = work.join("staged");
    let result = fetch_into(release, expected, &work, &staged, got, cancel).and_then(|()| {
        let _publishing = PUBLISH.lock();
        if cancel.load(Ordering::Relaxed) {
            return Err(Problem::Download(tr("已取消").into()));
        }
        let staging = staging_dir(&release.version);
        if staging.exists() {
            fs::remove_dir_all(&staging).map_err(|err| Problem::Install(err.to_string()))?;
        }
        fs::rename(&staged, &staging).map_err(|err| Problem::Install(err.to_string()))?;
        published.store(true, Ordering::Relaxed);
        Ok(())
    });
    let _ = fs::remove_dir_all(&work);
    result
}

/// 下到 `work` 里、核对校验值，在 `staged` 里摆好要换上的东西（安装程序直接放，发布包解压）。
/// 核对的就是要放进去的那一份文件。
fn fetch_into(
    release: &Release,
    expected: &str,
    work: &Path,
    staged: &Path,
    got: &AtomicU64,
    cancel: &AtomicBool,
) -> Result<(), Problem> {
    let package = work.join(&release.asset.name);
    let part = work.join(format!("{}.part", release.asset.name));
    let actual = download(&release.asset.url, &part, got, cancel)
        .map_err(|err| Problem::Download(format!("{err:#}")))?;
    if actual != expected {
        return Err(Problem::Digest);
    }
    // 安装程序、.deb、AppImage 不用解压，原样放进暂存目录
    if let Some(name) = single_file(&release.asset.name) {
        return stage_single(&part, staged, name)
            .map_err(|err| Problem::Install(format!("{err:#}")));
    }
    fs::rename(&part, &package).map_err(|err| Problem::Install(err.to_string()))?;
    extract(&package, staged).map_err(|err| Problem::Install(format!("{err:#}")))
}

/// 不用解压的发布包（安装程序、.deb、AppImage）在暂存目录里叫什么。
fn single_file(asset: &str) -> Option<&'static str> {
    let single = [
        (is_setup as fn(&str) -> bool, SETUP_EXE),
        (is_deb, DEB_FILE),
        (is_appimage, APPIMAGE_FILE),
    ];
    single
        .into_iter()
        .find(|(is, _)| is(asset))
        .map(|(_, name)| name)
}

/// 暂存目录里已经有这个版本、和 GitHub 记的校验值对得上的安装包（不用解压的那几种）。
fn staged_matches(release: &Release) -> bool {
    let (Some(expected), Some(name)) = (&release.asset.sha256, single_file(&release.asset.name))
    else {
        return false;
    };
    let staging = staging_dir(&release.version);
    verify_staged(&staging).is_ok()
        && sha256_file(&staging.join(name)).is_ok_and(|digest| digest == *expected)
}

/// 文件的 SHA-256，小写十六进制。
fn sha256_file(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// 下好的安装程序、.deb、AppImage 挪进暂存目录，叫 `name`。
fn stage_single(downloaded: &Path, out: &Path, name: &str) -> Result<()> {
    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    fs::create_dir_all(out)?;
    fs::rename(downloaded, out.join(name))?;
    write_ready(out)
}

/// 写暂存目录的就绪记号：里面每个文件一行「SHA-256 相对路径」（路径用 `/`），按路径排。
/// 换上之前照它再核对一遍（[`verify_staged`]）：暂存目录被改过、多了别的文件、没摆全都不换。
fn write_ready(out: &Path) -> Result<()> {
    let lines = staged_files(out)?;
    fs::write(out.join(READY_MARK), lines.join("\n"))?;
    Ok(())
}

/// 暂存目录里的文件（就绪记号除外）：「SHA-256 相对路径」，按路径排。
fn staged_files(root: &Path) -> Result<Vec<String>> {
    fn walk(root: &Path, dir: &Path, lines: &mut Vec<String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                walk(root, &path, lines)?;
                continue;
            }
            let rel = path
                .strip_prefix(root)?
                .to_string_lossy()
                .replace('\\', "/");
            if rel == READY_MARK {
                continue;
            }
            let digest = sha256_file(&path)?;
            lines.push(format!("{digest} {rel}"));
        }
        Ok(())
    }
    let mut lines = Vec::new();
    walk(root, root, &mut lines)?;
    lines.sort_by(|a, b| {
        a.split_once(' ')
            .map(|x| x.1)
            .cmp(&b.split_once(' ').map(|x| x.1))
    });
    Ok(lines)
}

/// 换上之前核对暂存目录：和就绪记号里记的一模一样（同样的文件、同样的内容）才换。
fn verify_staged(staging: &Path) -> Result<()> {
    let mark = fs::read_to_string(staging.join(READY_MARK)).context(tr("新版本未下载完成"))?;
    let recorded: Vec<&str> = mark.lines().filter(|line| !line.is_empty()).collect();
    let actual = staged_files(staging)?;
    if recorded.is_empty() || recorded != actual {
        bail!(tr("暂存版本校验未通过，请重新下载"));
    }
    Ok(())
}

/// 边下边算 SHA-256，返回小写十六进制。
fn download(url: &str, dest: &Path, got: &AtomicU64, cancel: &AtomicBool) -> Result<String> {
    let mut response = agent(Duration::from_secs(30 * 60))
        .get(url)
        .call()
        .with_context(|| tf!("无法连接 {host}", host = host_of(url)))?;
    let mut reader = response.body_mut().as_reader();
    let mut file = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            let _ = fs::remove_file(dest);
            bail!(tr("已取消"));
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
        got.fetch_add(n as u64, Ordering::Relaxed);
    }
    file.flush()?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// 解压发布包（Windows 是 zip，Linux 是 tar.gz）。包里最外层的文件夹（`Kuai/`）去掉，解出来的
/// 文件直接放在 `out` 下。
fn extract(package: &Path, out: &Path) -> Result<()> {
    if out.exists() {
        fs::remove_dir_all(out)?;
    }
    fs::create_dir_all(out)?;
    let name = package
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".tar.gz") {
        extract_tar_gz(package, out)?;
    } else {
        extract_zip(package, out)?;
    }
    if !out.join(EXE).is_file() {
        bail!("{}", tf!("发布包中缺少 {exe}", exe = EXE));
    }
    write_ready(out)
}

fn extract_zip(zip: &Path, out: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(zip)?)?;
    let mut entries = Vec::new();
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        let name = file
            .enclosed_name()
            .ok_or_else(|| anyhow!(tr("发布包中有不安全的路径")))?;
        entries.push((name, file.is_dir()));
    }
    let top = common_top(&entries);
    for (i, (name, is_dir)) in entries.iter().enumerate() {
        let rel = below_top(name, &top);
        if rel.as_os_str().is_empty() {
            continue;
        }
        let path = out.join(rel);
        if *is_dir {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = archive.by_index(i)?;
        io::copy(&mut file, &mut File::create(&path)?)?;
    }
    Ok(())
}

/// Linux 的发布包。只解普通文件和文件夹，带链接、`..`、绝对路径的不解；
/// 文件的权限（可执行）照包里记的。
fn extract_tar_gz(package: &Path, out: &Path) -> Result<()> {
    let open = || -> Result<tar::Archive<flate2::read::GzDecoder<File>>> {
        let file = File::open(package)?;
        Ok(tar::Archive::new(flate2::read::GzDecoder::new(file)))
    };
    // 先过一遍名字，看最外层的文件夹是哪个
    let mut entries = Vec::new();
    for entry in open()?.entries()? {
        if let Some(found) = tar_entry(&entry?)? {
            entries.push(found);
        }
    }
    let top = common_top(&entries);
    for entry in open()?.entries()? {
        let mut entry = entry?;
        let Some((name, is_dir)) = tar_entry(&entry)? else {
            continue;
        };
        let rel = below_top(&name, &top);
        if rel.as_os_str().is_empty() {
            continue;
        }
        let path = out.join(rel);
        if is_dir {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        entry.unpack(&path)?;
    }
    Ok(())
}

/// tar 里的一条：普通文件、文件夹返回（路径，是不是文件夹）；只带说明的（pax 头）、`./` 跳过；
/// 链接、设备、不安全的路径报错。
fn tar_entry<R: Read>(entry: &tar::Entry<R>) -> Result<Option<(PathBuf, bool)>> {
    use std::path::Component;
    use tar::EntryType;
    let is_dir = match entry.header().entry_type() {
        EntryType::Regular | EntryType::Continuous => false,
        EntryType::Directory => true,
        EntryType::XGlobalHeader | EntryType::XHeader => return Ok(None),
        _ => bail!(tr("发布包中有不安全的路径")),
    };
    let mut clean = PathBuf::new();
    for part in entry.path()?.components() {
        match part {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => bail!(tr("发布包中有不安全的路径")),
        }
    }
    Ok((!clean.as_os_str().is_empty()).then_some((clean, is_dir)))
}

/// 去掉最外层的文件夹以后的路径。
fn below_top<'a>(name: &'a Path, top: &Option<PathBuf>) -> &'a Path {
    match top {
        Some(top) => name.strip_prefix(top).unwrap_or(name),
        None => name,
    }
}

/// 所有条目都在同一个最外层文件夹里：返回它。
fn common_top(entries: &[(PathBuf, bool)]) -> Option<PathBuf> {
    let first = entries.first()?.0.components().next()?;
    let top = PathBuf::from(first.as_os_str());
    entries
        .iter()
        .all(|(name, is_dir)| name.starts_with(&top) && (name != &top || *is_dir))
        .then_some(top)
}

// ---------- 换上 ----------

/// 换上暂存目录里的新版本，打开新的 Kuai。成功后调用方马上退出。
fn install_and_launch(staging: &Path, carry: &Carry) -> Result<()> {
    verify_staged(staging)?;
    let setup = staging.join(SETUP_EXE);
    if setup.is_file() {
        return run_setup(&setup, carry);
    }
    let appimage = staging.join(APPIMAGE_FILE);
    if appimage.is_file() {
        let file = replace_appimage(&appimage)?;
        let _ = fs::remove_dir_all(staging);
        return relaunch(&file, carry.minimized);
    }
    let exe = install(staging)?;
    relaunch(&exe, carry.minimized)
}

/// 拉起新版本时要带过去的。启动时换上新版本的，开机自启的最小化和要打开的目录照样带上
/// （原来都丢了：开机自启弹出窗口，命令行给的目录不打开）；人点「重启」的用默认值。
#[derive(Default)]
struct Carry {
    minimized: bool,
    open: Option<String>,
}

/// 提权以后跑的（`$1` 是暂存的 .deb，`$2` 是它该有的 SHA-256）：先拷进只有 root 能写的临时
/// 文件夹，对过校验值再装，装完删掉。暂存目录这个用户能写，等认证的时候被换掉的话对不上，不装
/// （退出码 3）。原来在普通进程里对过就按路径交给 apt，装的未必是对过的那份。没有 apt 的用
/// dpkg；降级（发版撤回时）也照装。
const DEB_SCRIPT: &str = r#"set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cp -- "$1" "$dir/kuai.deb"
actual=$(sha256sum -- "$dir/kuai.deb" | cut -d ' ' -f 1)
[ "$actual" = "$2" ] || exit 3
if [ -x /usr/bin/apt-get ]; then
  /usr/bin/apt-get install -y --allow-downgrades "$dir/kuai.deb"
else
  /usr/bin/dpkg -i "$dir/kuai.deb"
fi
"#;

/// .deb 装的：经 pkexec 装下好的包（弹系统的管理员认证，等它装完），见 [`DEB_SCRIPT`]。`digest`
/// 是 GitHub 给这个附件记的 SHA-256。
fn install_deb(deb: &Path, digest: &str) -> Result<()> {
    if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(tr("GitHub 未提供文件校验值"));
    }
    let output = std::process::Command::new("pkexec")
        .args(["/bin/sh", "-c", DEB_SCRIPT, "kuai-update"])
        .arg(deb)
        .arg(digest.to_ascii_lowercase())
        .stdin(std::process::Stdio::null())
        .output();
    // 精简的桌面上可能没装（.deb 只是推荐装 pkexec）：说清楚怎么手动装
    let output = match output {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            bail!(tr(
                "未找到 pkexec。请从下载页下载 .deb，再用 sudo apt install 安装。"
            ))
        }
        other => other.context(tr("无法启动 pkexec"))?,
    };
    match output.status.code() {
        Some(0) => Ok(()),
        // pkexec：126 是没授权（点了取消），127 是认证没通过
        Some(126 | 127) => bail!(tr("未获得管理员授权")),
        Some(3) => bail!(tr("暂存版本校验未通过，请重新下载")),
        _ => {
            let text = String::from_utf8_lossy(&output.stderr);
            let last = text.lines().rev().find(|line| !line.trim().is_empty());
            bail!("{}", last.unwrap_or("").trim())
        }
    }
}

/// AppImage：把启动的那个 .AppImage 文件换成新的（先写在它旁边，再改名盖过去：正在运行的那份
/// 已经挂出来了，盖掉不碍事）。返回那个文件。
fn replace_appimage(staged: &Path) -> Result<PathBuf> {
    let file = fr_ui::packaging::appimage()
        .context(tr("未找到程序目录"))?
        .to_path_buf();
    let name = file.file_name().context(tr("未找到程序目录"))?;
    // 名字每次不一样、只新建（见 [`writable`]）：原来是固定的名字，已有的同名文件、链接会被盖掉、跟过去
    let partial = file.with_file_name(unique_name(&format!(
        ".{}.kuai-update",
        name.to_string_lossy()
    )));
    let written = write_new(staged, &partial).and_then(|out| executable(&out));
    if let Err(err) = written {
        let _ = fs::remove_file(&partial);
        return Err(err).with_context(|| tf!("无法替换 {path}", path = file.display()));
    }
    fs::rename(&partial, &file)
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })
        .with_context(|| tf!("无法替换 {path}", path = file.display()))?;
    let _ = fs::write(own_dir().join(DONE_MARK), env!("CARGO_PKG_VERSION"));
    Ok(file)
}

/// 安装版：在后台跑新的安装程序，不弹向导。它先等这个进程退出（`/waitpid`），装到这份 Kuai
/// 所在的文件夹，装好后打开新的 Kuai（`/relaunch`），见 `tools/installer/kuai.iss`。
/// 没装上的话新的 Kuai 不会打开；下次启动时读到记号里还是自己的版本号，就知道没装上。
fn run_setup(setup: &Path, carry: &Carry) -> Result<()> {
    let exe = fr_core::exe::path()?;
    let dir = exe.parent().context(tr("未找到程序目录"))?;
    let dir = dir.to_string_lossy();
    let dir = dir.strip_prefix(r"\\?\").unwrap_or(&dir);
    let _ = fs::write(own_dir().join(DONE_MARK), env!("CARGO_PKG_VERSION"));
    let mut command = std::process::Command::new(setup);
    command.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/relaunch=1",
    ]);
    // 带空格的路径照 Inno Setup 文档写成 /DIR="…"（交给 arg 的话整个参数外面加引号，成了
    // "/DIR=…"；Inno 解析时也会去掉，但不是文档写的格式）。Windows 路径里不会有引号
    let log = own_dir().join(SETUP_LOG);
    raw_switch(&mut command, "DIR", dir);
    raw_switch(&mut command, "LOG", &log.to_string_lossy());
    // 装好后拉起新的 Kuai 时带上（见 kuai.iss 的 RelaunchParams）
    if carry.minimized {
        command.arg("/minimized=1");
    }
    if let Some(open) = &carry.open {
        raw_switch(&mut command, "open", open);
    }
    command
        .arg(format!("/waitpid={}", std::process::id()))
        .spawn()
        .context(tr("无法启动安装程序"))?;
    Ok(())
}

/// 给安装程序加一个 `/名字="值"` 的开关。
fn raw_switch(command: &mut std::process::Command, name: &str, value: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.raw_arg(format!("/{name}=\"{value}\""));
    }
    #[cfg(not(windows))]
    command.arg(format!("/{name}={value}"));
}

/// 解压版：把暂存目录里的新版本换到程序所在的文件夹，别的文件先换（[`swap_in`]），程序（[`EXE`]）
/// 最后换；哪一步没成，换过的都换回去。返回 exe 的路径（已经是新版本了）。调用方先核对过暂存目录
/// （[`verify_staged`]）。
fn install(staging: &Path) -> Result<PathBuf> {
    let exe = fr_core::exe::path()?;
    let dir = exe.parent().context(tr("未找到程序目录"))?;
    let swap = swap_in(staging, dir)?;
    if let Err(err) = self_replace::self_replace(staging.join(EXE)) {
        let err = anyhow::Error::new(err).context(tf!("无法替换 {path}", path = EXE));
        return Err(match swap.undo() {
            Ok(()) => err,
            Err(undo) => undo.context(format!("{err:#}")),
        });
    }
    swap.finish();
    let _ = fs::write(own_dir().join(DONE_MARK), env!("CARGO_PKG_VERSION"));
    // 换上了就删掉：万一新程序报的版本号不比现在新（发版时标签打错），启动时也不会一遍遍地换
    let _ = fs::remove_dir_all(staging);
    Ok(exe)
}

/// 解压版换文件的记录。换下来的原文件挪进程序文件夹里的 `.kuai-update-old-<进程号>`（在同一个盘上，
/// 挪就是改名；Windows 上正在运行的程序也挪得动），哪一步没成就照着挪回去（[`Swap::undo`]）。原来是
/// 直接覆盖：盘满了这类错误会留下半套新、半套旧（随包的 kuaid 可能只写了一半），也换不回去。
struct Swap {
    dir: PathBuf,
    backup: PathBuf,
    /// 换过的：相对路径、原来有没有这个文件，按换的先后
    done: Vec<(PathBuf, bool)>,
    /// 为放新文件新建的文件夹，按建的先后
    made: Vec<PathBuf>,
}

impl Swap {
    /// 换上一个文件：新的先拷成旁边一个新名字的文件，原来的挪开，再改名换上。
    fn put(&mut self, staging: &Path, rel: &Path) -> Result<()> {
        let target = self.dir.join(rel);
        let fail = || tf!("无法替换 {path}", path = target.display());
        let parent = target.parent().context(tr("未找到程序目录"))?;
        let mut missing = Vec::new();
        let mut at = Some(parent);
        while let Some(dir) = at.filter(|dir| !dir.exists()) {
            missing.push(dir.to_path_buf());
            at = dir.parent();
        }
        for dir in missing.into_iter().rev() {
            fs::create_dir(&dir).with_context(fail)?;
            self.made.push(dir);
        }
        let name = target.file_name().context(tr("未找到程序目录"))?;
        let fresh = target.with_file_name(unique_name(&format!(
            ".{}.kuai-new",
            name.to_string_lossy()
        )));
        let source = staging.join(rel);
        let written = write_new(&source, &fresh).and_then(|out| {
            out.set_permissions(fs::metadata(&source)?.permissions())?;
            Ok(())
        });
        if let Err(err) = written {
            let _ = fs::remove_file(&fresh);
            return Err(err).with_context(fail);
        }
        let had = fs::symlink_metadata(&target).is_ok();
        if had {
            let old = self.backup.join(rel);
            let moved = old
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(&target, &old));
            if let Err(err) = moved {
                let _ = fs::remove_file(&fresh);
                return Err(err).with_context(fail);
            }
        }
        self.done.push((rel.to_path_buf(), had));
        if let Err(err) = fs::rename(&fresh, &target) {
            let _ = fs::remove_file(&fresh);
            return Err(err).with_context(fail);
        }
        Ok(())
    }

    /// 没换成：换过的挪回去，新建的文件夹删掉。有原文件没挪回去时备份不删：改成启动时不清理的
    /// 名字（[`KEPT_PREFIX`]）留着，报错里写明在哪。原来不管挪没挪回去都删掉整个备份。
    fn undo(self) -> Result<()> {
        let mut failed = Vec::new();
        for (rel, had) in self.done.iter().rev() {
            let target = self.dir.join(rel);
            let removed = !matches!(
                fs::remove_file(&target),
                Err(err) if err.kind() != std::io::ErrorKind::NotFound
            );
            if *had && !(removed && fs::rename(self.backup.join(rel), &target).is_ok()) {
                failed.push(rel.display().to_string());
            }
        }
        for dir in self.made.iter().rev() {
            let _ = fs::remove_dir(dir);
        }
        if failed.is_empty() {
            let _ = fs::remove_dir_all(&self.backup);
            return Ok(());
        }
        let kept = self.dir.join(unique_name(KEPT_PREFIX));
        let backup = if fs::rename(&self.backup, &kept).is_ok() {
            kept
        } else {
            self.backup.clone()
        };
        anyhow::bail!(tf!(
            "无法还原 {files}，原文件保存在 {path}",
            files = failed.join("、"),
            path = backup.display()
        ))
    }

    /// 都换好了：换下来的删掉（Windows 上正在运行的删不掉，升级后启动时再删，见
    /// [`remove_obsolete_files`]）。
    fn finish(self) {
        let _ = fs::remove_dir_all(&self.backup);
    }
}

/// 把暂存目录里程序、就绪记号以外的文件换进 `dir`（按路径的先后一个个换）。没成就把换过的换回去，
/// 返回错误。
fn swap_in(staging: &Path, dir: &Path) -> Result<Swap> {
    fn walk(root: &Path, from: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                walk(root, &path, out)?;
                continue;
            }
            let rel = path.strip_prefix(root)?.to_path_buf();
            if rel != Path::new(EXE) && rel != Path::new(READY_MARK) {
                out.push(rel);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(staging, staging, &mut files)?;
    files.sort();
    let mut swap = Swap {
        dir: dir.to_path_buf(),
        backup: dir.join(format!("{OLD_PREFIX}{}", std::process::id())),
        done: Vec::new(),
        made: Vec::new(),
    };
    for rel in &files {
        if let Err(err) = swap.put(staging, rel) {
            return Err(match swap.undo() {
                Ok(()) => err,
                Err(undo) => undo.context(format!("{err:#}")),
            });
        }
    }
    Ok(swap)
}

/// 拉起新的 Kuai，参数照旧。开机自启带的「最小化」只在 `keep_minimized` 时带（启动时换上新版本
/// 的）；人点「重启」的不带：人正看着呢。
/// 只运行一个 Kuai（`instance.rs`）：新的先等这个进程退出再启动，不然会把自己交给正在退出的这个。
fn relaunch(exe: &Path, keep_minimized: bool) -> Result<()> {
    let args = std::env::args_os().skip(1).filter(|arg| {
        let arg = arg.to_string_lossy();
        (keep_minimized || arg != fr_ui::autostart::MINIMIZED_FLAG)
            && !arg.starts_with(fr_ui::instance::WAIT_PID_FLAG)
    });
    std::process::Command::new(exe)
        .args(args)
        .arg(format!(
            "{}{}",
            fr_ui::instance::WAIT_PID_FLAG,
            std::process::id()
        ))
        .spawn()
        .context(tr("无法启动新版本"))?;
    Ok(())
}

/// 暂存好了的版本里最新的那个。
fn newest_staged() -> Option<Version> {
    fs::read_dir(own_dir())
        .ok()?
        .flatten()
        .filter(|entry| entry.path().join(READY_MARK).is_file())
        .filter_map(|entry| Version::parse(&entry.file_name().to_string_lossy()).ok())
        .max()
}

/// 记号里的版本号：换之前的版本。1.23 及以前写在 [`update_dir`] 里（不分是哪一份 Kuai），从那些
/// 版本升上来的头一次启动去那里找。
fn peek_done_mark() -> Option<String> {
    [own_dir(), update_dir()].iter().find_map(|dir| {
        let from = fs::read_to_string(dir.join(DONE_MARK)).ok()?;
        Some(from.trim().to_string()).filter(|v| !v.is_empty())
    })
}

/// 刚升级完：读出原来的版本号，删掉记号。
fn take_done_mark() -> Option<String> {
    let from = peek_done_mark();
    let _ = fs::remove_file(own_dir().join(DONE_MARK));
    let _ = fs::remove_file(update_dir().join(DONE_MARK));
    from
}

/// 删掉所有暂存的版本（上次没装上，不再自动重试）。
fn discard_staged() {
    let Ok(entries) = fs::read_dir(own_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        if Version::parse(&entry.file_name().to_string_lossy()).is_ok() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// 旧版本装进程序文件夹、新版本不再带的文件。解压版换文件时只覆盖不删，而换文件的是旧版本的
/// 代码，所以由升级后的新版本在启动时删（[`remove_obsolete_files`]）；安装版另由 kuai.iss 的
/// `[InstallDelete]` 删，.deb 由 dpkg 删
const OBSOLETE_FILES: &[&str] = &[
    // 1.23.0 及以前是 MIT 或 Apache-2.0 双许可，之后改成 GPL-3.0（LICENSE）
    "LICENSE-MIT",
    "LICENSE-APACHE",
];

/// 升级完了：删掉程序文件夹里旧版本留下的 [`OBSOLETE_FILES`]。文件夹不可写（.deb 装在 /opt、
/// AppImage 是只读挂载）时删不掉也不要紧，那两种本来就不会留下
fn remove_obsolete_files() {
    let Some(dir) = fr_core::exe::path()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    else {
        return;
    };
    for name in OBSOLETE_FILES {
        let _ = fs::remove_file(dir.join(name));
    }
    // 解压版换文件时挪开的旧文件（[`Swap`]）：换的时候正在运行、删不掉的留到了现在
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(OLD_PREFIX) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// 升级完了：删掉不比现在新的暂存目录和下了一半的文件（1.23 及以前直接放在 [`update_dir`] 里的
/// 也删；别的那几份 Kuai 自己的目录名字不是版本号，不动）。
fn clean_old_downloads() {
    let current = current_version();
    for dir in [own_dir(), update_dir()] {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let old = Version::parse(&name).is_ok_and(|v| v <= current);
            if old || name.starts_with(WORK_PREFIX) {
                let _ = fs::remove_dir_all(entry.path());
            } else if name.ends_with(".part") || name.ends_with(".zip") || name.ends_with(".tar.gz")
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    // 不能 `use super::*`：gpui_kit 里也有个叫 test 的属性宏，会盖住标准库的 #[test]
    use super::{Asset, Problem, Release, Stage, after_check, newest, since};
    use super::{CHECK_EVERY, wait_before_next};
    use super::{
        EXE, GhAsset, GhRelease, KEPT_PREFIX, Kind, PACKAGE_SUFFIX, READY_MARK, SETUP_EXE, Swap,
        Version, common_top, extract, install_tag, stage_single, swap_in, verify_staged, writable,
    };
    use super::{UpdateChannel, in_chinese, parse_release, plain};
    use std::fs::{self, File};
    use std::io::Write as _;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime};

    const STABLE: UpdateChannel = UpdateChannel::Stable;

    fn gh(tag: &str, assets: &[(&str, Option<&str>)]) -> GhRelease {
        GhRelease {
            tag_name: tag.into(),
            body: Some("新版本\n\n- **点一下升级**：见 [说明](https://x)\n* 修了 `kuaid` 的问题\n  - 缩进的不算\n正文".into()),
            published_at: Some("2026-11-20T08:00:00Z".into()),
            draft: false,
            prerelease: false,
            assets: assets
                .iter()
                .map(|(name, digest)| GhAsset {
                    name: (*name).into(),
                    browser_download_url: format!("https://github.com/x/{name}"),
                    size: 10,
                    digest: digest.map(Into::into),
                })
                .collect(),
        }
    }

    #[test]
    fn 没问成的过一会儿再试() {
        assert_eq!(wait_before_next(0), CHECK_EVERY);
        assert_eq!(wait_before_next(1), Duration::from_secs(60));
        assert_eq!(wait_before_next(3), Duration::from_secs(15 * 60));
        // 再多也是每小时一次，不会比正常的间隔还久
        assert_eq!(wait_before_next(4), Duration::from_secs(60 * 60));
        assert_eq!(wait_before_next(99), Duration::from_secs(60 * 60));
        assert!(wait_before_next(99) < CHECK_EVERY);
    }

    /// 这个平台的发布包的名字
    fn package(version: &str) -> String {
        format!("kuai-{version}{PACKAGE_SUFFIX}")
    }

    #[test]
    fn 中文的发布说明_取到了才换() {
        let name = package("3.6.0");
        let assets = [("release-notes.zh-CN.md", None), (name.as_str(), None)];
        let mut release = parse_release(gh("v3.6.0", &assets), Kind::Portable, STABLE).unwrap();
        assert_eq!(
            release.chinese.as_deref(),
            Some("https://github.com/x/release-notes.zh-CN.md")
        );
        let english = release.notes.clone();
        in_chinese(&mut release, "Not Found");
        assert_eq!(release.notes, english);
        in_chinese(&mut release, "- 新增 `kuai task stop`\n- 安卓：修复\n");
        assert_eq!(release.notes, ["新增 kuai task stop", "安卓：修复"]);
    }

    #[test]
    fn 认出发布包和校验值() {
        let name = package("1.8.0");
        let release = parse_release(
            gh(
                "v1.8.0",
                &[("notes.txt", None), (&name, Some("sha256:ABCD"))],
            ),
            Kind::Portable,
            STABLE,
        )
        .unwrap();
        assert_eq!(release.version, Version::new(1, 8, 0));
        assert_eq!(release.asset.name, name);
        assert_eq!(release.asset.sha256.as_deref(), Some("abcd"));
        assert_eq!(release.date.as_deref(), Some("2026-11-20"));
        assert_eq!(release.notes, ["点一下升级：见 说明", "修了 kuaid 的问题"]);
        assert_eq!(release.chinese, None);
        assert_eq!(
            release.page(),
            "https://github.com/finmoor/kuai/releases/tag/v1.8.0"
        );
    }

    #[test]
    fn 安装版要安装程序_解压版要zip() {
        let zip = package("1.8.0");
        let both = || {
            gh(
                "v1.8.0",
                &[
                    (&zip, Some("sha256:aa")),
                    ("kuai-1.8.0-windows-x64-setup.exe", Some("sha256:bb")),
                ],
            )
        };
        let installed = parse_release(both(), Kind::Installed, STABLE).unwrap();
        assert_eq!(installed.asset.name, "kuai-1.8.0-windows-x64-setup.exe");
        assert_eq!(installed.asset.sha256.as_deref(), Some("bb"));
        let portable = parse_release(both(), Kind::Portable, STABLE).unwrap();
        assert_eq!(portable.asset.name, zip);
        // 安装版遇到只有 zip 的版本：退回 zip
        let zip_only = gh("v1.8.0", &[(&zip, None)]);
        let fallback = parse_release(zip_only, Kind::Installed, STABLE).unwrap();
        assert_eq!(fallback.asset.name, zip);
        // 解压版遇到只有安装程序的版本：当作没有
        let setup_only = gh("v1.8.0", &[("kuai-1.8.0-windows-x64-setup.exe", None)]);
        assert!(parse_release(setup_only, Kind::Portable, STABLE).is_none());
    }

    /// 带着这个平台发布包的版本
    fn desktop(version: &str) -> GhRelease {
        gh(
            &format!("v{version}"),
            &[(&package(version), Some("sha256:aa"))],
        )
    }

    fn release(version: &str) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            date: None,
            notes: Vec::new(),
            chinese: None,
            asset: Asset {
                name: package(version),
                url: String::new(),
                size: 10,
                sha256: None,
            },
        }
    }

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn 版本号按数字比_两位数的次版本号也对() {
        // 按字符串比的话 "2.10.0" < "2.7.0"、"2.10.0" < "2.9.0"
        assert!(version("2.10.0") > version("2.9.0"));
        assert!(version("2.10.0") > version("2.7.0"));
        assert!(version("2.10.1") > version("2.10.0"));
        assert!(version("10.0.0") > version("9.99.99"));
        assert!(version("2.9.10") > version("2.9.9"));
        let parsed = parse_release(desktop("2.10.0"), Kind::Portable, STABLE).unwrap();
        assert_eq!(parsed.version, Version::new(2, 10, 0));
    }

    #[test]
    fn 一串发布里取版本号最大的() {
        // GitHub 列出来的顺序按建的时间，不是按版本号
        let list = vec![
            desktop("2.9.0"),
            desktop("2.10.0"),
            desktop("2.7.0"),
            gh("android-v0.1.0", &[("kuai-android-0.1.0.apk", None)]),
        ];
        let best = newest(list, Kind::Portable, STABLE).unwrap();
        assert_eq!(best.version, Version::new(2, 10, 0));
        // 安卓版的、预发布的、草稿都不算
        let mut pre = desktop("2.11.0");
        pre.prerelease = true;
        let mut draft = desktop("2.12.0");
        draft.draft = true;
        let android = gh("android-v9.0.0", &[("kuai-android-9.0.0.apk", None)]);
        let best = newest(
            vec![pre, draft, android, desktop("2.10.1")],
            Kind::Portable,
            STABLE,
        );
        assert_eq!(best.unwrap().version, Version::new(2, 10, 1));
        assert!(newest(Vec::new(), Kind::Portable, STABLE).is_none());
    }

    #[test]
    fn 预览版只给预览通道_正式版出来了两条通道都给() {
        let preview = |version: &str| {
            let mut release = desktop(version);
            release.prerelease = true;
            release
        };
        let pick = |list: Vec<GhRelease>, channel| {
            newest(list, Kind::Portable, channel).map(|release| release.version.to_string())
        };
        let before = || {
            vec![
                preview("2.25.0-preview.10"),
                preview("2.25.0-preview.9"),
                desktop("2.24.1"),
            ]
        };
        let got = |channel| pick(before(), channel);
        assert_eq!(got(STABLE).as_deref(), Some("2.24.1"));
        assert_eq!(
            got(UpdateChannel::Preview).as_deref(),
            Some("2.25.0-preview.10")
        );
        let after = || {
            let mut list = before();
            list.push(desktop("2.25.0"));
            list
        };
        assert_eq!(pick(after(), STABLE).as_deref(), Some("2.25.0"));
        assert_eq!(
            pick(after(), UpdateChannel::Preview).as_deref(),
            Some("2.25.0")
        );
        // 漏标了 Pre-release 的预览版，正式通道也不要
        let unmarked = vec![desktop("2.25.0-preview.11"), desktop("2.24.1")];
        assert_eq!(pick(unmarked, STABLE).as_deref(), Some("2.24.1"));
    }

    #[test]
    fn 下好了旧的_又出了新的_丢掉旧的提示新的() {
        let mut stage = Stage::Ready(release("2.7.0"));
        let old = after_check(&mut stage, Some(release("2.10.0")), false, false);
        assert_eq!(old, Some(version("2.7.0")));
        assert!(matches!(&stage, Stage::Available(r) if r.version == version("2.10.0")));
        // 新的也下好了：直接等重启
        let mut stage = Stage::Ready(release("2.9.0"));
        let old = after_check(&mut stage, Some(release("2.10.0")), true, false);
        assert_eq!(old, Some(version("2.9.0")));
        assert!(matches!(&stage, Stage::Ready(r) if r.version == version("2.10.0")));
    }

    #[test]
    fn 下好了的就是最新的_照旧等重启() {
        for newer in [Some(release("2.10.0")), Some(release("2.9.0")), None] {
            let mut stage = Stage::Ready(release("2.10.0"));
            assert_eq!(after_check(&mut stage, newer, false, true), None);
            assert!(matches!(&stage, Stage::Ready(r) if r.version == version("2.10.0")));
        }
    }

    #[test]
    fn 提示着旧的_问到新的就换成新的() {
        let mut stage = Stage::Available(release("2.7.0"));
        assert_eq!(
            after_check(&mut stage, Some(release("2.10.0")), false, false),
            None
        );
        assert!(matches!(&stage, Stage::Available(r) if r.version == version("2.10.0")));
        // 问到已经下好了的
        let mut stage = Stage::Idle;
        after_check(&mut stage, Some(release("2.10.0")), true, false);
        assert!(matches!(&stage, Stage::Ready(r) if r.version == version("2.10.0")));
        // 没有比自己新的
        let mut stage = Stage::Available(release("2.7.0"));
        after_check(&mut stage, None, false, false);
        assert!(matches!(stage, Stage::Idle));
    }

    #[test]
    fn 上次没装上的_自动检查只补上版本() {
        let failed = || Stage::Failed {
            release: None,
            problem: Problem::Install("x".into()),
        };
        let mut stage = failed();
        after_check(&mut stage, Some(release("2.10.0")), false, false);
        assert!(matches!(
            &stage,
            Stage::Failed { release: Some(r), problem: Problem::Install(_) }
                if r.version == version("2.10.0")
        ));
        // 手动检查的照常提示
        let mut stage = failed();
        after_check(&mut stage, Some(release("2.10.0")), false, true);
        assert!(matches!(&stage, Stage::Available(_)));
    }

    #[test]
    fn 时钟往回调了_当作过了很久() {
        let future = SystemTime::now() + Duration::from_secs(3600);
        assert!(since(future) >= CHECK_EVERY);
        let past = SystemTime::now() - Duration::from_secs(10);
        assert!(since(past) >= Duration::from_secs(10));
        assert!(since(past) < Duration::from_secs(60));
    }

    #[test]
    fn 只认这个平台的发布包() {
        let assets = [
            ("kuai-1.8.0-windows-x64-setup.exe", None),
            ("kuai-1.8.0-windows-x64.zip", None),
            ("kuai-1.8.0-linux-x64.tar.gz", None),
        ];
        let release = parse_release(gh("v1.8.0", &assets), Kind::Portable, STABLE).unwrap();
        assert_eq!(release.asset.name, package("1.8.0"));
        // 只发了别的平台的：当作没有
        let other = match cfg!(windows) {
            true => "kuai-1.8.0-linux-x64.tar.gz",
            false => "kuai-1.8.0-windows-x64.zip",
        };
        assert!(parse_release(gh("v1.8.0", &[(other, None)]), Kind::Portable, STABLE).is_none());
    }

    #[test]
    fn 没有发布包或者版本号不对就当没有() {
        let portable = |release| parse_release(release, Kind::Portable, STABLE);
        assert!(portable(gh("v1.8.0", &[("source.zip", None)])).is_none());
        assert!(portable(gh("nightly", &[(&package("x"), None)])).is_none());
        let mut pre = gh("v1.9.0-beta.1", &[(&package("1.9.0"), None)]);
        pre.prerelease = true;
        assert!(portable(pre).is_none());
    }

    #[test]
    fn 去掉_markdown_记号() {
        assert_eq!(
            plain("看 [这里](http://a) 和 [那里](http://b)。"),
            "看 这里 和 那里。"
        );
        assert_eq!(plain("[没闭合的方括号"), "[没闭合的方括号");
        assert_eq!(plain("a) [b](c"), "a) [b](c");
    }

    #[test]
    fn 最外层的文件夹() {
        let e = |p: &str, d: bool| (PathBuf::from(p), d);
        let entries = [
            e("Kuai/", true),
            e("Kuai/kuai.exe", false),
            e("Kuai/kuaid/x/kuaid", false),
        ];
        assert_eq!(common_top(&entries), Some(PathBuf::from("Kuai")));
        let flat = [e("kuai.exe", false), e("kuaid/x/kuaid", false)];
        assert_eq!(common_top(&flat), None);
    }

    #[test]
    fn 解压和换文件() {
        let root = std::env::temp_dir().join(format!("kuai-update-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // 和 tools/package.ps1 打的一样：最外层一个 Kuai 文件夹
        let zip_path = root.join("kuai-9.9.9-windows-x64.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file(format!("Kuai/{EXE}"), options).unwrap();
            zip.write_all(b"new exe").unwrap();
            zip.start_file("Kuai/kuaid/x86_64-unknown-linux-musl/kuaid", options)
                .unwrap();
            zip.write_all(b"new kuaid").unwrap();
            zip.finish().unwrap();
        }
        let staging = root.join("9.9.9");
        extract(&zip_path, &staging).unwrap();
        assert_eq!(fs::read(staging.join(EXE)).unwrap(), b"new exe");
        assert!(staging.join(READY_MARK).is_file());
        verify_staged(&staging).unwrap();

        // 别的文件覆盖到安装目录，程序和记号不动（程序由 self-replace 换）
        let installed = root.join("installed");
        fs::create_dir_all(installed.join("kuaid/x86_64-unknown-linux-musl")).unwrap();
        fs::write(installed.join(EXE), b"old exe").unwrap();
        fs::write(
            installed.join("kuaid/x86_64-unknown-linux-musl/kuaid"),
            b"old",
        )
        .unwrap();
        swap_in(&staging, &installed).unwrap().finish();
        let kuaid = installed.join("kuaid/x86_64-unknown-linux-musl/kuaid");
        assert_eq!(fs::read(kuaid).unwrap(), b"new kuaid");
        assert_eq!(fs::read(installed.join(EXE)).unwrap(), b"old exe");
        assert!(!installed.join(READY_MARK).exists());
        // 换下来的旧文件、临时文件都不留
        let left: Vec<String> = fs::read_dir(&installed)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 换文件中途没成_换过的都换回去() {
        let root = std::env::temp_dir().join(format!("kuai-swap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (staging, installed) = (root.join("staging"), root.join("installed"));
        fs::create_dir_all(staging.join("b")).unwrap();
        fs::write(staging.join("a"), b"new a").unwrap();
        fs::write(staging.join("b/c"), b"new c").unwrap();
        fs::write(staging.join("new-only"), b"new").unwrap();
        fs::create_dir_all(&installed).unwrap();
        fs::write(installed.join("a"), b"old a").unwrap();
        // b 在程序文件夹里是个文件：b/c 放不进去
        fs::write(installed.join("b"), b"old b").unwrap();
        assert!(swap_in(&staging, &installed).is_err());
        assert_eq!(fs::read(installed.join("a")).unwrap(), b"old a");
        assert_eq!(fs::read(installed.join("b")).unwrap(), b"old b");
        let mut left: Vec<String> = fs::read_dir(&installed)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["a", "b"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 还原没成_备份留着() {
        let root = std::env::temp_dir().join(format!("kuai-undo-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join("installed");
        let backup = dir.join(".kuai-update-old-1");
        fs::create_dir_all(&backup).unwrap();
        // a 换上了新的、原来的在备份里；b 的位置上是个删不掉的文件夹，原来的挪不回去
        fs::write(dir.join("a"), b"new a").unwrap();
        fs::write(backup.join("a"), b"old a").unwrap();
        fs::create_dir_all(dir.join("b/x")).unwrap();
        fs::write(backup.join("b"), b"old b").unwrap();
        let swap = Swap {
            dir: dir.clone(),
            backup: backup.clone(),
            done: vec![("a".into(), true), ("b".into(), true)],
            made: Vec::new(),
        };
        assert!(swap.undo().is_err());
        assert_eq!(fs::read(dir.join("a")).unwrap(), b"old a");
        // 备份换成启动时不清理的名字留着，b 原来的还在里面
        assert!(!backup.exists());
        let kept: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(KEPT_PREFIX))
            .map(|entry| entry.path())
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(fs::read(kept[0].join("b")).unwrap(), b"old b");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 试写不碰已有的同名文件() {
        let root = std::env::temp_dir().join(format!("kuai-probe-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join(".kuai-write-test"), b"keep").unwrap();
        assert!(writable(&root).is_ok());
        assert_eq!(fs::read(root.join(".kuai-write-test")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 各种装法各用各的目录() {
        assert_eq!(install_tag(Kind::Deb), "deb");
        let portable = install_tag(Kind::Portable);
        let installed = install_tag(Kind::Installed);
        assert!(portable.starts_with("portable-") && portable.len() == "portable-".len() + 8);
        assert_ne!(portable, installed);
        assert!(Version::parse(&portable).is_err());
    }

    /// 往 tar 里加一条：名字直接写进头里（`append_data` 不让写 `..`，测不了不安全的路径）
    fn tar_add(
        tar: &mut tar::Builder<impl std::io::Write>,
        name: &str,
        kind: tar::EntryType,
        mode: u32,
        data: &[u8],
    ) {
        let mut header = tar::Header::new_gnu();
        let field = &mut header.as_gnu_mut().unwrap().name;
        field[..name.len()].copy_from_slice(name.as_bytes());
        header.set_entry_type(kind);
        header.set_mode(mode);
        header.set_size(data.len() as u64);
        if kind == tar::EntryType::Symlink {
            header.set_link_name("/etc/passwd").unwrap();
        }
        header.set_cksum();
        tar.append(&header, data).unwrap();
    }

    /// tar 里的一条：名字、类型、权限、内容
    type TarItem<'a> = (&'a str, tar::EntryType, u32, &'a [u8]);

    fn tar_gz(path: &std::path::Path, entries: &[TarItem]) {
        let gz = flate2::write::GzEncoder::new(
            File::create(path).unwrap(),
            flate2::Compression::default(),
        );
        let mut tar = tar::Builder::new(gz);
        for (name, kind, mode, data) in entries {
            tar_add(&mut tar, name, *kind, *mode, data);
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn 解压_tar_gz() {
        use tar::EntryType::{Directory, Regular};
        let root = std::env::temp_dir().join(format!("kuai-update-tar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        // 和 tools/package-linux.sh 打的一样：最外层一个 Kuai 文件夹，程序可执行
        let package = root.join("kuai-9.9.9-linux-x64.tar.gz");
        let exe = format!("Kuai/{EXE}");
        tar_gz(
            &package,
            &[
                ("Kuai/", Directory, 0o755, b""),
                (&exe, Regular, 0o755, b"new exe"),
                (
                    "Kuai/kuaid/x86_64-unknown-linux-musl/kuaid",
                    Regular,
                    0o755,
                    b"new kuaid",
                ),
                ("Kuai/README.txt", Regular, 0o644, b"readme"),
            ],
        );
        let staging = root.join("9.9.9");
        extract(&package, &staging).unwrap();
        assert_eq!(fs::read(staging.join(EXE)).unwrap(), b"new exe");
        assert_eq!(fs::read(staging.join("README.txt")).unwrap(), b"readme");
        let kuaid = staging.join("kuaid/x86_64-unknown-linux-musl/kuaid");
        assert_eq!(fs::read(&kuaid).unwrap(), b"new kuaid");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(staging.join(EXE)), 0o755);
            assert_eq!(mode(kuaid), 0o755);
            assert_eq!(mode(staging.join("README.txt")), 0o644);
        }
        verify_staged(&staging).unwrap();
        // 没带程序的不算
        let empty = root.join("kuai-0.0.0-linux-x64.tar.gz");
        tar_gz(&empty, &[("Kuai/README.txt", Regular, 0o644, b"x")]);
        assert!(extract(&empty, &root.join("empty")).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tar_gz_里的链接和不安全的路径不解() {
        use tar::EntryType::{Regular, Symlink};
        let root = std::env::temp_dir().join(format!("kuai-update-tarslip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let exe = format!("Kuai/{EXE}");
        let cases: [&[TarItem]; 3] = [
            &[
                (&exe, Regular, 0o755, b"x"),
                ("Kuai/../../evil.txt", Regular, 0o644, b"x"),
            ],
            &[
                (&exe, Regular, 0o755, b"x"),
                ("/tmp/evil.txt", Regular, 0o644, b"x"),
            ],
            &[
                (&exe, Regular, 0o755, b"x"),
                ("Kuai/link", Symlink, 0o777, b""),
            ],
        ];
        for (i, entries) in cases.iter().enumerate() {
            let package = root.join(format!("bad-{i}.tar.gz"));
            tar_gz(&package, entries);
            let out = root.join(format!("out-{i}"));
            assert!(extract(&package, &out).is_err(), "第 {i} 个");
            assert!(!out.join("link").exists());
        }
        assert!(!root.join("evil.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 换上之前核对暂存的文件() {
        let root = std::env::temp_dir().join(format!("kuai-update-verify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let downloaded = root.join("setup.part");
        fs::write(&downloaded, b"installer").unwrap();
        let staging = root.join("9.9.9");
        stage_single(&downloaded, &staging, SETUP_EXE).unwrap();
        verify_staged(&staging).unwrap();
        // 改了内容、多了文件、少了文件、记号是空的（旧版本留下的）都不换
        let setup = staging.join(super::SETUP_EXE);
        fs::write(&setup, b"tampered").unwrap();
        assert!(verify_staged(&staging).is_err());
        fs::write(&setup, b"installer").unwrap();
        fs::write(staging.join("extra.dll"), b"x").unwrap();
        assert!(verify_staged(&staging).is_err());
        fs::remove_file(staging.join("extra.dll")).unwrap();
        verify_staged(&staging).unwrap();
        fs::remove_file(&setup).unwrap();
        assert!(verify_staged(&staging).is_err());
        fs::write(staging.join(READY_MARK), b"").unwrap();
        assert!(verify_staged(&staging).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn 不安全的路径不解() {
        let root = std::env::temp_dir().join(format!("kuai-update-slip-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("bad.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
            let options = zip::write::SimpleFileOptions::default();
            zip.start_file("../evil.txt", options).unwrap();
            zip.write_all(b"x").unwrap();
            zip.finish().unwrap();
        }
        assert!(extract(&zip_path, &root.join("out")).is_err());
        assert!(!root.join("evil.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
