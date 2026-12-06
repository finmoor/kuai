//! 主机页的「导入」：`~/.ssh/config`（窗口那台主机的，由它的 kuaid 读），electerm 导出的书签（在这台
//! 电脑上选文件）。读出来的列在右边的面板里，勾选后一批存进主机表。
//!
//! - `~/.ssh/config` 里的主机存的是别名：连接时 ssh 照那份设置连（地址、端口、用户名、私钥、跳板都在
//!   那里），面板里的地址只是给人认的。
//! - electerm 的书签存地址、端口、用户名、登录方式、分类（多级的照样建成各级分组，同一上级下同名的
//!   并进已有的）、备注、初始目录、密码（本机窗口进系统的凭据管理器，别的主机的窗口存在那台主机上）；
//!   只有一级跳转、跳的那台也在主机表或这一批里时设成跳板机。写在书签里的私钥内容、多级跳转不导入；
//!   不是 SSH 的书签跳过。

use std::path::Path;

use fr_core::protocol::SshConfigHost;
use fr_core::store::{Group, GroupTree, Op};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{Disableable as _, Selectable as _};
use serde_json::Value;

use super::*;

/// 书签文件最大这么大
const FILE_MAX: u64 = 16 << 20;

/// 从哪导入。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Config,
    /// electerm 的书签文件（文件名）
    Electerm(String),
}

/// 读出来的一台。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Candidate {
    name: String,
    /// 交给 ssh 的目标
    destination: String,
    /// 给人认的地址（和名字一样就不写）
    detail: String,
    /// 分组：从顶层起各级的名称，空的是未分组
    groups: Vec<String>,
    password_auth: bool,
    password: Option<String>,
    /// 跳板机的目标
    jump: Option<String>,
    note: Option<String>,
    start_dir: Option<String>,
    /// 主机表里已经有这个地址
    exists: bool,
    on: bool,
}

/// 右边的导入面板。
pub(super) struct Import {
    source: Source,
    /// 读出来的；None 是还在读
    items: Option<Vec<Candidate>>,
    /// 跳过了几条不是 SSH 的书签
    skipped: usize,
    error: Option<SharedString>,
    _task: Task<()>,
}

/// `~/.ssh/config` 里的一台：存别名。
fn from_config(host: SshConfigHost) -> Candidate {
    let mut detail = host.host.clone().unwrap_or_else(|| host.alias.clone());
    if let Some(user) = &host.user {
        detail = format!("{user}@{detail}");
    }
    if let Some(port) = host.port {
        detail = format!("{detail}:{port}");
    }
    Candidate {
        // 托管平台的（`User git`）一般不是要登录的主机：默认不勾
        on: host.user.as_deref() != Some("git"),
        detail: match detail == host.alias {
            true => String::new(),
            false => detail,
        },
        name: host.alias.clone(),
        destination: host.alias,
        ..Candidate::default()
    }
}

/// electerm 导出的书签（`bookmarks-*.json`）：`{bookmarkGroups, bookmarks}`，也认只有书签的数组。
/// 返回 SSH 的那些，和跳过了几条别的（串口、远程桌面之类，没写地址的）。不是这种文件是 None。
pub(super) fn parse_electerm(text: &str) -> Option<(Vec<Candidate>, usize)> {
    let list = |value: Option<Value>| match value {
        Some(Value::Array(list)) => list,
        _ => Vec::new(),
    };
    let (bookmarks, groups) = match serde_json::from_str(text).ok()? {
        Value::Array(list) => (list, Vec::new()),
        Value::Object(mut map) if map.contains_key("bookmarks") => (
            list(map.remove("bookmarks")),
            list(map.remove("bookmarkGroups")),
        ),
        _ => return None,
    };
    // 每一条都得像书签（写着地址或类型），不然是别的 JSON 文件
    let bookmarkish = |value: &Value| value["host"].is_string() || value["type"].is_string();
    if !bookmarks.iter().all(bookmarkish) {
        return None;
    }
    let text_of = |value: &Value, key: &str| -> String {
        value[key].as_str().unwrap_or_default().trim().to_string()
    };
    let filled = |text: String| (!text.is_empty()).then_some(text);
    // 地址、用户名、端口：交给 ssh 的目标，和给人认的写法
    let target_of = |value: &Value| -> Option<(String, String)> {
        let (host, user) = (text_of(value, "host"), text_of(value, "username"));
        let port = match &value["port"] {
            Value::Number(port) => port.as_u64().and_then(|port| u16::try_from(port).ok()),
            Value::String(port) => port.trim().parse().ok(),
            _ => None,
        };
        let port = port.filter(|port| ![0, 22].contains(port));
        let target = Target {
            host: host.clone(),
            user: user.clone(),
            port: port.map(|port| port.to_string()).unwrap_or_default(),
        };
        let destination = target.compose();
        if host.is_empty() || !Target::well_formed(&destination) {
            return None;
        }
        let mut detail = match user.is_empty() {
            true => host,
            false => format!("{user}@{host}"),
        };
        if let Some(port) = port {
            detail = format!("{detail}:{port}");
        }
        Some((destination, detail))
    };
    // 书签所在的分类和它的各级上级（子分类记在上级的 bookmarkGroupIds 里），从顶层起的名称；默认的
    // 那个分类在顶层、不算分组；绕成圈的到重复处为止
    let lists = |group: &Value, key: &str, id: &str| {
        !id.is_empty()
            && (group[key].as_array())
                .is_some_and(|ids| ids.iter().any(|item| item.as_str() == Some(id)))
    };
    let groups_of = |id: &str| -> Vec<String> {
        let (mut names, mut seen) = (Vec::new(), Vec::new());
        let mut next = groups.iter().find(|group| lists(group, "bookmarkIds", id));
        while let Some(group) = next {
            let at = group["id"].as_str().unwrap_or_default();
            if at == "default" || seen.contains(&at) {
                break;
            }
            seen.push(at);
            names.extend(filled(text_of(group, "title")));
            next = groups.iter().find(|up| lists(up, "bookmarkGroupIds", at));
        }
        names.reverse();
        names
    };
    let (mut items, mut skipped) = (Vec::new(), 0);
    for bookmark in &bookmarks {
        let ssh = matches!(bookmark["type"].as_str(), None | Some("" | "ssh"));
        let Some((destination, detail)) = target_of(bookmark).filter(|_| ssh) else {
            skipped += 1;
            continue;
        };
        // 密码不去空格
        let password = bookmark["password"].as_str().unwrap_or_default();
        let password_auth = match bookmark["authType"].as_str() {
            Some("password") => true,
            Some(_) => false,
            None => !password.is_empty(),
        };
        let hops = bookmark["connectionHoppings"].as_array();
        let jump = match hops.map(Vec::as_slice) {
            Some([only]) => target_of(only).map(|(destination, _)| destination),
            _ => None,
        };
        items.push(Candidate {
            name: filled(text_of(bookmark, "title")).unwrap_or_else(|| text_of(bookmark, "host")),
            destination,
            detail,
            groups: groups_of(bookmark["id"].as_str().unwrap_or_default()),
            password_auth,
            password: filled(password.to_string()).filter(|_| password_auth),
            jump,
            note: filled(text_of(bookmark, "description")),
            start_dir: filled(text_of(bookmark, "startDirectory")),
            exists: false,
            on: true,
        });
    }
    Some((items, skipped))
}

/// 读选中的书签文件。出错时是给用户看的那句话。
fn read_electerm(path: &Path) -> Result<(Vec<Candidate>, usize), String> {
    let shown = path.display().to_string();
    let failed = |err: std::io::Error| tf!("无法读取 {path}：{err}", path = shown, err = err);
    let size = std::fs::metadata(path).map_err(failed)?.len();
    let text = match size <= FILE_MAX {
        true => std::fs::read_to_string(path).map_err(failed)?,
        false => String::new(),
    };
    parse_electerm(&text).ok_or_else(|| tr("所选文件不是 electerm 导出的书签").to_string())
}

/// 路径（从顶层起各级的名称）对到的分组：逐级在上一级的子分组里按名称找。空路径是 None。
fn group_at<'a>(groups: &'a [Group], path: &[String]) -> Option<&'a Group> {
    let tree = GroupTree(groups);
    let mut found: Option<&'a Group> = None;
    for name in path {
        let under = found.map(|group| group.id.as_str());
        found = Some(
            tree.children(under)
                .into_iter()
                .find(|group| &group.name == name)?,
        );
    }
    found
}

/// 各条路径上还没有的分组逐级新建（上级在前，id 依次取 `ids`），加进 `groups`。返回新建的。
fn add_groups(
    groups: &mut Vec<Group>,
    paths: &[Vec<String>],
    mut ids: impl Iterator<Item = String>,
) -> Vec<Group> {
    let mut added = Vec::new();
    for path in paths {
        for depth in 1..=path.len() {
            if group_at(groups, &path[..depth]).is_some() {
                continue;
            }
            let Some(id) = ids.next() else {
                return added;
            };
            let group = Group {
                id,
                name: path[depth - 1].clone(),
                parent: group_at(groups, &path[..depth - 1]).map(|group| group.id.clone()),
                ..Group::default()
            };
            groups.push(group.clone());
            added.push(group);
        }
    }
    added
}

impl SshPage {
    /// 主机表里已经有的地址标出来，不勾。
    fn settle(&self, mut items: Vec<Candidate>, cx: &App) -> Vec<Candidate> {
        let hosts = self.app.read(cx).ssh_hosts(&self.home);
        for item in &mut items {
            let same = |host: &Host| host.destination == item.destination;
            item.exists = hosts.iter().any(same);
            item.on &= !item.exists;
        }
        items
    }

    fn open_import(&mut self, import: Import, cx: &mut Context<Self>) {
        self.import = Some(import);
        self.picked = None;
        self.picks.clear();
        self.armed = None;
        self.group_form = None;
        cx.notify();
    }

    /// 「导入 › ~/.ssh/config」：窗口的那台主机上的。
    fn import_config(&mut self, cx: &mut Context<Self>) {
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let read = conn.ssh_config().await;
            this.update(cx, |this, cx| {
                let items = (read.as_ref().ok())
                    .map(|hosts| hosts.iter().cloned().map(from_config).collect::<Vec<_>>())
                    .map(|items| this.settle(items, cx));
                let waiting = |import: &&mut Import| import.source == Source::Config;
                if let Some(import) = this.import.as_mut().filter(waiting) {
                    import.error = read.err().map(|err| format!("{err:#}").into());
                    import.items = items;
                }
                cx.notify();
            })
            .ok();
        });
        let import = Import {
            source: Source::Config,
            items: None,
            skipped: 0,
            error: None,
            _task: task,
        };
        self.open_import(import, cx);
    }

    /// 「导入 › electerm 书签…」：在这台电脑上选导出的文件。
    fn import_electerm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("选择 electerm 书签文件").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = (path.file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default();
            let read = cx
                .background_spawn(async move { read_electerm(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match read {
                Ok((items, skipped)) => {
                    let import = Import {
                        source: Source::Electerm(name),
                        items: Some(this.settle(items, cx)),
                        skipped,
                        error: None,
                        _task: Task::ready(()),
                    };
                    this.open_import(import, cx);
                }
                Err(text) => {
                    window.push_notification(Notification::error(text).autohide(false), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_import(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        let items = self
            .import
            .as_mut()
            .and_then(|import| import.items.as_mut());
        if let Some(item) = items.and_then(|items| items.get_mut(at)) {
            item.on = on && !item.exists;
        }
        cx.notify();
    }

    pub(super) fn close_import(&mut self, cx: &mut Context<Self>) {
        self.import = None;
        cx.notify();
    }

    /// 「导入 N 台」：勾着的一批存进主机表，分组按路径逐级对（没有的新建），密码另存。
    fn apply_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.import.as_mut().and_then(|import| import.items.take());
        let picked: Vec<Candidate> = (items.into_iter().flatten())
            .filter(|item| item.on && !item.exists)
            .collect();
        self.import = None;
        cx.notify();
        if picked.is_empty() {
            return;
        }
        let app = self.app.read(cx);
        let existing = app.ssh_hosts(&self.home);
        let mut groups = app.ssh_groups(&self.home);
        // kuaid 不认得上级时只按最后一级对顶层的分组
        let tree_ok = app.ssh_tree(&self.home);
        let paths: Vec<Vec<String>> = (picked.iter())
            .map(|item| match tree_ok {
                true => item.groups.clone(),
                false => item.groups.last().cloned().into_iter().collect(),
            })
            .collect();
        let group_ids = app.ssh_new_ids(&self.home, 'g', paths.iter().map(Vec::len).sum());
        let mut ops: Vec<Op> = add_groups(&mut groups, &paths, group_ids.into_iter())
            .into_iter()
            .map(|group| Op::PutGroup { group })
            .collect();
        let ids = app.ssh_new_ids(&self.home, 'h', picked.len());
        // 跳板机：按地址对到主机表里的、这一批里的
        let jump_of = |target: &str| {
            let known = existing.iter().find(|host| host.destination == target);
            let batch = picked.iter().position(|item| item.destination == target);
            (known.map(|host| host.id.clone())).or_else(|| batch.map(|at| ids[at].clone()))
        };
        let mut secrets: Vec<(Host, String)> = Vec::new();
        for ((item, id), path) in picked.iter().zip(&ids).zip(&paths) {
            let group = group_at(&groups, path);
            let host = Host {
                id: id.clone(),
                name: item.name.clone(),
                destination: item.destination.clone(),
                password_auth: item.password_auth,
                group: group.map(|group| group.id.clone()),
                jump: (item.jump.as_deref().and_then(jump_of)).filter(|jump| jump != id),
                note: item.note.clone(),
                start_dir: item.start_dir.clone(),
                ..Host::default()
            };
            if let Some(password) = &item.password {
                secrets.push((host.clone(), password.clone()));
            }
            ops.push(Op::PutHost { host });
        }
        let home = self.home.clone();
        if !(self.app).update(cx, |app, cx| app.apply(&home, ops, cx)) {
            return;
        }
        self.filter = hosts::Filter::All;
        self.keep_passwords(secrets, window, cx);
    }

    /// 导入的密码：本机窗口存进系统的凭据管理器，别的主机的窗口存在那台主机上。
    fn keep_passwords(
        &self,
        secrets: Vec<(Host, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if secrets.is_empty() {
            return;
        }
        let conn = match self.is_local() {
            true => None,
            false => self.app.read(cx).ssh_conn(&self.home),
        };
        let local = self.is_local();
        cx.spawn_in(window, async move |this, cx| {
            let failed: Option<String> = match conn {
                Some(conn) => {
                    let mut failed = None;
                    for (host, secret) in &secrets {
                        let saved = conn.ssh_secret(&host.id, Some(secret.as_str())).await;
                        if let Err(err) = saved {
                            failed = Some(format!("{err:#}"));
                            break;
                        }
                    }
                    failed
                }
                // 钥匙圈锁着时要等用户，不在界面线程上存
                None if local => {
                    let save = async move {
                        let mut each = secrets.iter();
                        each.find_map(|(host, secret)| {
                            crate::secrets::set(&data::loose(host), secret).err()
                        })
                    };
                    cx.background_spawn(save).await
                }
                None => Some(tr("主机未连接").to_string()),
            };
            let Some(err) = failed else {
                return;
            };
            this.update_in(cx, |_, window, cx| {
                let text = tf!("主机已导入，密码未保存：{err}", err = err);
                window.push_notification(Notification::error(text).autohide(false), cx);
            })
            .ok();
        })
        .detach();
    }

    /// 主机页顶上的「导入」。
    pub(super) fn render_import_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        Button::new("ssh-import")
            .label(tr("导入"))
            .dropdown_caret(true)
            .selected(self.import.is_some())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (config, electerm) = (this.clone(), this.clone());
                menu.item(
                    PopupMenuItem::new("~/.ssh/config").on_click(move |_, _, cx| {
                        config.update(cx, |this, cx| this.import_config(cx)).ok();
                    }),
                )
                .item(
                    PopupMenuItem::new(tr("electerm 书签…")).on_click(move |_, window, cx| {
                        (electerm.update(cx, |this, cx| this.import_electerm(window, cx))).ok();
                    }),
                )
            })
            .into_any_element()
    }

    /// 右边的导入面板。
    pub(super) fn render_import(&self, import: &Import, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let source: SharedString = match &import.source {
            Source::Config if self.is_local() => "~/.ssh/config".into(),
            Source::Config => tf!("{home} 的 ~/.ssh/config", home = self.home_name(cx)).into(),
            Source::Electerm(name) => name.clone().into(),
        };
        let head = h_flex()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("导入主机")),
            )
            .child(
                ui::head_button("ssh-import-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.close_import(cx))),
            );
        let note = |text: SharedString, color: Hsla| {
            div()
                .py(px(6.))
                .text_size(ui::text_px(13.))
                .text_color(color)
                .child(text)
        };
        let mut body = v_flex().child(
            ui::clipped("ssh-import-source", source)
                .text_size(ui::text_px(12.5))
                .text_color(muted),
        );
        let items = import.items.as_deref().unwrap_or_default();
        body = match (&import.error, &import.items) {
            (Some(error), _) => body.child(note(error.clone(), danger)),
            (None, None) => body.child(
                h_flex()
                    .py(px(6.))
                    .gap(px(8.))
                    .text_size(ui::text_px(13.))
                    .text_color(muted)
                    .child(Spinner::new().small())
                    .child(tr("正在读取…")),
            ),
            (None, Some(items)) if items.is_empty() => {
                body.child(note(tr("暂无可导入的主机").into(), muted))
            }
            (None, Some(_)) => body,
        };
        for (at, item) in items.iter().enumerate() {
            let mark = match item.exists {
                // 已经有的不能勾：占着勾选框的位置
                true => div().flex_none().size(px(16.)).into_any_element(),
                false => Checkbox::new(("ssh-import-check", at))
                    .checked(item.on)
                    .on_click(
                        cx.listener(move |this, on: &bool, _, cx| this.toggle_import(at, *on, cx)),
                    )
                    .into_any_element(),
            };
            let path = item.groups.join(" / ");
            let second: Vec<&str> = [item.detail.as_str(), path.as_str()]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect();
            let text = v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    ui::clipped(("ssh-import-name", at), item.name.clone())
                        .text_size(ui::text_px(13.5))
                        .when(item.exists, |el| el.text_color(muted)),
                )
                .when(!second.is_empty(), |el| {
                    el.child(
                        ui::clipped(("ssh-import-detail", at), second.join(" · "))
                            .text_size(ui::text_px(12.))
                            .text_color(muted),
                    )
                });
            let row = h_flex()
                .min_h(px(30.))
                .gap(px(10.))
                .child(mark)
                .child(text)
                .when(item.exists, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .text_size(ui::text_px(12.))
                            .text_color(muted)
                            .child(tr("已存在")),
                    )
                });
            body = body.child(row);
        }
        let count = items.iter().filter(|item| item.on).count();
        let foot = v_flex()
            .child(
                Button::new("ssh-import-apply")
                    .primary()
                    .w_full()
                    .label(tf!("导入 {n} 台", n = count.to_string()))
                    .disabled(count == 0)
                    .on_click(cx.listener(|this, _, window, cx| this.apply_import(window, cx))),
            )
            .when(import.skipped > 0, |foot| {
                foot.child(
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(tf!(
                            "已跳过 {n} 条非 SSH 书签。",
                            n = import.skipped.to_string()
                        )),
                )
            });
        Self::panel(head, body, foot, cx)
    }
}

#[cfg(test)]
mod tests {
    use fr_core::protocol::SshConfigHost;
    use fr_core::store::Group;

    use super::{add_groups, from_config, group_at, parse_electerm};

    #[test]
    fn ssh_config_里的主机存别名_地址只给人看() {
        let web = from_config(SshConfigHost {
            alias: "web".into(),
            host: Some("203.0.113.7".into()),
            user: Some("deploy".into()),
            port: Some(2222),
        });
        assert_eq!(
            (web.name.as_str(), web.destination.as_str(), web.on),
            ("web", "web", true)
        );
        assert_eq!(web.detail, "deploy@203.0.113.7:2222");
        // 没写地址的不重复写一遍别名；托管平台的默认不勾
        let bare = from_config(SshConfigHost {
            alias: "db".into(),
            ..SshConfigHost::default()
        });
        assert_eq!(bare.detail, "");
        let forge = from_config(SshConfigHost {
            alias: "git.example.com".into(),
            user: Some("git".into()),
            ..SshConfigHost::default()
        });
        assert!(!forge.on);
        assert_eq!(forge.detail, "git@git.example.com");
    }

    #[test]
    fn 读_electerm_的书签() {
        let text = r#"{
          "bookmarkGroups": [
            {"id": "default", "title": "default", "bookmarkIds": ["b1"]},
            {"id": "g1", "title": "生产", "bookmarkIds": ["b2", "b3", "b5"]}
          ],
          "bookmarks": [
            {"id": "b1", "title": "web", "host": "203.0.113.7", "port": 22, "username": "deploy",
             "authType": "password", "password": " p w ", "description": "前端", "type": "ssh"},
            {"id": "b2", "host": "198.51.100.5", "port": "2222", "username": "ops",
             "authType": "privateKey", "privateKey": "-----BEGIN-----", "password": "unused",
             "startDirectory": "/srv",
             "connectionHoppings": [{"host": "203.0.113.7", "port": 22, "username": "deploy"}]},
            {"id": "b3", "title": "串口", "type": "serial", "path": "COM3"},
            {"id": "b4", "title": "没写地址", "host": " "},
            {"id": "b5", "title": "两级", "host": "192.0.2.9",
             "connectionHoppings": [{"host": "a"}, {"host": "b"}]}
          ]
        }"#;
        let (items, skipped) = parse_electerm(text).unwrap();
        assert_eq!((items.len(), skipped), (3, 2));
        let web = &items[0];
        assert_eq!(
            (web.name.as_str(), web.destination.as_str()),
            ("web", "deploy@203.0.113.7")
        );
        assert_eq!(web.detail, "deploy@203.0.113.7");
        assert!(web.password_auth && web.on);
        assert_eq!(web.password.as_deref(), Some(" p w "));
        assert_eq!(
            (web.groups.is_empty(), web.note.as_deref()),
            (true, Some("前端"))
        );
        // 没起名字的用地址；带端口的写成 ssh://；私钥登录的不带密码；一级跳转记下跳的那台
        let db = &items[1];
        assert_eq!(db.name, "198.51.100.5");
        assert_eq!(db.destination, "ssh://ops@198.51.100.5:2222");
        assert_eq!(db.detail, "ops@198.51.100.5:2222");
        assert!(!db.password_auth && db.password.is_none());
        assert_eq!(db.groups, ["生产"]);
        assert_eq!(db.start_dir.as_deref(), Some("/srv"));
        assert_eq!(db.jump.as_deref(), Some("deploy@203.0.113.7"));
        // 多级跳转不认
        assert_eq!(
            (items[2].name.as_str(), items[2].jump.as_deref()),
            ("两级", None)
        );
        assert!(!items[2].password_auth);
        // 只有书签的数组、单独一条书签
        let (list, _) = parse_electerm(r#"[{"host": "a.example.com", "password": "x"}]"#).unwrap();
        assert!(list[0].password_auth && list[0].password.is_some());
        // 不是书签文件
        assert!(parse_electerm("{}").is_none());
        assert!(parse_electerm(r#"{"host": "a.example.com", "language": "en"}"#).is_none());
        assert!(parse_electerm(r#"[1, {"host": "a.example.com"}]"#).is_none());
        assert!(parse_electerm(r#"{"bookmarks": [{"name": "x"}]}"#).is_none());
        assert!(parse_electerm("not json").is_none());
        assert!(parse_electerm("").is_none());
    }

    #[test]
    fn electerm_的多级分类_从顶层起各级的名称() {
        let text = r#"{
          "bookmarkGroups": [
            {"id": "default", "title": "default", "bookmarkIds": ["b1"], "bookmarkGroupIds": ["g9"]},
            {"id": "g1", "title": "客户", "bookmarkIds": [], "bookmarkGroupIds": ["g2"], "level": 1},
            {"id": "g2", "title": "甲公司", "bookmarkIds": ["b2"], "bookmarkGroupIds": ["g3"], "level": 2},
            {"id": "g3", "title": "生产", "bookmarkIds": ["b3"]},
            {"id": "g9", "title": "默认下面的", "bookmarkIds": ["b4"]},
            {"id": "g7", "title": "甲", "bookmarkIds": ["b5"], "bookmarkGroupIds": ["g8"]},
            {"id": "g8", "title": "乙", "bookmarkGroupIds": ["g7"]}
          ],
          "bookmarks": [
            {"id": "b1", "host": "192.0.2.1"}, {"id": "b2", "host": "192.0.2.2"},
            {"id": "b3", "host": "192.0.2.3"}, {"id": "b4", "host": "192.0.2.4"},
            {"id": "b5", "host": "192.0.2.5"}, {"id": "b6", "host": "192.0.2.6"}
          ]
        }"#;
        let (items, _) = parse_electerm(text).unwrap();
        let groups: Vec<Vec<&str>> = (items.iter())
            .map(|item| item.groups.iter().map(String::as_str).collect())
            .collect();
        // 默认的分类、没有分类的是未分组；默认分类下面的子分类算顶层
        assert_eq!(groups[0], Vec::<&str>::new());
        assert_eq!(groups[1], ["客户", "甲公司"]);
        assert_eq!(groups[2], ["客户", "甲公司", "生产"]);
        assert_eq!(groups[3], ["默认下面的"]);
        // 绕成圈的到重复处为止
        assert_eq!(groups[4], ["乙", "甲"]);
        assert_eq!(groups[5], Vec::<&str>::new());
    }

    #[test]
    fn 导入的分组按路径逐级对_没有的新建() {
        let group = |id: &str, name: &str, parent: Option<&str>| Group {
            id: id.into(),
            name: name.into(),
            parent: parent.map(Into::into),
            ..Group::default()
        };
        let mut groups = vec![
            group("c", "客户", None),
            group("a", "甲公司", Some("c")),
            // 同名的顶层分组不算「客户 / 甲公司 / 生产」里的那一级
            group("p", "生产", None),
        ];
        let path =
            |names: &[&str]| -> Vec<String> { names.iter().map(|name| name.to_string()).collect() };
        let paths = [
            path(&["客户", "甲公司", "生产"]),
            path(&["客户", "乙公司"]),
            path(&[]),
            path(&["客户", "甲公司", "生产"]),
            path(&["实验室"]),
        ];
        let ids = (1..).map(|n| format!("n{n}"));
        let added = add_groups(&mut groups, &paths, ids);
        let shown: Vec<(&str, &str, Option<&str>)> = (added.iter())
            .map(|group| {
                (
                    group.id.as_str(),
                    group.name.as_str(),
                    group.parent.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("n1", "生产", Some("a")),
                ("n2", "乙公司", Some("c")),
                ("n3", "实验室", None)
            ]
        );
        let at = |names: &[&str]| group_at(&groups, &path(names)).map(|group| group.id.clone());
        assert_eq!(at(&["客户", "甲公司", "生产"]).as_deref(), Some("n1"));
        assert_eq!(at(&["生产"]).as_deref(), Some("p"));
        assert_eq!(at(&[]), None);
        assert_eq!(at(&["客户", "丙公司"]), None);
    }
}
