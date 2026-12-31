//! 网页端和手机共用的界面数据（见 Cargo.toml）。

pub mod batch;
pub mod board;
pub mod chat;
pub mod clock;
pub mod find;
pub mod forge;
pub mod form;
pub mod interlink;
pub mod links;
pub mod mcp;
pub mod memory;
pub mod message;
pub mod mods;
pub mod os;
pub mod past;
pub mod recent;
pub mod remote;
pub mod resume;
pub mod roll;
pub mod runner;
pub mod servers;
pub mod skills;
pub mod ssh;
pub mod store;
pub mod sync;
pub mod system;
pub mod talks;
pub mod task_edit;
pub mod task_merge;
pub mod task_run;
pub mod tasks;
pub mod tokens;
pub mod view;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
