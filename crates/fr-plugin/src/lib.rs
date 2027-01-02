//! 插件协议：kuaid 和 agent 实现（外部进程）之间。标准输入输出上一行一条 JSON-RPC 2.0，双向。
//!
//! - [`version`]：程序版本和版本区间
//! - [`manifest`]：清单文件 `plugin.toml`（做哪家、做哪几组、各功能点的限定）
//! - [`proto`]：消息里的数据
//! - [`rpc`]：收发
//! - [`serve`]：用 Rust 写插件时的架子
//! - [`run`]：起自己那家程序问几句（能选什么、额度）
//! - [`program`]：运行主机上的程序一次，读完它的输出；[`curl`]：让主机上的 curl 发一次请求
//! - [`watch`]：盯记录文件，变了告诉 kuaid
//! - [`sqlite`]：只读一个 SQLite 库
//! - [`shape`]：每个方法带什么、答什么；写错的找出来
//! - [`unread`]：找出写了而没人读的键
//! - [`shots`]：插件源里各个插件的配图
//!
//! 官方的几家编进 kuaid，由它用同一个文件另起进程（`kuaid agent-impl <名字>`），走的是同一套消息。

mod cells;
pub mod curl;
pub mod manifest;
pub mod oneshot;
pub mod program;
pub mod proto;
pub mod recent;
pub mod rpc;
pub mod run;
pub mod search;
pub mod serve;
pub mod shape;
pub mod shots;
pub mod sqlite;
pub mod unread;
pub mod version;
pub mod watch;

/// 这一版协议的编号（握手时两边对）。
pub const PROTOCOL: u32 = 4;
