//! 新建会话：在仓库里开终端（先问那台电脑现有几个、取最小的空号）、新建会话页（composer）、临时目录里开的会话。

use super::*;

impl TermOverview {
    /// 在一个仓库里新开一个终端，显示它，焦点进去；新开的 shell 里输入 `start`（None 是只开 shell）。
    /// 序号用这个仓库里最小的空号：先问一遍那台电脑的 kuaid 现在有哪几个（它可能刚被拉起来，列表
    /// 还没推过来）。
    pub fn new_terminal_with(
        &mut self,
        entry: RepoEntry,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_terminal_in(entry, String::new(), start, window, cx);
    }

    /// 同 [`Self::new_terminal_with`]，开在仓库里的 `dir` 目录（相对仓库根，空的是仓库根；文件页的
    /// 「终端」、目录树的「在此新建终端」）。
    pub fn new_terminal_in(
        &mut self,
        entry: RepoEntry,
        dir: String,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_composer(cx);
        let place = crate::session_new::Place::Here;
        match (start.as_ref()).and_then(|start| self.as_talk(&entry, &dir, start, cx)) {
            Some(begin) => self.new_agent(Some(entry), begin, Vec::new(), place, window, cx),
            None => self.new_terminal_first(entry, dir, start, None, None, None, window, cx),
        }
    }

    /// 在主机的临时目录里新开一个终端运行 `start`（「AI 程序」的安装、更新、登录）。
    pub fn new_bare_with(
        &mut self,
        start: presets::Start,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_composer(cx);
        self.new_bare_first(self.host.clone(), Some(start), None, window, cx);
    }

    /// 提交新建会话以后窗口换到了别的主机（终端在这一页打开时才启动）：不开在这一页，写好的话和附件
    /// 放回那台主机的新建会话页，提示一条带「前往」的。窗口还是 `host` 的回 false。
    pub(super) fn host_moved(
        &mut self,
        host: &str,
        prompt: Option<String>,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.host == host {
            return false;
        }
        let text = tr("已切换主机，会话未启动").to_string();
        self.left_behind(host, text, prompt.unwrap_or_default(), drafts, window, cx);
        true
    }

    /// 会话没开成（`text` 是提示）、窗口已经换了主机：不动正看着的。写好的话和附件放回主机 `host` 的新建
    /// 会话页，「前往」到那里；什么都没写的只提示。
    pub(super) fn left_behind(
        &mut self,
        host: &str,
        text: String,
        prompt: String,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if prompt.is_empty() && drafts.is_empty() {
            let note = Notification::warning(text).autohide(false);
            return window.push_notification(note, cx);
        }
        let page = self.written_page(host, window, cx);
        page.update(cx, |page, cx| page.put_back(prompt, drafts, window, cx));
        let kind = NotificationType::Warning;
        self.note_go(
            "new-session-go",
            kind,
            text,
            Go::Compose(host.into()),
            window,
            cx,
        );
    }

    /// 弹一条带「前往」的。
    pub(super) fn note_go(
        &self,
        id: &'static str,
        kind: NotificationType,
        text: String,
        go: Go,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        let note = ui::action_note(kind, text, move |_, _, cx| {
            let (this, go, note) = (this.clone(), go.clone(), cx.entity().downgrade());
            Button::new(id)
                .small()
                .primary()
                .label(tr("前往"))
                .on_click(move |_, window, cx| {
                    let go = go.clone();
                    this.update(cx, |_, cx| cx.emit(go)).ok();
                    note.update(cx, |note, cx| note.dismiss(window, cx)).ok();
                })
        });
        window.push_notification(note, cx);
    }

    /// 主机 `host` 的新建会话页：留着的（[`Self::written`]），没有就建一个留着。
    fn written_page(
        &mut self,
        host: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::session_new::NewSession> {
        if let Some(page) = self.written.get(host) {
            return page.clone();
        }
        let page = self.new_page(host.to_string(), None, window, cx);
        self.written.insert(host.to_string(), page.clone());
        page
    }

    /// 右边正写着新建会话页（空着的不算）。
    pub(super) fn writing(&self, cx: &App) -> bool {
        (self.composer.as_ref()).is_some_and(|page| !page.read(cx).is_blank(cx))
    }

    /// 新建会话页开的终端：开在仓库的目录、新工作树或已有的工作树里。
    pub(super) fn new_terminal_at(
        &mut self,
        entry: RepoEntry,
        place: crate::session_new::Place,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::session_new::Place;
        let (dir, tree) = match place {
            Place::Here => (String::new(), None),
            Place::New(tree) => (String::new(), Some(Tree::New(tree))),
            Place::Tree(path) => (path, None),
        };
        self.new_terminal_first(entry, dir, start, first, tree, None, window, cx);
    }

    /// 同 [`Self::new_terminal_in`]，`first` 是新建会话页写的第一句话（由 kuaid 输入），`tree`：开在
    /// 哪个工作树里，`continued`：继续的归档（kuaid 接上了删它）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new_terminal_first(
        &mut self,
        entry: RepoEntry,
        dir: String,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        tree: Option<Tree>,
        continued: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vars = (start.as_ref()).is_some_and(|start| presets::repo_vars_in(&start.command));
        let connecting = self.app.update(cx, |app, cx| match &entry.server {
            Some(server) if !app.knows_server(server) => None,
            Some(server) => Some(app.connect(server, cx)),
            None => Some(app.connect_local(cx)),
        });
        let Some(connecting) = connecting else {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(fr_ui::failure::from_text(&text), cx);
            if let Some(first) = first {
                self.restore_composer(Some(entry), first.prompt, Vec::new(), window, cx);
            }
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let listed = match connecting.await {
                Ok(conn) => {
                    // 仓库变量由 kuaid 照仓库换；旧版的不换，按原样交给 shell
                    let raw = vars && !conn.can(fr_core::protocol::CAP_REPO_VARS);
                    let terms = conn.term_list().await.map_err(|err| format!("{err:#}"));
                    terms.map(|terms| (terms, raw))
                }
                Err(err) => Err(err.to_string()),
            };
            this.update_in(cx, |this, window, cx| match listed {
                Ok(_) if !on_machine(&this.host, &entry) => {
                    let prompt = first.map(|first| first.prompt);
                    let host = crate::workspace::scope::host_of(&entry);
                    this.host_moved(&host, prompt, Vec::new(), window, cx);
                }
                Ok((terms, raw)) => {
                    if raw {
                        let text = tr(
                            "主机上的 kuaid 版本较旧，预设中的 $branch、$sha 等变量按原样运行。",
                        );
                        window.push_notification(Notification::warning(text), cx);
                    }
                    let mut used: Vec<u32> = terms
                        .iter()
                        .filter_map(|term| terminal::session_number(&entry.path, &term.key))
                        .collect();
                    // 连着点了两次：前一个刚开、kuaid 里还没有它，问到的列表里也就没有。同名的
                    // term_open 只是接上，两次开的会是同一个终端
                    let opening = this.opening.iter().filter(|slot| slot.entry == entry);
                    used.extend(opening.map(|slot| slot.number));
                    if let Some((_, rows)) = repo_in(&this.hub(cx), &entry) {
                        used.extend(rows.iter().map(|row| row.number));
                    }
                    let slot = TermSlot {
                        entry,
                        number: free_number(&used),
                    };
                    this.fresh.push((slot.clone(), start, String::new()));
                    if !dir.is_empty() {
                        this.start_dirs.push((slot.clone(), dir));
                    }
                    if let Some(first) = first {
                        this.first_runs.push((slot.clone(), first));
                    }
                    if let Some(tree) = tree {
                        this.new_trees.push((slot.clone(), tree));
                    }
                    if let Some(archive) = continued {
                        if let Some(raising) = &mut this.raising {
                            raising.slot = Some(slot.clone());
                        }
                        this.continued.push((slot.clone(), archive));
                    }
                    this.open(slot, window, cx);
                }
                Err(err) => {
                    this.raising = None;
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                    if let Some(first) = first {
                        this.restore_composer(Some(entry), first.prompt, Vec::new(), window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 启动失败：新建会话页带着写好的第一句话、附件重开，不让它们丢掉。等的这一会儿又开了新建会话页、
    /// 写了新的：不换它选的仓库，原来写的接在后面（[`crate::session_new::NewSession::put_back`]）。
    pub(super) fn restore_composer(
        &mut self,
        repo: Option<RepoEntry>,
        prompt: String,
        drafts: Vec<fr_chat::chat::attach::Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let writing = self.writing(cx) || self.written.contains_key(&self.host);
        self.compose(repo.filter(|_| !writing), window, cx);
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.put_back(prompt, drafts, window, cx));
        }
    }

    /// 新建会话页开终端时附了图片、文件：换成路径（本机的直接给，剪贴板里的图片存成临时文件；服务器上
    /// 的、运行环境里看不到的先传上去），接在第一句话后面，再开终端。
    pub(super) fn new_terminal_files(
        &mut self,
        begin: crate::session_new::Begin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = match &begin.repo {
            Some(entry) => machine_of(entry).to_string(),
            None => self.host.clone(),
        };
        let local = host == fr_ui::machines::LOCAL;
        let sees = {
            use crate::session_new::Place;
            let dir = match (&begin.place, &begin.repo) {
                (Place::Tree(path), _) => path.as_str(),
                (Place::Here, Some(entry)) => entry.path.as_str(),
                _ => "",
            };
            let runner = begin.start.as_ref().and_then(|start| start.runner.as_ref());
            fr_chat::chat::attach::Sees::of(local, runner, dir)
        };
        let direct = matches!(sees, fr_chat::chat::attach::Sees::All);
        let connecting = match local {
            true if direct => None,
            true => Some(self.app.update(cx, |app, cx| app.connect_local(cx))),
            false => self.app.update(cx, |app, cx| {
                app.knows_server(&host).then(|| app.connect(&host, cx))
            }),
        };
        if !direct && connecting.is_none() {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(fr_ui::failure::from_text(&text), cx);
            let prompt = begin.first.map(|first| first.prompt).unwrap_or_default();
            return self.restore_composer(begin.repo, prompt, begin.drafts, window, cx);
        }
        let items: Vec<fr_term::terminal::Attachment> = begin
            .drafts
            .iter()
            .map(|draft| draft.attachment.clone())
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let paths: Result<Vec<String>, String> = async {
                let Some(connecting) = connecting else {
                    return cx
                        .background_spawn(async move { fr_term::terminal::local_paths(items) })
                        .await;
                };
                let conn = connecting.await.map_err(|err| err.to_string())?;
                let (mut paths, items) = sees.split(items);
                let (uploads, folder) = cx
                    .background_spawn(async move { fr_term::terminal::uploads(items) })
                    .await?;
                if let Some(name) = folder {
                    return Err(tf!("无法发送文件夹：{name}", name));
                }
                paths.extend(fr_chat::chat::attach::upload(conn, uploads).await?);
                Ok(paths)
            }
            .await;
            this.update_in(cx, |this, window, cx| match paths {
                Ok(_) if this.host != host => {
                    let prompt = begin.first.map(|first| first.prompt);
                    this.host_moved(&host, prompt, begin.drafts, window, cx);
                }
                Ok(paths) => {
                    let first = begin.first.map(|mut first| {
                        first.prompt = fr_chat::chat::attach::with_paths(&first.prompt, &paths);
                        first
                    });
                    match begin.repo {
                        Some(entry) => {
                            this.new_terminal_at(entry, begin.place, begin.start, first, window, cx)
                        }
                        // 开在提交时的主机上（附件也是按它准备的），不是窗口现在的主机
                        None => this.new_bare_first(host, begin.start, first, window, cx),
                    }
                }
                Err(err) => {
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                    let prompt = begin.first.map(|first| first.prompt).unwrap_or_default();
                    this.restore_composer(begin.repo, prompt, begin.drafts, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// 新建一个不绑仓库的会话（新建会话页的「不选仓库」）：请主机 `host`（提交时窗口的主机）建一个
    /// 临时目录（要运行的程序会问信任的由主机替它信任），会话开在里面。`first` 是写的第一句话（由
    /// kuaid 输入）。
    pub(super) fn new_bare_first(
        &mut self,
        host: String,
        start: Option<presets::Start>,
        first: Option<fr_core::protocol::TermLaunch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connecting = self.app.update(cx, |app, cx| match host.as_str() {
            fr_ui::machines::LOCAL => Some(app.connect_local(cx)),
            host if app.knows_server(host) => Some(app.connect(host, cx)),
            _ => None,
        });
        let Some(connecting) = connecting else {
            let text = tf!("终端启动失败：{err}", err = tr("未找到主机设置"));
            window.push_notification(fr_ui::failure::from_text(&text), cx);
            if let Some(first) = first {
                self.restore_composer(None, first.prompt, Vec::new(), window, cx);
            }
            return;
        };
        let ask = fr_core::tasks::SessionDirAsk {
            command: start
                .as_ref()
                .map(|start| start.command.clone())
                .unwrap_or_default(),
        };
        cx.spawn_in(window, async move |this, cx| {
            let made = match connecting.await {
                Ok(conn) => conn
                    .session_dir(&ask)
                    .await
                    .map_err(|err| format!("{err:#}")),
                Err(err) => Err(err.to_string()),
            };
            this.update_in(cx, |this, window, cx| match made {
                Ok(_) if this.host != host => {
                    let prompt = first.map(|first| first.prompt);
                    this.host_moved(&host, prompt, Vec::new(), window, cx);
                }
                Ok(dir) => {
                    // 目录照主机报的写（Windows 上也是正斜杠），终端列表里按同样的写法归到它
                    // （见 `term_board::owner`）
                    let entry = RepoEntry {
                        server: (host != fr_ui::machines::LOCAL).then(|| host.clone()),
                        path: fr_core::dir::forward_slashes(&dir.path),
                    };
                    let slot = TermSlot { entry, number: 1 };
                    this.fresh.push((slot.clone(), start, String::new()));
                    if let Some(first) = first {
                        this.first_runs.push((slot.clone(), first));
                    }
                    this.open(slot, window, cx);
                }
                Err(err) => {
                    let text = tf!("终端启动失败：{err}", err);
                    window.push_notification(fr_ui::failure::from_text(&text), cx);
                    if let Some(first) = first {
                        this.restore_composer(None, first.prompt, Vec::new(), window, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 「新建」（侧栏顶上的、Ctrl+Shift+N）：右边换成新建会话页，仓库先填选中的那个。
    pub fn pick_new_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 写了一半留着的接着写，仓库照它选的
        let kept = self.composer.is_none() && self.written.contains_key(&self.host);
        let repo = self.current_repo(cx).filter(|_| !kept);
        self.compose(repo, window, cx);
    }

    /// 右边换成新建会话页；`repo` 是先填上的仓库（没有就是上次选的）。已经开着、写了一半留着的就只换仓库。
    pub fn compose(
        &mut self,
        repo: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::session_new::NewSessionEvent;
        // 右边显示着定时任务、归档：换回会话这一边。已经开着的新建会话页留着，写了的不清掉
        self.close_archive(cx);
        if self.aside.is_some() {
            cx.emit(Go::Sessions);
        }
        if let Some(composer) = &self.composer {
            if let Some(entry) = repo {
                composer.update(cx, |page, cx| page.set_repo(entry, cx));
            }
            composer.focus_handle(cx).focus(window, cx);
            return;
        }
        let composer = match self.written.remove(&self.host) {
            Some(page) => {
                if let Some(entry) = repo.filter(|entry| page.read(cx).repo() != Some(entry)) {
                    page.update(cx, |page, cx| page.set_repo(entry, cx));
                }
                page
            }
            None => self.new_page(self.host.clone(), repo, window, cx),
        };
        self._composer = Some(cx.subscribe_in(
            &composer,
            window,
            |this, _, event: &NewSessionEvent, window, cx| match event {
                NewSessionEvent::Begin(begin) => {
                    if let Some(page) = this.composer.take() {
                        page.update(cx, |page, cx| page.handed_over(cx));
                    }
                    this._composer = None;
                    let begin = crate::session_new::Begin::clone(begin);
                    if let Some(entry) = &begin.repo {
                        this.recognize_dir(entry, cx);
                    }
                    if let Some(chat) = begin.chat {
                        let (repo, drafts, place) = (begin.repo, begin.drafts, begin.place);
                        return this.new_agent(repo, chat, drafts, place, window, cx);
                    }
                    if !begin.drafts.is_empty() && begin.first.is_some() {
                        return this.new_terminal_files(begin, window, cx);
                    }
                    match begin.repo {
                        Some(entry) => this.new_terminal_at(
                            entry,
                            begin.place,
                            begin.start,
                            begin.first,
                            window,
                            cx,
                        ),
                        None => {
                            let host = this.host.clone();
                            this.new_bare_first(host, begin.start, begin.first, window, cx)
                        }
                    }
                }
                NewSessionEvent::PickRepo => this.pick_composer_repo(window, cx),
                NewSessionEvent::Cancel => {
                    this.close_composer(cx);
                    this.focus.focus(window, cx);
                }
            },
        ));
        composer.focus_handle(cx).focus(window, cx);
        self.composer = Some(composer);
        cx.notify();
    }

    fn new_page(
        &self,
        host: String,
        repo: Option<RepoEntry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::session_new::NewSession> {
        let (app, overview) = (self.app.clone(), cx.entity().downgrade());
        cx.new(|cx| {
            let mut page = crate::session_new::NewSession::new(app, host, repo, window, cx);
            // 仓库现在的分支、改动：会话页读过的（详情面板）
            page.set_look_of(std::rc::Rc::new(move |entry: &RepoEntry, cx: &App| {
                overview.upgrade()?.read(cx).repo_look(entry)
            }));
            page
        })
    }

    /// 会话开在「其他目录…」里、按普通目录打开的成了仓库：那个目录自己就是仓库的话登记进列表（没加入
    /// 工作区的那一组），它的分支、改动、Git 页才看得到。别的仓库的工作树、列表里的仓库里面的不登记。
    pub(crate) fn recognize_dir(&self, entry: &RepoEntry, cx: &mut Context<Self>) {
        let known = crate::workspace::scope::candidates(self.app.read(cx), &self.host);
        if (known.iter()).any(|repo| repo.same_repo(entry) || repo.contains(entry)) {
            return;
        }
        let channel = match &entry.server {
            None => Some(Channel::Local),
            Some(_) => (self.board.read(cx).conn(machine_of(entry))).map(Channel::Remote),
        };
        let Some(asked) = channel.map(|channel| channel.repo_locate(&entry.path)) else {
            return;
        };
        let (app, host, entry) = (self.app.clone(), self.host.clone(), entry.clone());
        cx.spawn(async move |_, cx| {
            let Ok(found) = asked.await else {
                return;
            };
            let here = (found.root.as_deref())
                .is_some_and(|root| fr_core::repo_tabs::same_path(root, &entry.path));
            if here && !found.worktree {
                app.update(cx, |app, cx| app.adopt_repo(&host, &entry, cx));
            }
        })
        .detach();
    }

    /// 收起新建会话页。写了一半的留着，再点「新建」接着写。
    pub(super) fn close_composer(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = self.composer.take() {
            self._composer = None;
            if !page.read(cx).is_blank(cx) {
                let host = page.read(cx).host().to_string();
                self.written.insert(host, page);
            }
            cx.notify();
        }
    }

    /// 新建会话页上点了仓库：弹选仓库的框（可按工作区筛，第一行「不选仓库」）。
    pub(super) fn pick_composer_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (app, host) = (self.app.clone(), self.host.clone());
        let picker = cx.new(|cx| QuickOpen::new(app, host, window, cx));
        cx.subscribe_in(&picker, window, |this, _, event: &Picked, window, cx| {
            window.close_dialog(cx);
            if let Some(composer) = &this.composer {
                composer.update(cx, |page, cx| page.set_repo(event.0.clone(), cx));
                composer.focus_handle(cx).focus(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&picker, window, |this, _, _: &PickDir, window, cx| {
            window.close_dialog(cx);
            this.pick_composer_dir(window, cx);
        })
        .detach();
        show_picker(picker, tr("选择仓库").into(), window, cx);
    }

    /// 选仓库的框里点了「其他目录…」：选这台主机上的一个目录（不必是仓库），会话开在里面。本机用
    /// 系统的选文件夹框，远程主机用目录浏览框。
    pub(super) fn pick_composer_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host.clone();
        if host == fr_ui::machines::LOCAL {
            let picked = cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some(tr("选择").into()),
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(paths))) = picked.await else {
                    return;
                };
                let Some(dir) = paths.into_iter().next() else {
                    return;
                };
                let dir = dir.to_string_lossy().into_owned();
                this.update_in(cx, |this, window, cx| {
                    this.set_composer_dir(None, dir, window, cx)
                })
                .ok();
            })
            .detach();
            return;
        }
        use fr_ui::browser::{BrowserEvent, RemoteBrowser};
        let title = tf!(
            "选择 {name} 上的目录",
            name = self.app.read(cx).machine_name(&host)
        );
        let app = self.app.clone();
        let server = host.clone();
        let browser =
            cx.new(|cx| RemoteBrowser::new_dir_picker(app, server, String::new(), window, cx));
        cx.subscribe_in(
            &browser,
            window,
            move |this, _, event: &BrowserEvent, window, cx| {
                if let BrowserEvent::Dir(dir) = event {
                    window.close_dialog(cx);
                    this.set_composer_dir(Some(host.clone()), dir.clone(), window, cx);
                }
            },
        )
        .detach();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(680.))
                // 回车是「前往」输入的路径，不是关掉对话框
                .on_ok(|_, _, _| false)
                .child(browser.clone())
        });
    }

    /// 新建会话页的「仓库」换成一个目录。路径一律写成正斜杠、去掉末尾的斜杠：终端列表里按同样的
    /// 写法归到它（见 `term_board::owner`）。
    pub(super) fn set_composer_dir(
        &mut self,
        server: Option<String>,
        dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Linux 路径里的反斜杠是名字里的字符，只换 Windows 路径的
        let mut path = fr_core::dir::forward_slashes(&dir);
        while path.len() > 1 && path.ends_with('/') && !path.ends_with(":/") {
            path.pop();
        }
        if let Some(composer) = &self.composer {
            composer.update(cx, |page, cx| page.set_repo(RepoEntry { server, path }, cx));
            composer.focus_handle(cx).focus(window, cx);
        }
    }

    /// [`Self::new_terminal_here`] 开在哪个仓库里（选中的仓库，没选是 None）：快捷键按它所在的主机
    /// 取预设。
    pub fn target_repo(&self) -> Option<RepoEntry> {
        self.repo.clone()
    }

    /// 在选中的仓库里新开一个终端，输入 `start`（Ctrl+Shift+`、给预设设的快捷键）。
    pub fn new_terminal_here(
        &mut self,
        start: Option<presets::Start>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.repo.clone() {
            Some(entry) => self.new_terminal_with(entry, start, window, cx),
            // 主机上还没有会话、没选仓库：打开新建会话页，带上所选的程序
            None => {
                self.compose(None, window, cx);
                if let Some(composer) = &self.composer {
                    composer.update(cx, |page, cx| page.pick_start(start.as_ref(), cx));
                }
            }
        }
    }
}
