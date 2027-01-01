package io.github.finmoor.kuai.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.Notifier
import io.github.finmoor.kuai.NotifyLevel
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SystemSide
import io.github.finmoor.kuai.Updater
import io.github.finmoor.kuai.core.ChangedView
import io.github.finmoor.kuai.core.CommandPlace
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.OutsideTalk
import io.github.finmoor.kuai.front.RollAsk
import io.github.finmoor.kuai.front.GroupKind
import io.github.finmoor.kuai.front.SessionGroup
import io.github.finmoor.kuai.front.SessionRow
import io.github.finmoor.kuai.front.TalkOpen
import io.github.finmoor.kuai.front.TaskView
import io.github.finmoor.kuai.front.ViewTab
import io.github.finmoor.kuai.front.WaitWhy
import io.github.finmoor.kuai.front.WaitingRow
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

@Composable
fun App(app: Kuai) {
    val loaded by app.board.hosts.collectAsState()
    // 核心还在启动：先只画底色
    val hosts = loaded ?: run {
        Box(Modifier.fillMaxSize().background(kuai.bg))
        return
    }
    val sessions by app.board.sessions.collectAsState()
    val archives by app.board.archives.collectAsState()
    val tasks by app.board.tasks.collectAsState()
    val sshPages by app.board.ssh.collectAsState()
    val prompts by app.board.prompts.collectAsState()
    val waiting by app.board.waiting.collectAsState()
    val places by app.board.places.collectAsState()
    val asked by app.board.form.collectAsState()
    val decided by app.notifier.decided.collectAsState()
    val openRequest by app.openRequest.collectAsState()
    val picked by app.current.collectAsState()
    val host = hosts.firstOrNull { it.id == picked } ?: hosts.firstOrNull()
    // 手机登录的电脑：别的主机都经它连接
    val hub = hosts.firstOrNull { it.hub }
    val sources by app.board.sources.collectAsState()
    val roll = rememberRoll(app.core, hub)
    // 「添加主机」开着
    var adding by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf(false) }
    // 更新说明开着（首页的小牌、设置里「检查更新」点开）
    var updating by remember { mutableStateOf(false) }
    // 打开着的会话（主机、编号）
    var openHost by rememberSaveable { mutableStateOf<String?>(null) }
    var openId by rememberSaveable { mutableStateOf<String?>(null) }
    // 新建会话页开着（在哪台主机上）
    var newOn by rememberSaveable { mutableStateOf<String?>(null) }
    // 扫码添加主机开着
    var pairing by rememberSaveable { mutableStateOf(false) }
    // 主机页（哪台）、设置页开着
    var hostPage by rememberSaveable { mutableStateOf<String?>(null) }
    var settings by rememberSaveable { mutableStateOf(false) }
    // 「已归档」页开着（哪台主机）、点开的那一组；点开的那条归档
    var archivesOn by rememberSaveable { mutableStateOf<String?>(null) }
    var archiveGroup by rememberSaveable { mutableStateOf<String?>(null) }
    var archiveOpen by rememberSaveable { mutableStateOf<String?>(null) }
    // 会话的「查看改动」开着：哪台主机、哪个目录、仓库的名字，点开的文件
    var changesHost by rememberSaveable { mutableStateOf<String?>(null) }
    var changesDir by rememberSaveable { mutableStateOf<String?>(null) }
    var changesName by rememberSaveable { mutableStateOf("") }
    var diffFile by remember { mutableStateOf<ChangedView?>(null) }
    // 点开的任务（哪台主机上的）、运行，运行的终端画面
    var taskHost by rememberSaveable { mutableStateOf<String?>(null) }
    var taskOpen by rememberSaveable { mutableStateOf<String?>(null) }
    var runOpen by rememberSaveable { mutableStateOf<String?>(null) }
    var runTerm by rememberSaveable { mutableStateOf(false) }
    // 首页在哪个标签；「远程」页添加、编辑主机开着（在哪台主机上、编辑的哪台、搜索框带过来的地址）；打开着的终端、
    // 网页视图（哪台的）
    var homeTab by rememberSaveable { mutableStateOf(HomeTab.SESSIONS) }
    var sshAddOn by rememberSaveable { mutableStateOf<String?>(null) }
    var sshEdit by rememberSaveable { mutableStateOf("") }
    var sshPrefill by rememberSaveable { mutableStateOf("") }
    var sshTermHost by rememberSaveable { mutableStateOf<String?>(null) }
    var sshTermId by rememberSaveable { mutableStateOf<String?>(null) }
    var sshTermOf by rememberSaveable { mutableStateOf("") }
    var sshWeb by rememberSaveable { mutableStateOf<String?>(null) }
    // 打开着的插件页面（哪台主机上的、`插件/编号`）
    var pluginHost by rememberSaveable { mutableStateOf<String?>(null) }
    var pluginPage by rememberSaveable { mutableStateOf<String?>(null) }
    // 插件库开着
    var store by rememberSaveable { mutableStateOf(false) }
    // 从哪个会话里跳过去的：返回时回到它
    var pageFrom by rememberSaveable { mutableStateOf<String?>(null) }
    // 「搜索对话」页开着（在哪台主机上）；从它打开的：搜到的那一处，外部对话
    var talksOn by rememberSaveable { mutableStateOf<String?>(null) }
    var found by rememberSaveable(stateSaver = FoundSaver) { mutableStateOf<Found?>(null) }
    var outside by rememberSaveable(stateSaver = OutsideSaver) { mutableStateOf<OutsideTalk?>(null) }
    val core = app.core
    // 当前主机的额度；弹层开着
    val quota = rememberQuota(core, host?.id, host?.status is HostStatus.Connected)
    var quotaOpen by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    // 首页各个标签滑到哪里：打开别的页面再回来还在原处
    val scroll = remember(host?.id) { HomeScroll() }

    // 开着哪台的详情，它在别处被移除了：关掉，不然底下的设置也打不开
    LaunchedEffect(hosts) { if (hosts.isNotEmpty() && hosts.none { it.id == hostPage }) hostPage = null }

    /** 切到别的主机上（首页「待查看」、点了通知）：关掉别的页面。 */
    fun leaveAll(hostId: String) {
        app.select(hostId)
        pairing = false
        settings = false
        hostPage = null
        changesDir = null
        diffFile = null
        newOn = null
        taskOpen = null
        runOpen = null
        runTerm = false
        archivesOn = null
        archiveOpen = null
        sshAddOn = null
        sshTermId = null
        sshWeb = null
        pluginPage = null
        store = false
        talksOn = null
        outside = null
        found = null
        sheet = false
        quotaOpen = false
        openId = null
    }

    /** 打开搜到的一处 `at`：会话、归档、任务的一次运行，外部对话 `talk`。它们返回时回到「搜索对话」页。 */
    fun openTalk(hostId: String, at: Found, to: TalkOpen, talk: OutsideTalk?) {
        when (to) {
            is TalkOpen.Session -> {
                openHost = hostId
                openId = to.id
            }
            is TalkOpen.Archive -> {
                val group = archives[hostId].orEmpty().firstOrNull { group -> group.rows.any { it.id == to.id } } ?: return
                archivesOn = hostId
                archiveGroup = group.id()
                archiveOpen = to.id
            }
            is TalkOpen.Run -> {
                taskHost = hostId
                taskOpen = to.task
                runOpen = to.id
                runTerm = false
            }
            TalkOpen.Outside -> outside = talk
        }
        found = at
    }

    /** 从搜索结果打开的那次运行关掉了：回到「搜索对话」页，不停在它的任务上。 */
    fun leaveRun() {
        runOpen = null
        if (found != null) {
            taskOpen = null
            found = null
        }
    }

    /** 从搜索结果打开的归档关掉了：回到「搜索对话」页，不停在「已归档」。 */
    fun leaveArchive() {
        archiveOpen = null
        if (found != null) {
            archivesOn = null
            archiveGroup = null
            found = null
        }
    }

    // 上次看着的是自动列出的一台：开着的接着连，没开着的等人点（连它要先把它开起来）
    LaunchedEffect(core, host?.id, host?.status, host?.off) {
        if (core != null && host != null && host.status is HostStatus.Idle && !host.off) call { core.openHost(host.id, ask = false) }
    }

    /** 打开「远程」页的一台：终端 `term`，空的是它的网页视图。 */
    fun openRemote(hostId: String, one: String, term: String) {
        sshTermHost = hostId
        sshTermId = term.ifEmpty { null }
        sshTermOf = one
        sshWeb = one.takeIf { term.isEmpty() }
    }

    /** 打开别的主机上的会话（首页「待查看」、点了通知）：切到那台，关掉别的页面。 */
    fun openAt(hostId: String, session: String) {
        if (hosts.none { it.id == hostId }) return
        leaveAll(hostId)
        homeTab = HomeTab.SESSIONS
        openHost = hostId
        openId = session
    }

    /** 打开定时任务的一次运行（「待查看」里的、点了通知）：在「任务」标签下打开。 */
    fun openRun(hostId: String, task: String, run: String) {
        if (hosts.none { it.id == hostId }) return
        leaveAll(hostId)
        homeTab = HomeTab.TASKS
        taskHost = hostId
        taskOpen = task
        runOpen = run
    }
    // 离开会话再回来，输入框里没发的字还在（按会话分开存）
    val drafts = rememberSaveableStateHolder()
    // 插件做完以后要跳过去的：从页面、会话里点的都叠在它们上面打开
    val desk = if (core != null && host != null) {
        rememberDesk(
            core,
            host.id,
            host.name,
            find = { wanted -> sessions[host.id].orEmpty().firstNotNullOfOrNull { group -> group.sessions.firstOrNull { it.id == wanted } } },
            toSession = {
                openHost = host.id
                openId = it
            },
            toPage = {
                pageFrom = openId
                openId = null
                pluginHost = host.id
                pluginPage = it
            },
        )
    } else {
        null
    }
    LaunchedEffect(openRequest) {
        val request = openRequest ?: return@LaunchedEffect
        // 盖在最上面的文件、网页收起，不然看不到
        desk?.nav?.pages?.clear()
        if (request.run.isNotEmpty()) openRun(request.host, request.task, request.run) else openAt(request.host, request.session)
        app.openRequest.value = null
    }
    // 提示上点了「打开」：不在那台主机上的先切过去，换了 desk 再来
    val follow by app.follow.collectAsState()
    LaunchedEffect(follow, desk) {
        val to = follow ?: return@LaunchedEffect
        if (hosts.any { it.id == to.host }) {
            leaveAll(to.host)
            if (desk?.host != to.host) return@LaunchedEffect
            desk.nav.pages.clear()
            when (to) {
                is Follow.Session -> openAt(to.host, to.id)
                is Follow.New -> newOn = to.host
                is Follow.Work -> desk.scope.launch { desk.settle(to.name, to.rest) }
            }
        }
        app.follow.value = null
    }
    // 新会话开成了、没开成：新建页在眼前的打开它、写原因，离开了的在提示里说。开成了那一页写着的才清掉
    val starts by app.starts.collectAsState()
    var onNew by remember { mutableStateOf<String?>(null) }
    val started = stringResource(R.string.session_started)
    val notStarted = stringResource(R.string.session_not_started)
    val noHost = stringResource(R.string.number_unreachable)
    LaunchedEffect(starts, onNew) {
        starts.forEach { (at, start) ->
            val session = start.id
            if (session != null) {
                app.starts.update { it - at }
                drafts.drop("new/$at")
                pickedOf("new/$at").clear()
                if (newOn == at) newOn = null
                if (onNew == at) {
                    openHost = at
                    openId = session
                } else {
                    val said = start.text.lineSequence().first().take(80)
                    app.note.value = DeskNote(at, started, said, follow = Follow.Session(at, session))
                }
            } else if (start.error != null && !start.told) {
                start.told = true
                if (onNew != at) app.note.value = DeskNote(at, notStarted, start.error, bad = true, follow = Follow.New(at))
            }
        }
    }
    val go = host?.let { at ->
        Go(
            session = {
                openHost = at.id
                openId = it
            },
            number = { number ->
                val found = core?.locateNumber(at.id, number)
                if (found == null) {
                    app.note.value = DeskNote(at.id, number, noHost, bad = true)
                } else {
                    openHost = found.server
                    openId = found.term
                }
            },
            run = { task, run -> openRun(at.id, task, run) },
            changes = { dir, name ->
                changesHost = at.id
                changesDir = dir
                changesName = name
                diffFile = null
            },
            host = { hostPage = at.id },
        )
    }
    CompositionLocalProvider(LocalDesk provides desk, LocalGo provides go) { Box(Modifier.fillMaxSize().background(kuai.bg)) {
        val id = openId
        when {
            pairing && core != null -> PairScreen(app) { pairing = false }
            settings && core != null && hostPage == null -> drafts.SaveableStateProvider("settings") {
                SettingsScreen(app, core, hub, app.updater, app.notifier, onHost = { hostPage = it }, onUpdate = { updating = true }) {
                    drafts.drop("settings")
                    settings = false
                }
            }
            host == null -> NoHosts(app.updater, legacy = core?.legacyHosts() == true, onUpdate = { updating = true }) { pairing = true }
            store && core != null -> PluginsScreen(core, host.id, library = true) { store = false }
            core != null && hostPage != null && hosts.any { it.id == hostPage } -> HostScreen(
                core,
                hosts.first { it.id == hostPage },
                hub = hub,
                others = hosts.count { !it.hub },
                roll = roll,
                onBack = { hostPage = null },
                onRemoved = { hostPage = null },
                onScan = {
                    hostPage = null
                    pairing = true
                },
                onOpen = { openAt(hostPage!!, it) },
            )
            core != null && changesDir != null && changesHost == host.id -> {
                val dir = changesDir!!
                val file = diffFile
                if (file != null) {
                    DiffScreen(core, host.id, dir, file) { diffFile = null }
                } else {
                    // 看完一个文件回来：还在列表原来的地方
                    val at = "changes/${host.id}/$dir"
                    drafts.SaveableStateProvider(at) {
                        ChangesScreen(core, host.id, dir, changesName, onBack = {
                            drafts.drop(at)
                            changesDir = null
                        }) { diffFile = it }
                    }
                }
            }
            core != null && id != null && openHost == host.id -> {
                // 正打开着的会话：App 在前台时不为它发通知
                DisposableEffect(host.id, id) {
                    val open = host.id to id
                    app.shown.value = open
                    onDispose { app.shown.compareAndSet(open, null) }
                }
                drafts.SaveableStateProvider("session/${host.id}/$id") {
                    SessionScreen(
                        core,
                        host,
                        id,
                        sessions[host.id],
                        found?.takeIf { it.talk == id },
                        onChanges = { dir, name ->
                            changesHost = host.id
                            changesDir = dir
                            changesName = name
                            diffFile = null
                        },
                        onOpen = { openId = it },
                        onHost = { hostPage = host.id },
                    ) {
                        openId = null
                        found = null
                    }
                }
            }
            core != null && newOn == host.id -> {
                DisposableEffect(host.id) {
                    onNew = host.id
                    onDispose { onNew = null }
                }
                // 关掉、点了通知离开的，写着的都留着
                drafts.SaveableStateProvider("new/${host.id}") {
                    NewSessionScreen(core, host, starts[host.id]) {
                        newOn = null
                        app.starts.update { now -> now.filterNot { it.key == host.id && !it.value.busy } }
                    }
                }
            }
            core != null && taskOpen != null && taskHost == host.id && tasks[host.id]?.any { it.id == taskOpen } == true -> {
                val task = tasks[host.id]!!.first { it.id == taskOpen }
                val run = task.runs.firstOrNull { it.id == runOpen }
                when {
                    run != null && runTerm -> RunTermScreen(core, host, task, run) { runTerm = false }
                    // 接着聊的对话没发的字：离开运行页再回来还在
                    run != null -> drafts.SaveableStateProvider("run/${host.id}/${run.id}") {
                        RunScreen(
                            core,
                            host,
                            task,
                            run,
                            found?.takeIf { it.talk == "run:" + run.id },
                            onBack = { leaveRun() },
                            onScreen = { runTerm = true },
                        ) { chat ->
                            // 转成了普通会话的对话：盖在这次运行上面打开，返回时回到运行页、仍在「任务」标签下
                            openHost = host.id
                            openId = chat
                        }
                    }
                    else -> TaskScreen(core, host, task, onBack = { taskOpen = null }) {
                        runOpen = it.id
                        runTerm = false
                    }
                }
            }
            core != null && archivesOn == host.id -> {
                val list = archives[host.id].orEmpty()
                val group = list.firstOrNull { it.id() == archiveGroup }
                val row = group?.rows?.firstOrNull { it.id == archiveOpen }
                // 这一组的归档都继续、删除了：回到上一层，不记着它；这一条继续、删除了同样
                LaunchedEffect(group == null) { if (group == null) archiveGroup = null }
                LaunchedEffect(row == null) { if (row == null) leaveArchive() }
                when {
                    group != null && row != null -> ArchiveScreen(core, host, group, row, found?.takeIf { it.talk == row.id }, onBack = { leaveArchive() }) {
                        // 继续：回到首页那一层，会话出现在它的仓库下面
                        archiveOpen = null
                        archivesOn = null
                        archiveGroup = null
                        found = null
                        openHost = host.id
                        openId = it
                    }
                    group != null -> ArchiveGroupScreen(group, onBack = { archiveGroup = null }) { archiveOpen = it.id }
                    else -> ArchivesScreen(list, onBack = { archivesOn = null }) { archiveGroup = it.id() }
                }
            }
            core != null && sshAddOn == host.id -> {
                val form = @Composable { done: () -> Unit ->
                    RemoteFormScreen(
                        core,
                        host,
                        sshPages[host.id],
                        sshEdit,
                        sshPrefill,
                        onClose = { sshAddOn = null },
                        onSaved = {
                            done()
                            sshAddOn = null
                        },
                    ) {
                        done()
                        sshAddOn = null
                        openRemote(host.id, it.host, it.term)
                    }
                }
                // 添加的写到一半离开了留着，存下了才清；编辑的每次照主机上的
                if (sshEdit.isEmpty()) {
                    val at = "sshadd/${host.id}/$sshPrefill"
                    drafts.SaveableStateProvider(at) { form { drafts.drop(at) } }
                } else {
                    form {}
                }
            }
            core != null && sshWeb != null && sshTermHost == host.id -> {
                val one = sshWeb!!
                RemoteWebScreen(
                    core,
                    host,
                    one,
                    sshPages[host.id],
                    onBack = { sshWeb = null },
                    onEdit = {
                        sshEdit = one
                        sshAddOn = host.id
                    },
                    onTerm = { openRemote(host.id, one, it) },
                )
            }
            core != null && sshTermId != null && sshTermHost == host.id -> drafts.SaveableStateProvider("ssh/${host.id}/$sshTermId") {
                SshTermScreen(
                    core,
                    host,
                    sshTermId!!,
                    sshTermOf,
                    sshPages[host.id],
                    onOpen = { openRemote(host.id, sshTermOf, it) },
                ) {
                    sshTermId = null
                }
            }
            core != null && desk != null && pluginPage != null && pluginHost == host.id -> {
                // 盖着打开了会话再回来：还在左栏的那一项
                val page = pluginPage!!
                drafts.SaveableStateProvider("plugin/${host.id}/$page") {
                    PluginPageScreen(core, host, page, places[host.id], desk) {
                        drafts.drop("plugin/${host.id}/$page")
                        pluginPage = null
                        pageFrom?.takeIf { desk.find(it) != null }?.let {
                            openHost = host.id
                            openId = it
                        }
                        pageFrom = null
                    }
                }
            }
            core != null && talksOn == host.id -> {
                val one = outside
                if (one != null) {
                    // 已经接着它开了会话、归档了、是任务的运行的：看那个
                    LaunchedEffect(one, sessions[host.id], archives[host.id], tasks[host.id]) {
                        val now = call { core.talkOpen(host.id, one.talk) }.getOrNull()
                        val id = when (now) {
                            is TalkOpen.Session -> now.id
                            is TalkOpen.Archive -> now.id
                            is TalkOpen.Run -> "run:" + now.id
                            TalkOpen.Outside, null -> return@LaunchedEffect
                        }
                        outside = null
                        openTalk(host.id, found?.copy(talk = id) ?: Found(id, "", ""), now, null)
                    }
                    OutsideScreen(
                        core,
                        host,
                        one,
                        found,
                        onBack = {
                            outside = null
                            found = null
                        },
                    ) {
                        outside = null
                        found = null
                        openHost = host.id
                        openId = it
                    }
                } else {
                    TalksScreen(host, app.talks(core, host.id), onBack = { talksOn = null }) { at, to, talk -> openTalk(host.id, at, to, talk) }
                }
            }
            else -> Home(
                host = host,
                hub = hub,
                updater = app.updater,
                tab = homeTab,
                onTab = { homeTab = it },
                scroll = scroll,
                tasks = tasks[host.id].orEmpty(),
                tasksContent = core?.let { c ->
                    { pad ->
                        TasksTab(c, host, tasks[host.id], scroll.tasks, pad) {
                            taskHost = host.id
                            taskOpen = it
                            runOpen = null
                            runTerm = false
                        }
                    }
                },
                sshContent = core?.let { c ->
                    { query, pad ->
                        SshHome(
                            c,
                            host,
                            sshPages[host.id],
                            query,
                            scroll.remote,
                            pad,
                            onOpen = { one, term -> openRemote(host.id, one, term) },
                            onAdd = {
                                sshEdit = ""
                                sshPrefill = it
                                sshAddOn = host.id
                            },
                            onEdit = {
                                sshEdit = it
                                sshAddOn = host.id
                            },
                        )
                    }
                },
                onAddRemote = {
                    sshEdit = ""
                    sshPrefill = it
                    sshAddOn = host.id
                },
                pages = places[host.id]?.pages.orEmpty().filter { it.bar },
                onPage = {
                    pageFrom = null
                    pluginHost = host.id
                    pluginPage = it
                },
                onStore = { store = true },
                hosts = hosts,
                waiting = waiting.filter { !it.notice },
                asks = roll?.asks.orEmpty(),
                ask = { one -> if (core != null) AskCard(core, one) },
                onWaiting = { if (it.run.isNotEmpty()) openRun(it.host, it.task, it.run) else openAt(it.host, it.session) },
                menu = { row, name, close ->
                    if (core != null) {
                        SessionMenu(
                            core,
                            host.id,
                            row.id,
                            row.title,
                            row.runner,
                            find = null,
                            panels = emptyList(),
                            onDismiss = close,
                            onPanel = {},
                            onChanges = {
                                close()
                                changesHost = host.id
                                changesDir = it
                                changesName = name
                                diffFile = null
                            },
                            onOpen = {
                                close()
                                openHost = host.id
                                openId = it
                            },
                            onGone = close,
                        )
                    }
                },
                optin = if (!decided && hub != null) {
                    { OptinCard(app.notifier, hub.name) }
                } else {
                    null
                },
                groups = sessions[host.id],
                onHosts = { sheet = true },
                lack = {
                    if (core != null && hub != null) {
                        val fix = rememberFix(core, hub.id, host)
                        Empty(R.drawable.ic_unplug, fix.text, body = fix.error, action = fix.button.ifEmpty { null }, onAction = fix.act)
                    }
                },
                onReconnect = { app.core?.reconnect(it) },
                onHub = { hub?.let { app.select(it.id) } },
                onScan = { pairing = true },
                onOpen = {
                    openHost = host.id
                    openId = it
                },
                onNew = { newOn = host.id },
                archived = archives[host.id]?.sumOf { it.rows.size } ?: 0,
                onArchives = {
                    archivesOn = host.id
                    archiveGroup = null
                },
                onHostInfo = { hostPage = host.id },
                onSettings = { settings = true },
                onSearch = if (host.status is HostStatus.Connected && core?.canSearch(host.id) == true) ({ talksOn = host.id }) else null,
                onUpdate = { updating = true },
                quota = quota,
                onQuota = {
                    quotaOpen = true
                    // 点开时再读一次（主机上存着刚读到的就直接给）
                    if (core != null) scope.launch { quota.load(refresh = false) }
                },
            )
        }
        if (desk != null) {
            // 插件让打开的文件、本机网址
            desk.nav.pages.lastOrNull()?.let { FilePageHost(desk.nav, it) }
            if (desk.covers == 0) DeskLayer(desk, Modifier.align(Alignment.BottomCenter))
        }
        // 插件做到一半要人填的
        asked?.let { form -> if (core != null) key(form.id) { PluginAskSheet(core, form) } }
        // kuaid 替 ssh 问的话（主机密钥、密码）：一次一个，先来的先问
        val prompt = prompts.firstOrNull()
        if (prompt != null && core != null) {
            val home = if (prompt.of.isEmpty()) host else hub
            PromptSheet(prompt, home?.name ?: "") { app.board.answer(core, prompt.id, it) }
        }
        if (sheet && core != null) {
            HostSheet(
                core,
                all = hosts,
                sources = sources,
                current = host?.id,
                roll = roll,
                onAdd = {
                    sheet = false
                    adding = true
                },
                onPick = {
                    app.select(it)
                    sheet = false
                    scope.launch { call { core.openHost(it, ask = true) } }
                },
                onInfo = {
                    sheet = false
                    hostPage = it
                },
                onDismiss = { sheet = false },
            )
        }
        if (adding && core != null) {
            AddHostSheet(core, onAdded = {
                adding = false
                app.select(it)
            }) { adding = false }
        }
        if (updating) UpdateSheet(app.updater) { updating = false }
        if (quotaOpen && core != null && host != null) {
            QuotaSheet(quota, onDismiss = { quotaOpen = false })
        }
    } }
}

/** 首页各个标签滑到哪里。 */
internal class HomeScroll {
    val sessions = LazyListState()
    val tasks = ScrollState(0)
    val remote = LazyListState()
    val plugins = LazyListState()

    /** 回到顶部 */
    suspend fun top(tab: HomeTab) = when (tab) {
        HomeTab.SESSIONS -> sessions.animateScrollToItem(0)
        HomeTab.TASKS -> tasks.animateScrollTo(0)
        HomeTab.REMOTE -> remote.animateScrollToItem(0)
        HomeTab.PLUGINS -> plugins.animateScrollToItem(0)
    }
}

/** 还没有主机：Kuai 的标志，扫码的按钮，下面写二维码在哪。`legacy`：存着旧版逐台添加的主机，要在电脑上
 * 移除此手机后重新添加。 */
@Composable
private fun NoHosts(updater: Updater, legacy: Boolean, onUpdate: () -> Unit, onScan: () -> Unit) {
    val p = kuai
    Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()) {
        UpdateLine(updater, onUpdate)
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Mark(84.dp)
            Text(
                stringResource(R.string.no_hosts),
                color = p.fg,
                fontSize = 21.sp,
                lineHeight = 30.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(top = 26.dp),
            )
            Text(
                stringResource(if (legacy) R.string.legacy_hosts_body else R.string.no_hosts_body),
                color = p.mute,
                fontSize = 14.5.sp,
                lineHeight = 23.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 4.dp),
            )
        }
        Box(Modifier.wide().padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 16.dp)) {
            Btn(stringResource(R.string.scan_qr), kind = Kind.MAIN, wide = true, icon = R.drawable.ic_scan_line, onClick = onScan)
        }
    }
}

/** 电脑连不上、此手机的公钥被移除、主机密钥变了时的提示（电脑和经它连接的主机共用）。后两种要重新扫码。 */
@Composable
private fun HubDown(hub: HostView, onReconnect: (String) -> Unit, onScan: () -> Unit) {
    when (val status = hub.status) {
        is HostStatus.Revoked -> Empty(
            icon = R.drawable.ic_circle_x,
            title = stringResource(R.string.revoked_title, hub.name),
            body = stringResource(R.string.revoked_body),
            bad = true,
            action = stringResource(R.string.scan_qr),
            onAction = onScan,
        )
        is HostStatus.KeyChanged -> Empty(
            icon = R.drawable.ic_shield_alert,
            title = stringResource(R.string.key_changed_title, hub.name),
            body = stringResource(R.string.key_changed_body),
            bad = true,
            action = stringResource(R.string.scan_qr),
            onAction = onScan,
        )
        is HostStatus.Failed -> Empty(
            icon = R.drawable.ic_cloud_off,
            title = stringResource(R.string.unreachable_title, hub.name),
            body = listOfNotNull(status.reason, lastConnected(hub.connectedAt)).joinToString(" · ") +
                "\n" + stringResource(R.string.all_via_hub),
            action = stringResource(R.string.reconnect),
            onAction = { onReconnect(hub.id) },
        )
        is HostStatus.Closed -> DaemonOff(hub, onReconnect)
        else -> Connecting(hub.name)
    }
}

/** `host` 的常驻进程被关闭了：点「启动」。 */
@Composable
private fun DaemonOff(host: HostView, onReconnect: (String) -> Unit) = Empty(
    icon = R.drawable.ic_power,
    title = stringResource(R.string.daemon_off_title, host.name),
    body = stringResource(R.string.daemon_off_body),
    action = stringResource(R.string.start_daemon),
    onAction = { onReconnect(host.id) },
)

/** 首页：四个标签（会话、任务、远程、插件）共用底部的一排，各有各的顶栏。没连上时哪个标签下都写为什么。 */
@Composable
private fun Home(
    host: HostView,
    hub: HostView?,
    updater: Updater,
    tab: HomeTab,
    onTab: (HomeTab) -> Unit,
    scroll: HomeScroll,
    tasks: List<TaskView>,
    tasksContent: (@Composable (PaddingValues) -> Unit)?,
    sshContent: (@Composable (String, PaddingValues) -> Unit)?,
    onAddRemote: (String) -> Unit,
    pages: List<ViewTab>,
    onPage: (String) -> Unit,
    onStore: () -> Unit,
    hosts: List<HostView>,
    waiting: List<WaitingRow>,
    onWaiting: (WaitingRow) -> Unit,
    // 请求连接其他主机的
    asks: List<RollAsk>,
    ask: @Composable (RollAsk) -> Unit,
    // 按住一行会话：它的菜单（仓库的名称，关掉）
    menu: @Composable (SessionRow, String, () -> Unit) -> Unit,
    optin: (@Composable () -> Unit)?,
    groups: List<SessionGroup>?,
    onHosts: () -> Unit,
    lack: @Composable () -> Unit,
    onReconnect: (String) -> Unit,
    onHub: () -> Unit,
    onScan: () -> Unit,
    onOpen: (String) -> Unit,
    onNew: () -> Unit,
    archived: Int,
    onArchives: () -> Unit,
    onHostInfo: () -> Unit,
    onSettings: () -> Unit,
    // 「搜索对话」：主机搜得了的才有
    onSearch: (() -> Unit)?,
    onUpdate: () -> Unit,
    quota: QuotaHolder,
    onQuota: () -> Unit,
) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val status = host.status
    val connected = status is HostStatus.Connected
    // 重连时先照上次的显示；头一份还没到时空着的不算
    val again = status is HostStatus.Connecting && host.listed && groups != null
    val ready = connected || again
    // 插件都停用了：回到会话
    LaunchedEffect(connected && pages.isEmpty()) {
        if (tab == HomeTab.PLUGINS && connected && pages.isEmpty()) onTab(HomeTab.SESSIONS)
    }
    val at = if (tab == HomeTab.PLUGINS && pages.isEmpty()) HomeTab.SESSIONS else tab
    // 别的标签下按返回先回到会话
    BackHandler(enabled = at != HomeTab.SESSIONS) { onTab(HomeTab.SESSIONS) }
    var query by rememberSaveable(host.id) { mutableStateOf("") }
    Page(
        head = {
            when (at) {
                HomeTab.SESSIONS -> HomeBar(title = { HostTitle(host, hosts, busy = again, asked = asks.isNotEmpty(), onHosts) }, floats = true) {
                    if (onSearch != null) BarButton(R.drawable.ic_search, stringResource(R.string.search_chats), onClick = onSearch)
                    // 读到了、一个能查额度的账号都没有的不画
                    if (connected && quota.board?.rows?.isEmpty() != true) BarButton(R.drawable.ic_circle_gauge, stringResource(R.string.quota), onClick = onQuota)
                    BarButton(R.drawable.ic_settings, stringResource(R.string.settings), onClick = onSettings)
                }
                HomeTab.TASKS -> HomeBar(title = { RootTitle(stringResource(R.string.scheduled_tasks)) })
                HomeTab.REMOTE -> HomeBar(title = { RootTitle(stringResource(R.string.tab_remote)) })
                HomeTab.PLUGINS -> HomeBar(title = { RootTitle(stringResource(R.string.plugins)) })
            }
        },
        foot = {
            val attention = tasks.sumOf { it.attention.toInt() }
            val failed = tasks.any { task -> task.runs.any { it.attention && it.tone == "bad" } }
            val tabs = listOfNotNull(
                HomeTab.SESSIONS to DockItem(R.drawable.ic_list_checks, stringResource(R.string.tab_sessions)),
                HomeTab.TASKS to DockItem(
                    R.drawable.ic_clock,
                    stringResource(R.string.tab_tasks),
                    dot = if (attention == 0) null else if (failed) p.bad else p.wdot,
                    note = if (attention == 0) "" else stringResource(R.string.waiting_count, attention),
                ),
                HomeTab.REMOTE to DockItem(R.drawable.ic_server, stringResource(R.string.tab_remote)),
                (HomeTab.PLUGINS to DockItem(R.drawable.ic_plug, stringResource(R.string.plugins))).takeIf { pages.isNotEmpty() },
            )
            val add: (@Composable () -> Unit)? = when {
                !connected -> null
                at == HomeTab.SESSIONS -> ({ AddButton(R.drawable.ic_plus, R.string.new_session, onNew) })
                at == HomeTab.REMOTE -> ({ AddButton(R.drawable.ic_plus, R.string.add_remote_host) { onAddRemote(if (looksLikeAddress(query)) query.trim() else "") } })
                at == HomeTab.PLUGINS -> ({ AddButton(R.drawable.ic_download, R.string.plugin_library, onStore) })
                else -> null
            }
            FootColumn {
                val find = at == HomeTab.REMOTE && ready
                if (find) SearchField(query, stringResource(R.string.ssh_search_hint), modifier = Modifier.wide(), glass = true) { query = it }
                // 打字时让给列表
                if (!find || !typing()) {
                    Dock(tabs.map { it.second }, tabs.indexOfFirst { it.first == at }, { i ->
                        val to = tabs[i].first
                        if (to == at) scope.launch { scroll.top(at) } else onTab(to)
                    }, add)
                }
            }
        },
    ) { pad ->
        if (!ready) {
            Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(pad).wide()) {
                Offline(host, hub, lack, onReconnect, onHub, onScan, onHostInfo)
            }
            return@Page
        }
        when (at) {
            HomeTab.REMOTE -> sshContent?.invoke(query, pad)
            HomeTab.TASKS -> tasksContent?.invoke(pad)
            HomeTab.PLUGINS -> PluginsTab(pages, scroll.plugins, pad, onPage)
            HomeTab.SESSIONS -> if (groups != null && host.listed) {
                val needs = waiting.filter { it.needs }.distinctBy { Triple(it.host, it.session, it.run) }
                // 「待查看」里列了的这台的会话，下面不再列
                val top = needs.filter { it.host == host.id && it.run.isEmpty() }.map { it.session }.toSet()
                val shown = groups.map { g -> g.copy(sessions = g.sessions.filter { it.id !in top }) }.filter { it.sessions.isNotEmpty() }
                SessionList(
                    scroll.sessions,
                    pad,
                    needs,
                    asks,
                    ask,
                    { row -> hosts.firstOrNull { it.id == row.host }?.takeIf { it.id != host.id } },
                    onWaiting,
                    shown,
                    all = groups,
                    onOpen,
                    menu,
                    header = {
                        UpdateLine(updater, onUpdate)
                        optin?.invoke()
                    },
                ) {
                    if (archived > 0) {
                        RowItem(
                            stringResource(R.string.archived),
                            Modifier.padding(top = 18.dp),
                            icon = R.drawable.ic_archive,
                            onClick = onArchives,
                        ) { Tail(archived.toString()) }
                    }
                }
            } else {
                Column(Modifier.padding(pad)) { Connecting(host.name) }
            }
        }
    }
}

/** 输入法弹出着。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun typing(): Boolean = WindowInsets.isImeVisible

/** 底部右边的圆按钮：每个标签最多一个。 */
@Composable
private fun AddButton(icon: Int, label: Int, onClick: () -> Unit) {
    RoundButton(icon, stringResource(label), kind = Round.MAIN, size = 56.dp, iconSize = 23.dp, onClick = onClick)
}

/** 大标题是当前主机的名称，点开是主机列表。`busy`：正在重新连接，下面还是上次读到的。别的主机上有待查看的，后面有个点。 */
@Composable
private fun RowScope.HostTitle(host: HostView, hosts: List<HostView>, busy: Boolean, asked: Boolean, onClick: () -> Unit) {
    val p = kuai
    val others = hosts.filter { it.id != host.id && it.status !is HostStatus.Disabled }
    Row(
        Modifier
            .weight(1f, fill = false)
            .tap(onClick = onClick)
            .glass(CircleShape)
            .heightIn(min = if (isLandscape()) 42.dp else 48.dp)
            .padding(start = 11.dp, end = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(if (narrow()) 6.dp else 8.dp),
    ) {
        HostMark(host, 27.dp)
        Text(
            host.name,
            color = p.fg,
            fontSize = 18.sp,
            lineHeight = 26.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false).semantics { heading() },
        )
        if (busy) {
            val said = stringResource(R.string.connecting_to, host.name)
            Sticks(20.dp, Modifier.semantics { contentDescription = said })
        } else {
            Ico(R.drawable.ic_chevron_down, p.mute, 18.dp)
        }
        when {
            asked || others.any { it.waiting > 0u } -> Dot(p.wdot, stringResource(R.string.others_waiting))
            others.any { it.unread > 0u } -> Dot(p.ndot, stringResource(R.string.others_new))
        }
    }
}

/** 没连上：正在连、连不上的原因、没开着，和能做的一件事。 */
@Composable
private fun Offline(
    host: HostView,
    hub: HostView?,
    lack: @Composable () -> Unit,
    onReconnect: (String) -> Unit,
    onHub: () -> Unit,
    onScan: () -> Unit,
    onHostInfo: () -> Unit,
) {
    val status = host.status
    when {
        lacking(host, hub) -> lack()
        status is HostStatus.Connecting -> Connecting(host.name)
        // 电脑连不上：它自己和经它连接的主机都显示电脑的情况
        hub != null && (host.hub || status is HostStatus.Unavailable) &&
            hub.status !is HostStatus.Connected -> HubDown(hub, onReconnect, onScan)
        status is HostStatus.KeyChanged -> Empty(
            icon = R.drawable.ic_shield_alert,
            title = stringResource(R.string.key_changed_title, host.name),
            body = stringResource(R.string.key_changed_body),
            bad = true,
            action = stringResource(R.string.host_info),
            onAction = onHostInfo,
        )
        status is HostStatus.Disabled -> Empty(
            icon = R.drawable.ic_power,
            title = stringResource(R.string.host_disabled_title),
            action = stringResource(R.string.host_info),
            onAction = onHostInfo,
        )
        status is HostStatus.Closed -> DaemonOff(host, onReconnect)
        status is HostStatus.Idle || (status is HostStatus.Failed && host.off) -> Empty(
            icon = R.drawable.ic_power,
            title = stringResource(if (host.off) R.string.host_off_title else R.string.host_idle_title, host.name),
            body = (status as? HostStatus.Failed)?.reason,
            action = stringResource(R.string.connect),
            onAction = { onReconnect(host.id) },
        )
        status is HostStatus.Failed -> Empty(
            icon = R.drawable.ic_cloud_off,
            title = stringResource(R.string.unreachable_title, host.name),
            body = listOfNotNull(status.reason, lastConnected(host.connectedAt)).joinToString(" · "),
            action = stringResource(R.string.reconnect),
            onAction = { onReconnect(host.id) },
            more = if (hub == null || host.hub) null else stringResource(R.string.back_to_host, hub.name),
            onMore = onHub,
        )
        else -> Connecting(hub?.name ?: host.name)
    }
}

/** 首页顶部「开启通知」（第一次，答过就不再出现）：开启时依次请求系统的通知权限、允许在后台运行。 */
@Composable
private fun OptinCard(notifier: Notifier, hub: String) {
    val p = kuai
    val enable = rememberNotifyEnabler(notifier)
    Face(Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 6.dp)) {
        Column(Modifier.padding(start = 18.dp, end = 18.dp, top = 16.dp, bottom = 16.dp)) {
            Text(stringResource(R.string.notify_optin_title), color = p.fg, fontWeight = FontWeight.SemiBold)
            Text(
                stringResource(R.string.notify_optin_body, hub),
                color = p.mute,
                fontSize = 14.5.sp,
                lineHeight = 23.sp,
                modifier = Modifier.padding(top = 4.dp, bottom = 14.dp),
            )
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Btn(stringResource(R.string.notify_optin_no), Modifier.weight(1f)) { notifier.decide(false) }
                Btn(stringResource(R.string.notify_optin_yes), Modifier.weight(1f), Kind.MAIN) { enable(null) }
            }
        }
    }
}

/**
 * 开启通知（传范围的是设置里选的，`null` 是首页卡片的「开启」）：没有通知权限的先请求（安卓 13 起），记成开着，
 * 原来没开的再请求允许在后台运行。系统对话框关掉后回到前台时会重读这两项（[Notifier.refresh]）。
 */
@Composable
internal fun rememberNotifyEnabler(notifier: Notifier): (NotifyLevel?) -> Unit {
    val context = LocalContext.current
    val asked = remember { arrayOfNulls<NotifyLevel>(1) }
    // 系统不让发通知时不再问后台运行：设置里写「系统已禁止」
    fun done(level: NotifyLevel?, granted: Boolean) {
        val was = notifier.keeping
        if (level != null) notifier.setLevel(level) else notifier.decide(true)
        if (granted && !was && !SystemSide.unrestricted(context)) SystemSide.askUnrestricted(context)
    }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { done(asked[0], it) }
    return { level ->
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            asked[0] = level
            notifier.askedPermission = true
            launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            done(level, true)
        }
    }
}

@Composable
internal fun lastConnected(at: ULong): String? =
    if (at == 0uL) null else stringResource(R.string.last_connected, whenText(at))


/**
 * 首页的会话列表：最上面是「待查看」（各台要人处理的，新的在前），下面一个仓库一组，只列有会话的。`other`：这一条在
 * 哪台别的主机上。`all`：没去掉「待查看」里那些的，一个会话都没有时写「暂无会话」。`header` 在最上面，`footer` 在最后
 * （已归档）。
 */
@Composable
private fun SessionList(
    state: LazyListState,
    pad: PaddingValues,
    needs: List<WaitingRow>,
    asks: List<RollAsk>,
    ask: @Composable (RollAsk) -> Unit,
    other: (WaitingRow) -> HostView?,
    onWaiting: (WaitingRow) -> Unit,
    groups: List<SessionGroup>,
    all: List<SessionGroup>,
    onOpen: (String) -> Unit,
    menu: @Composable (SessionRow, String, () -> Unit) -> Unit,
    header: @Composable () -> Unit,
    footer: @Composable () -> Unit,
) {
    val p = kuai
    val desk = LocalDesk.current
    val commands = if (desk == null) emptyList() else rememberCommands(desk.core, desk.host, CommandPlace.REPO)
    var more by remember { mutableStateOf<SessionGroup?>(null) }
    more?.let { RepoCommands(it.name, it.key, commands) { more = null } }
    var held by remember { mutableStateOf<String?>(null) }
    held?.let { id ->
        val group = all.firstOrNull { g -> g.sessions.any { it.id == id } }
        val row = group?.sessions?.firstOrNull { it.id == id }
        if (row == null) LaunchedEffect(id) { held = null } else menu(row, group.name) { held = null }
    }
    // 横屏时内容限宽居中，滑动仍是整个宽度
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val side = sideOf(maxWidth)
        val around = PaddingValues(start = side, end = side, top = pad.calculateTopPadding(), bottom = pad.calculateBottomPadding())
        LazyColumn(Modifier.fillMaxSize(), state, around) {
            item(key = "header") { Column { header() } }
            if (needs.isNotEmpty() || asks.isNotEmpty()) {
                item(key = "needs") { SectionLabel(stringResource(R.string.waiting_title), first = true) }
                items(asks, key = { "ask:" + it.machine }) { ask(it) }
                items(needs, key = { "need:" + it.host + it.session + it.run }) { row ->
                    val here = other(row) == null && row.run.isEmpty()
                    WaitingLine(row, other(row), if (here) ({ held = row.session }) else null) { onWaiting(row) }
                }
            }
            itemsIndexed(groups, key = { _, it -> it.kind.name + it.key }) { i, group ->
                Column {
                    val open = if (commands.isEmpty() || group.kind != GroupKind.REPO) null else ({ more = group })
                    SectionLabel(group.name, group.workspace, first = i == 0 && needs.isEmpty() && asks.isEmpty(), onClick = open, trail = open?.let { { More(it) } })
                    group.sessions.forEach { row -> SessionLine(row, onLong = { held = row.id }) { onOpen(row.id) } }
                }
            }
            if (all.isEmpty() && needs.isEmpty() && asks.isEmpty()) item(key = "none") { Blank(R.drawable.ic_message_square, stringResource(R.string.no_sessions)) }
            item(key = "footer") { Column { footer() } }
        }
    }
}

/** 分组标题右边的「⋯」：插件加在仓库上的命令。 */
@Composable
private fun More(onClick: () -> Unit) {
    RoundButton(R.drawable.ic_ellipsis, stringResource(R.string.more), Modifier.offset(x = 9.dp), Round.BARE, 36.dp, 18.dp, onClick = onClick)
}

/** 一行要人处理的：名称、在哪台别的主机上，右边写在等什么。 */
@Composable
private fun WaitingLine(row: WaitingRow, other: HostView?, onLong: (() -> Unit)?, onClick: () -> Unit) {
    val p = kuai
    RowItem(
        row.title,
        onLong = onLong,
        onClick = onClick,
        beside = other?.let { host -> { Text(host.name, color = p.dim, fontSize = 14.sp, maxLines = 1, modifier = Modifier.padding(start = 9.dp)) } },
    ) {
        // 「等待确认 · 运行 npm test」只写前半句
        Tail(row.text.substringBefore(" · "), if (row.why == WaitWhy.FAILED) p.bad else p.wait)
    }
}

/** 一行会话：名称，在哪个运行环境里；右边要处理的写字，别的是 [RowEnd]。 */
@Composable
private fun SessionLine(row: SessionRow, onLong: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val side = row.side
    RowItem(
        row.title,
        off = side.tone != "fg",
        onLong = onLong,
        onClick = onClick,
        beside = row.runner?.let { { Box(Modifier.padding(start = 8.dp)) { RunnerIcon(it, p.dim, 15.dp) } } },
    ) {
        if (side.cell == "word") {
            Tail(
                side.text,
                when (side.tint) {
                    "wait" -> p.wait
                    "bad" -> p.bad
                    else -> p.mute
                },
            )
        } else {
            RowEnd(row)
        }
    }
}

/** 行尾：有新回复的蓝点、干完活的时间、图标（运行中是筷子，休眠是月亮）；图标占固定的宽，各行对齐。 */
@Composable
private fun RowEnd(row: SessionRow) {
    val p = kuai
    val side = row.side
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (side.fresh) Dot(p.ndot, stringResource(R.string.new_reply), size = 8.dp, modifier = Modifier.padding(end = 7.dp))
        if (side.`when`.isNotEmpty()) {
            Text(
                side.`when`,
                color = if (side.fresh) p.fg else p.mute,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                maxLines = 1,
                style = LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                modifier = Modifier.padding(end = 10.dp),
            )
        }
        Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) {
            when (side.cell) {
                "run" -> Sticks(22.dp, Modifier.semantics { contentDescription = side.text })
                "moon" -> Glyph(R.drawable.ic_moon)
                else -> ToolIco(row.tool, 20.dp)
            }
        }
    }
}

/** 时刻写短：今天的写时分，昨天的写「昨天 时分」，更早的写月日，不是今年的写上年份。 */
@Composable
fun whenText(secs: ULong): String {
    val at = wallAt(secs)
    val today = today()
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return when (at.toLocalDate()) {
        today -> time
        today.minusDays(1) -> stringResource(R.string.yesterday_at, time)
        else -> at.format(DateTimeFormatter.ofPattern(if (at.year == today.year) "MM-dd" else "yyyy-MM-dd"))
    }
}

/**
 * 不要 [key] 存着的了。正显示着的那一页，第一次只是离开时不再存；切出去（选文件、拍照也算）时系统让存下的那一份
 * 还在，回来就又出现，第二次才去掉它。
 */
private fun SaveableStateHolder.drop(key: Any) = repeat(2) { removeState(key) }

/** 正在连接。 */
@Composable
private fun Connecting(name: String) = Empty(0, stringResource(R.string.connecting_to, name))
