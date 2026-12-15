//! 「导入」对话框：左边选来源（读哪台主机上的九种程序，或选文件），右边列出读到的、按来源的文件夹
//! 分好，勾选后存进窗口那台的主机表（`ssh.import.apply`，读法、改法见 kuaid 的 `sshx::import`、
//! `fr_core::ssh_import`）。已存在的（地址、端口、用户名相同）默认不勾，勾上即更新。程序存的会话由
//! 所选那台的 kuaid 读（密码在那台解出来），选的文件由本机的 kuaid 读。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use fr_core::protocol::{ImportFile, SshImportRead};
use fr_core::ssh::Target;
use fr_core::ssh_import::{self, Batch, Candidate, Source};
use gpui_kit::component::Disableable as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;

use super::*;

/// 选的文件夹最多读这么多个文件、一共这么大
const FILES: usize = 4096;
const TOTAL: u64 = 64 << 20;

/// 导入后的分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grouping {
    /// 按来源的文件夹
    Source,
    /// 都放进以来源命名的分组，文件夹在它下面
    Under,
    /// 不分组
    Flat,
}

pub(super) struct ImportDialog {
    app: Entity<AppState>,
    page: WeakEntity<SshPage>,
    /// 窗口那台：存到它的主机表
    home: String,
    /// 读哪台上的程序（机器的键）
    machine: String,
    /// 那台上各程序存着几台；还没读到是 None
    counts: Option<BTreeMap<Source, usize>>,
    source: Source,
    /// 选的文件：名称、内容
    file: Option<(SharedString, Vec<ImportFile>)>,
    /// 选的 Kuai 文件加了密，还没打开
    locked: bool,
    passphrase: Entity<InputState>,
    /// 口令不对：下次画时全选口令框，重输直接盖掉
    retype: bool,
    /// 读出来的；None 是还没读
    batch: Option<Batch>,
    reading: bool,
    error: Option<SharedString>,
    /// 各台勾没勾（和 `batch.items` 一一对应）
    on: Vec<bool>,
    /// 收起的文件夹
    folded: HashSet<Vec<String>>,
    search: Entity<InputState>,
    grouping: Grouping,
    passwords: bool,
    keys: bool,
    applying: bool,
    /// 第几次读：晚回来的旧结果不算
    turn: u64,
    _watch: Vec<Subscription>,
}

impl SshPage {
    /// 「导入…」
    pub(super) fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, home) = (self.app.clone(), self.home.clone());
        let page = cx.entity().downgrade();
        let view = cx.new(|cx| ImportDialog::new(app, page, home, window, cx));
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(940.))
                .p_0()
                .close_button(false)
                // 回车由输入框处理（口令框是「打开」），不关对话框
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }

    /// 主机页顶上的「导入…」「导出…」。
    pub(super) fn render_port_buttons(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap(px(8.))
            .child(
                Button::new("ssh-import")
                    .label(tr("导入…"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
            )
            .when(!self.app.read(cx).ssh_hosts(&self.home).is_empty(), |el| {
                el.child(
                    Button::new("ssh-export")
                        .label(tr("导出…"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_export(window, cx))),
                )
            })
    }
}

/// 选的文件或文件夹读成要交给 kuaid 的（文件夹里的含子文件夹，太多、太大的不读）。
fn read_picked(path: &Path) -> Result<Vec<ImportFile>, String> {
    let failed =
        |err: std::io::Error| tf!("无法读取 {path}：{err}", path = path.display(), err = err);
    let file = |path: &Path, name: String| -> Result<ImportFile, String> {
        let data = std::fs::read(path).map_err(failed)?;
        Ok(ImportFile {
            path: name,
            data: fr_core::b64::encode(&data),
        })
    };
    if !path.is_dir() {
        let size = std::fs::metadata(path).map_err(failed)?.len();
        if size > ssh_import::FILE_MAX {
            return Err(tr("文件过大").to_string());
        }
        let name =
            (path.file_name()).map_or_else(String::new, |name| name.to_string_lossy().into());
        return Ok(vec![file(path, name)?]);
    }
    let (mut out, mut total) = (Vec::new(), 0u64);
    let mut stack = vec![(path.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = match rel.is_empty() {
                true => name,
                false => format!("{rel}/{name}"),
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && depth < 8 {
                stack.push((entry.path(), rel, depth + 1));
                continue;
            }
            let size = entry.metadata().map_or(u64::MAX, |meta| meta.len());
            if !kind.is_file() || size > ssh_import::FILE_MAX {
                continue;
            }
            if out.len() >= FILES || total + size > TOTAL {
                return Ok(out);
            }
            total += size;
            out.push(file(&entry.path(), rel)?);
        }
    }
    Ok(out)
}

/// Kuai 文件加没加密（最外层写着 `cipher`）。
fn kuai_locked(files: &[ImportFile]) -> bool {
    let Some(data) = files
        .first()
        .and_then(|file| fr_core::b64::decode(&file.data))
    else {
        return false;
    };
    ssh_import::kuai_encrypted(&data)
}

/// 左栏来源的小方块：缩写和颜色。
fn badge(source: Source) -> (&'static str, u32) {
    match source {
        Source::Openssh => ("SSH", 0x94a3b8),
        Source::Xshell => ("Xs", 0xfb923c),
        Source::Putty => ("Pu", 0x60a5fa),
        Source::Mobaxterm => ("Mx", 0x4ade80),
        Source::Securecrt => ("Cr", 0xa78bfa),
        Source::Finalshell => ("Fs", 0x38bdf8),
        Source::Windterm => ("Wt", 0xf472b6),
        Source::Tabby => ("Tb", 0xfacc15),
        Source::Winscp => ("Ws", 0x2dd4bf),
        Source::Electerm => ("el", 0x86efac),
        Source::Csv => ("CSV", 0x94a3b8),
        Source::Kuai => ("K", 0x8aaaff),
    }
}

/// 选文件时选文件夹的来源（会话一个文件一个）。
fn wants_folder(source: Source) -> bool {
    matches!(
        source,
        Source::Xshell | Source::Securecrt | Source::Finalshell
    )
}

/// 勾选框：勾上、部分勾上（None）、没勾。
pub(super) fn check_box(on: Option<bool>, cx: &App) -> Div {
    let theme = cx.theme();
    let filled = on != Some(false);
    div()
        .flex_none()
        .size(px(15.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .when(filled, |el| el.bg(theme.primary))
        .when(!filled, |el| {
            el.border_1().border_color(ui::tones(cx).line_strong)
        })
        .children(filled.then(|| {
            let icon = match on {
                Some(true) => IconName::Check,
                _ => IconName::Minus,
            };
            Icon::new(icon)
                .size(px(11.))
                .text_color(theme.primary_foreground)
        }))
}

/// 一组里勾了几台：全勾是 Some(true)，一台没勾是 Some(false)，部分是 None。
fn tri(on: usize, all: usize) -> Option<bool> {
    match on {
        0 => Some(false),
        n if n == all => Some(true),
        _ => None,
    }
}

#[derive(Clone, Copy)]
enum Chip {
    Plain,
    Outline,
    Update,
    New,
    Warn,
}

/// 小标。
fn chip(text: &'static str, kind: Chip, cx: &App) -> Div {
    let theme = cx.theme();
    let base = div()
        .flex_none()
        .h(px(20.))
        .px(px(7.))
        .rounded(px(5.))
        .flex()
        .items_center()
        .text_size(ui::text_px(11.5))
        .child(text);
    match kind {
        Chip::Plain => base.bg(theme.list_hover).text_color(theme.muted_foreground),
        Chip::Outline => (base.border_1())
            .border_color(theme.border)
            .text_color(theme.muted_foreground),
        Chip::Update => base
            .bg(theme.primary.opacity(0.14))
            .text_color(theme.primary),
        Chip::New => base
            .bg(theme.success.opacity(0.13))
            .text_color(theme.success),
        Chip::Warn => base.bg(theme.danger.opacity(0.12)).text_color(theme.danger),
    }
}

impl ImportDialog {
    fn new(
        app: Entity<AppState>,
        page: WeakEntity<SshPage>,
        home: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(tr("搜索")));
        let passphrase = cx.new(|cx| InputState::new(window, cx).masked(true));
        let watch = vec![
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(
                &passphrase,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.unlock(window, cx);
                    }
                },
            ),
        ];
        let mut this = ImportDialog {
            app,
            page,
            machine: home.clone(),
            home,
            counts: None,
            source: Source::Openssh,
            file: None,
            locked: false,
            retype: false,
            passphrase,
            batch: None,
            reading: false,
            error: None,
            on: Vec::new(),
            folded: HashSet::new(),
            search,
            grouping: Grouping::Source,
            passwords: true,
            keys: true,
            applying: false,
            turn: 0,
            _watch: watch,
        };
        this.scan(true, cx);
        this
    }

    /// 能读的主机：本机、连着的各台（和窗口那台）。
    fn machines(&self, cx: &App) -> Vec<(String, SharedString)> {
        let app = self.app.read(cx);
        let mut keys = vec![LOCAL.to_string()];
        keys.extend(
            app.settings
                .servers()
                .iter()
                .map(|server| server.id.clone()),
        );
        if !keys.contains(&self.home) {
            keys.push(self.home.clone());
        }
        (keys.into_iter())
            .filter(|key| app.ssh_conn(key).is_some())
            .map(|key| {
                let name = app.machine_name(&key);
                (key, name)
            })
            .collect()
    }

    /// 读所选那台上各程序有几台。`first`：刚打开时，挑第一个有的来源。
    fn scan(&mut self, first: bool, cx: &mut Context<Self>) {
        self.counts = None;
        let Some(conn) = self.app.read(cx).ssh_conn(&self.machine) else {
            self.counts = Some(BTreeMap::new());
            return;
        };
        let machine = self.machine.clone();
        cx.spawn(async move |this, cx| {
            let scan = conn.ssh_import_scan().await;
            this.update(cx, |this, cx| {
                if this.machine != machine {
                    return;
                }
                let found = scan.map(|scan| scan.found).unwrap_or_default();
                let counts: BTreeMap<Source, usize> = found
                    .into_iter()
                    .map(|found| (found.source, found.count))
                    .collect();
                if first {
                    let found =
                        (Source::PROGRAMS.into_iter()).find(|source| counts.contains_key(source));
                    this.source = found.unwrap_or(Source::Openssh);
                }
                this.counts = Some(counts);
                if !this.source.is_file() && this.file.is_none() {
                    this.read(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_machine(&mut self, machine: String, cx: &mut Context<Self>) {
        if machine == self.machine {
            return;
        }
        self.machine = machine;
        self.reset();
        self.scan(false, cx);
        cx.notify();
    }

    fn reset(&mut self) {
        self.file = None;
        self.locked = false;
        self.batch = None;
        self.error = None;
        self.on.clear();
        self.folded.clear();
        self.turn += 1;
        self.reading = false;
    }

    fn pick_source(&mut self, source: Source, window: &mut Window, cx: &mut Context<Self>) {
        self.source = source;
        self.reset();
        self.search
            .update(cx, |input, cx| input.set_value("", window, cx));
        if !source.is_file() {
            self.read(cx);
        }
        cx.notify();
    }

    /// 读当前的来源：选了文件的由本机读，没选的由所选那台读它的程序存的。
    fn read(&mut self, cx: &mut Context<Self>) {
        let files = self
            .file
            .as_ref()
            .map(|(_, files)| files.clone())
            .unwrap_or_default();
        let from = match files.is_empty() {
            true => self.machine.clone(),
            false => LOCAL.to_string(),
        };
        let Some(conn) = self.app.read(cx).ssh_conn(&from) else {
            self.error = Some(tr("主机未连接").into());
            return;
        };
        let ask = SshImportRead {
            source: self.source,
            files,
            passphrase: self.passphrase.read(cx).value().to_string(),
            secrets: true,
        };
        self.turn += 1;
        let turn = self.turn;
        self.reading = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let read = conn.ssh_import_read(&ask).await;
            this.update(cx, |this, cx| {
                if this.turn != turn {
                    return;
                }
                this.reading = false;
                match read {
                    Ok(mut batch) => {
                        let store = this.app.read(cx).ssh_store(&this.home);
                        ssh_import::settle(&mut batch.items, store);
                        this.on = batch.items.iter().map(|item| item.on).collect();
                        this.batch = Some(batch);
                        this.locked = false;
                    }
                    Err(err) => {
                        this.retype = this.locked;
                        this.error = Some(format!("{err:#}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 「选择文件…」：在这台电脑上选文件（会话一个文件一个的程序选文件夹）。
    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = wants_folder(self.source);
        let prompt = match folder {
            true => tf!("选择 {s} 的会话文件夹", s = self.source.label()),
            false => tf!("选择 {s} 的文件", s = self.source.label()),
        };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name: SharedString = (path.file_name())
                .map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into(),
                )
                .into();
            let read = cx.background_spawn(async move { read_picked(&path) }).await;
            this.update_in(cx, |this, window, cx| {
                this.reset();
                match read {
                    Ok(files) => {
                        this.locked = this.source == Source::Kuai && kuai_locked(&files);
                        this.file = Some((name, files));
                        match this.locked {
                            true => this.passphrase.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.focus(window, cx);
                            }),
                            false => this.read(cx),
                        }
                    }
                    Err(text) => this.error = Some(text.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 加了密的 Kuai 文件：填了口令点「打开」。
    fn unlock(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.locked && !self.passphrase.read(cx).value().is_empty() {
            self.read(cx);
            cx.notify();
        }
    }

    /// 搜索框里的字对得上的（名称、地址）。
    fn shown(&self, cx: &App) -> Vec<usize> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let items = self
            .batch
            .as_ref()
            .map(|batch| batch.items.as_slice())
            .unwrap_or_default();
        (0..items.len())
            .filter(|at| {
                let item = &items[*at];
                query.is_empty()
                    || item.name.to_lowercase().contains(&query)
                    || item.destination.to_lowercase().contains(&query)
            })
            .collect()
    }

    fn set_on(&mut self, ats: &[usize], on: bool, cx: &mut Context<Self>) {
        for at in ats {
            if let Some(slot) = self.on.get_mut(*at) {
                *slot = on;
            }
        }
        cx.notify();
    }

    fn picked(&self) -> Vec<&Candidate> {
        let items = self
            .batch
            .as_ref()
            .map(|batch| batch.items.as_slice())
            .unwrap_or_default();
        (items.iter().zip(&self.on))
            .filter(|(_, on)| **on)
            .map(|(item, _)| item)
            .collect()
    }

    /// 「导入 N 台」：勾选的照下面的选项改好，交给窗口那台存。
    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(read) = &self.batch else {
            return;
        };
        let under = self.source.label().to_string();
        let mut batch = Batch {
            items: self.picked().into_iter().cloned().collect(),
            groups: read.groups.clone(),
            snippets: read.snippets.clone(),
            ..Batch::default()
        };
        if batch.items.is_empty() {
            return;
        }
        for item in &mut batch.items {
            match self.grouping {
                Grouping::Source => {}
                Grouping::Under => item.groups.insert(0, under.clone()),
                Grouping::Flat => item.groups.clear(),
            }
            if !self.passwords {
                item.password = None;
            }
            // 没勾「密钥」：Kuai 里已有的照样用，没有的不导
            if !self.keys && item.key.as_ref().is_some_and(|key| !key.known) {
                item.key = None;
            }
        }
        if self.grouping == Grouping::Under {
            for group in &mut batch.groups {
                group.path.insert(0, under.clone());
            }
        }
        let Some(conn) = self.app.read(cx).ssh_conn(&self.home) else {
            self.error = Some(tr("主机未连接").into());
            cx.notify();
            return;
        };
        self.applying = true;
        cx.notify();
        let page = self.page.clone();
        cx.spawn_in(window, async move |this, cx| {
            let done = conn.ssh_import_apply(&batch).await;
            this.update_in(cx, |this, window, cx| {
                this.applying = false;
                let done = match done {
                    Ok(done) => done,
                    Err(err) => {
                        this.error = Some(format!("{err:#}").into());
                        cx.notify();
                        return;
                    }
                };
                window.close_dialog(cx);
                page.update(cx, |page, cx| {
                    page.filter = hosts::Filter::All;
                    cx.notify();
                })
                .ok();
                // 主机导入了，密码、私钥有没存成的：说一声
                let mut problems = Vec::new();
                if let Some(err) = &done.unsaved_error {
                    let names = done.unsaved.join(tr("、"));
                    problems.push(tf!("{names} 的密码未保存：{err}", names, err));
                }
                if let Some(err) = &done.key_error {
                    let names = done.unkeyed.join(tr("、"));
                    problems.push(tf!("{names} 的密钥未导入：{err}", names, err));
                }
                if !problems.is_empty() {
                    window.push_notification(fr_ui::failure::from_text(&problems.join("\n")), cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ImportDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.retype) {
            (self.passphrase).update(cx, |input, cx| input.select_all(window, cx));
        }
        let border = cx.theme().border;
        // 窗口矮时跟着矮
        let height = (window.viewport_size().height - px(80.))
            .min(px(610.))
            .max(px(360.));
        let head = h_flex()
            .flex_none()
            .h(px(52.))
            .pl(px(20.))
            .pr(px(12.))
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex_1()
                    .text_size(ui::text_px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("导入")),
            )
            .child(
                ui::head_button("ssh-import-close", IconName::X, false, cx)
                    .tooltip(|window, cx| ui::tip(tr("关闭"), window, cx))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            );
        let body = h_flex()
            .flex_1()
            .min_h_0()
            .items_start()
            .child(self.render_sources(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.render_preview(cx)),
            );
        v_flex()
            .h(height)
            .child(head)
            .child(body)
            .child(self.render_foot(cx))
    }
}

impl ImportDialog {
    /// 左栏：读哪台、九种程序（有的在前）、三种文件。
    fn render_sources(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, active) = (theme.muted_foreground, theme.list_hover, theme.list_active);
        let (border, side) = (theme.border, theme.sidebar);
        let dim = ui::tones(cx).dim;
        let machines = self.machines(cx);
        let this = cx.entity().downgrade();
        let current = self.machine.clone();
        let name = self.app.read(cx).machine_name(&self.machine);
        let machine_icon = |key: &str| match key == LOCAL {
            true => IconName::Monitor,
            false => IconName::Server,
        };
        let picker = Button::new("ssh-import-machine")
            .outline()
            .w_full()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(Icon::new(machine_icon(&self.machine)).size(px(15.)))
                    .child(div().truncate().child(name)),
            )
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu.min_w(px(200.));
                for (key, name) in &machines {
                    let (this, key) = (this.clone(), key.clone());
                    let checked = key == current;
                    menu = menu.item(
                        PopupMenuItem::new(name.clone())
                            .icon(Icon::new(machine_icon(&key)))
                            .checked(checked)
                            .on_click(move |_, _, cx| {
                                let key = key.clone();
                                this.update(cx, |this, cx| this.pick_machine(key, cx)).ok();
                            }),
                    );
                }
                menu
            });
        let counts = self.counts.clone().unwrap_or_default();
        let scanned = self.counts.is_some();
        let row = |source: Source, cx: &mut Context<Self>| {
            let on = self.source == source;
            let count = counts.get(&source).copied();
            let missing = !source.is_file() && scanned && count.is_none();
            let (text, color) = badge(source);
            let color: Hsla = match missing {
                true => dim,
                false => rgb(color).into(),
            };
            let label: SharedString = match source.is_file() {
                true => format!("{}…", source.label()).into(),
                false => source.label().into(),
            };
            div()
                .id(SharedString::from(format!("ssh-import-src-{source:?}")))
                .flex_none()
                .h(px(32.))
                .px(px(10.))
                .rounded(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .text_size(ui::text_px(13.5))
                .when(missing, |el| el.text_color(dim))
                .when(on, |el| el.bg(active))
                .when(!on, |el| el.hover(|s| s.bg(hover)))
                .child(
                    div()
                        .flex_none()
                        .size(px(22.))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(ui::text_px(9.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .bg(color.opacity(0.17))
                        .child(text),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(count.map(|n| {
                    div()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(n.to_string())
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pick_source(source, window, cx);
                    // 文件：点了直接选
                    if source.is_file() {
                        this.pick_file(window, cx);
                    }
                }))
        };
        // 有的程序在前，没有的灰着在后
        let (found, rest): (Vec<Source>, Vec<Source>) = (Source::PROGRAMS.into_iter())
            .partition(|source| !scanned || counts.contains_key(source));
        let mut list = v_flex()
            .id("ssh-import-sources")
            .flex_none()
            .w(px(214.))
            .h_full()
            .px(px(8.))
            .py(px(10.))
            .gap(px(1.))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(border)
            .bg(side)
            .child(div().flex_none().mb(px(8.)).child(picker));
        for source in found.into_iter().chain(rest) {
            list = list.child(row(source, cx));
        }
        list = list.child(
            div()
                .flex_none()
                .px(px(10.))
                .pt(px(14.))
                .pb(px(4.))
                .text_size(ui::text_px(12.))
                .text_color(muted)
                .child(tr("从文件")),
        );
        for source in Source::FILES {
            list = list.child(row(source, cx));
        }
        list
    }

    /// 右边：读到的，或者选文件、填口令、没找到。
    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, fg, hover) = (
            theme.muted_foreground,
            theme.danger,
            theme.foreground,
            theme.list_hover,
        );
        let empty = || {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(14.))
                .text_size(ui::text_px(13.5))
                .text_color(muted)
        };
        let choose = Button::new("ssh-import-file")
            .label(tr("选择文件…"))
            .on_click(cx.listener(|this, _, window, cx| this.pick_file(window, cx)));
        if self.reading || (self.counts.is_none() && !self.source.is_file()) {
            return empty()
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(Spinner::new().small())
                        .child(tr("正在读取…")),
                )
                .into_any_element();
        }
        let file_name = self.file.as_ref().map(|(name, _)| name.clone());
        if self.locked {
            return empty()
                .child(
                    h_flex()
                        .gap(px(10.))
                        .text_color(fg)
                        .child(Icon::new(IconName::File).size(px(18.)).text_color(muted))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(file_name.unwrap_or_default()),
                        )
                        .child(chip(tr("已加密"), Chip::Plain, cx)),
                )
                .child(
                    h_flex()
                        .w(px(340.))
                        .gap(px(8.))
                        .items_end()
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(6.))
                                .text_color(fg)
                                .child(div().text_size(ui::text_px(13.)).child(tr("口令")))
                                .child(Input::new(&self.passphrase)),
                        )
                        .child(
                            Button::new("ssh-import-unlock")
                                .primary()
                                .label(tr("打开"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.unlock(window, cx)),
                                ),
                        ),
                )
                .children(
                    self.error
                        .clone()
                        .map(|error| div().text_color(danger).child(error)),
                )
                .into_any_element();
        }
        if let Some(error) = &self.error {
            return empty()
                .child(
                    div()
                        .max_w(px(520.))
                        .text_color(danger)
                        .child(error.clone()),
                )
                .child(choose)
                .into_any_element();
        }
        let Some(batch) = &self.batch else {
            // 文件还没选
            let format = match self.source {
                Source::Csv => tr("名称,主机地址,端口,用户名,分组"),
                Source::Kuai => tr("Kuai 导出的文件（.kuai）"),
                _ => tr("electerm 导出的书签（.json）"),
            };
            return empty()
                .child(
                    div()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(hover)
                        .font_family(fr_ui::fonts::mono())
                        .text_size(ui::text_px(12.5))
                        .child(format),
                )
                .child(choose)
                .into_any_element();
        };
        if batch.items.is_empty() {
            let text = match file_name {
                Some(name) => tf!("{name} 中没有可导入的主机", name = name),
                None => tr("未找到可导入的主机").into(),
            };
            return empty().child(text).child(choose).into_any_element();
        }
        self.render_tree(batch, cx).into_any_element()
    }

    /// 读到的：顶上一行全选、来源、搜索；下面按文件夹分好。
    fn render_tree(&self, batch: &Batch, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover, border) = (theme.muted_foreground, theme.list_hover, theme.border);
        let shown = self.shown(cx);
        let all_on = shown.iter().filter(|at| self.on[**at]).count();
        let title: SharedString = match &self.file {
            Some((name, _)) => name.clone(),
            None => self.source.label().into(),
        };
        let toggle_all = shown.clone();
        let head = h_flex()
            .id("ssh-import-all")
            .flex_none()
            .h(px(50.))
            .pl(px(24.))
            .pr(px(16.))
            .gap(px(10.))
            .border_b_1()
            .border_color(border)
            .cursor_pointer()
            .child(check_box(tri(all_on, shown.len()), cx))
            .child(
                ui::clipped("ssh-import-title", title)
                    .min_w_0()
                    .text_size(ui::text_px(14.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(ui::text_px(12.5))
                    .text_color(muted)
                    .child(tf!("{n} 台", n = batch.items.len())),
            )
            .child(div().flex_1())
            .child(
                div()
                    .flex_none()
                    .w(px(200.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(ui::filter_field(&self.search, cx)),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let on = toggle_all.iter().filter(|at| this.on[**at]).count() < toggle_all.len();
                this.set_on(&toggle_all, on, cx);
            }));
        // 文件夹：按来源里的先后（导入后分组也按这个顺序建），未分组的在最后
        let mut folders: Vec<Vec<String>> = Vec::new();
        for at in &shown {
            let path = &batch.items[*at].groups;
            if !folders.contains(path) {
                folders.push(path.clone());
            }
        }
        folders.sort_by_key(|path| path.is_empty());
        let existing = self.app.read(cx).ssh_store(&self.home).groups.clone();
        let mut tree = v_flex()
            .id("ssh-import-tree")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(8.))
            .pt(px(6.))
            .pb(px(12.));
        for (index, folder) in folders.into_iter().enumerate() {
            let members: Vec<usize> = (shown.iter().copied())
                .filter(|at| batch.items[*at].groups == folder)
                .collect();
            let on = members.iter().filter(|at| self.on[**at]).count();
            let folded = self.folded.contains(&folder);
            let fresh = !folder.is_empty() && ssh_import::group_at(&existing, &folder).is_none();
            let name: SharedString = match folder.is_empty() {
                true => tr("未分组").into(),
                false => folder.join(" › ").into(),
            };
            let (key, toggle) = (folder.clone(), members.clone());
            let head = h_flex()
                .id(("ssh-import-folder", index))
                .flex_none()
                .h(px(34.))
                .mt(px(6.))
                .pl(px(4.))
                .pr(px(10.))
                .gap(px(10.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(ui::text_px(13.5))
                .hover(|s| s.bg(hover))
                .child(
                    div()
                        .id(("ssh-import-fold", index))
                        .flex_none()
                        .text_color(muted)
                        .child(
                            Icon::new(match folded {
                                true => IconName::ChevronRight,
                                false => IconName::ChevronDown,
                            })
                            .size(px(12.)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if !this.folded.remove(&key) {
                                this.folded.insert(key.clone());
                            }
                            cx.notify();
                        })),
                )
                .child(check_box(tri(on, members.len()), cx))
                .child(Icon::new(IconName::Folder).size(px(15.)).text_color(muted))
                .child(
                    ui::clipped(("ssh-import-folder-name", index), name)
                        .min_w_0()
                        .font_weight(FontWeight::MEDIUM),
                )
                .children(fresh.then(|| chip(tr("新分组"), Chip::New, cx)))
                .child(div().flex_1())
                .child(
                    div()
                        .flex_none()
                        .text_size(ui::text_px(12.))
                        .text_color(muted)
                        .child(members.len().to_string()),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let on = toggle.iter().filter(|at| this.on[**at]).count() < toggle.len();
                    this.set_on(&toggle, on, cx);
                }));
            tree = tree.child(head);
            if folded {
                continue;
            }
            for at in members {
                tree = tree.child(self.render_item(at, &batch.items[at], cx));
            }
        }
        v_flex().size_full().child(head).child(tree)
    }

    /// 一台：勾选框、名称、地址、登录方式、已存在。
    fn render_item(&self, at: usize, item: &Candidate, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, hover) = (theme.muted_foreground, theme.list_hover);
        let on = self.on[at];
        let address: SharedString = Target::parse(&item.destination).authority().into();
        let auth = match (&item.key, item.has_password) {
            (Some(_), _) => Some(tr("密钥")),
            (None, true) => Some(tr("密码")),
            _ => None,
        };
        let state = match (&item.existing, on) {
            (Some(_), true) => Some(chip(tr("将更新"), Chip::Update, cx)),
            (Some(_), false) => Some(chip(tr("已存在"), Chip::Outline, cx)),
            (None, _) if item.jump_lost => Some(chip(tr("跳板机未导入"), Chip::Warn, cx)),
            _ => None,
        };
        h_flex()
            .id(("ssh-import-item", at))
            .flex_none()
            .h(px(34.))
            .pl(px(31.))
            .pr(px(10.))
            .gap(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(ui::text_px(13.5))
            .hover(|s| s.bg(hover))
            .child(check_box(Some(on), cx))
            .child(
                ui::clipped(("ssh-import-name", at), item.name.clone())
                    .w(px(180.))
                    .flex_none()
                    .when(item.existing.is_some(), |el| el.text_color(muted)),
            )
            .child(
                ui::clipped_with_tip(("ssh-import-address", at), address.clone(), address)
                    .flex_1()
                    .min_w_0()
                    .font_family(fr_ui::fonts::mono())
                    .text_size(ui::text_px(12.5))
                    .text_color(muted),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(64.))
                    .children(auth.map(|auth| chip(auth, Chip::Plain, cx))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .w(px(110.))
                    .justify_end()
                    .children(state),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let on = !this.on[at];
                this.set_on(&[at], on, cx);
            }))
    }

    /// 底下：分组方式、带不带密码和密钥、取消、导入。
    fn render_foot(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let picked = self.picked();
        let passwords = picked.iter().filter(|item| item.has_password).count();
        let keys = (picked.iter())
            .filter(|item| item.key.as_ref().is_some_and(|key| !key.known))
            .count();
        let count = picked.len();
        let ready = self
            .batch
            .as_ref()
            .is_some_and(|batch| !batch.items.is_empty())
            && !self.locked;
        let label = |grouping: Grouping, source: Source| -> SharedString {
            match grouping {
                Grouping::Source => tr("按来源").into(),
                Grouping::Under => tf!("归入「{s}」", s = source.label()).into(),
                Grouping::Flat => tr("不分组").into(),
            }
        };
        let this = cx.entity().downgrade();
        let (current, source) = (self.grouping, self.source);
        let grouping = Button::new("ssh-import-grouping")
            .outline()
            .small()
            .label(label(current, source))
            .dropdown_caret(true)
            .dropdown_menu(move |mut menu, _, _| {
                for grouping in [Grouping::Source, Grouping::Under, Grouping::Flat] {
                    let this = this.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label(grouping, source))
                            .checked(grouping == current)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.grouping = grouping;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    );
                }
                menu
            });
        let toggle = |id: &'static str, on: bool, text: &'static str, n: usize| {
            h_flex()
                .id(id)
                .ml(px(8.))
                .gap(px(9.))
                .cursor_pointer()
                .child(check_box(Some(on), cx))
                .child(text)
                .child(div().text_color(muted).child(n.to_string()))
        };
        let passwords_box = toggle(
            "ssh-import-pw",
            self.passwords,
            trc("复数", "密码"),
            passwords,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.passwords = !this.passwords;
            cx.notify();
        }));
        let keys_box = toggle("ssh-import-keys", self.keys, trc("复数", "密钥"), keys).on_click(
            cx.listener(|this, _, _, cx| {
                this.keys = !this.keys;
                cx.notify();
            }),
        );
        h_flex()
            .flex_none()
            .h(px(62.))
            .pl(px(20.))
            .pr(px(16.))
            .gap(px(12.))
            .border_t_1()
            .border_color(border)
            .text_size(ui::text_px(13.5))
            .when(ready, |foot| {
                foot.child(
                    div()
                        .text_size(ui::text_px(13.))
                        .text_color(muted)
                        .child(trc("复数", "分组")),
                )
                .child(grouping)
                .when(passwords > 0, |foot| foot.child(passwords_box))
                .when(keys > 0, |foot| foot.child(keys_box))
            })
            .child(div().flex_1())
            .child(
                Button::new("ssh-import-cancel")
                    .label(tr("取消"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("ssh-import-apply")
                    .primary()
                    .loading(self.applying)
                    .label(match count {
                        0 => tr("导入").to_string(),
                        n => tf!("导入 {n} 台", n = n),
                    })
                    .disabled(count == 0 || self.applying)
                    .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx))),
            )
    }
}
