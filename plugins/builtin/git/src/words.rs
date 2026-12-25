//! 提交说明、标题怎么写，git 的输出里挑哪一行说。

/// 回复取头几行、几个字：提交说明里放不下全文
const LINES: usize = 10;
const CHARS: usize = 1000;

/// 回复的头几行：空行不算在内，但照样留着段落。
fn head(reply: &str) -> String {
    let reply = reply.replace('\r', "");
    let (mut kept, mut count) = (Vec::new(), 0);
    for line in reply.trim().split('\n') {
        count += usize::from(!line.trim().is_empty());
        if count > LINES {
            break;
        }
        kept.push(line.trim_end());
    }
    let text = kept.join("\n");
    let text = text.trim_end();
    match text.char_indices().nth(CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None if count > LINES => format!("{text}…"),
        None => text.to_string(),
    }
}

/// 今天是哪天（这台主机的本地时间），`2026-12-23`。
pub fn today() -> String {
    let mut now = fr_core::files::local_time_now();
    now.truncate("2026-12-23".len());
    now
}

/// 照模板写提交说明。空的（模板只有 `{reply}`、没有回复）用任务名称。
pub fn fill(template: &str, task: &str, reply: &str, date: &str) -> String {
    let template = template.replace("\\n", "\n");
    let reply = head(reply);
    let words = [("{task}", task), ("{reply}", &reply), ("{date}", date)];
    let (mut text, mut rest) = (String::new(), template.as_str());
    while let Some(at) = rest.find('{') {
        text.push_str(&rest[..at]);
        rest = &rest[at..];
        // 填进去的字里又有 `{reply}` 的不再填
        let (word, skip) = (words.iter())
            .find(|(name, _)| rest.starts_with(name))
            .map_or(("{", 1), |(name, word)| (*word, name.len()));
        text.push_str(word);
        rest = &rest[skip..];
    }
    text.push_str(rest);
    // 中间空着一样的，不多空出几行
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    let text = [text.trim(), task, date]
        .into_iter()
        .find(|one| !one.is_empty());
    format!("{}\n", text.unwrap_or_default())
}

/// 合并请求的标题。
pub fn titled(title: &str, task: &str, date: &str) -> String {
    match title.trim() {
        "" => format!("{task} · {date}"),
        title => title.to_string(),
    }
}

/// 出错时说哪一行：git 说了 `fatal:`、`error:`、`! [rejected]` 的，不然最后一行。
pub fn last(text: &str) -> &str {
    let lines = || text.lines().map(str::trim).filter(|line| !line.is_empty());
    let marked = |line: &str| line.starts_with("! [") || unmarked(line).is_some();
    let said = lines().find(|line| marked(line)).or(lines().next_back());
    let said = said.unwrap_or_default();
    unmarked(said)
        .and_then(|said| said.strip_prefix(' '))
        .unwrap_or(said)
}

/// `fatal: 没有权限` 去掉前面的 `fatal:`；不是这种的是 None。
fn unmarked(line: &str) -> Option<&str> {
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    ["fatal:", "error:", "ERROR:"]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATE: &str = "2026-12-03";

    #[test]
    fn 提交说明_模板里的几样_回复取头几行_标题() {
        let fill = |template: &str, task: &str, reply: &str| fill(template, task, reply, DATE);
        assert_eq!(
            fill(
                "{task}\\n\\n{reply}",
                "更新依赖",
                "## 结果\n\n- 更新了 3 个\n"
            ),
            "更新依赖\n\n## 结果\n\n- 更新了 3 个\n"
        );
        assert_eq!(fill("{task}\\n\\n{reply}", "更新依赖", ""), "更新依赖\n");
        assert_eq!(
            fill("chore: {task} ({date}) {other}", "$& {reply}", "x"),
            "chore: $& {reply} (2026-12-03) {other}\n"
        );
        assert_eq!(fill("{reply}", "更新依赖", " "), "更新依赖\n");
        assert_eq!(fill("{reply}\\n\\n\\n\\n{task}", "a", "b"), "b\n\na\n");
        assert_eq!(fill("{{task}} {", "a", ""), "{a} {\n");
        assert_eq!(fill("", "", ""), "2026-12-03\n");
        let long: Vec<String> = (0..30).map(|n| format!("第 {n} 行")).collect();
        assert!(head(&long.join("\n")).ends_with("第 9 行…"));
        assert_eq!(head(&"字".repeat(2000)).chars().count(), 1001);
        assert_eq!(head(&"字".repeat(1000)).chars().count(), 1000);
        // 只去掉了行尾空格、回车的不算截过
        assert_eq!(
            head("做完了。  \r\n改了 a.txt \r\n"),
            "做完了。\n改了 a.txt"
        );
        assert_eq!(titled("", "更新依赖", DATE), "更新依赖 · 2026-12-03");
        assert_eq!(titled(" 改版 ", "更新依赖", DATE), "改版");
        let today = today();
        assert!(today.len() == 10 && today.starts_with("20"), "{today}");
    }

    #[test]
    fn git_没做成_挑要紧的一行() {
        let rejected = "To https://git.example.com/a.git\n ! [rejected]        topic -> topic (fetch first)\nerror: failed to push some refs to 'https://git.example.com/a.git'\nhint: Updates were rejected";
        assert_eq!(
            last(rejected),
            "! [rejected]        topic -> topic (fetch first)"
        );
        assert_eq!(
            last(
                "remote: ERROR: Permission denied\nfatal: Could not read from remote repository.\n"
            ),
            "Permission denied"
        );
        assert_eq!(last("a\r\nb\r\n"), "b");
        assert_eq!(last(" \n"), "");
        assert_eq!(last("hint: a\nfatal:b"), "fatal:b");
    }
}
