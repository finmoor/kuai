//! 经协议走一遍：页面里加、插入、存为提示词。

use std::io::{BufRead, BufReader, PipeWriter, Write};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use fr_plugin::serve::serve_on;

use serde_json::Map;

use super::*;
use crate::book::tests::Dir;

/// 替 kuaid 说话的。
struct Stand {
    dir: Dir,
    write: PipeWriter,
    said: Receiver<Value>,
    /// 说过、还没人看的
    left: Vec<Value>,
    /// 存着的：编号 → 各格
    shared: Map<String, Value>,
    /// 存不下了
    full: bool,
    last: u64,
}

impl Stand {
    fn new(name: &str) -> Stand {
        Stand::with(name, |_| {})
    }

    /// 数据目录里先放好 `put` 写的。
    fn with(name: &str, put: impl FnOnce(&Dir)) -> Stand {
        let dir = Dir::new(name);
        put(&dir);
        let (read, write) = std::io::pipe().unwrap();
        let (answers, out) = std::io::pipe().unwrap();
        let agent = Prompts::new(dir.0.clone());
        std::thread::spawn(move || serve_on(agent, BufReader::new(read), out));
        let (put, said) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(answers).lines().map_while(Result::ok) {
                let _ = put.send(serde_json::from_str(&line).unwrap());
            }
        });
        let mut one = Stand {
            dir,
            write,
            said,
            left: Vec::new(),
            shared: Map::new(),
            full: false,
            last: 0,
        };
        one.call("initialize", json!({ "protocol": 4 }));
        one
    }

    fn send(&mut self, message: Value) {
        writeln!(self.write, "{message}").unwrap();
    }

    /// 发一个请求，不等。
    fn ask(&mut self, method: &str, mut params: Value) -> u64 {
        self.last += 1;
        params["by"] = json!({ "lang": "zh-CN", "ask": "1" });
        self.send(json!({ "id": self.last, "method": method, "params": params }));
        self.last
    }

    fn next(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(at) = self.left.iter().position(&wanted) {
                return self.left.remove(at);
            }
            let said = self.said.recv_timeout(Duration::from_secs(10));
            let said = said.expect("没等到");
            match said["method"].as_str() {
                Some(method) if method.starts_with("host.share.") => self.share(&said),
                _ => self.left.push(said),
            }
        }
    }

    /// 答 `host.share.*`。
    fn share(&mut self, asked: &Value) {
        let params = &asked["params"];
        let id = params["id"].as_str().unwrap_or_default();
        if self.full && asked["method"] == "host.share.set" {
            let error = json!({ "code": RpcError::OTHER, "message": "写不了" });
            return self.send(json!({ "id": asked["id"], "error": error }));
        }
        match asked["method"].as_str().unwrap() {
            "host.share.set" => {
                let one = self.shared.entry(id).or_insert(json!({}));
                let cells = params["value"].as_object().unwrap().clone();
                one.as_object_mut().unwrap().extend(cells);
            }
            "host.share.delete" => drop(self.shared.remove(id)),
            _ => {}
        }
        self.send(json!({ "id": asked["id"], "result": { "items": self.shared } }));
    }

    fn answer(&mut self, id: u64) -> Value {
        self.next(|said| said["id"] == id && said["method"].is_null())
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.ask(method, params);
        self.answer(id)
    }

    fn run(&mut self, command: &str, target: Value) -> u64 {
        self.ask(
            "command.run",
            json!({ "command": command, "target": target }),
        )
    }

    fn act(&mut self, action: &str, item: &str) -> u64 {
        let params = json!({ "key": "k", "action": action, "item": item });
        self.ask("view.action", params)
    }

    /// 等它问，照 `values` 答；回它问的。
    fn fill(&mut self, values: Value) -> Value {
        let asked = self.next(|said| said["method"] == "host.ask");
        self.send(json!({ "id": asked["id"], "result": { "values": values } }));
        asked["params"].clone()
    }

    /// 存着的叫 `name` 的那一个：编号、各格。
    fn kept(&self, name: &str) -> (String, Value) {
        let found = self.shared.iter().find(|(_, one)| one["name"] == name);
        let (id, one) = found.unwrap_or_else(|| panic!("没有 {name}：{:?}", self.shared));
        (id.clone(), one.clone())
    }
}

#[test]
fn 页面里加_输入框里打名称插入_要填的先问() {
    let mut one = Stand::new("insert");
    let typed = |one: &mut Stand, text: &str| {
        one.run(
            "insert",
            json!({ "kind": "input", "session": "t1", "text": text }),
        )
    };
    // 一个都没有：去页面
    let id = typed(&mut one, "审查");
    let page = json!({ "open": { "page": "prompts/prompts" }, "message": "请先添加提示词" });
    assert_eq!(one.answer(id)["result"], page);

    let opened = one.call("view.open", json!({ "key": "k", "page": "prompts" }));
    assert_eq!(opened["result"]["blocks"][0]["kind"], "text");
    let id = one.act("add", "");
    one.fill(json!({ "name": "审查", "text": "审查改动\n只看 {{目录=src}}" }));
    let changed = one.next(|said| said["method"] == "view.changed");
    assert_eq!(
        changed["params"]["blocks"][0]["rows"][0]["cells"],
        json!(["审查", "审查改动 只看 {{目录=src}}", "0"])
    );
    // 只发变了的
    assert!(changed["params"]["buttons"].is_null() && changed["params"]["item"].is_null());
    assert!(one.answer(id)["error"].is_null());
    // 重名的写在那一格，填过的留着
    let id = one.act("add", "");
    one.fill(json!({ "name": "审查", "text": "b" }));
    let again = one.fill(json!({ "name": "审查安全", "text": "b" }));
    assert_eq!(again["errors"], json!({ "name": "已有同名的提示词" }));
    assert_eq!(again["values"], json!({ "name": "审查", "text": "b" }));
    assert!(one.answer(id)["error"].is_null());

    let id = typed(&mut one, "审查");
    let asked = one.fill(json!({ "v0": "web" }));
    assert_eq!(
        (
            &asked["title"],
            &asked["fields"][0]["label"],
            &asked["values"]
        ),
        (&json!("审查"), &json!("目录"), &json!({ "v0": "src" }))
    );
    assert_eq!(
        one.answer(id)["result"],
        json!({ "insert": { "text": "审查改动\n只看 web" } })
    );
    let used = |name: &str| one.kept(name).1["used"].clone();
    assert_eq!((used("审查"), used("审查安全")), (json!(1), json!(0)));

    // 对得上几个的、从菜单里点的，问用哪个
    let id = one.run("insert", json!({ "kind": "session", "session": "t1" }));
    let choice = one.fill(json!({ "id": one.kept("审查安全").0 }));
    assert_eq!(
        choice["fields"][0]["option_names"],
        json!(["审查", "审查安全", "管理提示词…"])
    );
    assert_eq!(
        one.answer(id)["result"],
        json!({ "insert": { "text": "b" } })
    );
    let id = one.run("insert", json!({ "kind": "session", "session": "t1" }));
    one.fill(json!({ "id": "manage" }));
    assert_eq!(
        one.answer(id)["result"],
        json!({ "open": { "page": "prompts/prompts" } })
    );
    let id = typed(&mut one, "没有的");
    let choice = one.fill(json!({ "id": "gone" }));
    assert_eq!(choice["text"], "没有名称含「没有的」的提示词。");
    assert_eq!(one.answer(id)["error"]["message"], "此提示词已被删除");

    // 次数存不下的照样插入
    one.full = true;
    let id = typed(&mut one, "审查");
    one.fill(json!({ "v0": "web" }));
    assert_eq!(
        one.answer(id)["result"],
        json!({ "insert": { "text": "审查改动\n只看 web" } })
    );
    assert!(one.next(|said| said["method"] == "host.log")["params"]["text"].is_string());
}

#[test]
fn 别的主机上改的_开着的页面跟着变_原来存的搬过来() {
    let mut one = Stand::with("shared", |dir| {
        dir.write(
            "prompts.json",
            r#"[{"id":"1","name":"旧的","text":"a","used":1}]"#,
        );
    });
    let names = |changed: &Value| {
        let rows = changed["blocks"][0]["rows"].as_array().unwrap();
        rows.iter()
            .map(|row| row["cells"][0].clone())
            .collect::<Vec<_>>()
    };
    let opened = one.call("view.open", json!({ "key": "k", "page": "prompts" }));
    assert_eq!(names(&opened["result"]), ["旧的"]);
    assert_eq!(one.kept("旧的").1["used"], 1);
    assert!(one.dir.read("prompts.json").is_empty());

    let other = json!({ "name": "新的", "text": "b", "used": 5 });
    one.shared.insert("p2".into(), other);
    one.send(json!({ "method": "share.changed", "params": { "ids": ["p2"] } }));
    let changed = one.next(|said| said["method"] == "view.changed");
    assert_eq!(names(&changed["params"]), ["新的", "旧的"]);
    // 关了的不再说；别的照做
    one.send(json!({ "method": "view.close", "params": { "key": "k" } }));
    let id = one.run(
        "insert",
        json!({ "kind": "input", "session": "t1", "text": "新的" }),
    );
    assert_eq!(one.answer(id)["result"]["insert"]["text"], "b");
}

#[test]
fn 消息存为提示词_太长的不存_删了的说一声() {
    let mut one = Stand::new("save");
    let text = "第一行\n第二行 {{x}}";
    let message =
        json!({ "kind": "message", "session": "t1", "item": "a", "role": "user", "text": text });
    let id = one.run("save", message.clone());
    let asked = one.fill(json!({ "name": "两行", "text": text }));
    // 消息里的 `{{` 不是要填的
    let literal = json!({ "name": "", "text": "第一行\n第二行 \\{{x}}" });
    assert_eq!(asked["values"], literal);
    assert_eq!(
        one.answer(id)["result"],
        json!({ "message": "已存为提示词" })
    );
    assert_eq!(one.kept("两行").1["text"], text);
    let mut long = message;
    long["cut"] = json!(true);
    let id = one.run("save", long);
    assert_eq!(
        one.answer(id)["error"]["message"],
        "此消息过长，无法存为提示词"
    );

    let closed = one.act("copy", "x");
    assert_eq!(one.answer(closed)["error"]["message"], "页面已关闭");
    one.call("view.open", json!({ "key": "k", "page": "prompts" }));
    let kept = one.kept("两行").0;
    let id = one.act("copy", &kept);
    assert_eq!(one.answer(id)["result"], json!({ "copy": text }));
    let id = one.act("drop", &kept);
    assert!(one.answer(id)["error"].is_null());
    assert!(one.shared.is_empty());
    let id = one.act("copy", &kept);
    assert_eq!(one.answer(id)["error"]["message"], "此提示词已被删除");
    let id = one.act("nope", "");
    assert_eq!(one.answer(id)["error"]["message"], "没有这个操作：nope");
    // 他取消了：这个请求也取消，什么都没存
    let id = one.act("add", "");
    let asked = one.next(|said| said["method"] == "host.ask");
    let cancelled = json!({ "code": RpcError::CANCELLED, "message": "已取消" });
    one.send(json!({ "id": asked["id"], "error": cancelled }));
    assert_eq!(one.answer(id)["error"]["code"], RpcError::CANCELLED);
    assert!(one.shared.is_empty());
}
