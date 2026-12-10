//! 自定义命令（`repo.custom.run`）：借 git 的 shell 别名在仓库根目录里用 sh 跑（本机、主机上都有，
//! Windows 上是 Git 自带的）。用户写的就是 shell 命令，这里只是找个 sh。

use fr_core::write as w;

use super::{Done, Run, Step, invalid};

pub fn run(run: &Run, ask: w::Custom) -> Done {
    if ask.command.trim().is_empty() {
        return Err(invalid("command"));
    }
    // 先去掉给 git 设的两个环境变量，脚本里的 git 才和终端里一样（路径按通配符理解、能开编辑器）
    let alias = format!(
        "alias.kuai-run=!unset GIT_LITERAL_PATHSPECS GIT_EDITOR; {}",
        ask.command
    );
    let args = vec!["-c".to_string(), alias, "kuai-run".into()];
    // 按联网的一步跑：可以取消
    run.must(Step::args(args).net().shown(ask.command))?;
    Ok(None)
}
