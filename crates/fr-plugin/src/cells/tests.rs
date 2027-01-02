use std::collections::BTreeMap;
use std::fmt::Debug;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::*;

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    Plain,
    One(u8),
    Two(u8, String),
    Named { id: u32, more: Option<Box<Row>> },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
enum Tagged {
    Text { text: String },
    Rows { rows: Vec<Row> },
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(untagged)]
enum Either {
    Many(Vec<u8>),
    Word(String),
}

#[derive(Debug, PartialEq, Deserialize)]
struct Id(u64);

#[derive(Debug, PartialEq, Deserialize)]
struct Shared {
    from: Option<i32>,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Row {
    id: Id,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    share: f32,
    #[serde(default)]
    by: BTreeMap<u16, bool>,
    #[serde(default)]
    on: BTreeMap<Side, i64>,
    #[serde(default)]
    pair: Option<(u8, char)>,
    #[serde(default)]
    tagged: Vec<Tagged>,
    #[serde(default)]
    either: Option<Either>,
    #[serde(flatten)]
    shared: Shared,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Side {
    Left,
    Right,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Strict {
    rows: Vec<Plain>,
    #[serde(default)]
    on: BTreeMap<Side, Vec<Kind>>,
    #[serde(default)]
    by: BTreeMap<u16, Option<bool>>,
    #[serde(default)]
    nothing: (),
}

#[derive(Debug, PartialEq, Deserialize)]
struct Plain {
    id: u32,
    name: String,
}

/// 和 serde_path_to_error 读出来的、说的都一样。
fn same<T: DeserializeOwned + PartialEq + Debug>(value: Value) -> bool {
    let old = serde_path_to_error::deserialize::<_, T>(&value).map_err(|err| {
        match err.path().to_string() {
            at if at == "." => err.inner().to_string(),
            at => format!("{at}: {}", err.inner()),
        }
    });
    let new = read::<T>(&value).map_err(|fail| fail.to_string());
    match &old {
        // 键不对的，它只说 `by.?`，这里写得出是哪个键
        Err(said) if said.contains('?') => {
            let (at, why) = said.split_once('?').unwrap();
            let new = new.as_ref().unwrap_err();
            assert!(new.starts_with(at) && new.ends_with(why), "{new}\n{said}");
        }
        // 从键里读数字的，它多说一句没用的「第 1 行第几列」
        Err(said) => {
            let said = said.split(" at line 1 column ").next().unwrap();
            assert_eq!(new.as_ref().unwrap_err(), said, "{value}");
        }
        Ok(old) => assert_eq!(new.as_ref().unwrap(), old, "{value}"),
    }
    new.is_ok()
}

#[test]
fn 读得成的和读不成的_都和原来的一样() {
    let good = [
        json!({ "id": 1 }),
        json!({ "id": 1, "kind": "plain", "share": 2, "from": -3, "other": [1, {}] }),
        json!({ "id": 1, "kind": { "one": 2 }, "share": 0.5, "by": { "3": true }, "on": { "left": -1 } }),
        json!({ "id": 1, "kind": { "two": [2, "a"] }, "pair": [1, "字"], "either": "a" }),
        json!({ "id": 1, "kind": { "named": { "id": 2, "more": { "id": 3 } } }, "either": [1, 2] }),
        json!({ "id": 1, "tagged": [{ "type": "text", "text": "a" }, { "type": "rows", "rows": [{ "id": 2 }] }] }),
    ];
    for value in good {
        assert!(same::<Row>(value));
    }
    let wrong = [
        json!(null),
        json!([]),
        json!("字"),
        json!({}),
        json!({ "id": null }),
        json!({ "id": -1 }),
        json!({ "id": 1.5 }),
        json!({ "id": 1, "kind": "gone" }),
        json!({ "id": 1, "kind": 3 }),
        json!({ "id": 1, "kind": {} }),
        json!({ "id": 1, "kind": { "plain": 1, "one": 2 } }),
        json!({ "id": 1, "kind": { "plain": 1 } }),
        json!({ "id": 1, "kind": "one" }),
        json!({ "id": 1, "kind": { "one": 300 } }),
        json!({ "id": 1, "kind": { "two": [1] } }),
        json!({ "id": 1, "kind": { "two": [1, "a", 2] } }),
        json!({ "id": 1, "kind": { "two": {} } }),
        json!({ "id": 1, "kind": { "named": [1] } }),
        json!({ "id": 1, "kind": { "named": { "id": 2, "more": { "id": "3" } } } }),
        json!({ "id": 1, "share": "a" }),
        json!({ "id": 1, "by": { "a": true } }),
        json!({ "id": 1, "by": { "70000": true } }),
        json!({ "id": 1, "by": { "3": 1 } }),
        json!({ "id": 1, "on": { "up": 1 } }),
        json!({ "id": 1, "on": { "left": 1.5 } }),
        json!({ "id": 1, "pair": [1, "两个"] }),
        json!({ "id": 1, "pair": [1, "a", 2] }),
        json!({ "id": 1, "tagged": [{ "type": "text", "text": "a" }, { "type": "gone" }] }),
        json!({ "id": 1, "tagged": [{ "type": "rows", "rows": [{ "id": 1 }, { "id": "a" }] }] }),
        json!({ "id": 1, "either": { "a": 1 } }),
        json!({ "id": 1, "from": "a" }),
    ];
    for value in wrong {
        assert!(!same::<Row>(value));
    }
    let plain = json!({ "id": 1, "name": "a" });
    assert!(same::<Strict>(json!({
        "rows": [plain, plain], "on": { "right": ["plain"] }, "by": { "1": null }, "nothing": null,
    })));
    for value in [
        json!({ "rows": [plain, { "id": 1 }] }),
        json!({ "rows": [plain, { "id": 1, "name": ["a"] }] }),
        json!({ "rows": { "a": 1 } }),
        json!({ "rows": [], "more": 1 }),
        json!({ "rows": [], "on": { "up": [] } }),
        json!({ "rows": [], "on": { "left": ["plain", { "one": "a" }] } }),
        json!({ "rows": [], "on": { "left": [{ "gone": 1 }] } }),
        json!({ "rows": [], "by": { "-1": true } }),
        json!({ "rows": [], "by": { "1": "a" } }),
        json!({ "rows": [], "nothing": 1 }),
    ] {
        assert!(!same::<Strict>(value));
    }
}

#[test]
fn 位置从外往里写() {
    let value = json!({ "rows": [{ "id": 1, "name": "a" }, { "id": "x", "name": "b" }] });
    let said = read::<Strict>(&value).unwrap_err().to_string();
    assert_eq!(said, "rows[1].id: invalid type: string \"x\", expected u32");
}
