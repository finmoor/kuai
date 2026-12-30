//! 窗口的主机（标题栏主机菜单里的，[`Store::servers`]）怎么接入：SSH，或者插件带来的接入方式（清单的
//! `[[reach]]`）；插件自动列出的（[`Found::servers`]）叠在名单上，只读。SSH 那张表单各端自己的，不在这里。
//!
//! `machine` 一律是名单所在的那台（机器标识），插件装在它上面。

use std::collections::{BTreeMap, HashMap};

use fr_core::form::{self, Field, Kind, Values};
use fr_core::i18n::{tr, trc};
use fr_core::offers::{self, Offer};
use fr_core::plugins::Plugins;
use fr_core::store::{Found, Reach, Server, Store};
use fr_core::tf;

use crate::form::FormCell;
use crate::remote::{RemoteLack, RemoteRow, field_text, lacking, lists_hosts, text};

/// 一种接入方式。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ReachWay {
    /// `插件/编号`；SSH 是空的
    pub id: String,
    pub name: String,
    /// SVG 的文字，单色；SSH、没写图标的是空的
    pub icon: String,
}

/// 名单里的一台怎么接入。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ServerWay {
    /// `插件/编号`；SSH 是空的
    pub id: String,
    /// SSH、缺插件的是空的
    pub name: String,
    pub icon: String,
    /// 缺的插件的名字：没装、停用了、换成没有它的一版（[`lack`]）
    pub missing: String,
    /// 自动列出它的来源的名字：只读；自己加的是空的
    pub source: String,
    /// 自动列出它的来源（`插件/编号`）
    pub source_id: String,
}

/// 主机菜单里的一段：自己加的在最前（`id` 是空的），插件自动列出的一个来源一段。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ServerGroup {
    /// `插件/来源`
    pub id: String,
    pub name: String,
    /// 名字下面写的一句：正在列、没列成、一台也没有
    pub note: String,
    pub servers: Vec<ServerItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ServerItem {
    pub id: String,
    pub name: String,
    pub way: ServerWay,
    pub disabled: bool,
    /// 来源说它现在没开着
    pub off: bool,
    /// 连过的：机器标识
    pub machine: String,
}

/// 表单（插件的接入方式）里填着的。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ReachForm {
    /// 改的那台；新建是空的
    pub id: String,
    /// `插件/编号`
    pub way: String,
    /// 各格里写着的（同 [`form::submit`]）
    pub typed: HashMap<String, String>,
    pub name: String,
    pub start_dir: String,
    /// 启动时自动连接
    pub auto_connect: bool,
}

/// 打开表单要的。
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ReachFormView {
    pub form: ReachForm,
    /// 接入方式的名字
    pub name: String,
    pub icon: String,
    pub cells: Vec<FormCell>,
    /// 名称留空时用什么
    pub name_hint: String,
    /// 由哪个插件接入
    pub plugin: String,
}

fn way_of(offer: &Offer) -> ReachWay {
    ReachWay {
        id: offer.key(),
        name: offer.shown().to_string(),
        icon: offer.icon.clone(),
    }
}

/// 主机 `machine` 上名为 `id`（`插件/编号`）的接入方式，不管这一端有没有。
fn offer(machine: &str, id: &str) -> Option<Offer> {
    let mut all = offers::anywhere(machine, "reach").into_iter();
    all.find(|one| one.key() == id)
}

/// 「添加主机」时能选的接入方式：SSH 在最前，插件带来的照插件的名字排。
pub fn reaches(machine: &str) -> Vec<ReachWay> {
    let mut all = offers::of(machine, "reach");
    all.sort_by(|a, b| a.plugin.cmp(&b.plugin));
    let ssh = ReachWay {
        name: "SSH".to_string(),
        ..ReachWay::default()
    };
    [ssh].into_iter().chain(all.iter().map(way_of)).collect()
}

/// 主机 `id` 怎么接入、是不是自动列出的；名单里没有它是 None。
pub fn server_way(store: &Store, machine: &str, id: &str) -> Option<ServerWay> {
    let server = store.server(id)?;
    let source = store.found_by(id);
    let listed = ServerWay {
        source: source
            .map(|one| one.shown().to_string())
            .unwrap_or_default(),
        source_id: source.map(|one| one.id.clone()).unwrap_or_default(),
        ..ServerWay::default()
    };
    let Some(reach) = &server.reach else {
        return Some(listed);
    };
    let way = reach.kind();
    let known = offer(machine, &way);
    Some(ServerWay {
        id: way,
        name: known
            .as_ref()
            .map(|one| one.shown().to_string())
            .unwrap_or_default(),
        missing: match known {
            Some(_) => String::new(),
            None => reach.plugin.clone(),
        },
        icon: known.map(|one| one.icon).unwrap_or_default(),
        ..listed
    })
}

/// 接入方式写给人看的名字；缺插件的是编号。
pub fn reach_name(machine: &str, reach: &Reach) -> String {
    offers::name_of(machine, "reach", &reach.kind()).unwrap_or_else(|| reach.kind())
}

/// 一台主机缺插件 `name`（同 [`crate::remote::lack`]）：`way` 是它的接入方式（[`ServerWay::id`]）。
pub fn lack(plugins: &Plugins, name: &str, way: &str) -> RemoteLack {
    lacking(plugins, "reach", name, way)
}

/// 内置的来源 `found` 没什么可列的（没装 WSL）：没用过的人不用看见它。
fn unused(machine: &str, found: &Found) -> bool {
    found.servers.is_empty()
        && found.error.is_empty()
        && (offers::of(machine, "hosts").iter()).any(|one| one.builtin && one.key() == found.id)
}

/// 主机菜单里的各段。来源现在没开着的排在自己那段的最后；一台也没列出来的来源留着名字，写一句为什么。
pub fn menu(store: &Store, machine: &str) -> Vec<ServerGroup> {
    let item = |server: &Server, off: bool| ServerItem {
        id: server.id.clone(),
        name: match server.name.trim() {
            "" => server.shown_target(),
            name => name.to_string(),
        },
        way: server_way(store, machine, &server.id).unwrap_or_default(),
        disabled: server.disabled,
        off,
        machine: server.machine.clone().unwrap_or_default(),
    };
    let own = ServerGroup {
        servers: store.servers.iter().map(|one| item(one, false)).collect(),
        ..ServerGroup::default()
    };
    let mut found: Vec<&Found> = (store.found.iter())
        .filter(|one| !one.servers.is_empty() || !lists_hosts(machine, one))
        .filter(|one| !unused(machine, one))
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    let listed = found.into_iter().map(|one| {
        let is_off = |server: &&Server| one.off.contains(&server.id);
        let on = one.servers.iter().filter(|server| !is_off(server));
        let off = one.servers.iter().filter(is_off);
        ServerGroup {
            id: one.id.clone(),
            name: one.shown().to_string(),
            note: note(one),
            servers: (on.map(|server| item(server, false)))
                .chain(off.map(|server| item(server, true)))
                .collect(),
        }
    });
    [own].into_iter().chain(listed).collect()
}

/// 来源名字下面写的一句；列好了、有主机的是空的。
fn note(found: &Found) -> String {
    let reason = found.error.trim().trim_end_matches(['。', '.']);
    match (reason.is_empty(), found.servers.is_empty()) {
        (false, _) => tf!("更新失败：{reason}", reason),
        (true, false) => String::new(),
        (true, true) if found.pending => tr("正在读取…").to_string(),
        (true, true) => tr("暂无主机").to_string(),
    }
}

/// 表单：`way` 是哪种接入方式，`id` 是改的那台（空的是新建）。没有这种接入方式的是 None。
pub fn open_reach(store: &Store, machine: &str, way: &str, id: &str) -> Option<ReachFormView> {
    let offer = offer(machine, way)?;
    let server = store.servers.iter().find(|one| one.id == id);
    let reach = (server.and_then(|server| server.reach.as_ref())).filter(|one| one.kind() == way);
    let values = reach.map(|one| one.values.clone()).unwrap_or_default();
    let cells: Vec<FormCell> = (form::cells(&offer.fields, &values, &[]).into_iter())
        .map(FormCell::from)
        .collect();
    Some(ReachFormView {
        form: ReachForm {
            id: server.map(|one| one.id.clone()).unwrap_or_default(),
            way: way.to_string(),
            typed: (cells.iter())
                .map(|cell| (cell.id.clone(), cell.text.clone()))
                .collect(),
            name: server.map(|one| one.name.clone()).unwrap_or_default(),
            start_dir: (server.and_then(|one| one.start_dir.clone())).unwrap_or_default(),
            auto_connect: server.is_none_or(|one| !one.manual_connect),
        },
        name_hint: match naming(&offer) {
            Some(field) => tf!("留空使用「{label}」", label = field.shown()),
            None => tf!("留空使用「{label}」", label = trc("字段", "接入方式")),
        },
        cells,
        name: offer.shown().to_string(),
        icon: offer.icon.clone(),
        plugin: offer.plugin,
    })
}

/// 名称留空时用的那一格：头一个能写字的。
fn naming(offer: &Offer) -> Option<&Field> {
    offer.fields.iter().find(|field| field.kind == Kind::Text)
}

fn default_name(offer: &Offer, values: &Values) -> String {
    naming(offer)
        .and_then(|field| text(&form::value_text(field, values.get(&field.id))))
        .unwrap_or_else(|| offer.shown().to_string())
}

/// 表单收成主机，编号是 `id`；没填对的说是哪一项。改已有的（`base` 是打开表单时的样子）只套改过的几样，没动的
/// 留着别处刚改的。
pub fn save_reach(
    store: &Store,
    machine: &str,
    form: &ReachForm,
    base: Option<&ReachForm>,
    id: &str,
) -> Result<Server, String> {
    let offer = offer(machine, &form.way).ok_or_else(|| tr("不支持此接入方式").to_string())?;
    let typed: BTreeMap<String, String> = form.typed.clone().into_iter().collect();
    let values = form::submit(&offer.fields, &typed, &[])?;
    let old = store.servers.iter().find(|one| one.id == form.id);
    let mut server = old.cloned().unwrap_or_default();
    server.id = id.to_string();
    let kept = (server.reach.as_ref()).is_some_and(|reach| reach.kind() == form.way);
    if !kept || base.is_none_or(|base| base.typed != form.typed) {
        server.reach = Some(Reach {
            plugin: offer.plugin.clone(),
            id: offer.id.clone(),
            values: values.clone(),
        });
    }
    if base.is_none_or(|base| base.name != form.name) {
        server.name = text(&form.name).unwrap_or_else(|| default_name(&offer, &values));
    }
    if base.is_none_or(|base| base.start_dir != form.start_dir) {
        server.start_dir = text(&form.start_dir);
    }
    if base.is_none_or(|base| base.auto_connect != form.auto_connect) {
        server.manual_connect = !form.auto_connect;
    }
    Ok(server)
}

/// 不经 SSH 的一台写成几行：接入方式、填了的各格。SSH 的、名单里没有的是空的。
pub fn server_rows(store: &Store, machine: &str, id: &str) -> Vec<RemoteRow> {
    let Some(reach) = store.server(id).and_then(|server| server.reach.as_ref()) else {
        return Vec::new();
    };
    let row = |name: &str, value: String| RemoteRow::new(name, value, String::new());
    let Some(offer) = offer(machine, &reach.kind()) else {
        return vec![row(tr("主机地址"), reach.shown())];
    };
    let mut rows = vec![row(trc("字段", "接入方式"), offer.shown().to_string())];
    let stored = Default::default();
    for field in &offer.fields {
        if let Some(value) = field_text(machine, field, &reach.values, &stored) {
            rows.push(row(field.shown(), value));
        }
    }
    rows
}

/// 自动列出的主机 `id` 另存一份的样子：编号 `new`，之后和来源没有关系。不是列出来的是 None。
pub fn keep_server(store: &Store, id: &str, new: &str, name: &str) -> Option<Server> {
    store.found_by(id)?;
    let server = store.server(id)?.clone();
    Some(Server {
        id: new.to_string(),
        name: text(name).unwrap_or(server.name),
        ..server
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::program::{Hosted, hosted};
    use serde_json::json;

    const DOCKER: &str = r#"{"plugin":"docker-reach","id":"docker","name":"Docker 容器","icon":"<svg/>","kind":"reach",
        "fields":[{"id":"container","label":"容器","required":true,"source":true},{"id":"user","label":"用户"},
        {"id":"start","label":"未运行时启动容器","kind":"bool","default":true}]}"#;
    const LIST: &str =
        r#"{"plugin":"docker-reach","id":"containers","name":"Docker 容器","kind":"hosts"}"#;
    const WSL: &str = r#"{"plugin":"wsl-reach","id":"wsl","name":"WSL 发行版","kind":"reach",
        "fields":[{"id":"distro","label":"发行版","source":true}]}"#;

    fn install(machine: &str, offers: &[&str]) {
        let offers = (offers.iter())
            .map(|one| serde_json::from_str(one).unwrap())
            .collect();
        hosted(
            machine,
            &Hosted {
                offers,
                ..Hosted::default()
            },
        );
    }

    fn source(servers: Vec<Server>, off: &[&str], error: &str, pending: bool) -> Found {
        let id = |name: &&str| format!("docker-reach.containers.{name}");
        Found {
            id: "docker-reach/containers".into(),
            name: "Docker 容器".into(),
            servers,
            off: off.iter().map(id).collect(),
            error: error.into(),
            pending,
            ..Found::default()
        }
    }

    fn container(id: &str, values: serde_json::Value) -> Server {
        Server {
            id: id.into(),
            name: id.into(),
            reach: Some(Reach {
                plugin: "docker-reach".into(),
                id: "docker".into(),
                values: serde_json::from_value(values).unwrap(),
            }),
            ..Server::default()
        }
    }

    fn typed(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        let pair = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
        pairs.iter().map(pair).collect()
    }

    #[test]
    fn 能选的接入方式_ssh_在最前_没装插件时只有它() {
        assert_eq!(reaches("servers-none").len(), 1);
        install("servers-ways", &[WSL, DOCKER]);
        let names: Vec<String> = (reaches("servers-ways").into_iter())
            .map(|one| one.name)
            .collect();
        assert_eq!(names, ["SSH", "Docker 容器", "WSL 发行版"]);
    }

    #[test]
    fn 主机菜单_自己的在前_来源一个一段_没开着的在最后() {
        install("servers-menu", &[DOCKER, LIST]);
        let id = |name: &str| format!("docker-reach.containers.{name}");
        let ssh = Server {
            id: "s1".into(),
            destination: "dev@10.0.0.5".into(),
            ..Server::default()
        };
        let mut store = Store {
            servers: vec![ssh, container("s2", json!({"container": "web"}))],
            found: vec![source(
                vec![
                    container(&id("db"), json!({"container": "db"})),
                    container(&id("api"), json!({"container": "api"})),
                ],
                &["db"],
                "",
                false,
            )],
            ..Store::default()
        };
        let groups = menu(&store, "servers-menu");
        assert_eq!(groups.len(), 2);
        // 没起名字的写地址；接入方式的图标跟着
        assert_eq!(groups[0].servers[0].name, "dev@10.0.0.5");
        assert_eq!(groups[0].servers[0].way, ServerWay::default());
        assert_eq!(groups[0].servers[1].way.icon, "<svg/>");
        let listed: Vec<(&str, bool)> = (groups[1].servers.iter())
            .map(|one| (one.name.as_str(), one.off))
            .collect();
        let (api, db) = (id("api"), id("db"));
        assert_eq!(listed, [(api.as_str(), false), (db.as_str(), true)]);
        assert_eq!(groups[1].note, "");
        // 一台也没有的来源也写着，说明为什么
        for (error, pending, note) in [
            ("无法连接 Docker。", false, "更新失败：无法连接 Docker"),
            ("", true, "正在读取…"),
            ("", false, "暂无主机"),
        ] {
            store.found = vec![source(Vec::new(), &[], error, pending)];
            assert_eq!(menu(&store, "servers-menu")[1].note, note);
        }
        // 只列「远程」页主机的来源不在这里
        store.found[0].id = "tailscale-hosts/tailnet".into();
        assert_eq!(menu(&store, "servers-menu").len(), 1);
    }

    #[test]
    fn 内置的来源_没有可列的不写_出错的写() {
        let mut distros = LIST.replace("docker-reach", "wsl-reach");
        distros = distros.replace(r#""kind":"hosts""#, r#""kind":"hosts","builtin":true"#);
        install("servers-unused", &[WSL, &distros]);
        let groups = |servers: Vec<Server>, error: &str, pending: bool| {
            let found = Found {
                id: "wsl-reach/containers".into(),
                ..source(servers, &[], error, pending)
            };
            let store = Store {
                found: vec![found],
                ..Store::default()
            };
            menu(&store, "servers-unused").len()
        };
        assert_eq!(groups(Vec::new(), "", false), 1);
        assert_eq!(groups(Vec::new(), "", true), 1);
        assert_eq!(groups(Vec::new(), "wsl.exe 未响应", false), 2);
        let distro = container("wsl-reach.containers.Ubuntu", json!({}));
        assert_eq!(groups(vec![distro], "", false), 2);
    }

    #[test]
    fn 怎么接入_缺插件的认得出缺哪个_自动列出的写来源() {
        install("servers-way", &[DOCKER, LIST]);
        let listed = "docker-reach.containers.web";
        let mut wsl = container("s2", json!({}));
        wsl.reach.as_mut().unwrap().plugin = "wsl-reach".into();
        let store = Store {
            servers: vec![
                Server {
                    id: "s1".into(),
                    destination: "dev".into(),
                    ..Server::default()
                },
                wsl,
            ],
            found: vec![Found {
                id: "docker-reach/containers".into(),
                name: "Docker 容器".into(),
                servers: vec![container(
                    listed,
                    json!({"container": "web", "user": "root", "start": true}),
                )],
                ..Found::default()
            }],
            ..Store::default()
        };
        let way = |id: &str| server_way(&store, "servers-way", id).unwrap();
        assert_eq!(way("s1"), ServerWay::default());
        assert_eq!(
            (way("s2").missing.as_str(), way("s2").name.as_str()),
            ("wsl-reach", "")
        );
        let one = way(listed);
        assert_eq!(
            (one.name.as_str(), one.source_id.as_str()),
            ("Docker 容器", "docker-reach/containers")
        );
        assert!(server_way(&store, "servers-way", "gone").is_none());
        let rows: Vec<(String, String)> = (server_rows(&store, "servers-way", listed).into_iter())
            .map(|row| (row.name, row.value))
            .collect();
        let row = |name: &str, value: &str| (name.to_string(), value.to_string());
        assert_eq!(
            rows,
            [
                row("接入方式", "Docker 容器"),
                row("容器", "web"),
                row("用户", "root"),
                row("未运行时启动容器", "是"),
            ]
        );
        // 另存一份：换了编号，来源的设置照旧
        let kept = keep_server(&store, listed, "s9", " 网站 ").unwrap();
        assert_eq!((kept.id.as_str(), kept.name.as_str()), ("s9", "网站"));
        assert_eq!(kept.reach, store.server(listed).unwrap().reach);
        assert!(keep_server(&store, "s1", "s9", "").is_none());
    }

    #[test]
    fn 表单_名称留空用头一格_改的时候没动的不盖回去() {
        install("servers-form", &[DOCKER, WSL]);
        let machine = "servers-form";
        let mut store = Store::default();
        let view = open_reach(&store, machine, "docker-reach/docker", "").unwrap();
        assert_eq!(view.name_hint, "留空使用「容器」");
        assert!(view.form.auto_connect && view.cells[0].source);
        assert!(open_reach(&store, machine, "docker-reach/gone", "").is_none());
        // 必填的没填
        assert!(save_reach(&store, machine, &view.form, None, "s1").is_err());
        let mut form = view.form;
        form.typed.extend(typed(&[("container", "web")]));
        form.start_dir = " /app ".into();
        let made = save_reach(&store, machine, &form, None, "s1").unwrap();
        assert_eq!((made.id.as_str(), made.name.as_str()), ("s1", "web"));
        assert_eq!(made.start_dir.as_deref(), Some("/app"));
        assert_eq!(made.reach.as_ref().unwrap().values["start"], json!(true));
        // 头一格也空着：接入方式的名字
        let blank = open_reach(&store, machine, "wsl-reach/wsl", "")
            .unwrap()
            .form;
        assert_eq!(
            save_reach(&store, machine, &blank, None, "s2")
                .unwrap()
                .name,
            "WSL 发行版"
        );
        // 开着表单的时候别处改了名字、停用了它：只套改过的初始目录
        store.servers = vec![made];
        let base = open_reach(&store, machine, "docker-reach/docker", "s1")
            .unwrap()
            .form;
        store.servers[0].name = "网站".into();
        store.servers[0].disabled = true;
        let mut form = base.clone();
        form.start_dir = String::new();
        let saved = save_reach(&store, machine, &form, Some(&base), "s1").unwrap();
        assert_eq!((saved.name.as_str(), saved.disabled), ("网站", true));
        assert_eq!(saved.start_dir, None);
    }
}
