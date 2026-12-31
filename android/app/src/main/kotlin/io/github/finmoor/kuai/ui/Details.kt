package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ChangeKind
import io.github.finmoor.kuai.core.ChangedView
import io.github.finmoor.kuai.core.ChangesView
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.SessionProvider
import io.github.finmoor.kuai.core.SidePlace
import io.github.finmoor.kuai.core.memBook
import io.github.finmoor.kuai.core.memPlaceOf
import io.github.finmoor.kuai.core.memSeat
import io.github.finmoor.kuai.front.AboutView
import io.github.finmoor.kuai.front.ChatInfo
import io.github.finmoor.kuai.front.Mark
import io.github.finmoor.kuai.front.ModTree
import io.github.finmoor.kuai.front.PaneTab
import io.github.finmoor.kuai.front.ServerRow
import io.github.finmoor.kuai.front.ViewTab
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.launch

// 对话页顶栏的「详情」（电脑版的右侧栏）：环境、MCP 服务、改动，后面收着插件的面板、提供方、此仓库的会话；程序的 mod 开着面板时
// 顶上多一排标签。

/** 从对话里去别处，首页给的：打开会话、任务的一次运行，看改动（目录、仓库的名字），看主机。 */
internal class Go(
    val session: (String) -> Unit,
    /** 会话号指的会话，可以在别的主机上；手机连不到的说一声 */
    val number: (String) -> Unit,
    val run: (task: String, run: String) -> Unit,
    val changes: (dir: String, name: String) -> Unit,
    val host: () -> Unit,
)

internal val LocalGo = compositionLocalOf<Go?> { null }

/** 盖住对话的一整页，返回时回到「详情」。 */
internal sealed interface DetailPage {
    data object Rules : DetailPage
    data object Memories : DetailPage
    /** 目录所在项目的记忆（由 Kuai 管理的） */
    class Mind(val dir: String) : DetailPage
    class Diff(val dir: String, val file: ChangedView) : DetailPage
}

/** 一个会话的「详情」：开没开着，看着哪个标签，读到的（再打开时先画着）。 */
@Stable
internal class Details(val onPanel: (ViewTab) -> Unit) {
    /** 正看着连着的对话：顶栏上才有按钮 */
    var ready by mutableStateOf(false)
    var open by mutableStateOf(false)
    var page by mutableStateOf<DetailPage?>(null)

    /** 看着的面板，空的是「详情」 */
    var tab by mutableStateOf("")
    var place by mutableStateOf<SidePlace?>(null)
    var about by mutableStateOf<AboutView?>(null)

    /** 所在项目的记忆（核心认的 JSON）；没读到、不在哪个项目里是空的 */
    var mind by mutableStateOf<String?>(null)
    var changes by mutableStateOf<ChangesView?>(null)
    val panes = mutableStateMapOf<String, ModTree>()
    val unfolded = mutableStateMapOf<String, Boolean>()
}

internal val LocalDetails = compositionLocalOf<Details?> { null }

/** 改动先列几个文件 */
private const val FILES = 8

/** `live`：连着；[Details.open] 时才画。 */
@Composable
internal fun DetailsSheet(core: Core, host: String, id: String, info: ChatInfo, live: Boolean, details: Details) {
    val scope = rememberCoroutineScope()
    val tab = info.panes.firstOrNull { it.key == details.tab }
    var closing by remember { mutableStateOf("") }
    var error by remember(details.tab) { mutableStateOf<String?>(null) }
    // 面板没了：回到「详情」
    LaunchedEffect(tab == null) { if (tab == null) details.tab = "" }
    Sheet({ details.open = false }, if (info.panes.isEmpty()) stringResource(R.string.details) else "", steady = true) {
        if (info.panes.isNotEmpty()) {
            Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 10.dp, bottom = 6.dp).heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                    Tag(stringResource(R.string.details), tab == null) { details.tab = "" }
                    info.panes.forEach { pane -> Tag(pane.title, pane.key == tab?.key) { details.tab = pane.key } }
                }
                if (tab != null) {
                    RoundButton(R.drawable.ic_x, stringResource(R.string.close_panel), kind = Round.BARE, size = 44.dp, iconSize = 18.dp, enabled = live, busy = closing == tab.key) {
                        closing = tab.key
                        error = null
                        scope.launch {
                            call { core.closePane(host, id, tab.key) }.onFailure { error = it.reason() }
                            closing = ""
                        }
                    }
                }
            }
        }
        ErrorLine(error)
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            if (tab != null) key(tab.key) { PaneBody(core, host, id, tab, live, details) } else DetailsBody(core, host, id, info, live, details)
        }
    }
}

/** 一个面板的画面：变了就重读，手上的先留着。 */
@Composable
private fun PaneBody(core: Core, host: String, id: String, pane: PaneTab, live: Boolean, details: Details) {
    var error by remember { mutableStateOf<String?>(null) }
    val rev by rememberUpdatedState(pane.rev)
    LaunchedEffect(live) {
        // 一次读完再读下一次：变得比读得快时也看得到
        if (live) snapshotFlow { rev }.conflate().collect {
            call { core.chatPane(host, id, pane.key) }.fold(
                {
                    details.panes[pane.key] = it.tree
                    error = null
                },
                { error = it.reason() },
            )
        }
    }
    val tree = details.panes[pane.key]
    when {
        tree != null -> ModPanel(tree, Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 10.dp))
        error != null -> ErrorLine(error)
        else -> Notice(0, stringResource(R.string.reading), spin = true)
    }
}

@Composable
private fun ColumnScope.DetailsBody(core: Core, host: String, id: String, info: ChatInfo, live: Boolean, details: Details) {
    val go = LocalGo.current
    val nav = LocalFileNav.current
    val p = kuai
    // 重新连接过 MCP 服务
    var turn by remember { mutableIntStateOf(0) }
    val side = remember(live) { core.canSide(host) }
    LaunchedEffect(live, info.busy, turn) {
        // 正说着的不问，说完再问
        if (!live || info.busy && details.place != null) return@LaunchedEffect
        val place = call { core.sessionPlace(host, id) }.getOrNull() ?: return@LaunchedEffect
        details.place = place
        if (side) launch { call { core.chatAbout(host, id) }.onSuccess { details.about = it } }
        call { core.repoChanges(host, place.dir) }.onSuccess { details.changes = it }
    }
    val scope = rememberCoroutineScope()
    val desk = remember(core, host) { MemDesk(core, host, scope) }
    val dir = details.place?.dir
    LaunchedEffect(live, dir, syncTurn(host), desk.turn) {
        if (!live || dir == null || !core.canMemory(host)) return@LaunchedEffect
        call { core.memoryBook(host, "", dir, "") }.onSuccess { details.mind = it }
    }
    var folder by remember { mutableStateOf(false) }
    var server by remember { mutableStateOf<String?>(null) }
    val (place, about, changes) = Triple(details.place, details.about, details.changes)
    val leave = { act: () -> Unit ->
        details.open = false
        act()
    }
    val toChanges = { place?.let { at -> leave { go?.changes(at.dir, at.name) } } ?: Unit }

    SectionLabel(stringResource(R.string.environment), first = true)
    if (nav != null) RowItem(nav.hostName, icon = R.drawable.ic_monitor, onClick = { leave { go?.host() } })
    if (place != null) {
        RowItem(place.name, icon = R.drawable.ic_folder, onClick = { folder = true }, beside = {
            if (place.above.isNotEmpty()) {
                Text(
                    " · " + place.above,
                    color = p.mute,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
            }
        })
    }
    if (changes != null && changes.branch.isNotEmpty()) {
        val ahead = changes.ahead.toInt()
        val said = pluralStringResource(R.plurals.unpushed, ahead, ahead)
        RowItem(changes.branch, icon = R.drawable.ic_git_branch, onClick = toChanges) {
            if (ahead > 0) Box(Modifier.semantics { contentDescription = said }) { Tail("↑$ahead") }
        }
    }
    if (side && about == null) RowItem(stringResource(R.string.rules), icon = R.drawable.ic_file_text) { Sticks(18.dp) }
    if (about != null && about.rules.isNotEmpty()) {
        val set = about.rules.count { it.exists }
        RowItem(stringResource(R.string.rules), icon = R.drawable.ic_file_text, onClick = { details.page = DetailPage.Rules }) {
            Tail(if (set == 0) stringResource(R.string.rules_none) else pluralStringResource(R.plurals.rules_count, set, set))
        }
    }
    if (about != null) MemoryLine(details, desk, about.memories)
    if (!about?.servers.isNullOrEmpty()) {
        SectionLabel(stringResource(R.string.mcp_servers))
        if (about.late && live) LateLine(core, host, id, able = !info.busy) { turn++ }
        about.servers.forEach { one ->
            RowItem(one.name, lead = { Badge(one.mark) }, onClick = { server = one.name }) { Tail(one.state, if (one.warn) p.wait else p.mute) }
        }
    }
    if (changes != null && changes.files.isNotEmpty()) {
        SectionLabel(stringResource(R.string.changes) + " " + changes.files.size, onClick = toChanges) { Ico(R.drawable.ic_chevron_right, p.dim, 16.dp) }
        val files = remember(changes) { changes.files.sortedBy { it.kind != ChangeKind.CONFLICTED } }
        // 只多一个的直接列出来
        val shown = if (files.size <= FILES + 1) files else files.take(FILES)
        shown.forEach { file -> ChangedLine(file) { place?.let { details.page = DetailPage.Diff(it.dir, file) } } }
        val rest = files.size - shown.size
        if (rest > 0) Box(Modifier.padding(start = EDGE - 10.dp)) { TextLink(pluralStringResource(R.plurals.files_rest, rest, rest), onClick = toChanges) }
    }
    Folded(core, host, id, details, leave)

    if (folder && place != null) FolderSheet(core, host, place, leave) { folder = false }
    about?.servers?.firstOrNull { it.name == server }?.let { one ->
        ServerSheet(core, host, id, one, live, onDone = { turn++ }) { server = null }
    }
    desk.opening?.let { MemOnSheet(desk, it, live) { desk.opening = null } }
}

/** 「记忆」：项目开着 Kuai 的记忆的写它有几条；没开的，程序自己有的写它的几条（[own]），没有的写「未开启」、点了开启。 */
@Composable
private fun MemoryLine(details: Details, desk: MemDesk, own: UInt?) {
    val mind = details.mind
    val on = remember(mind) { mind != null && memBook(mind, 0).project.on }
    val text = if (mind != null && (on || own == null || own == 0u)) memSeat(mind) else own?.toString() ?: return
    RowItem(stringResource(R.string.memories), icon = R.drawable.ic_brain, onClick = {
        when {
            mind != null && on -> details.place?.let { details.page = DetailPage.Mind(it.dir) }
            mind != null && (own == null || own == 0u) -> desk.opening = memPlaceOf(mind)
            else -> details.page = DetailPage.Memories
        }
    }) { Tail(text) }
}

/** MCP 服务的清单改过，会话带着的还是旧的那份：重启会话（休眠再接上）后生效。 */
@Composable
private fun LateLine(core: Core, host: String, id: String, able: Boolean, onDone: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Notice(R.drawable.ic_triangle_alert, stringResource(R.string.mcp_late)) {
        TextLink(stringResource(R.string.restart_session), enabled = able && !busy) {
            busy = true
            error = null
            scope.launch {
                call {
                    core.sleepSession(host, id)
                    core.wakeSession(host, id)
                }.onFailure { error = it.reason() }
                busy = false
                onDone()
            }
        }
    }
    ErrorLine(error)
}

/** 名字头一个字的小方块。 */
@Composable
private fun Badge(mark: Mark) {
    // 方块不跟着系统字号变大，字也不变
    val size = with(LocalDensity.current) { 12.5.dp.toSp() }
    Box(Modifier.size(22.dp).background(kuai.hov, RoundedCornerShape(6.dp)), contentAlignment = Alignment.Center) {
        Text(mark.letter, color = kuai.mute, fontSize = size, lineHeight = size * 1.3f, maxLines = 1)
    }
}

/** 改动的一个文件：路径放不下时留着文件名。 */
@Composable
private fun ChangedLine(file: ChangedView, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().rowTap(onClick = onClick).heightIn(min = 42.dp).padding(horizontal = EDGE, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Text(file.path, color = p.fg, fontSize = 15.sp, lineHeight = 21.sp, maxLines = 1, overflow = TextOverflow.StartEllipsis, modifier = Modifier.weight(1f))
        when (file.kind) {
            ChangeKind.UNTRACKED -> Tail(stringResource(R.string.untracked))
            ChangeKind.CONFLICTED -> Tail(stringResource(R.string.conflicted), p.wait)
            else -> Counts(file.added, file.removed)
        }
    }
}

/** 排在后面收着的：插件的面板、提供方、此仓库的会话。 */
@Composable
private fun Folded(core: Core, host: String, id: String, details: Details, leave: (() -> Unit) -> Unit) {
    val app = LocalContext.current.applicationContext as Kuai
    val go = LocalGo.current
    val places by app.board.places.collectAsState()
    val sessions by app.board.sessions.collectAsState()
    var providers by remember { mutableStateOf<List<SessionProvider>>(emptyList()) }
    LaunchedEffect(id) { providers = call { core.sessionProviders(host, id) }.getOrDefault(emptyList()) }
    val panels = places[host]?.panels.orEmpty()
    val others = sessions[host].orEmpty().firstOrNull { group -> group.sessions.any { it.id == id } }?.sessions?.filter { it.id != id }.orEmpty()
    Fold("panels", stringResource(R.string.plugin_panels), panels.size, details) {
        panels.forEach { one ->
            MenuRow(0, one.name, lead = { PluginIcon(one.icon, "panel", kuai.mute, 20.dp) }, trail = one.by) { leave { details.onPanel(one) } }
        }
    }
    Fold("providers", stringResource(R.string.provider), providers.size, details) { ProviderRows(providers) }
    Fold("sessions", stringResource(R.string.repo_sessions), others.size, details) {
        others.forEach { row -> RowItem(row.title, lead = { ToolIco(row.tool, 20.dp) }, onClick = { leave { go?.session(row.id) } }) }
    }
}

/** 能点开的一段；一个也没有的不画。 */
@Composable
private fun Fold(key: String, title: String, count: Int, details: Details, content: @Composable () -> Unit) {
    if (count == 0) return
    val open = details.unfolded[key] == true
    SectionLabel(title, note = count.toString(), onClick = { details.unfolded[key] = !open }) {
        Ico(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, kuai.dim, 16.dp)
    }
    if (open) content()
}

/** 点了目录：浏览文件，在此新建终端，复制路径。 */
@Composable
private fun FolderSheet(core: Core, host: String, place: SidePlace, leave: (() -> Unit) -> Unit, onDismiss: () -> Unit) {
    val nav = LocalFileNav.current
    val go = LocalGo.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet(onDismiss, place.name) {
        PathLine(place.dir)
        MenuRow(R.drawable.ic_folder_open, stringResource(R.string.browse_files)) { leave { nav?.browse() } }
        MenuRow(R.drawable.ic_terminal, stringResource(R.string.terminal_here), busy = busy) {
            if (busy) return@MenuRow
            busy = true
            error = null
            scope.launch {
                call { core.openShell(host, place.dir) }.fold({ leave { go?.session(it) } }) { error = it.reason() }
                busy = false
            }
        }
        MenuRow(R.drawable.ic_copy, stringResource(R.string.copy_path)) {
            // 弹层收起后它的协程就停了：交给会话页的
            copyText(clipboard, nav?.scope ?: scope, place.dir)
            onDismiss()
        }
        ErrorLine(error)
    }
}

/** 一个 MCP 服务：连着没有、写在哪，「重新连接」。`onDone`：连过了，再问一次。 */
@Composable
private fun ServerSheet(core: Core, host: String, id: String, server: ServerRow, live: Boolean, onDone: () -> Unit, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Sheet(onDismiss, server.name) {
        if (server.state.isNotEmpty()) Field(stringResource(R.string.status), server.state, color = if (server.warn) kuai.wait else null)
        if (server.from.isNotEmpty()) Field(stringResource(R.string.mcp_from), server.from)
        ErrorLine(error)
        if (server.again) {
            Btns {
                Btn(stringResource(R.string.reconnect), Modifier.weight(1f), enabled = live, busy = busy) {
                    busy = true
                    error = null
                    scope.launch {
                        call { core.reconnectServer(host, id, server.name) }.onFailure { error = it.reason() }
                        busy = false
                        onDone()
                    }
                }
            }
        }
    }
}
