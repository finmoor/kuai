//! 叫插件做一件事（页面里的按钮和表单、菜单里的命令、点开的链接）：做得久的在界面上出一张卡片
//! （[`JobView`]），写做到哪了、能取消；做完回 [`WorkDone`]，界面照着复制、打开网址、跳过去、提示一句。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use fr_channel::{FormOwner, Work, WorkItem};
use fr_core::i18n::tr;
use fr_core::plugins::{Outcome, Progress};
use fr_core::protocol::{ApiError, ErrorCode};
use fr_front::view::ViewProgress;
use futures::StreamExt as _;
use tokio::sync::oneshot;

use crate::app::{Core, CoreError, Inner};
use crate::ssh::runtime;

/// 做了这么久还没完的才出卡片
const SLOW: Duration = Duration::from_millis(800);

/// 做的是什么：卡片上写的。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Job {
    pub(crate) name: String,
    /// 是哪个插件的；随 Kuai 提供的是空的，不写
    pub(crate) by: String,
}

/// 正在做的一件。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct JobView {
    /// 取消时用（[`Core::cancel_job`]）
    pub id: u64,
    pub name: String,
    pub by: String,
    /// 做到哪了；插件没报过的写「正在执行…」
    pub progress: ViewProgress,
}

/// 插件做完了回的：都可以没有。
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct WorkDone {
    /// 提示里写的（复制了什么也写在里面），空的不用提示
    pub note: String,
    pub url: String,
    /// `url` 是主机自己的地址：经主机转发到手机上打开
    pub local: bool,
    pub copy: String,
    /// 插进一个会话的输入框，不替用户按回车
    pub insert: Option<WorkInsert>,
    pub open: Option<WorkOpen>,
    /// 表单不收：字段的编号 → 原因
    pub errors: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkInsert {
    pub session: String,
    pub text: String,
}

/// 跳过去看哪一样。
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum WorkOpen {
    Session {
        session: String,
    },
    /// 主机上的完整路径
    File {
        path: String,
    },
    /// 插件的页面：`插件/编号`
    Page {
        key: String,
    },
}

impl From<Outcome> for WorkDone {
    fn from(done: Outcome) -> WorkDone {
        WorkDone {
            note: match done.copy.is_empty() {
                true => done.note(),
                // 复制了什么，安卓自己会提示
                false => done.message.trim().to_string(),
            },
            open: done.open.and_then(|open| {
                if !open.session.is_empty() {
                    Some(WorkOpen::Session {
                        session: open.session,
                    })
                } else if !open.file.is_empty() {
                    Some(WorkOpen::File { path: open.file })
                } else {
                    (!open.page.is_empty()).then_some(WorkOpen::Page { key: open.page })
                }
            }),
            insert: done.insert.map(|insert| WorkInsert {
                session: insert.session,
                text: insert.text,
            }),
            url: done.url,
            local: done.local,
            copy: done.copy,
            errors: done.errors.into_iter().collect(),
        }
    }
}

struct Running {
    id: u64,
    owner: FormOwner,
    job: Job,
    /// 做得久了：该出卡片了
    slow: bool,
    progress: Option<Progress>,
    stop: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct List {
    serial: u64,
    all: Vec<Running>,
    /// 正等着人填的（[`crate::asks`]）：弹着表单，不另出卡片
    asking: Vec<FormOwner>,
}

impl List {
    fn add(&mut self, owner: FormOwner, job: Job) -> (u64, oneshot::Receiver<()>) {
        self.serial += 1;
        let (stop, stopped) = oneshot::channel();
        self.all.push(Running {
            id: self.serial,
            owner,
            job,
            slow: false,
            progress: None,
            stop: Some(stop),
        });
        (self.serial, stopped)
    }

    fn at(&mut self, id: u64) -> Option<&mut Running> {
        self.all.iter_mut().find(|one| one.id == id)
    }

    /// 该出的卡片：先开始的在前。
    fn cards(&self) -> Vec<JobView> {
        (self.all.iter())
            .filter(|one| one.slow && !self.asking.contains(&one.owner))
            .map(|one| JobView {
                id: one.id,
                // 菜单、按钮上表示还要填的「…」不带
                name: one.job.name.trim_end_matches('…').to_string(),
                by: one.job.by.clone(),
                progress: match &one.progress {
                    Some(progress) => fr_front::view::progress(progress),
                    None => ViewProgress {
                        text: tr("正在执行…").to_string(),
                        ..ViewProgress::default()
                    },
                },
            })
            .collect()
    }
}

/// 正在做的各件，和上次交给界面的卡片。
#[derive(Default)]
pub(crate) struct Jobs {
    list: Mutex<List>,
    shown: Mutex<Vec<JobView>>,
}

impl Inner {
    /// 等插件做完 `job`：途中的进度写在卡片上。取消了的是空的。
    pub(crate) fn work(&self, job: Job, work: Work) -> Result<Option<WorkDone>, CoreError> {
        let done = runtime().block_on(self.follow_work(job, work))?;
        Ok(done.map(WorkDone::from))
    }

    async fn follow_work(&self, job: Job, mut work: Work) -> anyhow::Result<Option<Outcome>> {
        let (id, mut stopped) = self.jobs.list.lock().unwrap().add(work.owner, job);
        let slow = tokio::time::sleep(SLOW);
        tokio::pin!(slow);
        let mut quick = true;
        let got = loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break Ok(None),
                item = work.next() => match item {
                    Some(Ok(WorkItem::Progress(now))) => {
                        if let Some(one) = self.jobs.list.lock().unwrap().at(id) {
                            one.progress = Some(now);
                        }
                        self.publish_jobs();
                    }
                    Some(Ok(WorkItem::Done(value))) => {
                        break fr_channel::plugin_outcome(value).map(Some);
                    }
                    Some(Err(err)) if ApiError::code_of(&err) == Some(ErrorCode::Cancelled) => {
                        break Ok(None);
                    }
                    Some(Err(err)) => break Err(err),
                    None => break Err(anyhow::anyhow!(tr("主机连接已断开"))),
                },
                _ = &mut slow, if quick => {
                    quick = false;
                    if let Some(one) = self.jobs.list.lock().unwrap().at(id) {
                        one.slow = true;
                    }
                    self.publish_jobs();
                }
            }
        };
        // 取消了的：请求跟着丢弃，主机那边停下
        drop(work);
        (self.jobs.list.lock().unwrap().all).retain(|one| one.id != id);
        self.publish_jobs();
        got
    }

    /// 正等着人填的是哪几件。
    pub(crate) fn asking(&self, owners: Vec<FormOwner>) {
        self.jobs.list.lock().unwrap().asking = owners;
        self.publish_jobs();
    }

    /// 卡片变了就交给界面。
    fn publish_jobs(&self) {
        let mut shown = self.jobs.shown.lock().unwrap();
        let cards = self.jobs.list.lock().unwrap().cards();
        if *shown != cards {
            *shown = cards.clone();
            self.listener.jobs_changed(cards);
        }
    }
}

#[uniffi::export]
impl Core {
    /// 往会话 `session` 的终端里插一段字，不按回车（正显示着对话的由界面接在输入框的字后面）。
    pub fn insert_text(
        &self,
        host: String,
        session: String,
        text: String,
    ) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        Ok(runtime().block_on(conn.session_insert(&session, &text))?)
    }

    /// 取消正在做的一件。
    pub fn cancel_job(&self, id: u64) {
        let stop = (self.inner.jobs.list.lock().unwrap().at(id)).and_then(|one| one.stop.take());
        if let Some(stop) = stop {
            let _ = stop.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 做得久的才出卡片_没报进度的写正在执行() {
        let mut list = List::default();
        let job = |name: &str| Job {
            name: name.into(),
            by: "todo".into(),
        };
        let owner = |request| FormOwner { conn: 1, request };
        let (first, _keep) = list.add(owner(1), job("同步"));
        let (second, mut stopped) = list.add(owner(2), job("删除…"));
        assert!(list.cards().is_empty());
        list.at(second).unwrap().slow = true;
        list.at(first).unwrap().slow = true;
        list.at(second).unwrap().progress = Some(Progress {
            plugin: "todo".into(),
            text: "正在删除".into(),
            done: 3,
            total: 8,
        });
        let cards = list.cards();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].progress.text, "正在执行…");
        assert_eq!(cards[1].progress.count, "3 / 8");
        assert_eq!(cards[1].name, "删除");
        // 弹着表单等人填的那件不出
        list.asking = vec![owner(1)];
        assert_eq!(list.cards().len(), 1);
        let stop = list.at(second).unwrap().stop.take().unwrap();
        stop.send(()).unwrap();
        assert!(stopped.try_recv().is_ok());
    }

    #[test]
    fn 做完了回的() {
        let done = WorkDone::from(Outcome {
            message: " 已创建 ".into(),
            copy: "abc".into(),
            open: Some(fr_core::plugins::Open {
                file: "/work/a.md".into(),
                ..Default::default()
            }),
            ..Outcome::default()
        });
        assert_eq!(done.note, "已创建");
        assert_eq!(
            done.open,
            Some(WorkOpen::File {
                path: "/work/a.md".into()
            })
        );
        // 只复制了的不用提示
        let done = WorkDone::from(Outcome {
            copy: "abc".into(),
            ..Outcome::default()
        });
        assert_eq!((done.note.as_str(), done.copy.as_str()), ("", "abc"));
        let empty = Outcome {
            open: Some(Default::default()),
            ..Outcome::default()
        };
        assert_eq!(WorkDone::from(empty).open, None);
    }
}
