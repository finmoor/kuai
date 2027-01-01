package io.github.finmoor.kuai.ui

import android.Manifest
import android.app.LocaleManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import io.github.finmoor.kuai.Appearance
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.Notifier
import io.github.finmoor.kuai.NotifyLevel
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.SystemSide
import io.github.finmoor.kuai.Updater
import io.github.finmoor.kuai.core.CommandOn
import io.github.finmoor.kuai.core.CommandPlace
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HandoffChoice
import io.github.finmoor.kuai.core.HostDetail
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.SessionActions
import io.github.finmoor.kuai.core.mcpSide
import io.github.finmoor.kuai.core.memSide
import io.github.finmoor.kuai.core.skillSide
import io.github.finmoor.kuai.front.McpSide
import io.github.finmoor.kuai.front.MemSide
import io.github.finmoor.kuai.front.RollAct
import io.github.finmoor.kuai.front.RollView
import io.github.finmoor.kuai.front.RunnerMark
import io.github.finmoor.kuai.front.SkillSide
import io.github.finmoor.kuai.front.ViewTab
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 在后台线程调核心，出错交给 `onError`。 */
internal suspend fun <T> call(block: () -> T): Result<T> = withContext(Dispatchers.IO) { runCatching(block) }

/** 会话的「⋯」：在此对话中搜索（看着对话时），文件和网址（给了 `onFiles` 时），浏览文件（给了 `onBrowse` 时），查看改动（在仓库、目录里的），转交（连着对话的），导出对话（长按选
 * 格式），主机（`hostRow`，看着会话时有），插件的面板（点了交给 `onPanel`）和命令，休眠或继续、不自动休眠（AI 会话）、归档、结束并删除。做完关掉
 * 会话页（`onGone`）；「查看改动」把会话所在的目录交给 `onChanges`，转交开的新会话交给 `onOpen`。 */
@Composable
fun SessionMenu(
    core: Core,
    host: String,
    id: String,
    title: String,
    runner: RunnerMark?,
    find: ChatFind?,
    panels: List<ViewTab>,
    onDismiss: () -> Unit,
    onPanel: (ViewTab) -> Unit,
    onChanges: (String) -> Unit,
    onFiles: (() -> Unit)? = null,
    onBrowse: (() -> Unit)? = null,
    hostRow: (@Composable () -> Unit)? = null,
    onOpen: (String) -> Unit,
    onGone: () -> Unit,
) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var actions by remember { mutableStateOf<SessionActions?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var ending by remember { mutableStateOf(false) }
    val commands = rememberCommands(core, host, CommandPlace.SESSION)
    var formats by remember { mutableStateOf(false) }
    var handoff by remember { mutableStateOf(false) }
    LaunchedEffect(id) { actions = call { core.sessionActions(host, id) }.getOrNull() }
    if (formats) return ExportSheet(core, host, id, onDismiss)
    if (handoff) return HandoffSheet(core, host, id, onDismiss, onOpen)
    fun run(block: () -> Unit, gone: Boolean) {
        scope.launch {
            call(block).fold({ if (gone) onGone() else onDismiss() }, { error = it.reason() })
        }
    }
    if (ending) {
        return Confirm(
            title = stringResource(R.string.end_delete_title),
            body = stringResource(R.string.end_delete_body, title),
            action = stringResource(R.string.end_delete_short),
            onDismiss = { ending = false },
        ) {
            ending = false
            run({ core.endSession(host, id) }, gone = true)
        }
    }
    Sheet(onDismiss, title, scroll = true) {
        val a = actions
        if (runner != null) RunnerLine(core, host, runner)
        FindRow(find, onDismiss)
        if (onFiles != null) MenuRow(R.drawable.ic_files, stringResource(R.string.files_and_links), onClick = onFiles)
        if (onBrowse != null && a != null && a.dir.isNotEmpty()) {
            MenuRow(R.drawable.ic_folder, stringResource(R.string.browse_files), onClick = onBrowse)
        }
        if (a != null && a.dir.isNotEmpty()) {
            MenuRow(R.drawable.ic_file_diff, stringResource(R.string.view_changes)) { onChanges(a.dir) }
        }
        if (a?.handoff == true) {
            MenuRow(R.drawable.ic_arrow_right_left, stringResource(R.string.handoff)) { handoff = true }
        }
        if (a?.exports == true) ExportRow(core, host, id, onDismiss, onFormats = { formats = true }) { error = it }
        hostRow?.invoke()
        if (panels.isNotEmpty() || commands.isNotEmpty()) {
            SectionLabel(stringResource(R.string.plugins))
            panels.forEach { one ->
                MenuRow(0, one.name, lead = { PluginIcon(one.icon, "panel", p.mute, 20.dp) }, trail = one.by) { onPanel(one) }
            }
            CommandRows(commands, sep = false, onDismiss = onDismiss) { CommandOn.Session(id) }
        }
        if (panels.isNotEmpty() || commands.isNotEmpty() || onFiles != null || hostRow != null || (a != null && (a.dir.isNotEmpty() || a.exports || a.handoff))) MenuSep()
        // 休眠那一组（同电脑版右键）：休眠或继续、不自动休眠
        if (a?.sleep == true) {
            MenuRow(R.drawable.ic_moon, stringResource(R.string.sleep_now)) { run({ core.sleepSession(host, id) }, gone = false) }
        }
        if (a?.wake == true) {
            MenuRow(R.drawable.ic_play, stringResource(R.string.continue_label)) { run({ core.wakeSession(host, id) }, gone = false) }
        }
        a?.noSleep?.let { on ->
            MenuRow(R.drawable.ic_moon, stringResource(R.string.no_sleep), checked = on) {
                run({ core.setNoSleep(host, id, !on) }, gone = false)
            }
        }
        if (a?.sleep == true || a?.wake == true || a?.noSleep != null) MenuSep()
        MenuRow(R.drawable.ic_archive, stringResource(R.string.archive)) { run({ core.archiveSession(host, id) }, gone = true) }
        MenuRow(R.drawable.ic_trash, stringResource(R.string.end_delete), danger = true) { ending = true }
        ProviderLines(core, host, id)
        ErrorLine(error)
    }
}

/** 转交：选一个能开成对话的预设，在新会话中接着聊，开好了打开它。额度要问主机，先列出来再补上。 */
@Composable
private fun HandoffSheet(core: Core, host: String, id: String, onDismiss: () -> Unit, onOpen: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var choices by remember { mutableStateOf<List<HandoffChoice>>(emptyList()) }
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(id) {
        call { core.handoffChoices(host, false) }.fold({ choices = it }, { error = it.reason() })
        call { core.handoffChoices(host, true) }.onSuccess { choices = it }
    }
    Sheet(onDismiss, stringResource(R.string.handoff_title)) {
        Lead(stringResource(R.string.handoff_note))
        choices.forEach { choice ->
            MenuRow(0, choice.name, lead = { ToolIco(choice.tool, 20.dp) }, trail = choice.used, busy = busy == choice.id) {
                if (busy != null) return@MenuRow
                busy = choice.id
                error = null
                scope.launch {
                    call { core.handOff(host, id, choice.id, null) }.fold(onOpen) { error = it.reason() }
                    busy = null
                }
            }
        }
        ErrorLine(error)
    }
}

/** 一行「名称 值」：名称一列一样宽，值长的折行，下面可有一句小字。 */
@Composable
internal fun Field(label: String, value: String, mono: Boolean = false, note: String? = null, color: Color? = null) {
    val p = kuai
    Row(Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 5.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Text(label, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = Modifier.width(84.dp).alignByBaseline())
        Column(Modifier.weight(1f).alignByBaseline()) {
            Text(
                value,
                color = color ?: p.fg,
                fontSize = if (mono) 14.sp else 15.5.sp,
                lineHeight = 23.sp,
                fontFamily = if (mono) FontFamily.Monospace else null,
            )
            if (note != null) Text(note, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
        }
    }
}

/** 「重新连接」最多转多久（毫秒） */
private const val REDIAL = 15_000L

/** 主机页：占用、网速、占用最多的进程（点占用进「概览」，见 HostInfo.kt），地址、账户、连接方式；下面是「AI 程序」「MCP」「技能」
 * 「插件」「通知」「同步」（各进一页，见 Plugins.kt、Mcp.kt、Skills.kt、Memory.kt、Notify.kt、Sync.kt）。主机有这几项功能才有。没连着的写原因，底下是去连接、去处理的按钮。
 * 电脑另有主机密钥；经它连接的主机由电脑核对主机密钥。「移除主机…」：电脑是从手机上移除，别的从各台的名单里移除。
 * `hub` 是电脑，`others` 是经它连接的主机有几台，`roll` 是电脑的主机名单。 */
@Composable
fun HostScreen(
    core: Core,
    host: HostView,
    hub: HostView?,
    others: Int,
    roll: RollView?,
    onBack: () -> Unit,
    onRemoved: () -> Unit,
    onScan: () -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var detail by remember { mutableStateOf<HostDetail?>(null) }
    var removing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 「概览」「AI 程序」「插件」「通知」：主机有哪几项、等着确认的插件有几个、开着哪一页
    var extras by remember { mutableStateOf<List<String>>(emptyList()) }
    var waiting by remember { mutableStateOf(0u) }
    var notify by remember { mutableStateOf(false) }
    // MCP 服务有几个、要处理的；旧版主机没有这一行
    var mcp by remember { mutableStateOf<McpSide?>(null) }
    // 技能，同上
    var skills by remember { mutableStateOf<SkillSide?>(null) }
    // 开着记忆的项目，同上
    var memory by remember { mutableStateOf<MemSide?>(null) }
    // 来源；旧版主机没有这一行
    var sources by remember { mutableStateOf(false) }
    // 主机编号；旧版主机没有
    var code by remember { mutableStateOf("") }
    var sub by rememberSaveable { mutableStateOf<String?>(null) }
    val access = rememberAccess()
    LaunchedEffect(host.id, host.status) { detail = call { core.hostDetail(host.id) }.getOrNull() }
    // 从那两页回来再读一遍（可能刚确认过）
    LaunchedEffect(host.id, host.status, sub) {
        if (sub != null) return@LaunchedEffect
        extras = call { core.hostExtras(host.id) }.getOrDefault(emptyList())
        waiting = if ("plugins" in extras) call { core.plugins(host.id).waiting }.getOrDefault(0u) else 0u
        notify = call { core.canNotify(host.id) }.getOrDefault(false)
        val servers = call { core.canMcp(host.id) }.getOrDefault(false)
        mcp = if (servers) call { mcpSide(core.mcpList(host.id)) }.getOrDefault(McpSide(0u, "")) else null
        val shelf = call { core.canSkills(host.id) }.getOrDefault(false)
        skills = if (shelf) call { skillSide(core.skillsList(host.id)) }.getOrDefault(SkillSide(0u, "")) else null
        val minds = call { core.canMemory(host.id) }.getOrDefault(false)
        memory = if (minds) call { memSide(core.memoryList(host.id)) }.getOrDefault(MemSide(false, 0u, "")) else null
        sources = call { core.canSources(host.id) }.getOrDefault(false)
        code = call { core.interlink(host.id).code }.getOrDefault("")
    }
    val connected = host.status is HostStatus.Connected
    val load = rememberLoad(host.id, on = connected && "system" in extras && (sub == null || sub == "overview")) {
        core.watchHost(host.id, host.name, it)
    }
    // 从下面几页回来还在原处
    val scroll = rememberScrollState()
    when (sub) {
        "overview" -> return LoadScreen(stringResource(R.string.overview), host.name, connected, load) { sub = null }
        "programs" -> return ProgramsScreen(core, host.id) { sub = null }
        "mcp" -> return McpScreen(core, host.id, connected, onPlugins = { sub = "plugins" }) { sub = null }
        "skills" -> return SkillsScreen(core, host.id, connected) { sub = null }
        "memory" -> return ProjectMemoryScreen(core, host.id, connected) { sub = null }
        "plugins" -> return PluginsScreen(core, host.id) { sub = null }
        "sources" -> return SourcesScreen(core, host.id, connected) { sub = null }
        "notify" -> return NotifyScreen(core, host.id) { sub = null }
        "sync" -> return SyncScreen(core, host.id, host.name) { sub = null }
        "interlink" -> return InterlinkScreen(core, host.id, host.name, host.status is HostStatus.Connected) { sub = null }
    }
    val sync = rememberSync(core, host.id, connected)
    // 点了「重新连接」：换上新的连接以前转着，等太久不再转
    var redial by remember { mutableStateOf<ULong?>(null) }
    LaunchedEffect(redial) {
        if (redial != null) delay(REDIAL)
        redial = null
    }
    val status = host.status
    val (said) = hostState(host)
    // 缺插件的：写缺什么，下面是去处理的按钮
    val fix = if (lacking(host, hub) && hub != null) rememberFix(core, hub.id, host) else null
    val again = stringResource(if (status is HostStatus.Idle || host.off) R.string.connect else R.string.reconnect)
    val scan = stringResource(R.string.scan_qr)
    val start = stringResource(R.string.start_daemon)
    val next: Pair<String, () -> Unit>? = when {
        status is HostStatus.Revoked || status is HostStatus.KeyChanged -> scan to onScan
        fix != null -> if (fix.button.isEmpty()) null else fix.button to fix.act
        status is HostStatus.Closed -> start to { core.reconnect(host.id) }
        status is HostStatus.Failed || status is HostStatus.Idle -> again to { core.reconnect(host.id) }
        else -> null
    }
    val info by load.info.collectAsState()
    val d = detail
    Page(
        head = {
            TopBar(host.name, onBack, sub = if (connected) info?.brief else null, trail = if (!connected) null else ({
                BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.reconnect), busy = redial == host.connectedAt) {
                    redial = host.connectedAt
                    core.reconnect(host.id)
                }
            }))
        },
        foot = next?.let { (text, go) -> { Btn(text, kind = Kind.MAIN, wide = true, onClick = go) } },
    ) { pad ->
        Rolling(pad, scroll) {
            if (!connected) {
                val why = when (status) {
                    is HostStatus.Failed -> if (fix != null) fix.error else listOfNotNull(status.reason, lastConnected(host.connectedAt)).joinToString(" · ")
                    is HostStatus.Closed -> stringResource(R.string.daemon_off_body)
                    is HostStatus.KeyChanged -> stringResource(R.string.key_changed_body)
                    is HostStatus.Revoked -> stringResource(R.string.revoked_body)
                    is HostStatus.Unavailable -> hub?.let { h ->
                        when (h.status) {
                            is HostStatus.Revoked -> stringResource(R.string.revoked_title, h.name)
                            is HostStatus.Closed -> stringResource(R.string.daemon_off_title, h.name)
                            is HostStatus.Failed, is HostStatus.KeyChanged -> stringResource(R.string.unreachable_title, h.name)
                            else -> stringResource(R.string.connecting_to, h.name)
                        }
                    }
                    else -> null
                }
                val icon = when {
                    fix != null -> R.drawable.ic_unplug
                    status is HostStatus.Connecting -> 0
                    status is HostStatus.KeyChanged -> R.drawable.ic_shield_alert
                    status is HostStatus.Revoked -> R.drawable.ic_circle_x
                    status is HostStatus.Disabled || status is HostStatus.Idle || status is HostStatus.Closed || host.off -> R.drawable.ic_power
                    else -> R.drawable.ic_cloud_off
                }
                Empty(icon, fix?.text ?: said, body = why, bad = status is HostStatus.KeyChanged || status is HostStatus.Revoked)
            }
            HostTime(core, host.id)
            if ("system" in extras) HostLoads(load) { sub = "overview" }
            if (d == null) return@Rolling
            val route = when {
                !d.hub -> stringResource(R.string.route_hub, d.via)
                d.jump.isEmpty() -> stringResource(R.string.route_direct)
                status is HostStatus.Connected -> if (status.jump) stringResource(R.string.route_via, d.jump) else stringResource(R.string.route_direct)
                else -> stringResource(R.string.route_auto, d.jump)
            }
            SectionLabel(stringResource(R.string.connection))
            if (connected) {
                // 「kuaid 版本 · 用时」：连得慢时看慢在哪
                val note = listOfNotNull(d.kuaid.takeIf { it.isNotEmpty() }?.let { "kuaid $it" }, d.took.takeIf { it.isNotEmpty() }).joinToString(" · ")
                Field(stringResource(R.string.status), said, note = note.ifEmpty { null })
            }
            if (d.rows.isEmpty()) {
                Field(stringResource(R.string.host_address), d.address, mono = true)
                if (d.user.isNotEmpty()) Field(stringResource(R.string.user_name), d.user, mono = true)
            }
            d.rows.forEach { row -> Field(row.name, row.value, note = row.from.ifEmpty { null }?.let { stringResource(R.string.value_from, it) }) }
            Field(stringResource(R.string.route), route)
            if (d.hub) Field(stringResource(R.string.host_key), d.hostKey, mono = true)
            AccessRow(core, host, hub, access)
            ErrorLine(access.error)
            val (programs, plugins) = listOf("programs" in extras, "plugins" in extras)
            val (servers, shelf, minds) = Triple(mcp, skills, memory)
            if (programs || plugins || notify || servers != null || shelf != null || minds != null || connected) {
                SectionLabel(stringResource(R.string.this_host))
                if (programs) ValueRow(stringResource(R.string.ai_programs), "") { sub = "programs" }
                if (servers != null) {
                    val text = servers.need.ifEmpty { if (servers.count > 0u) servers.count.toString() else "" }
                    ValueRow("MCP", text, valueColor = if (servers.need.isEmpty()) null else p.wait) { sub = "mcp" }
                }
                if (shelf != null) {
                    val text = shelf.need.ifEmpty { if (shelf.count > 0u) shelf.count.toString() else "" }
                    ValueRow(stringResource(R.string.skills), text, valueColor = if (shelf.need.isEmpty()) null else p.wait) { sub = "skills" }
                }
                if (minds != null) {
                    val text = minds.need.ifEmpty { if (minds.count > 0u) minds.count.toString() else "" }
                    ValueRow(stringResource(R.string.memories), text, valueColor = if (minds.need.isEmpty()) null else p.wait) { sub = "memory" }
                }
                if (plugins) {
                    // 等着确认的插件有几个（未确认、文件变了）
                    ValueRow(stringResource(R.string.plugins), if (waiting > 0u) waiting.toString() else "", valueColor = p.wait) { sub = "plugins" }
                }
                if (sources) ValueRow(stringResource(R.string.sources), "") { sub = "sources" }
                if (notify) ValueRow(stringResource(R.string.notify), "") { sub = "notify" }
                if (connected) {
                    val (state, color) = syncState(sync.board)
                    ValueRow(stringResource(R.string.sync), state, valueColor = color) { sub = "sync" }
                    if (code.isNotEmpty()) ValueRow(stringResource(R.string.interlink), code) { sub = "interlink" }
                }
            }
            Spacer(Modifier.height(18.dp))
            // 自己加的 SSH 主机从名单里移除；电脑自己不可连接其他主机的移除不了
            val listed = !d.hub && roll?.can == true && host.way.id.isEmpty() && host.way.source.isEmpty()
            if (d.hub || listed) {
                RowItem(stringResource(R.string.remove_host_ellipsis), icon = R.drawable.ic_trash, danger = true, onClick = { removing = true })
            } else {
                val source = host.way.source
                Lead(if (source.isEmpty()) stringResource(R.string.managed_on_hub, d.via) else stringResource(R.string.listed_by, source))
            }
            ErrorLine(error)
        }
    }
    AccessSheet(access)
    if (removing && !host.hub) {
        var act by remember { mutableStateOf<RollAct?>(null) }
        LaunchedEffect(host.id) {
            call { core.rollAct("remove", host.id, connected) }.fold({ act = it }, {
                removing = false
                error = it.reason()
            })
        }
        act?.let { says ->
            val body = listOf(says.body, says.warn).filter { it.isNotEmpty() }.joinToString("\n\n")
            Confirm(says.title, body, says.ok, onDismiss = { removing = false }) {
                removing = false
                scope.launch { call { core.removeListed(host.id) }.fold({ onRemoved() }, { error = it.reason() }) }
            }
        }
    }
    if (removing && host.hub) {
        Confirm(
            title = stringResource(R.string.remove_host_title, host.name),
            body = if (others > 0) {
                stringResource(R.string.remove_hub_body, host.name, others)
            } else {
                stringResource(R.string.remove_hub_body_alone, host.name)
            },
            action = stringResource(R.string.remove),
            onDismiss = { removing = false },
        ) {
            removing = false
            scope.launch { call { core.removeHost(host.id) }.fold({ onRemoved() }, { error = it.reason() }) }
        }
    }
}

/**
 * 设置 → 通知：待查看时通知的范围（全部、仅等待确认、关闭）；开着时下面写后台运行受不受限制。系统禁止了
 * 通知时写「系统已禁止」，点了请求权限或打开系统设置。
 */
@Composable
private fun NotifySection(notifier: Notifier) {
    val p = kuai
    val context = LocalContext.current
    val level by notifier.level.collectAsState()
    val decided by notifier.decided.collectAsState()
    val allowed by notifier.allowed.collectAsState()
    val unrestricted by notifier.unrestricted.collectAsState()
    val enable = rememberNotifyEnabler(notifier)
    var picking by remember { mutableStateOf(false) }
    // 首页卡片还没答的算关着
    val on = decided && level != NotifyLevel.OFF
    SectionLabel(stringResource(R.string.notify_section))
    if (on && !allowed) {
        ValueRow(stringResource(R.string.notify_when), stringResource(R.string.notify_blocked), valueColor = p.bad) {
            // 没请求过权限的先请求；请求过、被拒了的系统不再弹框，打开系统设置
            if (Build.VERSION.SDK_INT >= 33 &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
                !notifier.askedPermission
            ) {
                enable(level)
            } else {
                SystemSide.openNotificationSettings(context)
            }
        }
    } else {
        ValueRow(stringResource(R.string.notify_when), levelName(if (on) level else NotifyLevel.OFF)) { picking = true }
    }
    if (on && allowed) {
        if (unrestricted) {
            ValueRow(stringResource(R.string.background_run), stringResource(R.string.background_allowed))
        } else {
            ValueRow(
                stringResource(R.string.background_run),
                stringResource(R.string.background_limited),
                sub = stringResource(R.string.background_limited_sub),
                valueColor = p.wait,
            ) { SystemSide.askUnrestricted(context) }
        }
    }
    if (on) ValueRow(stringResource(R.string.notify_sound), "") { SystemSide.openNotificationSettings(context) }
    if (picking) {
        PickSheet(stringResource(R.string.notify_when), onDismiss = { picking = false }) {
            listOf(
                Triple(NotifyLevel.ALL, R.string.notify_all, R.string.notify_all_sub),
                Triple(NotifyLevel.ASK, R.string.notify_ask, R.string.notify_ask_sub),
                Triple(NotifyLevel.OFF, R.string.notify_off, R.string.notify_off_sub),
            ).forEach { (choice, name, sub) ->
                PickLine(stringResource(name), on = (if (on) level else NotifyLevel.OFF) == choice, sub = stringResource(sub)) {
                    picking = false
                    if (choice == NotifyLevel.OFF) notifier.setLevel(choice) else enable(choice)
                }
            }
        }
    }
}

@Composable
private fun levelName(level: NotifyLevel): String = stringResource(
    when (level) {
        NotifyLevel.ALL -> R.string.notify_all
        NotifyLevel.ASK -> R.string.notify_ask
        NotifyLevel.OFF -> R.string.notify_off
    },
)

/**
 * 设置 → 显示：外观（跟随系统、浅色、深色）、语言（Android 13 起点了打开系统里本应用的语言设置）、时区、
 * 终端字号（同终端上双指缩放的那个）。
 */
@Composable
private fun DisplaySection(app: Kuai) {
    val p = kuai
    val context = LocalContext.current
    val appearance by app.appearance.collectAsState()
    val keepOn by app.keepOn.collectAsState()
    val show by app.sessionShow.collectAsState()
    var picking by remember { mutableStateOf(false) }
    var pickingShow by remember { mutableStateOf(false) }
    var font by remember { mutableStateOf(app.termFont) }
    SectionLabel(stringResource(R.string.display_section))
    ValueRow(stringResource(R.string.appearance), appearanceName(appearance)) { picking = true }
    val perApp = Build.VERSION.SDK_INT >= 33
    ValueRow(
        stringResource(R.string.language),
        appLanguage(context) ?: stringResource(R.string.follow_system),
        onClick = if (perApp) ({ SystemSide.openLanguageSettings(context) }) else null,
    )
    ZoneSetting(app)
    fun step(by: Float) {
        font = (font.roundToInt() + by).coerceIn(Kuai.TERM_FONT_MIN, Kuai.TERM_FONT_MAX)
        app.setTermFont(font)
    }
    RowItem(stringResource(R.string.term_font_size)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            StepButton(R.drawable.ic_minus, stringResource(R.string.smaller), enabled = font > Kuai.TERM_FONT_MIN) { step(-1f) }
            Text(font.roundToInt().toString(), color = p.fg, fontSize = 16.sp, textAlign = TextAlign.Center, modifier = Modifier.widthIn(min = 30.dp))
            StepButton(R.drawable.ic_plus, stringResource(R.string.larger), enabled = font < Kuai.TERM_FONT_MAX) { step(1f) }
        }
    }
    ValueRow(stringResource(R.string.session_show), showName(show), sub = stringResource(R.string.session_show_sub)) { pickingShow = true }
    SwitchRow(stringResource(R.string.keep_screen_on), keepOn, sub = stringResource(R.string.keep_screen_on_sub)) { app.setKeepOn(it) }
    if (picking) {
        PickSheet(stringResource(R.string.appearance), onDismiss = { picking = false }) {
            Appearance.entries.forEach { choice ->
                PickLine(appearanceName(choice), on = appearance == choice) {
                    picking = false
                    app.setAppearance(choice)
                }
            }
        }
    }
    if (pickingShow) {
        PickSheet(stringResource(R.string.session_show), onDismiss = { pickingShow = false }) {
            SessionShow.entries.forEach { choice ->
                PickLine(showName(choice), on = show == choice) {
                    pickingShow = false
                    app.setSessionShow(choice)
                }
            }
        }
    }
}

/** 加减字号的按钮。 */
@Composable
private fun StepButton(icon: Int, label: String, enabled: Boolean, onClick: () -> Unit) {
    Box(Modifier.tap(label, enabled, onClick = onClick).size(40.dp).well(CircleShape), contentAlignment = Alignment.Center) {
        Ico(icon, if (enabled) kuai.fg else kuai.dim.copy(alpha = 0.5f), 16.dp)
    }
}

@Composable
private fun showName(value: SessionShow): String = stringResource(
    when (value) {
        SessionShow.TERMINAL -> R.string.kind_term
        SessionShow.CHAT -> R.string.kind_chat
    },
)

@Composable
private fun appearanceName(value: Appearance): String = stringResource(
    when (value) {
        Appearance.AUTO -> R.string.follow_system
        Appearance.LIGHT -> R.string.appearance_light
        Appearance.DARK -> R.string.appearance_dark
    },
)

/** 在系统里给本应用单独设的语言（Android 13 起）；跟随系统的是 null。 */
private fun appLanguage(context: Context): String? {
    if (Build.VERSION.SDK_INT < 33) return null
    val locales = context.getSystemService(LocaleManager::class.java)?.applicationLocales ?: return null
    if (locales.isEmpty) return null
    val locale = locales[0]
    return locale.getDisplayName(locale).replaceFirstChar { it.titlecase(locale) }
}

/**
 * 设置 → 安全：打开时验证身份（用系统的指纹、面容或锁屏密码，开启前先验证一次），开着时可选离开多久再回来要
 * 重新验证。
 */
@Composable
private fun SecuritySection(app: Kuai) {
    val on by app.lockOn.collectAsState()
    val after by app.lockAfter.collectAsState()
    var picking by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val noLock = stringResource(R.string.lock_no_secure)
    val verify = rememberVerify(app) {
        when (it) {
            Verified.OK -> app.setLock(true)
            Verified.NO_LOCK -> error = noLock
            Verified.CANCELLED -> {}
        }
    }
    val title = stringResource(R.string.verify_title)
    SectionLabel(stringResource(R.string.security_section))
    SwitchRow(stringResource(R.string.app_lock), on, sub = stringResource(R.string.app_lock_sub)) { want ->
        error = null
        if (want) verify(title) else app.setLock(false)
    }
    if (on) {
        ValueRow(stringResource(R.string.lock_after), lockAfterName(after)) { picking = true }
    }
    ErrorLine(error)
    if (picking) {
        PickSheet(stringResource(R.string.lock_after), onDismiss = { picking = false }) {
            Kuai.LOCK_AFTER_CHOICES.forEach { minutes ->
                PickLine(lockAfterName(minutes), on = after == minutes) {
                    picking = false
                    app.setLockAfter(minutes)
                }
            }
        }
    }
}

@Composable
private fun lockAfterName(minutes: Int): String =
    if (minutes == 0) stringResource(R.string.lock_now) else stringResource(R.string.lock_after_minutes, minutes)

/** 设置 → 更新：检查更新（写状态，有新版本时点击看更新说明）、更新通道、自动检查、连接 WLAN 时自动下载。 */
@Composable
private fun UpdateSection(updater: Updater, onUpdate: () -> Unit) {
    val auto by updater.autoCheck.collectAsState()
    val wifi by updater.wifiDownload.collectAsState()
    val preview by updater.preview.collectAsState()
    var picking by remember { mutableStateOf(false) }
    val name = @Composable { on: Boolean -> stringResource(if (on) R.string.channel_preview else R.string.channel_stable) }
    SectionLabel(stringResource(R.string.update_section))
    UpdateCheckRow(updater, onUpdate)
    ValueRow(stringResource(R.string.update_channel), name(preview)) { picking = true }
    SwitchRow(stringResource(R.string.update_auto_check), auto, sub = stringResource(R.string.update_auto_check_sub)) { updater.setAutoCheck(it) }
    SwitchRow(stringResource(R.string.update_wifi_download), wifi) { updater.setWifiDownload(it) }
    if (picking) {
        PickSheet(stringResource(R.string.update_channel), onDismiss = { picking = false }) {
            listOf(false to R.string.channel_stable_sub, true to R.string.channel_preview_sub).forEach { (one, sub) ->
                PickLine(name(one), on = preview == one, sub = stringResource(sub), subLines = 2) {
                    picking = false
                    updater.setPreview(one)
                }
            }
        }
    }
}

/** 设置 → 关于：版本、源代码、许可证（同电脑版）。 */
@Composable
private fun AboutSection(updater: Updater) {
    val context = LocalContext.current
    SectionLabel(stringResource(R.string.about))
    ValueRow(stringResource(R.string.version), updater.current)
    ValueRow(stringResource(R.string.source_code), "GitHub", icon = R.drawable.ic_external_link) { openUrl(context, Updater.SOURCE) }
    var license by remember { mutableStateOf(false) }
    ValueRow(stringResource(R.string.license), "GPL 3.0") { license = true }
    if (license) Sheet({ license = false }, stringResource(R.string.license), scroll = true) { SheetText(stringResource(R.string.license_text)) }
}

/** 设置：显示、通知、安全、此手机（名称、密钥指纹）、更新、关于。 */
@Composable
fun SettingsScreen(app: Kuai, core: Core, updater: Updater, notifier: Notifier, onUpdate: () -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    var name by remember { mutableStateOf("") }
    var fingerprint by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        name = call { core.phoneName() }.getOrDefault("")
        fingerprint = call { core.keyFingerprint() }.getOrDefault("")
    }
    Page(head = { TopBar(stringResource(R.string.settings), onBack) }) { pad ->
        Rolling(pad) {
            DisplaySection(app)
            NotifySection(notifier)
            SecuritySection(app)
            SectionLabel(stringResource(R.string.this_phone))
            if (name.isNotEmpty()) Field(stringResource(R.string.name), name)
            Field(stringResource(R.string.key_fingerprint), fingerprint.ifEmpty { "—" }, mono = true, note = stringResource(R.string.key_in_keystore))
            UpdateSection(updater, onUpdate)
            AboutSection(updater)
        }
    }
}
