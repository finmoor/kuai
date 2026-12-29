//! 「远程」页：当前主机（发起连接的那台）上存的主机、插件自动列出的主机、快捷命令，和它上面已打开的终端
//! （电脑上开的也在）、手机开着的网页视图。怎么排、怎么写由 [`fr_front::ssh`]、[`fr_front::remote`] 算，和网页版、
//! 电脑版同一套；表单、来源见 [`crate::remote`]。

use std::time::Duration;

use fr_channel::{Connection, TermItem};
use fr_core::i18n::tr;
use fr_core::plugins::Plugins;
use fr_core::store::Op;
use fr_core::tf;
use fr_front::remote::{self, HostLook, HostWay, MarkChoice, RemoteRow, RemoteSource};
use fr_front::ssh::{HostCard, OpenView, TermState, group_hex};
use futures::StreamExt as _;

use crate::app::{Core, CoreError, Inner};
use crate::board::{Board, now_ms};
use crate::remote::{RemoteWeb, Webs};
use crate::ssh::runtime;

/// 等 kuaid 开出会话最多这么久
const OPEN_WAIT: Duration = Duration::from_secs(30);
/// 登录完以前留着开会话的那条流（kuaid 替 ssh 问的话跟着它），最多这么久
const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshPage {
    /// 已打开的终端、网页视图
    pub open: Vec<SshTermRow>,
    /// 按分组排的主机，没分组的在后，自动列出的一个来源一段排最后
    pub groups: Vec<SshGroupView>,
    /// 全部分组（添加主机时选），名字是完整路径
    pub group_options: Vec<GroupOption>,
    pub snippets: Vec<SnippetView>,
    /// 手机开着的网页视图，一台主机一个
    pub webs: Vec<RemoteWeb>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshTermRow {
    /// 会话的编号；网页视图的是空的
    pub id: String,
    /// `terminal`、`web`
    pub view: String,
    /// 主机的 id
    pub host: String,
    /// 主机的名字
    pub name: String,
    /// 起过名字的写名字，不然「终端 2」；不能再开几个的写连接方式
    pub label: String,
    /// 能再开几个的终端；不然是一条连接
    pub many: bool,
    pub way: HostWay,
    /// 屏幕上最后一行
    pub preview: String,
    pub state: TermState,
    /// 没连上、断开的原因
    pub reason: String,
    /// 连着时经过的几台（经的电脑、跳板机，「 › 」隔开）；直连的是空的
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshGroupView {
    /// 分组的 id，或来源的 `插件/编号`；未分组的是空的
    pub id: String,
    /// 只有未分组的一段时是空的
    pub name: String,
    /// `#rrggbb`；没有颜色的是空的
    pub color: String,
    /// 自动列出的一段：哪个来源
    pub source: Option<RemoteSource>,
    pub hosts: Vec<SshHostRow>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshHostRow {
    pub id: String,
    pub name: String,
    /// `用户@地址`，端口不是 22 的带上
    pub address: String,
    /// `#rrggbb`；没有颜色的是空的
    pub color: String,
    /// 有连着的终端、网页视图
    pub connected: bool,
    /// 路径标记：经的那台的名称，固定直连的写「直连」；自动直连的是空的
    pub route: String,
    /// 路径是固定的
    pub pinned: bool,
    pub way: HostWay,
    pub look: HostLook,
    /// 缺插件的：缺哪个（还不知道是没装还是停用了，详情里再写）；不缺的是空的
    pub lack: String,
    /// 来源说它没开着
    pub off: bool,
    /// 自动列出的（只读）
    pub found: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GroupOption {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SnippetView {
    pub id: String,
    pub name: String,
    pub command: String,
}

/// 主机详情。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SshHostDetail {
    pub id: String,
    pub name: String,
    pub way: HostWay,
    /// 连着几个
    pub live: u32,
    /// 没连着时的状态：「未连接」，自动列出的写来源说的「在线」「离线」
    pub state: String,
    /// 自动列出的：来源的名字；自己加的是空的
    pub source: String,
    pub look: HostLook,
    /// 「系统」能选的标志；不能改的是空的
    pub marks: Vec<MarkChoice>,
    pub rows: Vec<RemoteRow>,
}

/// 打开了哪一样。
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RemoteOpened {
    pub host: String,
    /// `terminal`、`web`
    pub view: String,
    /// 会话的编号；网页视图的是空的
    pub term: String,
}

fn row_of(card: HostCard) -> SshHostRow {
    SshHostRow {
        lack: lack_of(&card.way),
        look: card.look,
        id: card.id,
        name: card.name,
        address: card.address,
        color: card.color,
        connected: card.live > 0,
        route: card.route,
        pinned: card.pinned,
        way: card.way,
        off: card.off,
        found: !card.source.is_empty(),
    }
}

/// 缺插件的写缺哪个，不缺的是空的。
fn lack_of(way: &HostWay) -> String {
    match way.missing.is_empty() {
        true => String::new(),
        false => remote::lack(&Plugins::default(), &way.missing, &way.id).text,
    }
}

/// 这一页的样子。`online`：当前主机连着；`me` 是它的名字；`webs` 是手机开着的网页视图。
pub(crate) fn page(board: &Board, online: bool, me: &str, webs: &Webs) -> SshPage {
    let tree = board.store().group_tree();
    let views: Vec<OpenView> = webs.views(online);
    let mut open = Vec::new();
    for host in board.ssh_terms(online, &[], &views) {
        for row in host.terms {
            open.push(SshTermRow {
                preview: (board.info(&row.term))
                    .map(|info| info.last.clone())
                    .unwrap_or_default(),
                path: match row.state {
                    TermState::Connected => board.ssh_path(&row.term),
                    _ => String::new(),
                },
                id: match row.view.as_str() {
                    "terminal" => row.term,
                    _ => String::new(),
                },
                view: row.view,
                host: host.id.clone(),
                name: host.name.clone(),
                label: row.label,
                many: host.many,
                way: host.way.clone(),
                state: row.state,
                reason: row.reason,
            });
        }
    }
    let view = board.ssh_hosts(("all", "", ""), online, me);
    let mut sources = view.sources;
    let mut groups: Vec<SshGroupView> = Vec::new();
    let alone = view.sections.len() == 1 && sources.is_empty();
    for section in view.sections {
        let source = (sources.iter())
            .position(|one| one.id == section.source)
            .map(|at| sources.remove(at));
        let loose = section.group.is_empty() && source.is_none();
        groups.push(SshGroupView {
            color: match section.group.as_str() {
                "" => String::new(),
                group => group_hex(tree, group),
            },
            name: match alone && loose {
                true => String::new(),
                false => section.title,
            },
            id: match &source {
                Some(source) => source.id.clone(),
                None => section.group,
            },
            source,
            hosts: section.hosts.into_iter().map(row_of).collect(),
        });
    }
    // 还没列出来的、没列成的：段头写着在更新、为什么没列成
    groups.extend(sources.into_iter().map(|source| SshGroupView {
        id: source.id.clone(),
        name: source.name.clone(),
        color: String::new(),
        source: Some(source),
        hosts: Vec::new(),
    }));
    // 网页视图开着的主机也算连着
    for host in groups.iter_mut().flat_map(|group| &mut group.hosts) {
        host.connected |= online && webs.up(&host.id);
    }
    let store = board.store();
    SshPage {
        open,
        groups,
        group_options: (tree.walk().into_iter())
            .map(|(group, _)| GroupOption {
                id: group.id.clone(),
                name: tree.path(&group.id, " / "),
            })
            .collect(),
        snippets: (store.snippets.iter())
            .map(|snippet| SnippetView {
                id: snippet.id.clone(),
                name: snippet.name.clone(),
                command: snippet.command.clone(),
            })
            .collect(),
        webs: webs.shown(online),
    }
}

#[uniffi::export]
impl Core {
    /// 主机 `id` 的详情；没有这台是 None。要问存着哪些密码，在后台线程上调。
    pub fn ssh_host_detail(&self, host: String, id: String) -> Option<SshHostDetail> {
        let conn = self.inner.conn_of(&host);
        let stored = conn
            .as_ref()
            .map(|conn| crate::remote::stored(conn, &id))
            .unwrap_or_default();
        let me = self.inner.name_of(&host);
        let made = |board: &Board, webs: &Webs| {
            let now = now_ms() / 1000;
            let detail = board.ssh_detail(&id, &me, now, conn.is_some(), &stored)?;
            let found = board.store().found_by(&id);
            Some(SshHostDetail {
                live: detail.live as u32 + u32::from(conn.is_some() && webs.up(&id)),
                id: detail.id,
                name: detail.name,
                source: found.map_or_else(String::new, |found| found.shown().to_string()),
                state: tr(match found.map(|found| found.off.contains(&id)) {
                    None => "未连接",
                    Some(false) => "在线",
                    Some(true) => "离线",
                })
                .to_string(),
                way: detail.way,
                look: detail.look,
                marks: detail.marks,
                // 状态已经写了
                rows: (detail.rows.into_iter())
                    .filter(|row| row.name != tr("状态"))
                    .collect(),
            })
        };
        self.inner.read_remote(&host, made).flatten()
    }

    /// 手动选主机 `id` 的系统标志；空的是改回自动识别。
    pub fn ssh_mark(&self, host: String, id: String, mark: String) -> Result<(), CoreError> {
        let conn = self.live(&host)?;
        runtime().block_on(conn.state_apply(vec![Op::MarkHost { id, mark }]))?;
        Ok(())
    }

    /// 打开主机 `id`：照它默认的那种视图（`view` 是空的），或者指定的一种。有连着、正在连的就是它，不然由当前主机
    /// 新开。终端照普通终端打开（[`Core::open_term`]），网页视图的样子在 [`SshPage::webs`] 里。
    pub fn remote_open(
        &self,
        host: String,
        id: String,
        view: String,
    ) -> Result<RemoteOpened, CoreError> {
        let view = match view.is_empty() {
            true => self.first_view(&host, &id)?,
            false => view,
        };
        if view == "web" {
            self.inner.open_web(&host, &id, false)?;
            return Ok(RemoteOpened {
                host: id,
                view,
                term: String::new(),
            });
        }
        let conn = self.live(&host)?;
        let slot = self
            .inner
            .read_board(&host, |board| board.ssh_slot(&id))
            .ok_or_else(offline)?;
        let term = match slot.existing {
            Some(term) => term,
            None => {
                let start = start_ssh(&conn, &id, &slot.key);
                let (term, mut stream) = runtime().block_on(start)?;
                // 登录完以前留着这条流：kuaid 替 ssh 问的话（主机密钥、密码）跟着它来
                runtime().spawn(async move {
                    let _ = logged_in(&mut stream).await;
                });
                term
            }
        };
        Ok(RemoteOpened {
            host: id,
            view,
            term,
        })
    }
}

impl Core {
    /// 主机 `id` 默认打开哪种视图；手机上打不开、缺插件的是错误。
    pub(crate) fn first_view(&self, host: &str, id: &str) -> Result<String, CoreError> {
        let way = self
            .inner
            .read_board(host, |board| {
                let known = board.store().host(id);
                known.map(|known| remote::host_way(board.machine(), known))
            })
            .flatten();
        let Some(way) = way else {
            return Err(CoreError::Failed {
                reason: tf!("未找到主机 {id}", id),
            });
        };
        match way.views.first() {
            Some(view) => Ok(view.id.clone()),
            None => Err(CoreError::Failed {
                reason: match way.refuse.is_empty() {
                    true => lack_of(&way),
                    false => way.refuse,
                },
            }),
        }
    }
}

impl Inner {
    /// 主机 `host` 叫什么（电脑自己的，或者名单里的）；没有这台是空的。
    pub(crate) fn name_of(&self, host: &str) -> String {
        self.with_hosts(|config, servers| match host == crate::app::HUB {
            true => config.hub.as_ref().map(|hub| hub.name.clone()),
            false => (servers.iter())
                .find(|server| server.id == host)
                .map(|server| server.name.clone()),
        })
        .unwrap_or_default()
    }
}

pub(crate) fn offline() -> CoreError {
    CoreError::Failed {
        reason: tr("主机未连接").to_string(),
    }
}

/// 由当前主机开一个连到 `id` 的终端，会话名是 `key`：返回会话的编号和它的流。
pub(crate) async fn start_ssh(
    conn: &Connection,
    id: &str,
    key: &str,
) -> anyhow::Result<(String, fr_channel::TermStream)> {
    let (cols, rows) = crate::term::last_view();
    let mut stream = conn.ssh_open(&fr_core::protocol::SshOpen {
        host: id.into(),
        key: key.into(),
        cols,
        rows,
        quiet: true,
        ..Default::default()
    });
    let term = loop {
        match tokio::time::timeout(OPEN_WAIT, stream.next()).await {
            Ok(Some(Ok(TermItem::Opened { term, .. }))) => break term,
            Ok(Some(Ok(_))) => continue,
            Ok(Some(Err(err))) => return Err(err),
            Ok(None) => anyhow::bail!("{}", tr("主机连接已断开")),
            Err(_) => anyhow::bail!("{}", tr("主机响应超时")),
        }
    };
    Ok((term, stream))
}

/// 等终端登录上目标主机。没登录上（出错结束、断了、等了 [`LOGIN_WAIT`]）返回原因。
pub(crate) async fn logged_in(stream: &mut fr_channel::TermStream) -> anyhow::Result<()> {
    let waited = tokio::time::timeout(LOGIN_WAIT, async {
        while let Some(item) = stream.next().await {
            match item? {
                TermItem::Ssh(brief) if brief.connected => return Ok(()),
                TermItem::Ssh(brief) if brief.reason.is_some() => {
                    anyhow::bail!("{}", brief.reason.unwrap_or_default())
                }
                TermItem::Exited(_) => break,
                _ => {}
            }
        }
        anyhow::bail!("{}", tr("主机连接已断开"))
    })
    .await;
    waited.unwrap_or_else(|_| Err(anyhow::anyhow!(tr("主机响应超时"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_core::program::{Hosted, hosted};
    use fr_core::protocol::{SessionKind, SshBrief, TermInfo};
    use fr_core::store::{Connect, Found, Group, Host, Store};

    fn host(id: &str, group: Option<&str>, plugged: Option<(&str, &str)>) -> Host {
        Host {
            id: id.into(),
            name: id.into(),
            destination: match plugged {
                None => format!("ops@{id}"),
                Some(_) => String::new(),
            },
            group: group.map(str::to_string),
            connect: plugged.map(|(plugin, address)| Connect {
                plugin: plugin.into(),
                id: plugin.into(),
                address: address.into(),
                ..Connect::default()
            }),
            ..Host::default()
        }
    }

    fn board(machine: &str, store: Store) -> Board {
        fr_core::offers::Client::Mobile.set();
        let offers = [
            r#"{"plugin":"vnc","id":"vnc","name":"VNC","kind":"connect","views":["web"],"address":"{host}"}"#,
            r#"{"plugin":"ftp","id":"ftp","name":"FTP","kind":"connect","views":["files"],"address":"{host}"}"#,
        ];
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
        let mut board = Board::new(false);
        board.set_machine(machine.to_string());
        board.set_store(store);
        board
    }

    #[test]
    fn 远程页_连接方式写在地址后面_缺插件的和自动列出的() {
        let mut off = host("tail.b", None, None);
        off.name = "b".into();
        let store = Store {
            groups: vec![Group {
                id: "g".into(),
                name: "生产".into(),
                color: Some("#112233".into()),
                ..Group::default()
            }],
            hosts: vec![
                host("web", Some("g"), None),
                host("desk", None, Some(("vnc", "10.0.0.5"))),
                host("nas", None, Some(("ftp", "10.0.0.6"))),
                host("old", None, Some(("telnet", "10.0.0.7"))),
            ],
            found: vec![
                Found {
                    id: "tail/net".into(),
                    name: "Tailscale".into(),
                    hosts: vec![off],
                    off: vec!["tail.b".into()],
                    ..Found::default()
                },
                Found {
                    id: "zero/net".into(),
                    name: "ZeroTier".into(),
                    pending: true,
                    ..Found::default()
                },
            ],
            ..Store::default()
        };
        let page = page(&board("page-1", store), true, "home", &Webs::default());
        let names: Vec<(&str, usize)> = (page.groups.iter())
            .map(|group| (group.name.as_str(), group.hosts.len()))
            .collect();
        assert_eq!(
            names,
            [
                ("生产", 1),
                ("未分组", 3),
                ("Tailscale", 1),
                ("ZeroTier", 0)
            ]
        );
        assert_eq!(page.groups[0].color, "#112233");
        let loose = &page.groups[1].hosts;
        let of = |id: &str| loose.iter().find(|one| one.id == id).unwrap();
        assert_eq!(
            (of("desk").look.way.as_str(), of("desk").off),
            ("VNC", false)
        );
        assert_eq!(of("desk").way.views[0].id, "web");
        assert!(of("nas").way.refuse.contains("手机版不支持 FTP"));
        assert_eq!(of("old").lack, "需要插件「telnet」");
        assert_eq!(of("desk").lack, "");
        let found = &page.groups[2].hosts[0];
        assert!(found.off && found.found);
        // 还没列出来的来源也有一段：看得见在更新
        assert!(page.groups[3].source.as_ref().unwrap().pending);
    }

    #[test]
    fn 只有未分组的一段不写标题() {
        let store = Store {
            hosts: vec![host("web", None, None)],
            ..Store::default()
        };
        let page = page(&board("page-2", store), true, "home", &Webs::default());
        assert_eq!((page.groups.len(), page.groups[0].name.as_str()), (1, ""));
    }

    #[test]
    fn 打开着的_终端和网页视图各一行() {
        let store = Store {
            hosts: vec![
                host("web", None, None),
                host("desk", None, Some(("vnc", "10.0.0.5"))),
            ],
            ..Store::default()
        };
        let mut board = board("page-3", store);
        let term = |key: &str, connected: bool| TermInfo {
            term: format!("t-{key}"),
            key: key.into(),
            kind: SessionKind::Ssh,
            alive: true,
            last: "$ ".into(),
            ssh: Some(SshBrief {
                connected,
                ..SshBrief::default()
            }),
            ..TermInfo::default()
        };
        board.set_sessions(vec![term("ssh/web", true)]);
        let mut webs = Webs::default();
        webs.begin("desk");
        let rows = |page: &SshPage| -> Vec<(String, String, String, TermState)> {
            (page.open.iter())
                .map(|row| {
                    (
                        row.host.clone(),
                        row.view.clone(),
                        row.label.clone(),
                        row.state,
                    )
                })
                .collect()
        };
        let shown = page(&board, true, "home", &webs);
        assert_eq!(
            rows(&shown),
            [
                (
                    "desk".into(),
                    "web".into(),
                    "VNC".into(),
                    TermState::Connecting
                ),
                (
                    "web".into(),
                    "terminal".into(),
                    "终端 1".into(),
                    TermState::Connected
                ),
            ]
        );
        assert_eq!(shown.open[1].preview, "$ ");
        assert!(!shown.open[0].many && shown.open[1].many);
        // 和主机断着：不知道还连没连着
        let shown = page(&board, false, "home", &webs);
        assert!(shown.open.iter().all(|row| row.state == TermState::Unknown));
    }
}
