package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.pullToRefresh
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.front.SyncBoard
import io.github.finmoor.kuai.front.SyncChange
import io.github.finmoor.kuai.front.SyncClass
import io.github.finmoor.kuai.front.SyncLine
import io.github.finmoor.kuai.front.SyncOdd
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// 主机页 →「同步」：各台主机之间的配置（同电脑版 sync_page.rs）。插件页、通知页、表单也看它。

/** 主机和别的主机同步的情况；`error` 是没读到的原因（它的 Kuai 太旧）。 */
internal class SyncRead(private val core: Core, private val host: String) {
    var board by mutableStateOf<SyncBoard?>(null)
        private set
    var error by mutableStateOf<String?>(null)
        private set

    suspend fun load() {
        call { core.syncBoard(host, zoneMinutes()) }.fold({
            board = it
            error = null
        }, { error = it.reason() })
    }

    /** 「插件」那一类：开着、有别的主机参与的才有。 */
    val plugins: SyncClass? get() = board?.classes?.firstOrNull { it.id == "plugins" && it.shared }
}

/** 主机上同步的情况变过几次：变了的重读。 */
@Composable
internal fun syncTurn(host: String): Int {
    val turns by (LocalContext.current.applicationContext as Kuai).board.sync.collectAsState()
    return turns[host] ?: 0
}

/** 读着主机 `host` 的同步情况：变了、重新连上（`live`）都重读。 */
@Composable
internal fun rememberSync(core: Core, host: String, live: Boolean): SyncRead {
    val read = remember(host) { SyncRead(core, host) }
    val turn = syncTurn(host)
    LaunchedEffect(read, live, turn) { if (live) read.load() }
    return read
}

private val ICONS = mapOf(
    "hosts" to R.drawable.ic_monitor,
    "ssh" to R.drawable.ic_server,
    "plugins" to R.drawable.ic_plug,
    "presets" to R.drawable.ic_rocket,
    "notify" to R.drawable.ic_bell,
    "forges" to R.drawable.ic_git_pull_request,
    "mcp" to R.drawable.ic_wrench,
    "skills" to R.drawable.ic_layers,
    "memory" to R.drawable.ic_brain,
    "look" to R.drawable.ic_palette,
)

private fun SyncClass.checks() = on && lines.any { it.check }

private fun SyncClass.failed() = on && odds.any { it.act == "retry" }

/** 主机页「同步」那一行右边：要人处理的才写。 */
@Composable
internal fun syncState(board: SyncBoard?): Pair<String, Color> = when {
    board == null -> "" to kuai.mute
    board.classes.any { it.checks() } -> stringResource(R.string.sync_check) to kuai.wait
    board.classes.any { it.failed() } -> stringResource(R.string.sync_failed) to kuai.bad
    else -> "" to kuai.mute
}

/** 对主机做的几样。开关先照点的显示，读到新的再对上。 */
private class SyncActs(val core: Core, val host: String, val read: SyncRead, private val scope: CoroutineScope) {
    var busy by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    private val picked = mutableStateMapOf<String, Boolean>()

    fun on(cls: SyncClass) = picked[cls.id] ?: cls.on

    fun on(cls: SyncClass, line: SyncLine) = picked[cls.id + " " + line.machine] ?: !line.off

    /** 开、关一类（`machine` 空着）、其中的一台。 */
    fun set(cls: SyncClass, machine: String, on: Boolean) {
        val key = if (machine.isEmpty()) cls.id else cls.id + " " + machine
        if (key in picked) return
        picked[key] = on
        error = null
        scope.launch {
            call { core.setSync(host, cls.id, machine, on) }.fold({
                // 新的状态马上推过来，跟着重读
                var left = 20
                while (left-- > 0 && now(cls.id, machine) != on) delay(100)
            }, { error = it.reason() })
            picked.remove(key)
        }
    }

    private fun now(id: String, machine: String): Boolean? {
        val cls = read.board?.classes?.firstOrNull { it.id == id } ?: return null
        return if (machine.isEmpty()) cls.on else cls.lines.firstOrNull { it.machine == machine }?.let { !it.off }
    }

    /** 「立即同步」。 */
    fun poke() {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            call { core.syncNow(host) }.onFailure { error = it.reason() }
            read.load()
            busy = false
        }
    }

    fun run(block: () -> Unit) {
        error = null
        scope.launch {
            call(block).onFailure { error = it.reason() }
            read.load()
        }
    }
}

/** 「同步」页：各类一行，点开是各台主机和这一类最近的更改；最下面是设备码。`name` 是主机的名称。 */
@Composable
fun SyncScreen(core: Core, host: String, name: String, onBack: () -> Unit) {
    val hosts by (LocalContext.current.applicationContext as Kuai).board.hosts.collectAsState()
    val live = hosts?.firstOrNull { it.id == host }?.status is HostStatus.Connected
    val scope = rememberCoroutineScope()
    val read = rememberSync(core, host, live)
    val acts = remember(read) { SyncActs(core, host, read, scope) }
    val scroll = rememberScrollState()
    var open by rememberSaveable { mutableStateOf<String?>(null) }
    val board = read.board
    val cls = board?.classes?.firstOrNull { it.id == open }
    if (cls != null) return ClassScreen(cls, live, acts) { open = null }
    BackHandler(onBack = onBack)
    val now = board != null && !board.alone && live
    val off = if (live) null else stringResource(R.string.host_not_connected)
    Page(
        head = {
            TopBar(
                stringResource(R.string.sync),
                onBack,
                sub = listOf(name, off ?: board?.note.orEmpty()).filter { it.isNotEmpty() }.joinToString(" · "),
                trail = if (now) ({ BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.sync_now), busy = acts.busy, onClick = acts::poke) }) else null,
            )
        },
    ) { pad ->
        Pulled(pad, now, acts, scroll, shown = true) {
            ErrorLine(acts.error)
            if (board != null && board.twin.isNotEmpty()) Lead(board.twin)
            when {
                board == null -> when {
                    !live -> Empty(R.drawable.ic_cloud_off, stringResource(R.string.host_not_connected))
                    read.error != null -> Empty(R.drawable.ic_triangle_alert, read.error.orEmpty())
                    else -> Waiting(stringResource(R.string.reading))
                }
                board.alone -> Blank(R.drawable.ic_server, stringResource(R.string.sync_alone))
                else -> {
                    board.classes.forEach { one -> ClassLine(one, live, acts) { open = one.id } }
                    Changes(board.recent)
                    Spacer(Modifier.height(18.dp))
                    if (board.code.isNotEmpty()) Lead(stringResource(R.string.sync_code, board.code))
                    Lead(board.apart)
                }
            }
        }
    }
}

/** 一类：名称、数量，右边写最要紧的一样（没有的是各台的点）和整类的开关。 */
@Composable
private fun ClassLine(cls: SyncClass, live: Boolean, acts: SyncActs, onClick: () -> Unit) {
    val p = kuai
    val on = acts.on(cls)
    RowItem(cls.title, icon = ICONS[cls.id] ?: R.drawable.ic_refresh_cw, sub = cls.counts, subLines = 2, onClick = onClick) {
        Box(Modifier.weight(1f, fill = false)) {
            when {
                !on -> Tail(stringResource(R.string.sync_off))
                cls.checks() -> Tail(stringResource(R.string.sync_check), p.wait)
                cls.failed() -> Tail(stringResource(R.string.sync_failed), p.bad)
                else -> Spots(cls.lines.filter { !it.off })
            }
        }
        Toggle(on, stringResource(R.string.sync_class, cls.title), live) { acts.set(cls, "", it) }
    }
}

/** 各台主机的点：和这台一样的实心。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Spots(lines: List<SyncLine>) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalArrangement = Arrangement.spacedBy(5.dp),
        maxItemsInEachRow = 6,
    ) { lines.forEach { Spot(it.full) } }
}

@Composable
private fun Spot(full: Boolean) {
    val color = kuai.mute
    Box(Modifier.size(8.dp).then(if (full) Modifier.background(color, CircleShape) else Modifier.border(1.5.dp, color, CircleShape)))
}

/** 一类里：整类的开关、各台主机、和各台不一样的几条、最近的更改。 */
@Composable
private fun ClassScreen(cls: SyncClass, live: Boolean, acts: SyncActs, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    var more by remember { mutableStateOf<SyncLine?>(null) }
    var checking by remember { mutableStateOf<SyncLine?>(null) }
    var removing by remember { mutableStateOf<SyncLine?>(null) }
    val on = acts.on(cls)
    val sub = stringResource(R.string.sync) + if (live) "" else " · " + stringResource(R.string.host_not_connected)
    Page(head = { TopBar(cls.title, onBack, sub = sub) }) { pad ->
        Pulled(pad, live, acts) {
            ErrorLine(acts.error)
            SwitchRow(stringResource(R.string.sync_class, cls.title), on, sub = cls.counts, enabled = live) { acts.set(cls, "", it) }
            if (!on) return@Pulled
            SectionLabel(stringResource(R.string.hosts))
            cls.lines.forEach { line ->
                HostLine(cls, line, live, acts, onCheck = { checking = line }) { more = line }
            }
            if (cls.odds.isNotEmpty()) Spacer(Modifier.height(18.dp))
            cls.odds.forEach { OddLine(cls, it, live, acts) }
            Changes(cls.changes)
        }
    }
    more?.let { line ->
        Sheet({ more = null }, line.name, scroll = true) {
            if (line.why.isNotEmpty()) SheetText(line.why)
            if (line.gone && live) {
                MenuRow(R.drawable.ic_x, stringResource(R.string.sync_forget)) {
                    more = null
                    removing = line
                }
            }
        }
    }
    checking?.let { line ->
        CheckSheet(line, onDismiss = { checking = null }) {
            checking = null
            acts.run { acts.core.syncTrust(acts.host, line.machine, line.code) }
        }
    }
    removing?.let { line ->
        Confirm(
            stringResource(R.string.sync_forget_title, line.name),
            stringResource(R.string.sync_forget_body),
            stringResource(R.string.remove),
            danger = false,
            onDismiss = { removing = null },
        ) {
            removing = null
            acts.run { acts.core.syncForget(acts.host, line.machine) }
        }
    }
}

/** 一台主机：点、名称、一行小字、开关；没同步成的点开看原因，不用了的点开能移除。要核对设备码的下面多一个按钮。 */
@Composable
private fun HostLine(
    cls: SyncClass,
    line: SyncLine,
    live: Boolean,
    acts: SyncActs,
    onCheck: () -> Unit,
    onMore: () -> Unit,
) {
    val p = kuai
    val on = acts.on(cls, line)
    val more = line.gone || line.why.isNotEmpty()
    RowItem(
        line.name,
        sub = line.sub,
        subLines = 2,
        subColor = if (line.check) p.wait else null,
        lead = { Spot(line.full) },
        off = !on,
        beside = if (more) ({ Ico(if (line.gone) R.drawable.ic_ellipsis else R.drawable.ic_info, p.dim, 15.dp, Modifier.padding(start = 7.dp)) }) else null,
        onClick = if (more) onMore else null,
    ) { Toggle(on, line.name, live && line.machine.isNotEmpty()) { acts.set(cls, line.machine, it) } }
    if (line.check) Under { TextLink(stringResource(R.string.sync_verify), enabled = live, onClick = onCheck) }
}

/** 和各台不一样的一条：没换上的能重试，用着自己的选换成哪边的。 */
@Composable
private fun OddLine(cls: SyncClass, odd: SyncOdd, live: Boolean, acts: SyncActs) {
    val retry = odd.act == "retry"
    RowItem(
        odd.name,
        icon = ICONS[cls.id] ?: 0,
        sub = odd.text,
        subLines = 4,
        subColor = if (retry) kuai.bad else null,
        trail = if (odd.act == "wait") ({ Sticks(20.dp) }) else null,
    )
    if (retry) Under { TextLink(stringResource(R.string.retry), enabled = live) { acts.run { acts.core.syncRetry(acts.host, odd.key, odd.seen) } } }
    if (odd.act == "join") {
        val join = { mine: Boolean -> acts.run { acts.core.syncJoin(acts.host, odd.key, odd.seen, mine) } }
        Under {
            TextLink(stringResource(R.string.sync_theirs), enabled = live) { join(false) }
            TextLink(stringResource(R.string.sync_mine), enabled = live) { join(true) }
        }
    }
}

/** 一行下面的文字按钮：字和上面的名称对齐。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Under(content: @Composable () -> Unit) = FlowRow(Modifier.padding(start = EDGE + 26.dp, end = EDGE).offset(y = (-6).dp)) { content() }

/** 最近的更改：改了什么、在哪台改的、什么时候。 */
@Composable
private fun Changes(changes: List<SyncChange>) {
    if (changes.isEmpty()) return
    SectionLabel(stringResource(R.string.sync_recent))
    changes.forEach { RowItem(it.text, sub = it.by, lines = 2) { Tail(it.`when`) } }
}

/** 核对设备码：两台上看到的一样才点「一致」。 */
@Composable
private fun CheckSheet(line: SyncLine, onDismiss: () -> Unit, onSame: () -> Unit) {
    Sheet(onDismiss, stringResource(R.string.sync_verify_title, line.name), scroll = true) {
        if (line.code.isEmpty()) {
            SheetText(stringResource(R.string.sync_no_code))
            Btns { Btn(stringResource(R.string.close), Modifier.weight(1f), onClick = onDismiss) }
            return@Sheet
        }
        SheetText(stringResource(R.string.sync_verify_body, line.name))
        Text(line.code, fontSize = 17.sp, lineHeight = 26.sp, fontFamily = FontFamily.Monospace, modifier = Modifier.padding(horizontal = EDGE, vertical = 6.dp))
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.sync_same), Modifier.weight(1f), Kind.MAIN, onClick = onSame)
        }
    }
}

/** 往下拉就「立即同步」的一页（`on` 是假的不能拉）：拉着时顶栏下面露出筷子；`shown`：顶栏的按钮上在转，松手就收起。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Pulled(
    pad: PaddingValues,
    on: Boolean,
    acts: SyncActs,
    scroll: ScrollState = rememberScrollState(),
    shown: Boolean = false,
    content: @Composable ColumnScope.() -> Unit,
) {
    val state = rememberPullToRefreshState()
    Box(Modifier.fillMaxSize().pullToRefresh(acts.busy, state, enabled = on, onRefresh = acts::poke)) {
        Rolling(pad, scroll, content)
        Box(
            Modifier
                .align(Alignment.TopCenter)
                .padding(top = pad.calculateTopPadding())
                .graphicsLayer {
                    val pulled = state.distanceFraction.coerceIn(0f, 1f)
                    alpha = if (shown && (acts.busy || state.isAnimating)) 0f else pulled
                    translationY = (pulled - 1f) * 40.dp.toPx()
                }
                .glass(CircleShape)
                .padding(10.dp),
        ) { if (state.distanceFraction > 0f) Sticks(24.dp) else Spacer(Modifier.size(24.dp)) }
    }
}
