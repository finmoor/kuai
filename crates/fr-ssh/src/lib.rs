//! 远程页：主机和分组、快捷命令、端口转发、文件、密钥、导入；主机表单和添加主机；主机占用的画法（[`load`]）。
//! 数据在 fr-ui 的 `ssh_state`。

pub mod host_add;
pub mod host_conn;
pub mod host_form;
pub mod join_code;
pub mod link;
pub mod load;
mod reach_form;
pub mod source_form;
pub mod ssh;
