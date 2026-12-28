//! Claude Code 的工具调用和结果 → 对话里的一条。读记录（[`crate::records`]）用；kuaid 现有的对话会话
//! （直接驱动，`kuaid/src/agent/claude.rs`）在删掉之前也用这一份。

use std::path::Path;

use fr_core::agent::{Body, EditOp, FileEdit, Hunk, SentFile, Todo, TodoState, ToolClass};
use serde_json::Value;

/// 命令的输出、工具的结果最多留这么多字节（留后面的）
pub const OUTPUT_MAX: usize = 64 * 1024;
/// 列目录、搜索的结果最多留这么多字节（留前面的）
pub const LISTING_MAX: usize = 8 * 1024;

/// 把文件发给人的工具
pub const SEND: &str = "SendUserFile";

/// 一组字符串。
pub fn strings(value: &Value) -> Vec<String> {
    (value.as_array().into_iter().flatten())
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

/// `Write` 要写的文件已经有了是改写：和现在的内容对比（等确认时就看得出改了哪些），太大的不读。
/// 没有这个文件是新建，整份都是加的。
pub fn write_edit(path: &str, content: &str) -> FileEdit {
    /// 改写的文件不超过这么大才读出来对比
    const DIFF_MAX: u64 = 512 * 1024;
    let Some(meta) = std::fs::metadata(path).ok().filter(|meta| meta.is_file()) else {
        return FileEdit::new(
            path.to_string(),
            EditOp::Add,
            fr_core::agent::whole_file(content),
        );
    };
    let hunks = (meta.len() <= DIFF_MAX)
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
        .map(|old| vec![fr_core::agent::replace_hunk(&old, content)])
        .unwrap_or_else(|| fr_core::agent::whole_file(content));
    FileEdit::new(path.to_string(), EditOp::Update, hunks)
}

/// 工具调用 → 一条的内容（还没有结果）。
pub fn tool_body(name: &str, input: &Value) -> Body {
    let arg = |key: &str| input[key].as_str().unwrap_or_default().to_string();
    let tool = |class: ToolClass, target: String, detail: String| Body::Tool {
        class,
        name: name.to_string(),
        target,
        detail,
        input: String::new(),
        output: String::new(),
        images: Vec::new(),
        sub: None,
    };
    match name {
        "Bash" | "PowerShell" => Body::Command {
            command: arg("command"),
            cwd: String::new(),
            detail: arg("description"),
            output: String::new(),
            exit: None,
            background: input["run_in_background"].as_bool() == Some(true),
        },
        "Edit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("file_path"),
                EditOp::Update,
                vec![fr_core::agent::replace_hunk(
                    input["old_string"].as_str().unwrap_or_default(),
                    input["new_string"].as_str().unwrap_or_default(),
                )],
            )],
            output: String::new(),
        },
        "MultiEdit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("file_path"),
                EditOp::Update,
                input["edits"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|edit| {
                        fr_core::agent::replace_hunk(
                            edit["old_string"].as_str().unwrap_or_default(),
                            edit["new_string"].as_str().unwrap_or_default(),
                        )
                    })
                    .collect(),
            )],
            output: String::new(),
        },
        "Write" => Body::Edit {
            files: vec![write_edit(
                &arg("file_path"),
                input["content"].as_str().unwrap_or_default(),
            )],
            output: String::new(),
        },
        "NotebookEdit" => Body::Edit {
            files: vec![FileEdit::new(
                arg("notebook_path"),
                EditOp::Update,
                fr_core::agent::whole_file(input["new_source"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        "Read" => {
            let from = input["offset"].as_u64().map(|offset| offset.max(1));
            let lines = match (from, input["limit"].as_u64().filter(|limit| *limit > 0)) {
                (from, Some(limit)) => {
                    let from = from.unwrap_or(1);
                    format!("{from}-{}", from.saturating_add(limit - 1))
                }
                (Some(from), None) => format!("{from}-"),
                (None, None) => String::new(),
            };
            tool(ToolClass::Read, arg("file_path"), lines)
        }
        "Glob" => tool(ToolClass::List, arg("pattern"), arg("path")),
        "LS" => tool(ToolClass::List, arg("path"), String::new()),
        "Grep" => tool(ToolClass::Search, arg("pattern"), arg("path")),
        "WebSearch" => tool(ToolClass::Web, arg("query"), String::new()),
        "WebFetch" => tool(ToolClass::Fetch, arg("url"), String::new()),
        "Task" | "Agent" => tool(ToolClass::Agent, arg("description"), arg("subagent_type")),
        "TodoWrite" => Body::Todo {
            todos: input["todos"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|todo| Todo {
                    text: todo["content"].as_str().unwrap_or_default().to_string(),
                    state: match todo["status"].as_str() {
                        Some("completed") => TodoState::Done,
                        Some("in_progress") => TodoState::Active,
                        _ => TodoState::Pending,
                    },
                })
                .collect(),
        },
        "ExitPlanMode" => Body::Plan { text: arg("plan") },
        SEND => Body::Sent {
            text: arg("caption"),
            files: (strings(&input["files"]).into_iter())
                .map(|path| SentFile {
                    path,
                    ..SentFile::default()
                })
                .collect(),
        },
        "ReportFindings" => findings(input),
        _ => {
            let class = match name.starts_with("mcp__") {
                true => ToolClass::Mcp,
                false => ToolClass::Other,
            };
            let target = match class {
                ToolClass::Mcp => name.trim_start_matches("mcp__").replacen("__", " · ", 1),
                _ => input
                    .as_object()
                    .and_then(|map| map.values().find_map(|v| v.as_str()))
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
            };
            Body::Tool {
                class,
                name: name.to_string(),
                target,
                detail: String::new(),
                input: match input.as_object().is_some_and(|map| !map.is_empty()) {
                    true => serde_json::to_string_pretty(input).unwrap_or_default(),
                    false => String::new(),
                },
                output: String::new(),
                images: Vec::new(),
                sub: None,
            }
        }
    }
}

/// 直接摆出来的图最大多少字节，再大的列成卡片
const PICTURE_MAX: u64 = 20 << 20;

/// 发来的文件 `files`：相对的路径照 `cwd` 补全，写上多大；是图的（`call` 那次调用的第几个文件）摆出来，说了
/// 当附件的（`attach`）不摆。
pub fn settle_sent(files: &mut [SentFile], call: &str, cwd: &str, attach: bool) {
    for (nth, file) in files.iter_mut().enumerate() {
        let path = Path::new(cwd).join(&file.path);
        file.path = path.to_string_lossy().into_owned();
        let meta = std::fs::metadata(&path).ok().filter(|meta| meta.is_file());
        file.size = meta.map_or(0, |meta| meta.len());
        let shown = !attach && (1..=PICTURE_MAX).contains(&file.size);
        file.image = (picture(&path).filter(|_| shown)).map(|mime| fr_core::agent::Image {
            id: format!("{call}/{nth}"),
            mime: mime.to_string(),
            name: (path.file_name()).map_or(String::new(), |name| name.to_string_lossy().into()),
        });
    }
}

/// 图片的类型；不是图片、各端画不了的是 None。
pub fn picture(path: &Path) -> Option<&'static str> {
    let kind = path.extension()?.to_string_lossy().to_lowercase();
    Some(match kind.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// 发来的一张图：`row` 是写着那次调用的那一行，`id` 是 [`settle_sent`] 编的。
pub fn sent_image(row: &Value, id: &str) -> Option<fr_plugin::proto::ImageData> {
    let (call, nth) = id.rsplit_once('/')?;
    let block = (row["message"]["content"].as_array()?.iter())
        .find(|block| block["id"] == call && block["name"] == SEND)?;
    let path = strings(&block["input"]["files"])
        .into_iter()
        .nth(nth.parse().ok()?)?;
    read_picture(&Path::new(row["cwd"].as_str().unwrap_or_default()).join(path))
}

/// 读一个图片文件；太大的、不是图片的不读。
pub fn read_picture(path: &Path) -> Option<fr_plugin::proto::ImageData> {
    let mime = picture(path)?;
    let small = std::fs::metadata(path).is_ok_and(|meta| meta.len() <= PICTURE_MAX);
    Some(fr_plugin::proto::ImageData {
        mime: mime.to_string(),
        data: fr_core::b64::encode(&std::fs::read(path).ok().filter(|_| small)?),
    })
}

/// 代码审查的结论：程序只交给界面，不再另说一遍。写成一段回复。
fn findings(input: &Value) -> Body {
    let mut text = String::new();
    for (nth, one) in (input["findings"].as_array().into_iter().flatten()).enumerate() {
        let of = |key: &str| one[key].as_str().unwrap_or_default().trim().to_string();
        let place = match one["line"].as_u64() {
            Some(line) => format!("{}:{line}", of("file")),
            None => of("file"),
        };
        let more = of("failure_scenario").replace('\n', "\n   ");
        text.push_str(&format!(
            "{}. **{}**  \n   `{place}`  \n   {more}\n",
            nth + 1,
            of("summary").replace('\n', " "),
        ));
    }
    match text.is_empty() {
        true => Body::note(|| fr_core::i18n::tr("未发现问题").to_string(), false),
        false => Body::Assistant { text },
    }
}

/// 子任务里的一步：只留画一行要的（做什么、对谁、加减了几行），不带参数、对比和输出。
pub fn step_body(name: &str, input: &Value) -> Body {
    let mut body = match name {
        // 不去读现在的文件对比
        "Write" => Body::Edit {
            files: vec![FileEdit::new(
                input["file_path"].as_str().unwrap_or_default().to_string(),
                EditOp::Add,
                fr_core::agent::whole_file(input["content"].as_str().unwrap_or_default()),
            )],
            output: String::new(),
        },
        _ => tool_body(name, input),
    };
    match &mut body {
        Body::Edit { files, .. } => files.iter_mut().for_each(|file| file.hunks.clear()),
        Body::Tool { input, .. } => input.clear(),
        Body::Command {
            command, detail, ..
        } => {
            *command = head(command.lines().next().unwrap_or_default(), 300);
            detail.clear();
        }
        Body::Plan { text } => text.clear(),
        _ => {}
    }
    body
}

/// 工具结果的文字（字符串，或者一组 `{type: text}`）。
pub fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// 把结果放进那一条：命令的输出、改文件的对比（Claude Code 记的 `structuredPatch`）。
pub fn apply_result(body: &mut Body, text: &str, detail: &Value, error: bool) {
    match body {
        Body::Command { output, .. } => {
            let stdout = detail["stdout"].as_str().unwrap_or_default();
            let stderr = detail["stderr"].as_str().unwrap_or_default();
            let joined = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
                (false, false) => format!("{}\n{}", stdout.trim_end(), stderr.trim_end()),
                (false, true) => stdout.trim_end().to_string(),
                (true, false) => stderr.trim_end().to_string(),
                (true, true) if detail.is_object() && !error => String::new(),
                (true, true) => text.trim_end().to_string(),
            };
            *output = tail(&joined, OUTPUT_MAX);
        }
        Body::Edit { files, output } => {
            if error {
                *output = tail(text, OUTPUT_MAX);
                return;
            }
            let Some(file) = files.first_mut() else {
                return;
            };
            // 新建的、改完没变样的没有对比：照写进去的算。调用那时照磁盘上的文件对比出来的不算数——文件多半已经
            // 写好了，后来还可能又改过
            let patch = (detail["structuredPatch"].as_array()).filter(|patch| !patch.is_empty());
            if let (None, Some(content)) = (patch, detail["content"].as_str()) {
                let hunks = match (detail["type"].as_str(), detail["originalFile"].as_str()) {
                    (Some("update"), Some(old)) => vec![fr_core::agent::replace_hunk(old, content)],
                    _ => fr_core::agent::whole_file(content),
                };
                *file = FileEdit::new(file.path.clone(), file.op, hunks);
            }
            if let Some(patch) = patch {
                let hunks: Vec<Hunk> = patch
                    .iter()
                    .map(|hunk| Hunk {
                        old_start: hunk["oldStart"].as_u64().unwrap_or(0),
                        new_start: hunk["newStart"].as_u64().unwrap_or(0),
                        lines: strings(&hunk["lines"]),
                    })
                    .collect();
                *file = FileEdit::new(file.path.clone(), EditOp::Update, hunks);
            }
            match detail["type"].as_str() {
                Some("create") => file.op = EditOp::Add,
                Some("update") => file.op = EditOp::Update,
                _ => {}
            }
        }
        // 没发成（文件不在）：照别的工具写出错的话
        Body::Sent { files, .. } if error => {
            *body = Body::Tool {
                class: ToolClass::Other,
                name: SEND.to_string(),
                target: files
                    .first()
                    .map_or(String::new(), |file| file.path.clone()),
                detail: String::new(),
                input: String::new(),
                output: tail(text, OUTPUT_MAX),
                images: Vec::new(),
                sub: None,
            };
        }
        Body::Tool { class, output, .. } => {
            *output = match (class, error) {
                // 读的文件内容不留，只留出错的话
                (ToolClass::Read, false) => String::new(),
                // 起在后台的子任务：结果只是一句「已启动」，它最后答的从它的记录里取
                (ToolClass::Agent, false) if detail["status"] == "async_launched" => String::new(),
                (ToolClass::Read | ToolClass::List | ToolClass::Search, _) => {
                    head(text, LISTING_MAX)
                }
                _ => tail(text, OUTPUT_MAX),
            };
        }
        _ => {}
    }
}

pub fn head(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n…", &text[..end])
}

pub fn tail(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…\n{}", &text[start..])
}

/// 本地命令的输出（`<local-command-stdout>Set model to …</local-command-stdout>`）。
pub fn local_output(text: &str) -> Option<String> {
    let inner = text
        .strip_prefix("<local-command-stdout>")?
        .trim_end()
        .strip_suffix("</local-command-stdout>")
        .unwrap_or(text);
    let clean = inner.replace('`', "").trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

/// 按行排好的文字（本地命令的输出）当 Markdown 画时不走样：行尾加硬换行，行首的空格换成不会被
/// 吃掉的。本来就是 Markdown 的行（标题、列表、表格、引用、代码块）不动。
pub fn keep_lines(text: &str) -> String {
    fn fence(line: &str) -> bool {
        let line = line.trim_start();
        line.starts_with("```") || line.starts_with("~~~")
    }
    fn markdown(line: &str) -> bool {
        let line = line.trim_start();
        let numbered = line.split_once(['.', ')']).is_some_and(|(number, rest)| {
            !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && rest.starts_with(' ')
        });
        numbered
            || line.starts_with(['#', '|', '>'])
            || ["- ", "* ", "+ "].iter().any(|mark| line.starts_with(mark))
            || (line.len() >= 3 && line.bytes().all(|b| matches!(b, b'-' | b'=' | b'*' | b'_')))
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut out = String::with_capacity(text.len() + lines.len() * 2);
    let mut fenced = false;
    for (at, line) in lines.iter().enumerate() {
        if at > 0 {
            out.push('\n');
        }
        if fence(line) {
            fenced = !fenced;
            out.push_str(line);
            continue;
        }
        if fenced || line.trim().is_empty() || markdown(line) {
            out.push_str(line);
            continue;
        }
        let body = line.trim_start_matches(' ');
        out.extend(std::iter::repeat_n('\u{a0}', line.len() - body.len()));
        out.push_str(body.trim_end());
        let next = lines.get(at + 1).copied().unwrap_or_default();
        if !next.trim().is_empty() && !fence(next) && !markdown(next) {
            out.push_str("  ");
        }
    }
    out
}
