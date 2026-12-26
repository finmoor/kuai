//! 要人填的：提问工具（`question`）、MCP 服务问的，在服务里都是一张表单（`/api/session/{号}/form`），一题一个
//! 字段。一题出一个提问，答了的先记着，答完最后一题一起交。
//!
//! 只认几选一、多选、写一句话的；别的（到网页登录、填数字、看前面怎么答才问的）出成要到终端操作的。

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use fr_plugin::proto::{AskChoice, AskView, Presence};
use fr_plugin::rpc::RpcError;
use fr_plugin::serve::Reply;
use serde_json::{Map, Value, json};

/// 提问的记号：`form:<表单的编号>:<第几题>`，和批准的编号分开
const MARK: &str = "form:";

/// 各个会话正在答的。
#[derive(Default)]
pub struct Forms(Mutex<HashMap<String, Kept>>);

struct Kept {
    form: Value,
    /// 答了的几题
    done: Map<String, Value>,
}

/// 表单 `form` 是哪个会话问的。
fn owner(form: &Value) -> &str {
    form["sessionID"].as_str().unwrap_or_default()
}

/// `mark` 是表单的：表单的编号、第几题。
pub fn marked(mark: &str) -> Option<(&str, usize)> {
    let (id, at) = mark.strip_prefix(MARK)?.rsplit_once(':')?;
    Some((id, at.parse().ok()?))
}

fn fields(form: &Value) -> &[Value] {
    form["fields"].as_array().map_or(&[], Vec::as_slice)
}

/// 对话里答得了的一题。
fn plain(field: &Value) -> bool {
    let kind = field["type"].as_str().unwrap_or_default();
    matches!(kind, "string" | "multiselect")
        && field["key"].is_string()
        && field["hidden"].as_bool() != Some(true)
        && field["when"].as_array().is_none_or(Vec::is_empty)
}

/// 能不能自己写：写明能的，没有选项的。
fn writes(field: &Value) -> bool {
    field["custom"].as_bool() == Some(true) || field["options"].as_array().is_none_or(Vec::is_empty)
}

impl Forms {
    fn all(&self) -> MutexGuard<'_, HashMap<String, Kept>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn forget(&self, session: &str) {
        self.all().remove(session);
    }

    /// 会话 `session` 等着填的表单 `id` 是哪个会话问的：它自己，或者它的子会话。
    pub fn owner(&self, session: &str, id: &str) -> Option<String> {
        let all = self.all();
        let kept = all.get(session).filter(|kept| kept.form["id"] == id)?;
        Some(owner(&kept.form).to_string()).filter(|owner| !owner.is_empty())
    }

    /// 会话 `session` 等着填的表单 → 提问：还没答的头一题。
    pub fn ask(&self, session: &str, form: &Value) -> AskView {
        let mut all = self.all();
        let known = (all.get(session)).is_some_and(|kept| kept.form["id"] == form["id"]);
        if !known {
            let kept = Kept {
                form: form.clone(),
                done: Map::new(),
            };
            all.insert(session.to_string(), kept);
        }
        let at = all.get(session).map_or(0, |kept| kept.done.len());
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        let choice = |id: String, kind: &str| AskChoice {
            id,
            kind: kind.into(),
            ..AskChoice::default()
        };
        let cancel = choice("cancel".into(), "cancel");
        let mut ask = AskView {
            state: Presence::Present,
            mark: format!("{MARK}{}:{at}", text(&form["id"])),
            complete: true,
            ..AskView::default()
        };
        let field = (fields(form).get(at)).filter(|_| fields(form).iter().all(plain));
        let Some(field) = field else {
            ask.kind = "dialog".into();
            ask.title = text(&form["title"]);
            ask.choices = vec![cancel];
            return ask;
        };
        ask.kind = "question".into();
        let (title, more) = (text(&field["title"]), text(&field["description"]));
        (ask.title, ask.detail) = match more.is_empty() {
            true => (title, String::new()),
            false => (more, title),
        };
        for (at, option) in (field["options"].as_array().into_iter().flatten()).enumerate() {
            ask.choices.push(AskChoice {
                label: text(&option["label"]),
                hint: text(&option["description"]),
                ..choice(format!("o{at}"), "other")
            });
        }
        if writes(field) {
            ask.choices.push(choice("text".into(), "text"));
        }
        if field["type"] == "multiselect" {
            ask.choices.push(choice("submit".into(), "submit"));
        }
        ask.choices.push(cancel);
        ask
    }

    /// 答表单 `id` 的第 `at` 题：`picked` 是选的各项的名字、自己写的。答完了的给出要交的整份。
    pub fn answer(
        &self,
        session: &str,
        (id, at): (&str, usize),
        picked: &[&str],
    ) -> Reply<Option<Value>> {
        let mut all = self.all();
        let gone = || RpcError::other("该提问已结束").en("That question is already closed");
        let kept = (all.get_mut(session))
            .filter(|kept| kept.form["id"] == id && kept.done.len() == at)
            .ok_or_else(gone)?;
        let field = fields(&kept.form).get(at).filter(|field| plain(field));
        let field = field.ok_or_else(gone)?;
        let value = |name: &str| {
            let options = field["options"].as_array().into_iter().flatten();
            (options.into_iter())
                .find(|one| one["label"] == name)
                .map(|one| one["value"].clone())
        };
        let own: Vec<&str> = (picked.iter().copied())
            .filter(|name| value(name).is_none())
            .collect();
        if !own.is_empty() && !writes(field) {
            return Err(RpcError::bad_params("没有这一项").en("No such item"));
        }
        let own = (!own.is_empty()).then(|| json!(own.join(" ")));
        let values = picked.iter().filter_map(|name| value(name));
        let answer = match field["type"] == "multiselect" {
            true => Value::Array(values.chain(own).collect()),
            // 选了一项又写了的，照写的
            false => own.or_else(|| values.into_iter().next()).ok_or_else(gone)?,
        };
        let key = field["key"].as_str().unwrap_or_default().to_string();
        let mut whole = kept.done.clone();
        whole.insert(key, answer);
        // 交上去才算答完：没交成的还停在这一题
        if whole.len() >= fields(&kept.form).len() {
            return Ok(Some(Value::Object(whole)));
        }
        kept.done = whole;
        Ok(None)
    }
}
