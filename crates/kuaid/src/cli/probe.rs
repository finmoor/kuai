//! 不经常驻进程起一个插件：`kuai plugin check` 查它写得对不对，`kuai plugin call` 问它一句。

use std::collections::HashMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use fr_core::form;
use fr_core::i18n::tr;
use fr_core::offers::Client;
use fr_core::protocol::AskForm;
use fr_core::tf;
use fr_plugin::manifest::Manifest;
use fr_plugin::proto::{
    At, By, HostAnswer, HostAsk, HostKeep, HostKept, HostMemory, HostNote, HostNotes, HostNoticed,
    HostProjects, HostServers, HostSessions, HostSkills, Initialize, Initialized, Screen, View,
    ViewAsk,
};
use fr_plugin::rpc::{self, Incoming, Peer, RpcError};
use fr_plugin::shape;
use serde_json::{Value, json};

use super::out::{self, Ctx};
use super::path::absolute;

/// `kuai plugin call` 问一句最多等这么久
const LIMIT: Duration = Duration::from_secs(120);

/// 查一个插件的结果。
struct Report {
    manifest: Manifest,
    digest: String,
    /// 给人看的几行
    lines: Vec<String>,
    /// 写错了的
    mistakes: Vec<String>,
    /// 缺的外部程序
    missing: Vec<String>,
    /// 用了、没有声明的
    undeclared: Vec<String>,
    /// 多半不该同步到其他主机的设置
    travels: Vec<String>,
    samples: usize,
    /// 认得和记的不一样的样本：名字、哪里不一样
    wrong: Vec<(String, String)>,
}

impl Report {
    fn ok(&self) -> bool {
        self.wrong.is_empty() && self.mistakes.is_empty()
    }

    fn json(&self) -> Value {
        let wrong: Vec<Value> = (self.wrong.iter())
            .map(|(name, why)| json!({ "sample": name, "why": why }))
            .collect();
        json!({
            "name": self.manifest.name,
            "version": self.manifest.version,
            "digest": self.digest,
            "mistakes": self.mistakes,
            "missing": self.missing,
            "undeclared": self.undeclared,
            "local": self.travels,
            "samples": self.samples,
            "wrong": wrong,
            "ok": self.ok(),
        })
    }

    fn print(&self) {
        for line in &self.lines {
            outln!("{line}");
        }
        for (name, why) in &self.wrong {
            outln!("  {name}{}{why}", tr("："));
        }
    }
}

/// `kuai plugin check <目录>`：读清单（写错名字的键、用不了的图标也找出来）、算摘要、起一次握手，再拿样本
/// 核对认画面的结果。目录是插件源的仓库的，里面的一个个查。
pub fn check(ctx: &Ctx, dir: &str) -> Result<()> {
    let dir = PathBuf::from(absolute(dir));
    let several = crate::native::several(&dir);
    if !dir.join(crate::native::MANIFEST).is_file() && !several.is_empty() {
        return check_all(ctx, &dir, &several);
    }
    let report = look(&dir).map_err(out::failed)?;
    if ctx.json {
        out::json(&report.json())?;
    } else if !ctx.quiet {
        report.print();
    }
    if !report.wrong.is_empty() {
        return Err(out::failed(tr("样本的识别结果与记录的不一致")));
    }
    match report.mistakes.is_empty() {
        true => Ok(()),
        false => Err(out::failed(report.mistakes.join("\n"))),
    }
}

/// 插件源里的各个插件：除了一个个查，还看插件库里要列的几样、配图写对没有。
fn check_all(ctx: &Ctx, repo: &Path, dirs: &[PathBuf]) -> Result<()> {
    let (mut all, mut bad) = (Vec::new(), 0);
    let mut names = Vec::new();
    for dir in dirs {
        let name = (dir.file_name().unwrap_or_default()).to_string_lossy();
        let (value, wrong) = match look(dir) {
            Ok(mut report) => {
                report.mistakes.extend(shelved(dir, &report.manifest));
                let samples =
                    (report.wrong.iter()).map(|(sample, why)| format!("{sample}{}{why}", tr("：")));
                let wrong: Vec<String> = samples.chain(report.mistakes.iter().cloned()).collect();
                (report.json(), wrong)
            }
            Err(err) => (
                json!({ "name": name, "mistakes": [err], "ok": false }),
                vec![err],
            ),
        };
        bad += usize::from(!wrong.is_empty());
        verdict(ctx, &name, &wrong);
        all.push(value);
        names.push(name.into_owned());
    }
    // 只随 Kuai 提供的插件，配图也放在官方源里
    let known: Vec<String> = (names.iter().cloned())
        .chain(crate::native::builtin_names())
        .collect();
    let shots = crate::native::lint::shots(repo, &known);
    let odd = shots.iter().filter(|(_, wrong)| !wrong.is_empty()).count();
    for (name, wrong) in &shots {
        let label = format!("{}/{name}", fr_core::library::SHOTS);
        verdict(ctx, &label, wrong);
    }
    if ctx.json {
        let shots: Vec<Value> = (shots.iter())
            .map(|(name, wrong)| json!({ "name": name, "mistakes": wrong, "ok": wrong.is_empty() }))
            .collect();
        out::json(&json!({ "plugins": all, "shots": shots, "ok": bad + odd == 0 }))?;
    }
    let mut lines = Vec::new();
    if bad > 0 {
        let total = dirs.len();
        lines.push(tf!("{total} 个插件中有 {bad} 个未通过检查", total, bad));
    }
    if odd > 0 {
        lines.push(tf!("{count} 个插件的配图未通过检查", count = odd));
    }
    match lines.is_empty() {
        true => Ok(()),
        false => Err(out::failed(lines.join("\n"))),
    }
}

/// 一个的结果：通过，或者下面列出哪里写错了。
fn verdict(ctx: &Ctx, name: &str, wrong: &[String]) {
    if ctx.json || ctx.quiet {
        return;
    }
    match wrong.is_empty() {
        true => outln!("{name}{}{}", tr("："), tr("通过")),
        false => outln!("{name}{}", tr("：")),
    }
    for line in wrong.iter().flat_map(|one| one.lines()) {
        outln!("  {line}");
    }
}

/// 插件源里 `dir` 这个插件写错了的：目录名、介绍、更新记录，插件库里照它们列。
fn shelved(dir: &Path, manifest: &Manifest) -> Vec<String> {
    let mut wrong = Vec::new();
    let name = (dir.file_name().unwrap_or_default()).to_string_lossy();
    if name != manifest.name {
        wrong.push(tf!(
            "插件的名称（{manifest}）与目录名（{dir}）不一致",
            manifest = manifest.name.as_str(),
            dir = name
        ));
    }
    if manifest.about.is_empty() {
        wrong.push(tr("清单未写介绍（about）").to_string());
    }
    let changes = std::fs::read_to_string(dir.join(crate::native::CHANGES)).unwrap_or_default();
    match fr_core::library::changes(&changes).first() {
        Some(release) if release.version != manifest.version => wrong.push(tf!(
            "更新记录中最新的版本（{release}）与清单中的版本（{version}）不一致",
            release = release.version.as_str(),
            version = manifest.version.as_str()
        )),
        _ => {}
    }
    wrong
}

fn look(dir: &Path) -> std::result::Result<Report, String> {
    let manifest = crate::native::read_manifest(dir)?;
    let digest = crate::native::digest(dir)?;
    let mut mistakes = crate::native::lint::wrong(dir, &manifest);
    let mut lines = vec![tf!(
        "清单：{name} {version}",
        name = manifest.name.as_str(),
        version = manifest.version.as_str()
    )];
    let (what, provides) = crate::native::provides(&manifest);
    if !provides.is_empty() {
        lines.push(format!("{what}{}{provides}", tr("：")));
    }
    lines.extend(crate::native::lint::hidden(&manifest));
    let path = crate::native::search_path();
    let missing = crate::native::missing(manifest.uses.as_ref(), path.as_deref());
    lines.extend(fr_core::uses::absent(&missing));
    let undeclared = crate::native::lint::undeclared(dir, &manifest);
    lines.extend(undeclared.iter().cloned());
    let travels = crate::native::lint::travels(&manifest);
    lines.extend(travels.iter().cloned());
    if !manifest.runnable() {
        // `run` 写错了地方、写错了名字的，上面已经找出来了
        mistakes.insert(0, tr("清单未写明如何运行（run）").to_string());
        return Err(mistakes.join("\n"));
    }
    let samples = samples(dir);
    let wrong = match manifest.run.is_empty() {
        true => {
            lines.push(tr("仅含声明，无需运行").to_string());
            Vec::new()
        }
        false => {
            let probe = Probe::start(&manifest, dir, |_, _| {})?;
            // 照没填过设置的样子起：清单里的默认值
            let settings = form::filled(&manifest.settings, &form::Values::new());
            let answer = probe.handshake(settings)?;
            lines.push(tr("握手：通过").to_string());
            let unmet = crate::native::lint::unmet(&manifest, answer.methods.as_deref());
            mistakes.extend(unmet.iter().map(|one| one.say()));
            probe.views(&samples)
        }
    };
    if !samples.is_empty() {
        lines.push(tf!(
            "样本：{total} 个，{wrong} 个不一致",
            total = samples.len(),
            wrong = wrong.len()
        ));
    }
    Ok(Report {
        manifest,
        digest,
        lines,
        mistakes,
        missing,
        undeclared,
        travels,
        samples: samples.len(),
        wrong,
    })
}

/// `kuai plugin call <目录> <方法> [<参数>] …`：起目录里的插件，照先后问几句，写出回答。它问 kuaid 的在这里答：
/// `host.ask` 在终端里问人，`host.keep` 只记到这次结束。
pub fn call(
    ctx: &Ctx,
    dir: &str,
    calls: Vec<String>,
    set: &[String],
    wait: Option<&str>,
) -> Result<()> {
    let wait = wait.map(out::parse_span).transpose()?;
    let dir = PathBuf::from(absolute(dir));
    let manifest = crate::native::read_manifest(&dir).map_err(out::failed)?;
    if manifest.run.is_empty() {
        return Err(out::failed(tr("仅含声明，无需运行")));
    }
    let calls = asks(calls)?;
    // 没给的照没填过设置的样子起：必填的空着也起得来
    let typed = super::form::typed(set)?;
    let values = match typed.is_empty() {
        true => form::Values::new(),
        false => form::submit(&manifest.settings, &typed, &[]).map_err(out::usage)?,
    };

    let (name, kept) = (manifest.name.clone(), Mutex::new(HashMap::new()));
    let on = move |peer: &Arc<Peer>, incoming| answered(&name, &kept, peer, incoming);
    let probe = Probe::start(&manifest, &dir, on).map_err(out::failed)?;
    probe
        .handshake(form::filled(&manifest.settings, &values))
        .map_err(out::failed)?;
    let mut wrong = false;
    for (method, params) in calls {
        let Some(answer) = method.answer else {
            probe.peer.notify(method.name, params);
            continue;
        };
        let value = (probe.peer.call(method.name, params, LIMIT)).map_err(|err| {
            out::failed(tf!(
                "{method} 出错（{code}）：{err}",
                method = method.name,
                code = err.code,
                err = err.said()
            ))
        })?;
        if let Some(said) = answer.wrong(&value) {
            wrong = true;
            errln!("{}{}{said}", method.name, tr("："));
        }
        match ctx.json {
            true => out::json_line(&value)?,
            false => out::json(&value)?,
        }
    }
    if let Some(wait) = wait {
        let end = Instant::now() + wait;
        while Instant::now() < end && !probe.peer.is_closed() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    match wrong {
        true => Err(out::failed(tr("回答格式错误"))),
        false => Ok(()),
    }
}

/// 命令行上写的几句：方法后面跟着 `{…}` 的是它的参数（`-` 从标准输入读），没跟的是 `{}`。写错的先报，不起插件。
pub fn asks(words: Vec<String>) -> Result<Vec<(&'static shape::Method, Value)>> {
    let mut found: Vec<(&'static shape::Method, Value)> = Vec::new();
    let mut words = words.into_iter().peekable();
    while let Some(name) = words.next() {
        let Some(method) = shape::from_kuaid(&name) else {
            return Err(out::usage(tf!(
                "未找到方法 {name}，可用的方法见 plugins/docs/protocol.md",
                name
            )));
        };
        let text = match words.next_if(|word| word.starts_with('{') || word == "-") {
            Some(word) if word == "-" => out::stdin_text()?,
            Some(word) => word,
            None => "{}".to_string(),
        };
        let bad = |wrong: String| out::usage(tf!("{method} 的参数：{wrong}", method = name, wrong));
        let params: Value =
            (serde_json::from_str(&text)).map_err(|err| bad(tf!("格式错误：{err}", err = err)))?;
        // 谁发起的没写就是命令行；写了照写的，`{}` 是没人在场。有的方法没有这一格
        let mut signed = params.clone();
        if let Some(fields) = signed.as_object_mut() {
            let given = fields.get("by").cloned();
            let mut by = json!(By {
                lang: fr_core::i18n::lang().code().to_string(),
                client: given.is_none().then_some(Client::Cli),
                ask: match &given {
                    None => "call".to_string(),
                    Some(_) => String::new(),
                },
            });
            if let (Some(given), Some(by)) = (
                given.and_then(|by| by.as_object().cloned()),
                by.as_object_mut(),
            ) {
                by.extend(given);
            }
            fields.insert("by".to_string(), by);
        }
        let wrong = |params: &Value| method.params.wrong(params);
        let params = match (wrong(&signed), wrong(&params)) {
            (None, _) => signed,
            (_, None) => params,
            (Some(signed), Some(plain)) => {
                return Err(bad(match plain.contains("`by`") {
                    true => signed,
                    false => plain,
                }));
            }
        };
        // 没写的几样照 kuaid 真发的补上
        found.push((method, method.params.written(&params).map_err(bad)?));
    }
    Ok(found)
}

/// 插件发来的：写给人看；它问的当场答。
fn answered(
    plugin: &str,
    kept: &Mutex<HashMap<String, String>>,
    peer: &Arc<Peer>,
    incoming: Incoming,
) {
    let (id, method, params) = match incoming {
        Incoming::Notify { method, params } => (None, method, params),
        Incoming::Request { id, method, params } => (Some(id), method, params),
    };
    errln!("← {method} {params}");
    match shape::from_plugin(&method).map(|one| one.params.wrong(&params)) {
        None => errln!("{method}{}{}", tr("："), tr("无法识别的方法")),
        Some(Some(said)) => errln!("{method}{}{said}", tr("：")),
        Some(None) => {}
    }
    let Some(id) = id else { return };
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    let answer = match method.as_str() {
        "host.ask" => {
            // 等人的时候接着收别的
            let (peer, plugin) = (peer.clone(), plugin.to_string());
            std::thread::spawn(move || peer.respond(id, asked(&plugin, params)));
            return;
        }
        "host.sessions" => rpc::result(HostSessions::default()),
        "host.mcp.list" => rpc::result(HostServers::default()),
        "host.skill.list" => rpc::result(HostSkills::default()),
        "host.memory.projects" => rpc::result(HostProjects::default()),
        "host.memory.search" => rpc::result(HostNotes::default()),
        // 照样写成了，不真的写
        "host.memory.save" => rpc::params(params).and_then(|ask: HostMemory| {
            rpc::result(HostNote {
                name: ask.name,
                about: ask.about,
                kind: ask.kind,
                quote: ask.quote,
                text: ask.text,
                ..HostNote::default()
            })
        }),
        // 当有人收着：插件报过一次就不再报的，走得到那一步
        "host.notice" => rpc::result(HostNoticed { heard: true }),
        "host.keep.get" | "host.keep.set" | "host.keep.delete" => {
            rpc::params(params).and_then(|HostKeep { id, value }| match method.as_str() {
                "host.keep.get" => rpc::result(HostKept {
                    value: kept.get(&id).cloned(),
                }),
                "host.keep.set" => {
                    kept.insert(id, value);
                    Ok(json!({}))
                }
                _ => {
                    kept.remove(&id);
                    Ok(json!({}))
                }
            })
        }
        _ => Err(RpcError::no_method(&method)),
    };
    peer.respond(id, answer);
}

/// `host.ask`：在终端里问。
fn asked(plugin: &str, params: Value) -> std::result::Result<Value, RpcError> {
    let ask: HostAsk = rpc::params(params)?;
    if ask.ask.is_empty() {
        // 没人在场
        return Err(RpcError::cancelled());
    }
    let form = AskForm {
        plugin: plugin.to_string(),
        title: ask.title,
        text: ask.text,
        errors: ask.errors,
        values: ask.values,
        fields: ask.fields.clone(),
        confirm: ask.confirm,
    };
    let typed = super::form::fill(&form).map_err(|_| RpcError::cancelled())?;
    let values: form::Values = serde_json::from_str(&typed).map_err(RpcError::bad_params)?;
    rpc::result(HostAnswer {
        values: form::filled(&ask.fields, &values),
    })
}

/// `<目录>/samples/<程序版本>/*.json`：名字（`版本/文件名`）和内容，按名字排。
fn samples(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for version in std::fs::read_dir(dir.join("samples"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for file in std::fs::read_dir(version.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = file.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let name = format!(
                    "{}/{}",
                    version.file_name().to_string_lossy(),
                    file.file_name().to_string_lossy()
                );
                found.push((name, path));
            }
        }
    }
    found.sort();
    found
}

/// 起着的一个插件（检查用）：丢掉时结束它。
struct Probe {
    peer: Arc<Peer>,
    child: std::process::Child,
    ponged: Arc<AtomicBool>,
    /// 认画面时要不要颜色：不要的，样本里录着的也不给
    colors: bool,
    needs: String,
    /// 给它放数据的临时目录：装着的那份正在用的不碰
    data: PathBuf,
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.peer.close();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

impl Probe {
    /// `on`：它发来的（心跳的回话除外）。
    fn start(
        manifest: &Manifest,
        dir: &Path,
        on: impl Fn(&Arc<Peer>, Incoming) + Send + 'static,
    ) -> std::result::Result<Probe, String> {
        let data = std::env::temp_dir().join(format!("kuai-plugin-check-{}", std::process::id()));
        let mut command =
            crate::native::plugin_command(manifest, dir, data.clone()).map_err(|err| err.said())?;
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let needs = match manifest.needs() {
            "" => String::new(),
            needs => tf!("（需要 {needs}）", needs = needs),
        };
        let mut child = command.spawn().map_err(|err| {
            tf!(
                "无法运行 {run}：{err}{needs}",
                run = manifest.run.join(" "),
                err = err,
                needs = needs
            )
        })?;
        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.kill();
            return Err(tr("无法运行插件").to_string());
        };
        std::thread::spawn(move || {
            rpc::lines(BufReader::new(stderr), rpc::LINE, |line, _| {
                errln!("{}", crate::launch_env::text_of(line));
                true
            });
        });
        let peer = Peer::new(stdin);
        let ponged = Arc::new(AtomicBool::new(false));
        let (reader, seen) = (peer.clone(), ponged.clone());
        std::thread::spawn(move || {
            let got = |incoming| match incoming {
                Incoming::Notify { method, .. } if method == "pong" => {
                    seen.store(true, Ordering::SeqCst);
                }
                other => on(&reader, other),
            };
            reader.read(BufReader::new(stdout), got, |line| {
                let line = crate::native::stray(line);
                errln!("{}", tf!("标准输出中有非协议内容：{line}", line));
            });
        });
        Ok(Probe {
            peer,
            child,
            ponged,
            colors: manifest.colors(),
            needs,
            data,
        })
    }

    /// 握手、发一次心跳等它回。
    fn handshake(&self, settings: form::Values) -> std::result::Result<Initialized, String> {
        let init = Initialize {
            protocol: fr_plugin::PROTOCOL,
            kuaid: crate::VERSION.to_string(),
            settings,
            os: fr_plugin::manifest::Os::here().id().to_string(),
        };
        let answer: Initialized = (self.peer)
            .call("initialize", json!(init), crate::native::HANDSHAKE)
            .and_then(|answer| rpc::answer("initialize", answer))
            .map_err(|err| {
                tf!(
                    "握手失败：{err}{needs}",
                    err = err.said(),
                    needs = self.needs.as_str()
                )
            })?;
        if answer.protocol != fr_plugin::PROTOCOL {
            return Err(tf!(
                "协议版本不一致：插件为 {theirs}，此版本的 Kuai 为 {ours}",
                theirs = answer.protocol,
                ours = fr_plugin::PROTOCOL
            ));
        }
        self.peer.notify("ping", json!({ "n": 1 }));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !self.ponged.load(Ordering::SeqCst) {
            if std::time::Instant::now() >= deadline {
                return Err(tr("插件未回应心跳（ping）").to_string());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(answer)
    }

    /// 每个样本的画面问一次 `view`，和样本里记的结果比。回不一致的：名字和原因。
    fn views(&self, samples: &[(String, PathBuf)]) -> Vec<(String, String)> {
        let mut wrong = Vec::new();
        for (index, (name, path)) in samples.iter().enumerate() {
            let read = std::fs::read_to_string(path)
                .map_err(|err| err.to_string())
                .and_then(|text| {
                    serde_json::from_str::<Value>(&text).map_err(|err| err.to_string())
                });
            let sample = match read {
                Ok(sample) => sample,
                Err(err) => {
                    wrong.push((name.clone(), tf!("无法读取：{err}", err = err)));
                    continue;
                }
            };
            let mut screen = match serde_json::from_value::<Screen>(sample["screen"].clone()) {
                Ok(screen) => screen,
                Err(err) => {
                    wrong.push((
                        name.clone(),
                        tf!("画面（screen）格式错误：{err}", err = err),
                    ));
                    continue;
                }
            };
            if !self.colors {
                (screen.lines.iter_mut()).for_each(|line| line.style.clear());
            }
            let Ok(expected) = serde_json::from_value::<View>(sample["view"].clone()) else {
                wrong.push((name.clone(), tr("未写明期望的结果（view）").to_string()));
                continue;
            };
            let ask = ViewAsk {
                at: At {
                    session: format!("check{index}"),
                    run: 1,
                    bind: 0,
                    serve: 1,
                },
                screen,
            };
            let answer: std::result::Result<View, _> = (self.peer)
                .call("view", json!(ask), Duration::from_secs(5))
                .and_then(|answer| rpc::answer("view", answer));
            match answer {
                Ok(view) if view == expected => {}
                Ok(view) => wrong.push((
                    name.clone(),
                    tf!(
                        "现在识别为 {view}",
                        view = serde_json::to_string(&view).unwrap_or_default().as_str()
                    ),
                )),
                Err(err) => wrong.push((name.clone(), err.message)),
            }
        }
        wrong
    }
}
