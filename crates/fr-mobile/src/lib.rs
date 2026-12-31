//! 手机客户端的 Rust 核心，经 UniFFI 导出给安卓。
//!
//! - [`ssh`]：手机自带的 SSH，直连或经跳板机连到主机上的 kuaid。
//! - [`hosts`]：手机添加的主机和跳板机。
//! - [`board`]：一台主机的会话列表，算好状态、按仓库分组。
//! - [`app`]：给安卓的入口，连接各台主机、把变化交给界面。

pub mod app;
pub mod asks;
pub mod board;
pub mod changes;
pub mod chat;
pub mod clock;
pub mod export;
pub mod fields;
pub mod files;
pub mod forge;
pub mod form;
pub mod forward;
pub mod hosts;
pub mod interlink;
pub mod keys;
mod looks;
pub mod manage;
pub mod mcp;
pub mod md;
pub mod memory;
pub mod notify;
pub mod offers;
pub mod pair;
pub mod past;
pub mod pdiff;
pub mod pick;
pub mod plog;
pub mod plugins;
pub mod prompts;
pub mod remote;
pub mod roll;
pub mod send;
pub mod servers;
pub mod side;
pub mod skills;
pub mod sources;
pub mod ssh;
pub mod sshpage;
pub mod start;
pub mod store;
pub mod svg;
pub mod sync;
pub mod system;
pub mod talks;
pub mod tasks;
pub mod term;
pub mod tokens;
pub mod view;
mod webpage;
pub mod work;

pub use ssh::{Hop, Line, Route, Timings, Via, connect, load_key, parse_public_key};

uniffi::setup_scaffolding!();

/// 核心的版本：和电脑版、kuaid 同一个版本号
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").into()
}
