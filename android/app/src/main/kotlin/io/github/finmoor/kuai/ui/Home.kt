package io.github.finmoor.kuai.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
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
import io.github.finmoor.kuai.front.GroupKind
import io.github.finmoor.kuai.front.RowState
import io.github.finmoor.kuai.front.SessionGroup
import io.github.finmoor.kuai.front.SessionRow
import io.github.finmoor.kuai.front.TalkOpen
import io.github.finmoor.kuai.front.Tool
import io.github.finmoor.kuai.front.ViewTab
import io.github.finmoor.kuai.front.WaitWhy
import io.github.finmoor.kuai.front.WaitingRow
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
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
    // 从哪个会话里跳过去的：返回时回到它
    var pageFrom by rememberSaveable { mutableStateOf<String?>(null) }
    // 「搜索对话」页开着（在哪台主机上）；从它打开的：搜到的那一处，外部对话
    var talksOn by rememberSaveable { mutableStateOf<String?>(null) }
    var found by rememberSaveable(stateSaver = FoundSaver) { mutableStateOf<Found?>(null) }
    var outside by rememberSaveable(stateSaver = OutsideSaver) { mutableStateOf<OutsideTalk?>(null) }
    val core = app.core
    // 当前主机的额度（顶栏的环）；弹层开着
    val quota = rememberQuota(core, host?.id, host?.status is HostStatus.Connected)
    var quotaOpen by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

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
    LaunchedEffect(starts, onNew) {
        starts.forEach { (at, start) ->
            val session = start.id
            if (session != null) {
                app.starts.update { it - at }
                drafts.removeState("new/$at")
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
    CompositionLocalProvider(LocalDesk provides desk) { Box(Modifier.fillMaxSize().background(kuai.bg)) {
        val id = openId
        when {
            pairing && core != null -> PairScreen(app) { pairing = false }
            settings && core != null -> SettingsScreen(app, core, app.updater, app.notifier, onUpdate = { updating = true }) { settings = false }
            host == null -> NoHosts(app.updater, legacy = core?.legacyHosts() == true, onUpdate = { updating = true }) { pairing = true }
            core != null && hostPage != null && hosts.any { it.id == hostPage } -> HostScreen(
                core,
                hosts.first { it.id == hostPage },
                hub = hub,
                others = hosts.count { !it.hub },
                onBack = { hostPage = null },
                onRemoved = { hostPage = null },
                onScan = {
                    hostPage = null
                    pairing = true
                },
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
                            drafts.removeState(at)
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
                    drafts.SaveableStateProvider(at) { form { drafts.removeState(at) } }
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
                        drafts.removeState("plugin/${host.id}/$page")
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
                attention = tasks[host.id]?.sumOf { it.attention.toInt() } ?: 0,
                tasksContent = core?.let { c ->
                    { modifier ->
                        TasksTab(c, host, tasks[host.id], modifier) {
                            taskHost = host.id
                            taskOpen = it
                            runOpen = null
                            runTerm = false
                        }
                    }
                },
                sshContent = core?.let { c ->
                    { modifier ->
                        SshHome(
                            c,
                            host,
                            sshPages[host.id],
                            modifier,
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
                pages = places[host.id]?.pages.orEmpty().filter { it.bar },
                onPage = {
                    pageFrom = null
                    pluginHost = host.id
                    pluginPage = it
                },
                others = hosts.any { it.id != host.id && it.waiting + it.unread > 0u },
                hosts = hosts,
                waiting = waiting.filter { !it.notice },
                onWaiting = { if (it.run.isNotEmpty()) openRun(it.host, it.task, it.run) else openAt(it.host, it.session) },
                onSwitch = {
                    leaveAll(it)
                    homeTab = HomeTab.SESSIONS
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
                    if (core != null) scope.launch { quota.load(core, host.id, refresh = false) }
                },
            )
        }
        if (desk != null) {
            // 插件让打开的文件、本机网址
            desk.nav.pages.lastOrNull()?.let { FilePageHost(desk.nav, it) }
            if (desk.covers == 0) DeskLayer(desk, Modifier.align(Alignment.TopCenter).statusBarsPadding().padding(top = 52.dp))
        }
        // 插件做到一半要人填的
        asked?.let { form -> if (core != null) key(form.id) { PluginAskSheet(core, form) } }
        // kuaid 替 ssh 问的话（主机密钥、密码）：一次一个，先来的先问
        val prompt = prompts.firstOrNull()
        if (prompt != null && core != null) {
            val home = if (prompt.of.isEmpty()) host else hub
            PromptDialog(prompt, home?.name ?: "") { app.board.answer(core, prompt.id, it) }
        }
        if (sheet && core != null) {
            HostSheet(
                core,
                hosts = hosts,
                sources = sources,
                current = host?.id,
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
        if (updating) UpdateSheet(app.updater) { updating = false }
        if (quotaOpen && core != null && host != null) {
            QuotaSheet(
                quota,
                host.name,
                onRefresh = { scope.launch { quota.load(core, host.id, refresh = true) } },
                onDismiss = { quotaOpen = false },
            )
        }
    } }
}

/** 还没有主机：Kuai 的标志，扫码的按钮，下面写二维码在哪。`legacy`：存着旧版逐台添加的主机，要在电脑上
 * 移除此手机后重新添加。 */
@Composable
private fun NoHosts(updater: Updater, legacy: Boolean, onUpdate: () -> Unit, onScan: () -> Unit) {
    val p = kuai
    Box(Modifier.fillMaxSize().statusBarsPadding()) {
        Column(
            Modifier
                .fillMaxSize()
                // 标志后面一团淡淡的主色光
                .drawBehind {
                    drawRect(
                        Brush.radialGradient(
                            listOf(p.accFill.copy(alpha = 0.17f), p.bg.copy(alpha = 0f)),
                            center = Offset(size.width / 2, size.height * 0.4f),
                            radius = size.width * 0.6f,
                        ),
                    )
                }
                .padding(horizontal = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            val shape = RoundedCornerShape(22.dp)
            Box(
                Modifier
                    .size(84.dp)
                    .shadow(18.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow)
                    .clip(shape)
                    .background(colorResource(R.color.ic_launcher_background)),
                contentAlignment = Alignment.Center,
            ) {
                // 自适应图标的前景是 108 格、中间 72 格可见：放大到让可见的部分填满
                Image(painterResource(R.mipmap.ic_launcher_foreground), contentDescription = null, modifier = Modifier.requiredSize(126.dp))
            }
            Text(
                stringResource(R.string.no_hosts),
                color = p.fg,
                fontSize = 21.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(top = 16.dp),
            )
            Row(
                Modifier
                    .padding(top = 18.dp)
                    .height(50.dp)
                    .shadow(6.dp, RoundedCornerShape(14.dp), ambientColor = p.accGlow, spotColor = p.accGlow)
                    .clip(RoundedCornerShape(14.dp))
                    .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
                    .clickable(onClick = onScan)
                    .padding(horizontal = 24.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Ico(R.drawable.ic_scan_line, p.onAcc, size = 20.dp)
                Text(stringResource(R.string.scan_qr), color = p.onAcc, fontSize = 15.5.sp, fontWeight = FontWeight.SemiBold)
            }
            Text(
                stringResource(if (legacy) R.string.legacy_hosts_body else R.string.no_hosts_body),
                color = p.mute,
                fontSize = 13.5.sp,
                lineHeight = 21.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 14.dp),
            )
        }
        Row(Modifier.align(Alignment.TopEnd).height(56.dp).padding(end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            UpdatePill(updater, onUpdate)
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
        else -> Connecting(hub.name)
    }
}

@Composable
private fun Home(
    host: HostView,
    hub: HostView?,
    updater: Updater,
    tab: HomeTab,
    onTab: (HomeTab) -> Unit,
    attention: Int,
    tasksContent: (@Composable (Modifier) -> Unit)?,
    sshContent: (@Composable (Modifier) -> Unit)?,
    pages: List<ViewTab>,
    onPage: (String) -> Unit,
    others: Boolean,
    hosts: List<HostView>,
    waiting: List<WaitingRow>,
    onWaiting: (WaitingRow) -> Unit,
    onSwitch: (String) -> Unit,
    optin: (@Composable () -> Unit)?,
    groups: List<SessionGroup>?,
    onHosts: () -> Unit,
    lack: @Composable () -> Unit,
    onReconnect: (String) -> Unit,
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
    Column(
        Modifier
            .fillMaxSize()
            // 顶上一点很淡的主色光
            .drawBehind {
                drawRect(
                    Brush.radialGradient(
                        listOf(p.tonal, p.bg.copy(alpha = 0f)),
                        center = Offset(size.width * 0.2f, 0f),
                        radius = size.width * 0.9f,
                    ),
                )
            }
            .statusBarsPadding(),
    ) {
        Row(
            Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // 名字长的省略，右边的按钮不让它挤
            Box(Modifier.weight(1f)) { HostButton(host, others, onHosts) }
            UpdatePill(updater, onUpdate)
            if (onSearch != null) {
                val search = stringResource(R.string.search_chats)
                Box(
                    Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onSearch).semantics { contentDescription = search },
                    contentAlignment = Alignment.Center,
                ) {
                    Ico(R.drawable.ic_search, p.fg)
                }
            }
            if (host.status is HostStatus.Connected) QuotaRing(quota, onQuota)
            val settingsLabel = stringResource(R.string.settings)
            Box(
                Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onSettings).semantics { contentDescription = settingsLabel },
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_settings, p.fg)
            }
        }
        val status = host.status
        val connected = status is HostStatus.Connected
        // 重连时先照上次的显示，标签也留着；头一份还没到时空着的不算
        val again = status is HostStatus.Connecting && host.listed && groups != null
        val tabs = (connected || again) && sshContent != null && tasksContent != null
        if (tabs) Box(Modifier.wide()) { HomeTabs(tab, attention, plugins = pages.isNotEmpty(), onTab) }
        // 插件都停用了：回到会话
        LaunchedEffect(connected && pages.isEmpty()) {
            if (tab == HomeTab.PLUGINS && connected && pages.isEmpty()) onTab(HomeTab.SESSIONS)
        }
        if (again) Banner(stringResource(R.string.connecting_to, host.name))
        // 别的标签下按返回先回到会话
        BackHandler(enabled = tabs && tab != HomeTab.SESSIONS) { onTab(HomeTab.SESSIONS) }
        when {
            tabs && tab == HomeTab.REMOTE -> sshContent(Modifier.weight(1f))
            tabs && tab == HomeTab.TASKS -> tasksContent(Modifier.weight(1f))
            tabs && tab == HomeTab.PLUGINS && pages.isNotEmpty() -> PluginsTab(pages, Modifier.weight(1f), onPage)
            groups != null && host.listed && (connected || again) -> Box(Modifier.weight(1f)) {
                val header = @Composable {
                    optin?.invoke()
                    Inbox(waiting.filter { it.needs }, hosts, host.id, onWaiting)
                    OtherNews(waiting, hosts, host.id, onSwitch)
                }
                // 顶部「待查看」里列了的这台的会话，下面不再列
                val top = waiting.filter { it.needs && it.host == host.id && it.run.isEmpty() }.map { it.session }.toSet()
                val shown = groups.map { g -> g.copy(sessions = g.sessions.filter { it.id !in top }) }.filter { it.sessions.isNotEmpty() }
                Sessions(shown, empty = groups.isEmpty(), onOpen, header = header) {
                    if (archived > 0) ArchivesLine(archived, onArchives)
                }
                if (connected) NewButton(Modifier.align(Alignment.BottomEnd), onClick = onNew)
            }
            lacking(host, hub) -> lack()
            status is HostStatus.Connecting || connected -> Connecting(host.name)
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
            )
            else -> Connecting(hub?.name ?: host.name)
        }
    }
}

/** 首页「待查看」：各台要人处理的（等待确认、等待回答、出错）放在一起，新的在前；点了切到那台主机并打开。 */
@Composable
private fun Inbox(rows: List<WaitingRow>, hosts: List<HostView>, current: String, onOpen: (WaitingRow) -> Unit) {
    if (rows.isEmpty()) return
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_bell, p.wait, size = 16.dp)
        Text(stringResource(R.string.waiting_title), color = p.mute, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
        Text(
            rows.size.toString(),
            color = p.waitText,
            fontSize = 11.5.sp,
            fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(999.dp)).background(p.waitBg).padding(horizontal = 7.dp),
        )
    }
    Column(
        Modifier
            .padding(horizontal = 12.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(p.surf),
    ) {
        rows.forEachIndexed { i, row ->
            if (i > 0) Divider(ROW_INSET)
            val other = hosts.firstOrNull { it.id == row.host }?.takeIf { it.id != current }
            InboxLine(row, other) { onOpen(row) }
        }
    }
}

/** 一行要人处理的：图标、名称、（别的主机的写主机名）、在等什么。`other`：在别的主机上。 */
@Composable
private fun InboxLine(row: WaitingRow, other: HostView?, onClick: () -> Unit) {
    val p = kuai
    // 「等待确认 · 运行 npm test」只写前半句
    val why = row.text.substringBefore(" · ")
    val failed = row.why == WaitWhy.FAILED
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = ROW_HEIGHT)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(11.dp),
    ) {
        // 定时任务的运行：钟表，启动失败的标红
        if (row.run.isNotEmpty()) {
            Box(
                Modifier
                    .size(32.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(if (failed) p.red.copy(alpha = 0.12f) else p.waitBg),
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_clock, if (failed) p.red else p.wait, size = 17.dp)
            }
        } else {
            val state = if (failed) RowState.FAILED else RowState.WAITING
            ToolTile(row.tool, state, terminal = row.tool != Tool.Shell, size = 32.dp, radius = 10.dp)
        }
        Box(Modifier.weight(1f)) {
            TitleLine(row.title, FontWeight.SemiBold) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (other != null) HostTag(other)
                    WaitPill(why, bad = failed)
                }
            }
        }
    }
}

/** 会话所在的别的主机：图标和名字，淡色小字。 */
@Composable
private fun HostTag(host: HostView) {
    val p = kuai
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
        HostIcon(host, p.dim, 13.dp)
        Text(host.name, color = p.dim, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** 别的主机上的新回复：一台一行「T14P · 3 条新回复」，点了切过去（要处理的在「待查看」里）。 */
@Composable
private fun OtherNews(rows: List<WaitingRow>, hosts: List<HostView>, current: String, onSwitch: (String) -> Unit) {
    val p = kuai
    val counts = rows.filter { !it.needs && it.host != current }.groupingBy { it.host }.eachCount()
    for (h in hosts) {
        val n = counts[h.id] ?: continue
        Row(
            Modifier
                .padding(start = 12.dp, end = 12.dp, top = 10.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(16.dp))
                .background(p.surf)
                .clickable { onSwitch(h.id) }
                .padding(start = 14.dp, end = 12.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Ico(if (h.hub) R.drawable.ic_monitor else R.drawable.ic_server, p.mute, size = 16.dp)
            // 名字长了省略，条数照写；箭头靠右
            Row(
                Modifier.weight(1f),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    h.name,
                    color = p.fg,
                    fontSize = 14.5.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Box(Modifier.size(8.dp).background(p.acc, CircleShape))
                Text(
                    pluralStringResource(R.plurals.new_replies, n, n),
                    color = p.accText,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                )
            }
            Ico(R.drawable.ic_chevron_right, p.dim, size = 16.dp)
        }
    }
}

/** 首页顶部「开启通知」（第一次，答过就不再出现）：开启时依次请求系统的通知权限、允许在后台运行。 */
@Composable
private fun OptinCard(notifier: Notifier, hub: String) {
    val p = kuai
    val enable = rememberNotifyEnabler(notifier)
    Column(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 4.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(p.surf)
            .padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Box(Modifier.size(36.dp).clip(RoundedCornerShape(12.dp)).background(p.tonal), contentAlignment = Alignment.Center) {
                Ico(R.drawable.ic_bell, p.accText, size = 20.dp)
            }
            Text(stringResource(R.string.notify_optin_title), color = p.fg, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
        }
        Text(
            stringResource(R.string.notify_optin_body, hub),
            color = p.mute,
            fontSize = 14.sp,
            lineHeight = 23.sp,
            modifier = Modifier.padding(top = 10.dp),
        )
        Row(
            Modifier.fillMaxWidth().padding(top = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
        ) {
            Box(
                Modifier.heightIn(min = 40.dp).clip(RoundedCornerShape(12.dp)).background(p.high).clickable { notifier.decide(false) }
                    .padding(horizontal = 18.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.notify_optin_no), color = p.fg, fontSize = 14.5.sp)
            }
            Box(
                Modifier.heightIn(min = 40.dp).clip(RoundedCornerShape(12.dp)).background(p.accFill).clickable { enable(null) }
                    .padding(horizontal = 18.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.notify_optin_yes), color = p.onAcc, fontSize = 14.5.sp, fontWeight = FontWeight.SemiBold)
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

@Composable
private fun HostButton(host: HostView, others: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(Modifier.padding(start = 10.dp)) {
        Row(
            Modifier
                .height(40.dp)
                .widthIn(max = 280.dp)
                .clip(RoundedCornerShape(13.dp))
                .background(p.surf)
                .clickable(onClick = onClick)
                .padding(start = 11.dp, end = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            HostIcon(host, p.accText, 20.dp)
            Text(
                host.name,
                color = p.fg,
                fontSize = 15.5.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false),
            )
            Ico(R.drawable.ic_chevron_down, p.mute, size = 18.dp)
        }
        // 别的主机上有待查看的
        if (others) {
            Box(
                Modifier
                    .offset(25.dp, 7.dp)
                    .size(9.dp)
                    .background(p.surf, CircleShape)
                    .padding(1.dp)
                    .background(p.wait, CircleShape),
            )
        }
    }
}

/**
 * 首页的会话列表：只列有会话的仓库。`header` 在最上面（待查看），`footer` 在最后（已归档）。`empty`：这台一个
 * 会话都没有（会话都列在「待查看」里时不写「暂无会话」）。
 */
@Composable
private fun Sessions(
    groups: List<SessionGroup>,
    empty: Boolean,
    onOpen: (String) -> Unit,
    header: @Composable () -> Unit,
    footer: @Composable () -> Unit,
) {
    val p = kuai
    if (groups.isEmpty()) {
        Column(Modifier.wide()) {
            header()
            if (empty) {
                Text(
                    stringResource(R.string.no_sessions),
                    color = p.mute,
                    fontSize = 14.5.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
                )
            }
            footer()
        }
        return
    }
    // 横屏时内容限宽居中，滑动仍是整个宽度
    BoxWithConstraints(Modifier.fillMaxSize()) {
        SessionList(groups, onOpen, header, footer, sideOf(maxWidth))
    }
}

@Composable
private fun SessionList(
    groups: List<SessionGroup>,
    onOpen: (String) -> Unit,
    header: @Composable () -> Unit,
    footer: @Composable () -> Unit,
    side: Dp,
) {
    val p = kuai
    val desk = LocalDesk.current
    val commands = if (desk == null) emptyList() else rememberCommands(desk.core, desk.host, CommandPlace.REPO)
    var more by remember { mutableStateOf<SessionGroup?>(null) }
    more?.let { RepoCommands(it.name, it.key, commands) { more = null } }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = side)) {
        item(key = "header") { header() }
        items(groups, key = { it.kind.name + it.key }) { group ->
            GroupHeader(group, if (commands.isEmpty() || group.kind != GroupKind.REPO) null else ({ more = group }))
            Column(
                Modifier
                    .padding(horizontal = 12.dp)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(20.dp))
                    .background(p.surf),
            ) {
                group.sessions.forEachIndexed { i, row ->
                    if (i > 0) Divider(ROW_INSET)
                    SessionLine(row) { onOpen(row.id) }
                }
            }
        }
        item(key = "footer") { footer() }
        item { Spacer(Modifier.height(96.dp).navigationBarsPadding()) }
    }
}

@Composable
private fun Divider(inset: androidx.compose.ui.unit.Dp) {
    Box(Modifier.fillMaxWidth().padding(start = inset).height(1.dp).background(kuai.line))
}

@Composable
private fun GroupHeader(group: SessionGroup, onMore: (() -> Unit)?) {
    val p = kuai
    val icon = when (group.kind) {
        GroupKind.SCRATCH -> R.drawable.ic_message_square
        else -> R.drawable.ic_folder
    }
    val tint = when (group.kind) {
        GroupKind.REPO -> p.hues[Math.floorMod(group.key.hashCode(), p.hues.size)]
        else -> p.mute
    }
    Row(
        when (onMore) {
            null -> Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 8.dp)
            // 「⋯」比字高：上下少留些，这一行还是那么高
            else -> Modifier.fillMaxWidth().padding(start = 20.dp, end = 14.dp, top = 10.dp)
        },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(icon, tint, size = 16.dp)
        Text(
            group.name,
            color = p.mute,
            fontSize = 13.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (group.workspace.isNotEmpty()) {
            Text(
                group.workspace,
                color = p.mute,
                fontSize = 11.5.sp,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                modifier = Modifier
                    .clip(RoundedCornerShape(999.dp))
                    .background(p.surf)
                    .padding(horizontal = 8.dp, vertical = 1.dp),
            )
        }
        if (onMore != null) {
            val more = stringResource(R.string.more)
            Box(
                Modifier.size(36.dp).clip(CircleShape).clickable(onClick = onMore).semantics { contentDescription = more },
                contentAlignment = Alignment.Center,
            ) { Ico(R.drawable.ic_ellipsis_vertical, p.mute, size = 17.dp) }
        }
    }
}

/** 首页一行会话的高度、行间分隔线左边空出的宽（图标右边对齐）。 */
private val ROW_HEIGHT = 52.dp
private val ROW_INSET = 57.dp

/** 一行会话：图标、名称、状态或多久以前；有新回复的名称加粗。 */
@Composable
private fun SessionLine(row: SessionRow, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = ROW_HEIGHT)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(11.dp),
    ) {
        ToolTile(row.tool, row.state, terminal = row.tool != Tool.Shell, size = 32.dp, radius = 10.dp)
        Box(Modifier.weight(1f)) {
            val strong = row.state == RowState.UNREAD || row.state == RowState.WAITING || row.state == RowState.FAILED
            TitleLine(row.title, if (strong) FontWeight.SemiBold else FontWeight.Medium) {
                val runner = row.runner
                if (runner == null) StateText(row) else {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        RunnerIcon(runner)
                        StateText(row)
                    }
                }
            }
        }
    }
}

/**
 * 一行的标题和右边的状态。放得下都写全；放不下时标题至少留一半（本来就短的留它自己的宽），
 * 状态用剩下的、长了省略：字号调大时标题不被挤没。
 */
@Composable
private fun TitleLine(title: String, weight: FontWeight, state: @Composable () -> Unit) {
    Layout(
        content = {
            Text(title, color = kuai.fg, fontSize = 15.5.sp, fontWeight = weight, maxLines = 1, overflow = TextOverflow.Ellipsis)
            state()
        },
        modifier = Modifier.fillMaxWidth(),
    ) { (titleM, stateM), constraints ->
        val width = constraints.maxWidth
        val room = (width - 8.dp.roundToPx()).coerceAtLeast(0)
        val titleWant = titleM.maxIntrinsicWidth(constraints.maxHeight)
        val stateWant = stateM.maxIntrinsicWidth(constraints.maxHeight)
        val stateRoom = if (titleWant + stateWant <= room) stateWant else minOf(stateWant, room - minOf(titleWant, room / 2))
        val stateP = stateM.measure(Constraints(maxWidth = stateRoom.coerceAtLeast(0)))
        val titleP = titleM.measure(Constraints(maxWidth = (room - stateP.width).coerceAtLeast(0)))
        val height = maxOf(titleP.height, stateP.height)
        layout(width, height) {
            titleP.placeRelative(0, (height - titleP.height) / 2)
            stateP.placeRelative(width - stateP.width, (height - stateP.height) / 2)
        }
    }
}

@Composable
private fun StateText(row: SessionRow) {
    val p = kuai
    val plain = @Composable { color: Color ->
        Text(row.status, color = color, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
    when (row.state) {
        RowState.WAITING -> WaitPill(row.status)
        RowState.FAILED -> WaitPill(row.status, bad = true)
        // 有新回复：蓝点加多久以前
        RowState.UNREAD -> Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(Modifier.size(8.dp).background(p.acc, CircleShape))
            Text(row.status, color = p.accText, fontSize = 12.5.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        RowState.RUNNING -> Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Pulse(p.accText)
            Text(row.status, color = p.accText, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        else -> plain(p.dim)
    }
}

/** 时刻写短：今天的写时分，昨天的写「昨天 时分」，更早的写月日，不是今年的写上年份。 */
@Composable
fun whenText(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val today = LocalDate.now()
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return when (at.toLocalDate()) {
        today -> time
        today.minusDays(1) -> stringResource(R.string.yesterday_at, time)
        else -> at.format(DateTimeFormatter.ofPattern(if (at.year == today.year) "MM-dd" else "yyyy-MM-dd"))
    }
}

@Composable
private fun Banner(text: String) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, bottom = 8.dp)
            .fillMaxWidth()
            .heightIn(min = 38.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(p.surf)
            .padding(horizontal = 14.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Spinner(14.dp)
        Text(text, color = p.mute, fontSize = 13.sp)
    }
}

@Composable
private fun Connecting(name: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 36.dp, vertical = 64.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spinner(22.dp)
        Spacer(Modifier.height(14.dp))
        Text(stringResource(R.string.connecting_to, name), color = kuai.mute, fontSize = 14.5.sp)
    }
}

@Composable
fun Empty(
    icon: Int,
    title: String,
    body: String? = null,
    bad: Boolean = false,
    action: String? = null,
    onAction: () -> Unit = {},
) {
    val p = kuai
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 36.dp, vertical = 64.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier
                .clip(CircleShape)
                .background(if (bad) p.red.copy(alpha = 0.13f) else p.surf)
                .padding(16.dp),
        ) {
            Ico(icon, if (bad) p.red else p.mute, size = 36.dp)
        }
        Spacer(Modifier.height(16.dp))
        Text(title, color = p.fg, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        if (!body.isNullOrEmpty()) {
            Spacer(Modifier.height(4.dp))
            Text(body, color = p.mute, fontSize = 14.5.sp, lineHeight = 24.sp, textAlign = TextAlign.Center)
        }
        if (action != null) {
            Spacer(Modifier.height(20.dp))
            PrimaryButton(action, onAction)
        }
    }
}

@Composable
fun PrimaryButton(text: String, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .height(46.dp)
            .shadow(6.dp, RoundedCornerShape(14.dp), ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(RoundedCornerShape(14.dp))
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
            .clickable(onClick = onClick)
            .padding(horizontal = 20.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
internal fun NewButton(modifier: Modifier, text: Int = R.string.new_session, onClick: () -> Unit) {
    val p = kuai
    Row(
        modifier
            .navigationBarsPadding()
            .padding(end = 16.dp, bottom = 18.dp)
            .height(54.dp)
            .shadow(12.dp, RoundedCornerShape(18.dp), ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(RoundedCornerShape(18.dp))
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
            .border(0.dp, p.accFill, RoundedCornerShape(18.dp))
            .clickable(onClick = onClick)
            .padding(start = 16.dp, end = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_plus, p.onAcc)
        Text(stringResource(text), color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
    }
}
