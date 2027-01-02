//! 找出写了而没人读的键：类型里没有的字段读的时候悄悄忽略，多半是写错了名字。

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::cells;

/// `value` 读成 `T` 时没用上的键，写成 `notice[0].defualt` 这样，按字母排好；读不成的回原因。
pub fn unread<T: DeserializeOwned + PartialEq>(value: &Value) -> Result<Vec<String>, String> {
    let whole: T = crate::rpc::read(value.clone())?;
    let same = |value: &Value| cells::read::<T>(value).is_ok_and(|read| read == whole);
    let mut found = Vec::new();
    walk(&mut value.clone(), "", "", &same, &mut found);
    // 键的先后看 serde_json 是怎么编的（`preserve_order`）
    found.sort();
    Ok(found)
}

/// 挨个把键的值换成一段怪字、一个怪数：读不成了、读出来不一样了（`same` 说的），就是有人读它。
fn walk(
    root: &mut Value,
    at: &str,
    shown: &str,
    same: &dyn Fn(&Value) -> bool,
    found: &mut Vec<String>,
) {
    match root.pointer(at).cloned() {
        Some(Value::Object(map)) => {
            for (key, old) in map {
                let next = format!("{at}/{}", key.replace('~', "~0").replace('/', "~1"));
                let shown = match shown {
                    "" => key,
                    shown => format!("{shown}.{key}"),
                };
                let mut put = |value: Value| {
                    if let Some(place) = root.pointer_mut(&next) {
                        *place = value;
                    }
                    same(root)
                };
                let ignored = put(json!("\u{1}?")) && put(json!(987_654_321));
                put(old);
                match ignored {
                    true => found.push(shown),
                    false => walk(root, &next, &shown, same, found),
                }
            }
        }
        Some(Value::Array(items)) => {
            for index in 0..items.len() {
                let next = format!("{at}/{index}");
                walk(root, &next, &format!("{shown}[{index}]"), same, found);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{RecItem, SessionsAsk};

    #[test]
    fn 写错的键找得出来_写成默认值的不算() {
        let ask = json!({
            "ctx": { "cwd": "/srv", "user": { "root": false }, "progam": "pi" },
            "limit": 0,
            "aftr": null,
        });
        assert_eq!(
            unread::<SessionsAsk>(&ask).unwrap(),
            ["aftr", "ctx.progam"],
            "{ask}"
        );
        assert!(unread::<SessionsAsk>(&json!({ "limit": "x" })).is_err());
        // 自己写了读法的那种：缺的字段有默认值
        let item =
            json!({ "id": "u1", "turn": 1, "at": 1, "rev": 1, "kind": "user", "text": "hi" });
        assert_eq!(
            unread::<RecItem>(&item).unwrap(),
            Vec::<String>::new(),
            "{item}"
        );
    }
}
