//! git 报错里认得出的原因：写成一句中文说明和下一步（电脑版、网页共用）。

use crate::i18n::tr;

/// 常见失败的中文说明和下一步。认的是 git 报错里不随语言变的那部分；认不出来就只显示原文。
pub fn explain(detail: &str) -> Option<&'static str> {
    let text = detail.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "hook declined",
        "protected branch",
        "gh006",
        "[remote rejected]",
    ]) {
        Some(tr("远程拒绝推送。请查看输出中的 remote: 行。"))
    } else if has(&["not possible to fast-forward", "can't be fast-forwarded"]) {
        Some(tr("双方都有新提交，无法快进。请选择其他合并方式。"))
    } else if has(&["non-fast-forward", "fetch first", "stale info"]) {
        Some(tr("推送被拒绝：本地缺少远程提交。请先拉取。"))
    } else if has(&["unable to read askpass response"]) {
        // 要用户名、密码的框没得到回答：用户点了取消，或者在后台、弹不出框。说「认证失败、检查密码」
        // 不对，根本没输
        Some(tr("未输入登录信息，操作未执行。"))
    } else if has(&[
        "authentication failed",
        "permission denied",
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
    ]) {
        Some(tr("认证失败。请检查用户名、密码或密钥。"))
    } else if has(&[
        "could not resolve host",
        "connection timed out",
        "connection refused",
        "network is unreachable",
        "unable to access",
        "connection reset",
    ]) {
        Some(tr("无法连接远程仓库。请检查网络、代理和远程地址。"))
    } else if has(&[
        "would be overwritten",
        "please commit your changes or stash them",
    ]) {
        Some(tr("本地改动将被覆盖，操作未执行。请先提交或贮藏改动。"))
    } else if has(&["index.lock", "another git process"]) {
        Some(tr(
            "仓库已锁定。请稍后重试；若仍锁定，请确认无 git 进程使用此仓库后再删除 .git/index.lock。",
        ))
    } else if has(&["not fully merged"]) {
        Some(tr("此分支有未合并的提交。"))
    } else if has(&["no upstream", "has no upstream branch"]) {
        Some(tr("未设置上游，推送后将自动设置。"))
    } else if has(&["unmerged files", "unresolved conflict", "fix conflicts"]) {
        Some(tr("尚有冲突。请在「本地修改」中解决后重试。"))
    } else if has(&["not concluded your merge", "merge_head exists"]) {
        Some(tr("合并尚未提交。请点击「提交合并」或「中止」。"))
    } else if has(&["nothing to commit", "no changes added to commit"]) {
        Some(tr("没有可提交的改动。"))
    } else if has(&["already exists"]) {
        Some(tr("名称已占用。"))
    } else if has(&[
        "not a valid",
        "invalid refspec",
        "is not a valid branch name",
    ]) {
        Some(tr(
            "名称无效：不能包含空格、~ ^ : ? * [ 或连续的两个点，也不能以 / 或 . 结尾。",
        ))
    } else {
        None
    }
}
