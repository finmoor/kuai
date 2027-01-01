package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.mcpSide
import io.github.finmoor.kuai.core.memSide
import io.github.finmoor.kuai.core.skillSide
import io.github.finmoor.kuai.front.HostLine
import io.github.finmoor.kuai.front.HostTags
import io.github.finmoor.kuai.front.HostsBoard
import io.github.finmoor.kuai.front.McpSide
import io.github.finmoor.kuai.front.MemSide
import io.github.finmoor.kuai.front.SkillSide
import io.github.finmoor.kuai.front.SyncOdd
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 各台主机共用的设置（同电脑版的设置页）：设置里「几台主机共用」那一组，「主机」页，插件用在哪几台。

/** 各台主机现在的样子；`error` 是没读到的原因（它的 Kuai 太旧）。 */
internal class HostsRead(private val core: Core, private val host: String) {
    var board by mutableStateOf<HostsBoard?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    suspend fun load() {
        call { core.hostsBoard(host, zoneMinutes()) }.fold({
            board = it
            error = null
        }, { error = it.reason() })
    }

    /** 不止一台主机共用这份设置。 */
    val shared: Boolean get() = board?.shared == true
}

/** 主机上同步的情况变过几次：变了的重读。 */
@Composable
internal fun syncTurn(host: String): Int {
    val turns by (LocalContext.current.applicationContext as Kuai).board.sync.collectAsState()
    return turns[host] ?: 0
}

/** 读着电脑 `host` 那份设置各台传到了没有：变了、重新连上（`live`）都重读。 */
@Composable
internal fun rememberHosts(core: Core, host: String, live: Boolean): HostsRead {
    val read = remember(host) { HostsRead(core, host) }
    val turn = syncTurn(host)
    LaunchedEffect(read, live, turn) { if (live) read.load() }
    return read
}

/** 「主机」页：一台一行，点了看这台；下面是还没换上的几条。 */
@Composable
internal fun HostsScreen(core: Core, host: String, live: Boolean, onHost: (HostLine) -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    val read = rememberHosts(core, host, live)
    val scroll = rememberScrollState()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val board = read.board
    val retry = { odd: SyncOdd ->
        error = null
        scope.launch {
            call { core.syncRetry(host, odd.key) }.onFailure { error = it.reason() }
            read.load()
        }
    }
    Page(
        head = {
            TopBar(
                stringResource(R.string.hosts),
                onBack,
                sub = if (live) board?.note.orEmpty().ifEmpty { null } else stringResource(R.string.host_not_connected),
                trail = if (live && read.shared) ({
                    BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.sync_now), busy = busy) {
                        busy = true
                        error = null
                        scope.launch {
                            call { core.syncNow(host) }.onFailure { error = it.reason() }
                            read.load()
                            busy = false
                        }
                    }
                }) else null,
            )
        },
    ) { pad ->
        Rolling(pad, scroll) {
            ErrorLine(error)
            if (board == null) {
                when {
                    !live -> Empty(R.drawable.ic_cloud_off, stringResource(R.string.host_not_connected))
                    read.error != null -> Empty(R.drawable.ic_triangle_alert, read.error.orEmpty())
                    else -> Waiting(stringResource(R.string.reading))
                }
                return@Rolling
            }
            if (board.twin.isNotEmpty()) Lead(board.twin, color = p.wait)
            board.hosts.forEach { line ->
                RowItem(
                    line.name,
                    sub = listOf(line.sub, line.why).filter { it.isNotEmpty() }.joinToString("\n"),
                    subLines = 4,
                    subColor = if (line.old) p.wait else null,
                    lead = { Spot(line.full) },
                    onClick = { onHost(line) },
                ) { Ico(R.drawable.ic_chevron_right, p.dim, 16.dp) }
            }
            if (board.odds.isNotEmpty()) SectionLabel(stringResource(R.string.not_in_effect))
            board.odds.forEach { odd ->
                RowItem(odd.name, sub = odd.text, subLines = 4, subColor = if (odd.failed) p.bad else null) {
                    if (odd.failed) TextLink(stringResource(R.string.retry), enabled = live) { retry(odd) } else Sticks(20.dp)
                }
            }
            Spacer(Modifier.height(18.dp))
            Lead(stringResource(if (board.shared) R.string.hosts_share else R.string.hosts_alone))
        }
    }
}

/** 传到了是实心的点。 */
@Composable
private fun Spot(full: Boolean) {
    val color = kuai.mute
    Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
        Box(Modifier.size(8.dp).then(if (full) Modifier.background(color, CircleShape) else Modifier.border(1.5.dp, color, CircleShape)))
    }
}

/** 插件用在哪几台（同电脑版）：一组「所有主机」和各台，点一台就只给它，再点别的加上；下面是都不用。`busy`：上一下还没存好。 */
@Composable
internal fun HostsSheet(title: String, tags: HostTags, none: String, busy: Boolean, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    Sheet(onDismiss, title, scroll = true) {
        PickLine(stringResource(R.string.all_hosts), on = tags.all, enabled = !busy) {
            onPick("all")
            onDismiss()
        }
        MenuSep()
        tags.tags.forEach { tag -> PickLine(tag.name, on = tag.on, sub = tag.why, enabled = !busy && (tag.on || !tag.never)) { onPick(tag.machine) } }
        MenuSep()
        PickLine(none, on = tags.none, enabled = !busy) {
            onPick("none")
            onDismiss()
        }
    }
}

/** 设置里各台共用的几页开着哪一页：[SharedRows] 点开，[SharedScreen] 画。 */
internal val SHARED = listOf("mcp", "skills", "memory", "plugins", "sources", "notify", "hosts")

/** 设置里「几台主机共用」那一组：连着的电脑 `hub` 上的，在哪台改都一样。没有的功能不列。 */
@Composable
internal fun SharedRows(core: Core, hub: HostView, open: String?, onOpen: (String) -> Unit) {
    val p = kuai
    val live = hub.status is HostStatus.Connected
    val read = rememberHosts(core, hub.id, live)
    val turn = syncTurn(hub.id)
    // 先都列着，读到主机没有的再去掉：读完才冒出来的话，下面的行往下一跳，正要点的就点错了
    var has by remember { mutableStateOf(SHARED.toSet()) }
    var waiting by remember { mutableStateOf(0u) }
    // MCP 服务、技能、开着记忆的项目有几个，要处理的
    var mcp by remember { mutableStateOf(McpSide(0u, "")) }
    var skills by remember { mutableStateOf(SkillSide(0u, "")) }
    var memory by remember { mutableStateOf(MemSide(false, 0u, "")) }
    // 从那几页回来再读一遍（可能刚确认过）
    LaunchedEffect(hub.id, live, open, turn) {
        if (open != null || !live) return@LaunchedEffect
        val can = buildSet {
            if (call { core.canMcp(hub.id) }.getOrDefault(false)) add("mcp")
            if (call { core.canSkills(hub.id) }.getOrDefault(false)) add("skills")
            if (call { core.canMemory(hub.id) }.getOrDefault(false)) add("memory")
            if ("plugins" in call { core.hostExtras(hub.id) }.getOrDefault(emptyList())) add("plugins")
            if (call { core.canSources(hub.id) }.getOrDefault(false)) add("sources")
            if (call { core.canNotify(hub.id) }.getOrDefault(false)) add("notify")
        }
        has = can
        if ("mcp" in can) call { mcpSide(core.mcpList(hub.id)) }.onSuccess { mcp = it }
        if ("skills" in can) call { skillSide(core.skillsList(hub.id)) }.onSuccess { skills = it }
        if ("memory" in can) call { memSide(core.memoryList(hub.id, "")) }.onSuccess { memory = it }
        if ("plugins" in can) call { core.plugins(hub.id).waiting }.onSuccess { waiting = it }
    }
    val number = { n: UInt -> if (n > 0u) n.toString() else "" }
    val row = @Composable { key: String, name: String, need: String, count: UInt ->
        if (key in has) ValueRow(name, need.ifEmpty { number(count) }, valueColor = if (need.isEmpty()) null else p.wait) { onOpen(key) }
    }
    SectionLabel(read.board?.note.orEmpty().ifEmpty { hub.name })
    row("mcp", "MCP", mcp.need, mcp.count)
    row("skills", stringResource(R.string.skills), skills.need, skills.count)
    row("memory", stringResource(R.string.memories), memory.need, memory.count)
    // 等着确认的插件有几个（未确认、文件变了）
    row("plugins", stringResource(R.string.plugins), number(waiting), 0u)
    row("sources", stringResource(R.string.sources), "", 0u)
    row("notify", stringResource(R.string.notify_channels), "", 0u)
    val failed = read.board?.odds.orEmpty().any { it.failed }
    val state = when {
        !live -> stringResource(R.string.host_not_connected)
        failed -> stringResource(R.string.sync_failed)
        else -> ""
    }
    ValueRow(stringResource(R.string.hosts), state, valueColor = if (failed) p.bad else null) { onOpen("hosts") }
}

/** [SharedRows] 点开的那一页。 */
@Composable
internal fun SharedScreen(core: Core, hub: HostView, page: String, onHost: (HostLine) -> Unit, onOpen: (String) -> Unit, onBack: () -> Unit) {
    val live = hub.status is HostStatus.Connected
    when (page) {
        "mcp" -> McpScreen(core, hub.id, live, onPlugins = { onOpen("plugins") }, onBack = onBack)
        "skills" -> SkillsScreen(core, hub.id, live, onBack = onBack)
        "memory" -> ProjectMemoryScreen(core, hub.id, onBack = onBack)
        "plugins" -> PluginsScreen(core, hub.id, onBack = onBack)
        "sources" -> SourcesScreen(core, hub.id, live, onBack = onBack)
        "notify" -> NotifyScreen(core, hub.id, live, onBack = onBack)
        else -> HostsScreen(core, hub.id, live, onHost, onBack)
    }
}
