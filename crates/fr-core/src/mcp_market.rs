//! 官方的 MCP 目录（registry.modelcontextprotocol.io）：搜到的怎么列、换成清单里的一条。只算，由 kuaid 去取。
//!
//! 照条目写的结构拼命令，不套模板。要用户填的做成变量，参数里写 `${名称}`，启动时换（`Hub::resolve`）。版本写死：
//! 发布者以后改了包，不会自己进来；有新版的由人看过命令再换（[`renewed`]）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::i18n::tr;
use crate::mcp::{self, Entry, Fresh, Kind, Origin, Server, Var};

/// 问一次最多要多少
pub const MOST: usize = 30;

/// 搜 `query` 要问的几个网址，先列的在前。目录只在全名里找字、按字母排：搜 `github` 时，一大片 `io.github.…` 把官方的
/// 挤到后面。所以先找发布者是它的（`….github/`），再找名称以它开头的，最后才是带着它的。名称里没有空格：几个词的
/// 用 `-` 连着、直接连着各找一次。
///
/// `base` 是目录的地址；`query` 空着是从头列，`next` 是上一页给的。官方的不收太短的：只问够长的那几个，一个都没有时
/// 是空的。
pub fn searches(base: &str, query: &str, next: &str) -> Vec<String> {
    /// 官方目录要搜的至少几个字
    const LEAST: usize = 3;

    let words: Vec<&str> = query.split_whitespace().collect();
    let mut asks = match words[..] {
        [] => Vec::new(),
        [one] if one.contains('/') => vec![one.to_string()],
        [one] => vec![format!(".{one}/"), format!("/{one}"), one.to_string()],
        _ => vec![words.join("-"), words.concat()],
    };
    let base = root(base);
    let url = |more: String| format!("{base}/v0.1/servers?limit={MOST}&version=latest{more}");
    if asks.is_empty() {
        let next = match next {
            "" => String::new(),
            next => format!("&cursor={}", crate::oauth::encode(next)),
        };
        return vec![url(next)];
    }
    if base == crate::source::REGISTRY {
        asks.retain(|ask| ask.chars().count() >= LEAST);
    }
    (asks.into_iter())
        .map(|ask| url(format!("&search={}", crate::oauth::encode(&ask))))
        .collect()
}

fn root(base: &str) -> &str {
    let base = base.trim_end_matches('/');
    base.strip_suffix("/v0.1/servers").unwrap_or(base)
}

/// 问 `id` 最新一版的网址。
pub fn latest(base: &str, id: &str) -> String {
    let id = crate::oauth::encode(id);
    format!("{}/v0.1/servers/{id}/versions/latest", root(base))
}

/// 几次问到的合在一起，重复的（同一个、连法也一样）只留头一个。
pub fn join(found: Vec<Vec<Listed>>) -> Vec<Listed> {
    let mut seen = BTreeSet::new();
    (found.into_iter().flatten())
        .filter(|one| {
            let at = one.entry.as_ref().map(|entry| entry.server.at());
            seen.insert((one.id.clone(), at))
        })
        .collect()
}

/// 目录里的一个。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    /// 目录里的全名（`io.github.me/thing`）：看得出是谁发布的
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub version: String,
    /// 项目的网页
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site: String,
    /// 能直接添加的；不能的是 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<Entry>,
    /// 各个变量的说明，按名称
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hints: BTreeMap<String, String>,
    /// 还能填、没列进去的变量
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub optional: Vec<String>,
    /// 命令里写死版本的那个参数（`@me/thing@1.2.0`）；网址型的空着
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pin: String,
}

/// 目录回的 → 各条；停用了的不列。读不出来的是 None。又有网址、又能在本机运行的列两条，网址在前。
pub fn read(body: &[u8]) -> Option<Vec<Listed>> {
    let all: Value = serde_json::from_slice(body).ok()?;
    let servers = all["servers"].as_array()?;
    let active = |one: &&Value| {
        let meta = &one["_meta"]["io.modelcontextprotocol.registry/official"];
        meta["status"]
            .as_str()
            .is_none_or(|status| status == "active")
    };
    Some(
        (servers.iter().filter(active))
            .take(MOST)
            .flat_map(|one| listed(&one["server"]))
            .collect(),
    )
}

/// 目录回的最新一版（[`latest`]）；停用了的是空的。
pub fn read_latest(body: &[u8]) -> Option<Vec<Listed>> {
    let one: Value = serde_json::from_slice(body).ok()?;
    read(&serde_json::to_vec(&serde_json::json!({ "servers": [one] })).ok()?)
}

/// 仓库里的 `server.json`：一个服务，格式和目录里的一样。不是 JSON 的是 None。
pub fn read_one(text: &str) -> Option<Vec<Listed>> {
    let server: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    Some(listed(&server))
}

/// 目录回的一页后面还有没有：接着要带的。
pub fn next(body: &[u8]) -> String {
    let all: Value = serde_json::from_slice(body).unwrap_or_default();
    text(&all["metadata"], "nextCursor").to_string()
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
    value[name].as_array().map_or(&[], Vec::as_slice)
}

fn listed(server: &Value) -> Vec<Listed> {
    let id = text(server, "name").to_string();
    let short = id.rsplit('/').next().unwrap_or(&id);
    let name = match text(server, "title") {
        "" => short,
        title => title,
    };
    let site = [
        text(server, "websiteUrl"),
        text(&server["repository"], "url"),
    ];
    let site = site
        .into_iter()
        .find(|url| url.starts_with("https://"))
        .unwrap_or_default();
    let made = Listed {
        name: clean(name),
        about: clean(text(server, "description")),
        version: text(server, "version").into(),
        site: site.into(),
        id,
        ..Listed::default()
    };
    if made.id.is_empty() {
        return Vec::new();
    }
    let packages = list(server, "packages");
    let mut packed = ["npm", "pypi", "oci"]
        .iter()
        .flat_map(|kind| (packages.iter()).filter(|one| text(one, "registryType") == *kind));
    let ways = [
        list(server, "remotes").iter().find_map(remote),
        packed.find_map(package),
    ];
    let mut all: Vec<Listed> = (ways.into_iter().flatten())
        .map(|form| Listed {
            entry: Some(Entry {
                server: Server {
                    name: made.name.clone(),
                    from: (!form.pin.is_empty()).then(|| Origin {
                        base: String::new(),
                        id: made.id.clone(),
                        version: made.version.clone(),
                    }),
                    kind: form.kind,
                    vars: form.vars,
                    ..Server::default()
                },
                ..Entry::default()
            }),
            hints: form.hints,
            optional: form.optional,
            pin: form.pin,
            ..made.clone()
        })
        .collect();
    if all.is_empty() {
        all.push(made);
    }
    all
}

/// `found` 里从目录 `base` 来的记上它。
pub fn stamp(found: &mut [Listed], base: &str) {
    let servers = (found.iter_mut()).filter_map(|one| one.entry.as_mut());
    for from in servers.filter_map(|entry| entry.server.from.as_mut()) {
        from.base = base.to_string();
    }
}

/// 「名称@版本」「镜像:标签」拆开；没写版本的版本是空的。
fn pinned(arg: &str) -> (&str, &str) {
    let split = match arg.rfind('@').filter(|at| *at > 0) {
        Some(at) => Some(at),
        None => (arg.rfind(':')).filter(|at| !arg[*at..].contains('/')),
    };
    split.map_or((arg, ""), |at| (&arg[..at], &arg[at + 1..]))
}

/// `server` 换成目录里最新的 `latest`：换好的，和给人看的。参数只换版本，用户自己加的留着；新版要的变量写在参数里的，
/// 整条命令照新的。目录里没有更新的、用户改成了不写死版本或者别的包的是 None。
pub fn renewed(server: &Server, latest: &[Listed]) -> Option<(Server, Fresh)> {
    let from = server.from.as_ref()?;
    let Kind::Cmd { command, args } = &server.kind else {
        return None;
    };
    let latest = latest
        .iter()
        .find(|one| one.id == from.id && !one.pin.is_empty())?;
    let new = &latest.entry.as_ref()?.server;
    let Kind::Cmd {
        command: run,
        args: with,
    } = &new.kind
    else {
        return None;
    };
    let (name, version) = pinned(&latest.pin);
    let at = args.iter().position(|arg| pinned(arg).0 == name)?;
    let had = pinned(&args[at]).1;
    let same = had == version || latest.version == from.version;
    let loose = |version: &str| matches!(version, "" | "latest");
    if command != run || same || loose(had) || loose(version) {
        return None;
    }
    let known = |var: &&Var| !server.vars.iter().any(|one| one.name == var.name);
    let more: Vec<Var> = new.vars.iter().filter(known).cloned().collect();
    let args = match more.iter().any(|var| refers(with, &var.name)) {
        true => with.clone(),
        false => {
            let mut args = args.clone();
            args[at] = latest.pin.clone();
            // 带进容器的变量写在参数里：`-e 名称`
            for var in &more {
                let pass = ["-e".to_string(), var.name.clone()];
                let has = |args: &[String]| args.windows(2).any(|two| two == pass);
                if has(with) && !has(&args) {
                    args.splice(at..at, pass);
                }
            }
            args
        }
    };
    let mut made = server.clone();
    made.kind = Kind::Cmd {
        command: command.clone(),
        args,
    };
    made.vars.extend(more.iter().cloned());
    made.from = Some(Origin {
        version: latest.version.clone(),
        ..from.clone()
    });
    let fresh = Fresh {
        version: latest.version.clone(),
        at: made.at(),
        more,
    };
    Some((made, fresh))
}

/// 目录里谁都能写：去掉控制字符，一行放得下。
fn clean(text: &str) -> String {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    text.trim().chars().take(300).collect()
}

/// 拼着的一条。
#[derive(Default)]
struct Form {
    kind: Kind,
    vars: Vec<Var>,
    hints: BTreeMap<String, String>,
    optional: Vec<String>,
    /// [`Listed::pin`]
    pin: String,
}

impl Form {
    /// 要用户填的一个，回它的名称。
    fn ask(&mut self, name: &str, input: &Value) -> String {
        let mut made = String::new();
        for c in name.trim_start_matches('-').chars() {
            match c {
                c if c.is_ascii_alphanumeric() => made.push(c.to_ascii_uppercase()),
                _ if !made.is_empty() && !made.ends_with('_') => made.push('_'),
                _ => {}
            }
        }
        let made = match made.trim_matches('_') {
            "" => "VALUE".to_string(),
            made if made.starts_with(|c: char| c.is_ascii_digit()) => format!("_{made}"),
            made => made.to_string(),
        };
        self.var(&made, input);
        made
    }

    fn var(&mut self, name: &str, input: &Value) {
        if !self.vars.iter().any(|one| one.name == name) {
            self.vars.push(Var {
                name: name.to_string(),
                value: match text(input, "default") {
                    _ if secret(name, input) => String::new(),
                    usual => usual.to_string(),
                },
                secret: secret(name, input),
                ..Var::default()
            });
        }
        let about = clean(text(input, "description"));
        if !about.is_empty() {
            self.hints.entry(name.to_string()).or_insert(about);
        }
    }

    /// `{名称}` 换成 `${名称}`，要填的记下来。
    fn fill(&mut self, value: &str, input: &Value) -> String {
        let mut made = String::new();
        let mut rest = value;
        while let Some(at) = rest.find('{') {
            made.push_str(&rest[..at]);
            let after = &rest[at + 1..];
            let Some(end) = after.find('}') else {
                rest = &rest[at..];
                break;
            };
            let name = &after[..end];
            let known = &input["variables"][name];
            if known.is_object() {
                let name = self.ask(name, known);
                made.push_str(&format!("${{{name}}}"));
            } else {
                made.push_str(&rest[at..at + end + 2]);
            }
            rest = &after[end + 1..];
        }
        made.push_str(rest);
        made
    }

    /// 一个参数写成几个词；不用写的是空的。
    fn words(&mut self, input: &Value) -> Vec<String> {
        let name = text(input, "name");
        let must = input["isRequired"] == true;
        let value = match (text(input, "value"), text(input, "default")) {
            ("", "") if !must => {
                let hint = [name, text(input, "valueHint")];
                let hint = hint.into_iter().find(|text| !text.is_empty());
                self.optional.extend(hint.map(str::to_string));
                return Vec::new();
            }
            ("", "") if text(input, "format") == "boolean" => None,
            ("", "") => {
                let hint = [text(input, "valueHint"), name]
                    .into_iter()
                    .find(|text| !text.is_empty());
                Some(format!("${{{}}}", self.ask(hint.unwrap_or("value"), input)))
            }
            ("", usual) => Some(usual.to_string()),
            (value, _) => Some(self.fill(value, input)),
        };
        let flag = (text(input, "type") == "named" && !name.is_empty()).then(|| name.to_string());
        flag.into_iter().chain(value).collect()
    }

    fn args(&mut self, inputs: &[Value]) -> Vec<String> {
        inputs.iter().flat_map(|one| self.words(one)).collect()
    }

    fn env(&mut self, inputs: &[Value]) {
        for one in inputs {
            let name = text(one, "name");
            if name.is_empty() {
                continue;
            }
            let value = text(one, "value");
            if !value.is_empty() {
                let value = self.fill(value, one);
                self.vars.push(Var {
                    name: name.into(),
                    value,
                    ..Var::default()
                });
            } else if one["isRequired"] == true {
                self.var(name, one);
            } else {
                self.optional.push(name.into());
            }
        }
    }
}

fn secret(name: &str, input: &Value) -> bool {
    input["isSecret"] == true || mcp::looks_secret(name)
}

/// 一个包 → 命令。版本没写死、不会装的是 None。
fn package(one: &Value) -> Option<Form> {
    if text(&one["transport"], "type") != "stdio" {
        return None;
    }
    let (id, version) = (text(one, "identifier"), text(one, "version"));
    // 名称、版本拼进命令：只认正常的写法
    let plain = |text: &str, more: &str| {
        !text.is_empty()
            && !text.starts_with('-')
            && (text.chars()).all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    let mut form = Form::default();
    let before = form.args(list(one, "runtimeArguments"));
    let after = form.args(list(one, "packageArguments"));
    form.env(list(one, "environmentVariables"));
    let versioned = plain(version, ".-_+") && version != "latest";
    let (command, args) = match text(one, "registryType") {
        "npm" if versioned && plain(id, "@/.-_") && usual_hint(one, "npx") => {
            let mut args = before;
            if !args.iter().any(|arg| arg == "-y" || arg == "--yes") {
                args.push("-y".into());
            }
            form.pin = format!("{id}@{version}");
            args.push(form.pin.clone());
            ("npx", args)
        }
        "pypi" if versioned && plain(id, ".-_") && usual_hint(one, "uvx") => {
            let mut args = before;
            form.pin = format!("{id}@{version}");
            args.push(form.pin.clone());
            ("uvx", args)
        }
        "oci" if plain(id, "@/.-_:") && usual_hint(one, "docker") => {
            let mut args: Vec<String> = ["run", "-i", "--rm"].map(String::from).into();
            args.extend(
                before
                    .into_iter()
                    .filter(|arg| !matches!(arg.as_str(), "run" | "-i" | "--rm")),
            );
            for var in form.vars.iter().filter(|var| !refers(&after, &var.name)) {
                if !args.contains(&var.name) {
                    args.extend(["-e".to_string(), var.name.clone()]);
                }
            }
            let tagged =
                id.contains('@') || id.rsplit('/').next().is_some_and(|last| last.contains(':'));
            form.pin = match (tagged, versioned) {
                (true, _) => id.to_string(),
                (false, true) => format!("{id}:{version}"),
                (false, false) => return None,
            };
            args.push(form.pin.clone());
            ("docker", args)
        }
        _ => return None,
    };
    let args = args.into_iter().chain(after).collect();
    form.kind = Kind::Cmd {
        command: command.into(),
        args,
    };
    Some(form)
}

fn usual_hint(one: &Value, usual: &str) -> bool {
    let hint = text(one, "runtimeHint");
    hint.is_empty() || hint == usual
}

fn refers(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| mcp::refs(arg).contains(&name))
}

/// 一个网址；旧的传输、网址里有要填的是 None。
fn remote(one: &Value) -> Option<Form> {
    if text(one, "type") != "streamable-http" {
        return None;
    }
    let mut url = text(one, "url").to_string();
    for (name, input) in one["variables"].as_object().into_iter().flatten() {
        let usual = text(input, "default");
        if !usual.is_empty() {
            url = url.replace(&format!("{{{name}}}"), usual);
        }
    }
    if url.contains('{') || !crate::oauth::is_safe(&url) {
        return None;
    }
    let mut form = Form {
        kind: Kind::Url { url, sse: false },
        ..Form::default()
    };
    for header in list(one, "headers") {
        let name = text(header, "name");
        if name.is_empty() {
            continue;
        }
        let value = text(header, "value");
        // `Bearer {token}`：前面固定，后面用户填。别的写法拼不了
        let (prefix, input) = match value.split_once('{') {
            Some((prefix, rest)) => {
                let name = rest.strip_suffix('}')?;
                (prefix, &header["variables"][name])
            }
            None => ("", header),
        };
        if value.contains('{') || value.is_empty() {
            if header["isRequired"] != true && value.is_empty() {
                form.optional.push(name.into());
                continue;
            }
            form.var(name, input);
            let Some(var) = form.vars.last_mut() else {
                continue;
            };
            var.secret |= secret(name, header);
            if var.secret {
                var.value.clear();
                var.prefix = match name.eq_ignore_ascii_case("authorization") && prefix.is_empty() {
                    true => "Bearer ".into(),
                    false => prefix.into(),
                };
            } else if !prefix.is_empty() {
                return None;
            }
        } else {
            form.vars.push(Var {
                name: name.into(),
                value: value.into(),
                ..Var::default()
            });
        }
    }
    Some(form)
}

/// 不能自动添加的写的那句。
pub fn unable() -> &'static str {
    tr("暂不支持自动添加")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(server: Value) -> Listed {
        let body = json!({ "servers": [{ "server": server }] }).to_string();
        read(body.as_bytes()).unwrap().remove(0)
    }

    fn at(listed: &Listed) -> String {
        listed.entry.as_ref().unwrap().server.at()
    }

    #[test]
    fn 有新版_只换版本_用户自己加的参数留着() {
        let made = |version: &str, more: Value| {
            let mut package = json!({
                "registryType": "npm", "identifier": "@me/pg", "version": version,
                "transport": { "type": "stdio" },
            });
            for (name, value) in more.as_object().unwrap() {
                package[name] = value.clone();
            }
            let found = json!({ "server": {
                "name": "io.github.me/pg", "version": version, "packages": [package],
            } });
            let mut found = read_latest(found.to_string().as_bytes()).unwrap();
            stamp(&mut found, "https://registry.test");
            found
        };
        let old = made("0.1.3", json!({})).remove(0);
        let mut server = old.entry.unwrap().server;
        assert_eq!(server.from.as_ref().unwrap().base, "https://registry.test");
        let Kind::Cmd { args, .. } = &mut server.kind else {
            panic!();
        };
        args.push("--mine".into());
        // 没有更新的
        assert_eq!(renewed(&server, &made("0.1.3", json!({}))), None);
        let (new, fresh) = renewed(&server, &made("0.2.0", json!({}))).unwrap();
        assert_eq!(fresh.at, "npx -y @me/pg@0.2.0 --mine");
        assert_eq!((fresh.version.as_str(), fresh.more.len()), ("0.2.0", 0));
        assert_eq!(new.from.as_ref().unwrap().version, "0.2.0");
        assert_eq!(renewed(&new, &made("0.2.0", json!({}))), None);

        // 多出来要填的环境变量：参数还是自己的
        let env = json!({ "environmentVariables": [{ "name": "PG_KEY", "isRequired": true, "isSecret": true }] });
        let (new, fresh) = renewed(&server, &made("0.3.0", env)).unwrap();
        assert_eq!(fresh.at, "npx -y @me/pg@0.3.0 --mine");
        assert_eq!(fresh.more[0].name, "PG_KEY");
        assert!(new.vars[0].secret);
        // 写在参数里的：整条照新的
        let arg = json!({ "packageArguments": [
            { "type": "positional", "valueHint": "database_url", "isRequired": true },
        ] });
        let (_, fresh) = renewed(&server, &made("0.3.0", arg)).unwrap();
        assert_eq!(fresh.at, "npx -y @me/pg@0.3.0 ${DATABASE_URL}");

        // 不写死版本的、换成别的包的：不管
        let with = |args: &[&str]| Server {
            kind: Kind::Cmd {
                command: "npx".into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
            },
            ..server.clone()
        };
        for args in [
            ["-y", "@me/pg"],
            ["-y", "@me/pg@latest"],
            ["-y", "pg@0.1.3"],
        ] {
            assert_eq!(renewed(&with(&args), &made("0.2.0", json!({}))), None);
        }
        // 新的一版没写死版本
        assert_eq!(renewed(&server, &made("latest", json!({}))), None);
    }

    #[test]
    fn 容器的新版多出来的变量_带进容器() {
        let made = |version: &str, vars: &[&str]| {
            let vars: Vec<Value> = (vars.iter())
                .map(|name| json!({ "name": name, "isRequired": true }))
                .collect();
            let found = json!({ "server": {
                "name": "io.github.me/db", "version": version, "packages": [{
                    "registryType": "oci", "identifier": format!("ghcr.io/me/db:{version}"),
                    "transport": { "type": "stdio" }, "environmentVariables": vars,
                }],
            } });
            let mut found = read_latest(found.to_string().as_bytes()).unwrap();
            stamp(&mut found, "https://registry.test");
            found
        };
        let server = made("1.0", &["HOST"]).remove(0).entry.unwrap().server;
        assert_eq!(server.at(), "docker run -i --rm -e HOST ghcr.io/me/db:1.0");
        let (new, fresh) = renewed(&server, &made("2.0", &["HOST", "KEY"])).unwrap();
        assert_eq!(
            new.at(),
            "docker run -i --rm -e HOST -e KEY ghcr.io/me/db:2.0"
        );
        assert_eq!(fresh.more.len(), 1);
    }

    #[test]
    fn 镜像的版本在标签里() {
        assert_eq!(pinned("ghcr.io/me/x:1.2"), ("ghcr.io/me/x", "1.2"));
        assert_eq!(pinned("localhost:5000/me/x"), ("localhost:5000/me/x", ""));
        assert_eq!(pinned("me/x@sha256:ab"), ("me/x", "sha256:ab"));
        assert_eq!(pinned("@me/x"), ("@me/x", ""));
    }

    #[test]
    fn 包换成命令_要填的做成变量() {
        let made = one(json!({
            "name": "io.github.me/pg", "title": "PG", "version": "0.1.3",
            "repository": { "url": "https://github.com/me/pg" },
            "packages": [{
                "registryType": "npm", "identifier": "@me/pg", "version": "0.1.3", "transport": { "type": "stdio" },
                "packageArguments": [
                    { "type": "positional", "valueHint": "database_url", "isRequired": true, "isSecret": true, "description": "地址\n第二行" },
                    { "type": "named", "name": "--schema", "default": "public" },
                    { "type": "named", "name": "--max" },
                ],
                "environmentVariables": [
                    { "name": "PG_HOST", "isRequired": true, "default": "localhost" },
                    { "name": "PG_DSN", "value": "h={host};p={pass}", "variables": { "host": {}, "pass": { "isSecret": true } } },
                    { "name": "PG_LOG" },
                ],
            }],
        }));
        assert_eq!(
            at(&made),
            "npx -y @me/pg@0.1.3 ${DATABASE_URL} --schema public"
        );
        let vars = &made.entry.as_ref().unwrap().server.vars;
        let shown: Vec<_> = (vars.iter())
            .map(|var| (&*var.name, &*var.value, var.secret))
            .collect();
        assert_eq!(
            shown,
            [
                ("DATABASE_URL", "", true),
                ("PG_HOST", "localhost", false),
                ("HOST", "", false),
                ("PASS", "", true),
                ("PG_DSN", "h=${HOST};p=${PASS}", false),
            ]
        );
        assert_eq!(made.hints["DATABASE_URL"], "地址 第二行");
        assert_eq!(made.optional, ["--max", "PG_LOG"]);
        assert_eq!(made.site, "https://github.com/me/pg");
    }

    #[test]
    fn 各种包_不认的说不出命令() {
        let of = |package: Value| {
            let mut package = package;
            package["transport"] = json!({ "type": "stdio" });
            one(json!({ "name": "a/b", "packages": [package] }))
        };
        let py = of(json!({ "registryType": "pypi", "identifier": "x-y", "version": "1.0" }));
        assert_eq!((at(&py), py.name), ("uvx x-y@1.0".into(), "b".into()));
        let image = of(json!({
            "registryType": "oci", "identifier": "ghcr.io/a/b", "version": "2",
            "environmentVariables": [{ "name": "KEY", "isRequired": true }],
        }));
        assert_eq!(at(&image), "docker run -i --rm -e KEY ghcr.io/a/b:2");
        let tagged = of(json!({ "registryType": "oci", "identifier": "ghcr.io/a/b:3" }));
        assert_eq!(at(&tagged), "docker run -i --rm ghcr.io/a/b:3");
        for bad in [
            json!({ "registryType": "nuget", "identifier": "x", "version": "1" }),
            json!({ "registryType": "npm", "identifier": "x", "version": "latest" }),
            json!({ "registryType": "npm", "identifier": "x;rm", "version": "1" }),
            json!({ "registryType": "npm", "identifier": "--evil", "version": "1" }),
            json!({ "registryType": "npm", "identifier": "x", "version": "1", "runtimeHint": "sh" }),
        ] {
            assert!(of(bad.clone()).entry.is_none(), "{bad}");
        }
    }

    #[test]
    fn 网址_请求头里的令牌() {
        let of = |remote: Value| one(json!({ "name": "a/b", "remotes": [remote] }));
        let made = of(json!({
            "type": "streamable-http", "url": "https://{region}.a.com/mcp", "variables": { "region": { "default": "eu" } },
            "headers": [
                { "name": "Authorization", "value": "Bearer {key}", "isRequired": true, "variables": { "key": { "isSecret": true } } },
                { "name": "X-Team", "isRequired": true },
                { "name": "X-Api-Key", "isRequired": true, "isSecret": true },
                { "name": "X-Mode", "value": "fast" },
                { "name": "X-More" },
            ],
        }));
        assert_eq!(at(&made), "https://eu.a.com/mcp");
        let vars = &made.entry.as_ref().unwrap().server.vars;
        let shown: Vec<_> = (vars.iter())
            .map(|var| (&*var.name, &*var.prefix, &*var.value, var.secret))
            .collect();
        assert_eq!(
            shown,
            [
                ("Authorization", "Bearer ", "", true),
                ("X-Team", "", "", false),
                ("X-Api-Key", "", "", true),
                ("X-Mode", "", "fast", false),
            ]
        );
        assert_eq!(made.optional, ["X-More"]);
        for bad in [
            json!({ "type": "sse", "url": "https://a.com/sse" }),
            json!({ "type": "streamable-http", "url": "http://a.com/mcp" }),
            json!({ "type": "streamable-http", "url": "https://a.com/{team}/mcp", "variables": { "team": {} } }),
        ] {
            assert!(of(bad.clone()).entry.is_none(), "{bad}");
        }
    }

    #[test]
    fn 停用的不列_读不懂的说得出() {
        let meta = |status: &str| json!({ "io.modelcontextprotocol.registry/official": { "status": status } });
        let body = json!({ "servers": [
            { "server": { "name": "a/old" }, "_meta": meta("deprecated") },
            { "server": { "name": "a/new", "title": "\u{1b}[2J新" }, "_meta": meta("active") },
        ] });
        let all = read(body.to_string().as_bytes()).unwrap();
        assert_eq!((all.len(), &*all[0].name), (1, "[2J新"));
        assert!(read(b"<html>").is_none());
    }

    #[test]
    fn 先找发布者是它的_几个词的连起来找() {
        let base = "https://mcp.x.test";
        let start = format!("{base}/v0.1/servers?limit=30&version=latest");
        let asks = |query: &str| -> Vec<String> {
            let start = format!("{start}&search=");
            (searches(base, query, "").iter())
                .map(|url| url.strip_prefix(&start).unwrap().to_string())
                .collect()
        };
        assert_eq!(asks(" github "), [".github%2F", "%2Fgithub", "github"]);
        assert_eq!(asks("file system"), ["file-system", "filesystem"]);
        assert_eq!(asks("io.x/a&b"), ["io.x%2Fa%26b"]);
        assert_eq!(asks("db"), [".db%2F", "%2Fdb", "db"]);
        let official = |query: &str| -> Vec<String> {
            let asks = searches(crate::source::REGISTRY, query, "");
            let after = |url: &String| url.split_once("&search=").unwrap().1.to_string();
            asks.iter().map(after).collect()
        };
        assert_eq!(official("db"), [".db%2F", "%2Fdb"]);
        assert_eq!(official("x"), [".x%2F"]);
        assert!(official("x/").is_empty());
        // 没搜的一页一页列；地址写到底的也认
        let full = format!("{base}/v0.1/servers/");
        assert_eq!(searches(&full, " ", ""), [start.clone()]);
        assert_eq!(searches(base, "", "a b"), [format!("{start}&cursor=a%20b")]);
        assert_eq!(next(br#"{"metadata":{"nextCursor":"c1"}}"#), "c1");
        assert_eq!(next(b"{}"), "");
        let one = |id: &str| Listed {
            id: id.into(),
            ..Listed::default()
        };
        let all = join(vec![vec![one("b")], vec![], vec![one("a"), one("b")]]);
        assert_eq!(all, [one("b"), one("a")]);
    }

    #[test]
    fn 又有网址又有包的_各列一条() {
        let body = json!({ "servers": [{ "server": {
            "name": "io.x/docs", "title": "Docs", "version": "2.0.0",
            "packages": [
                { "registryType": "mcpb", "identifier": "https://x.example/a.mcpb", "transport": { "type": "stdio" } },
                { "registryType": "npm", "identifier": "@x/docs", "version": "2.0.0", "transport": { "type": "stdio" } },
            ],
            "remotes": [{ "type": "streamable-http", "url": "https://x.example/mcp" }],
        } }] });
        let all = read(body.to_string().as_bytes()).unwrap();
        let at = |one: &Listed| one.entry.as_ref().unwrap().server.at();
        assert_eq!(
            all.iter().map(at).collect::<Vec<_>>(),
            ["https://x.example/mcp", "npx -y @x/docs@2.0.0"]
        );
        assert!(
            all.iter()
                .all(|one| one.id == "io.x/docs" && one.name == "Docs")
        );
        // 两次都搜到的不重复，两种连法都留着
        assert_eq!(join(vec![all.clone(), all.clone()]), all);
    }
}
