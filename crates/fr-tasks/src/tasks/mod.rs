//! 定时任务（格式见 `fr_core::tasks`）：客户端这一边。设计见 `docs/design/scheduled-tasks/`。
//!
//! 任务存在仓库所在的主机上，由那台的 kuaid 保存、到点运行；Kuai 连上一台就订阅它的
//! （`events.subscribe` 的 `tasks`），哪台电脑改的都推过来。和仓库列表一样只放这次运行里读到的，断开了
//! 留着、只读。
//!
//! - 标题栏「任务」页（[`page`]）：按主机列出任务，右边是详情和运行记录；运行记录里点会话还开着的
//!   那一次，右边换成它的终端，可以接着输入、「转为普通会话」。
//! - 新建、编辑的对话框（[`editor`]）：保存时按终端预设拼好命令（`fr_core::task::compose`）一起存进
//!   任务，主机上没有预设；「将运行」切到「自定义」时存的是人写的命令（`fr_core::task::custom_launch`）。
//! - 主机页「常驻进程」一栏（[`daemon`]）：在运行多久、时区、开机时启动、重启。
//! - 任务开出来的终端只在任务页里看：`term_board` 从这里查哪个终端是哪个任务的哪一次
//!   （[`AppState::task_run_of`]），会话页、仓库的终端页不列它们。
//! - 提醒（[`alerts`]）：等待确认、启动失败的运行总会提醒；跑完了的，任务开着「完成时通知」才提醒。

pub mod alerts;
pub mod daemon;
pub mod editor;
mod kinds;
pub(crate) mod logon;
pub mod page;
pub(crate) mod text;
mod trigger;

pub use fr_ui::task_state::*;
