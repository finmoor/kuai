package io.github.finmoor.kuai.ui

import android.Manifest
import android.app.LocaleManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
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
import io.github.finmoor.kuai.front.RunnerMark
import io.github.finmoor.kuai.front.ViewTab
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 在后台线程调核心，出错交给 `onError`。 */
internal suspend fun <T> call(block: () -> T): Result<T> = withContext(Dispatchers.IO) { runCatching(block) }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Sheet(onDismiss: () -> Unit, color: Color = kuai.raised, content: @Composable ColumnScope.() -> Unit) {
    val p = kuai
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = color,
        scrimColor = p.scrim,
        shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
        dragHandle = {
            Box(
                Modifier
                    .padding(top = 10.dp, bottom = 2.dp)
                    .width(36.dp)
                    .height(4.dp)
                    .background(p.line, RoundedCornerShape(2.dp)),
            )
        },
    ) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp)) { content() }
    }
}

/** 菜单里的一行。`trail`：行尾的小字；`busy`：正在做，行尾转圈；`onLong`：长按；`lead`：不画 `icon`，画这个（插件自己的
 * 图标）。 */
@Composable
internal fun MenuRow(
    icon: Int,
    text: String,
    lead: (@Composable () -> Unit)? = null,
    danger: Boolean = false,
    checked: Boolean = false,
    trail: String = "",
    busy: Boolean = false,
    onLong: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    val p = kuai
    val color = if (danger) p.red else p.fg
    Row(
        Modifier.fillMaxWidth().heightIn(min = 54.dp).combinedClickable(onLongClick = onLong, onClick = onClick).padding(horizontal = 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        if (lead != null) lead() else Ico(icon, color, size = 22.dp)
        Text(text, color = color, fontSize = 16.sp, modifier = Modifier.weight(1f))
        if (trail.isNotEmpty()) Text(trail, color = p.mute, fontSize = 12.5.sp, maxLines = 1)
        if (busy) Spinner(18.dp)
        if (checked) Ico(R.drawable.ic_check, p.accText, size = 20.dp)
    }
}

/** 菜单里两组之间的分隔线（同电脑版右键菜单的分组）。 */
@Composable
internal fun MenuSep() {
    Box(Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 6.dp).height(1.dp).background(kuai.line))
}

/** 确认框：标题、正文、确认的按钮（[danger] 时是危险的红色）。 */
@Composable
internal fun Confirm(title: String, body: String, action: String, danger: Boolean = true, onDismiss: () -> Unit, onConfirm: () -> Unit) {
    val p = kuai
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = p.raised,
        title = { Text(title, color = p.fg, fontSize = 18.sp) },
        // 启用插件的那一问很长：放不下就滚
        text = { Text(body, color = p.mute, fontSize = 15.sp, modifier = Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = { TextButton(onClick = onConfirm) { Text(action, color = if (danger) p.red else p.accText) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel), color = p.fg) } },
    )
}

@Composable
internal fun ErrorLine(text: String?) {
    if (text.isNullOrEmpty()) return
    Text(text, color = kuai.red, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 18.dp, vertical = 6.dp))
}

/** 会话的「⋯」：在此对话中搜索（看着对话时），浏览文件（给了 `onBrowse` 时），查看改动（在仓库、目录里的），转交（连着对话的），导出对话（长按选
 * 格式），插件的面板（点了交给 `onPanel`）和命令，休眠或继续、不自动休眠（AI 会话）、归档、结束并删除。做完关掉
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
    onBrowse: (() -> Unit)? = null,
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
    Sheet(onDismiss) { Column(Modifier.verticalScroll(rememberScrollState())) {
        val a = actions
        if (runner != null) RunnerLine(core, host, runner)
        FindRow(find, onDismiss)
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
        if (panels.isNotEmpty() || commands.isNotEmpty()) {
            SectionLabel(stringResource(R.string.plugins))
            panels.forEach { one ->
                MenuRow(0, one.name, lead = { PluginIcon(one.icon, "panel", p.fg, 22.dp) }, trail = one.plugin) { onPanel(one) }
            }
            CommandRows(commands, sep = false, onDismiss = onDismiss) { CommandOn.Session(id) }
        }
        if (panels.isNotEmpty() || commands.isNotEmpty() || (a != null && (a.dir.isNotEmpty() || a.exports || a.handoff))) MenuSep()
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
    } }
    if (ending) {
        Confirm(
            title = stringResource(R.string.end_delete_title),
            body = stringResource(R.string.end_delete_body, title),
            action = stringResource(R.string.end_delete_short),
            onDismiss = { ending = false },
        ) {
            ending = false
            run({ core.endSession(host, id) }, gone = true)
        }
    }
}

/** 转交：选一个能开成对话的预设，在新会话中接着聊，开好了打开它。额度要问主机，先列出来再补上。 */
@Composable
private fun HandoffSheet(core: Core, host: String, id: String, onDismiss: () -> Unit, onOpen: (String) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    var choices by remember { mutableStateOf<List<HandoffChoice>>(emptyList()) }
    var busy by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(id) {
        call { core.handoffChoices(host, false) }.fold({ choices = it }, { error = it.reason() })
        call { core.handoffChoices(host, true) }.onSuccess { choices = it }
    }
    Sheet(onDismiss) {
        MenuTitle(stringResource(R.string.handoff_title))
        choices.forEach { choice ->
            MenuRow(toolIcon(choice.tool), choice.name, trail = choice.used, busy = busy == choice.id) {
                if (busy != null) return@MenuRow
                busy = choice.id
                error = null
                scope.launch {
                    call { core.handOff(host, id, choice.id) }.fold(onOpen) { error = it.reason() }
                    busy = null
                }
            }
        }
        Text(
            stringResource(R.string.handoff_note),
            color = p.mute,
            fontSize = 12.5.sp,
            modifier = Modifier.padding(horizontal = 18.dp, vertical = 6.dp),
        )
        ErrorLine(error)
    }
}

/** 顶栏：返回（`close` 时是关闭）和标题，下面可有一行小字。 */
@Composable
internal fun TopBar(title: String, onBack: () -> Unit, close: Boolean = false, sub: String = "") {
    val p = kuai
    val back = stringResource(if (close) R.string.close else R.string.back)
    val land = isLandscape()
    Row(
        Modifier.fillMaxWidth().height(if (land) 48.dp else 56.dp).padding(start = 4.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            Modifier.size(if (land) 44.dp else 48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(if (close) R.drawable.ic_x else R.drawable.ic_arrow_left, p.fg)
        }
        Column {
            Text(title, color = p.fg, fontSize = 18.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (sub.isNotEmpty()) Text(sub, color = p.mute, fontSize = 12.5.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** 一组的名称，右边可有一句（放不下的截断）。 */
@Composable
internal fun SectionLabel(text: String, trail: String = "") {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(text, color = p.mute, fontSize = 13.sp, fontWeight = FontWeight.Medium, modifier = Modifier.alignByBaseline())
        if (trail.isNotEmpty()) {
            Text(
                trail,
                color = p.mute,
                fontSize = 12.5.sp,
                textAlign = TextAlign.End,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).alignByBaseline(),
            )
        }
    }
}

@Composable
internal fun Group(content: @Composable () -> Unit) {
    Column(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .background(kuai.surf),
    ) { content() }
}

/** 一行「名称：值」，值长的折到下一行。 */
@Composable
internal fun Field(label: String, value: String, mono: Boolean = false, note: String? = null, color: Color? = null) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
        Text(label, color = p.mute, fontSize = 13.sp)
        Spacer(Modifier.height(3.dp))
        Text(value, color = color ?: p.fg, fontSize = if (mono) 14.sp else 15.5.sp, fontFamily = if (mono) FontFamily.Monospace else null)
        if (note != null) Text(note, color = p.mute, fontSize = 12.5.sp, modifier = Modifier.padding(top = 4.dp))
    }
}

/** 主机页：状态、占用（进「概览」，见 HostInfo.kt）、地址、账户、连接方式；连着时下面是「AI 程序」「插件」两行
 * （各进一页，见 Plugins.kt）。主机有这几项功能才有。
 * 电脑另有主机密钥和「移除主机…」；经它连接的主机由电脑核对主机密钥，在电脑版中管理。
 * `hub` 是电脑，`others` 是经它连接的主机有几台。 */
@Composable
fun HostScreen(
    core: Core,
    host: HostView,
    hub: HostView?,
    others: Int,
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
    var sub by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(host.id, host.status) { detail = call { core.hostDetail(host.id) }.getOrNull() }
    // 从那两页回来再读一遍（可能刚确认过）
    LaunchedEffect(host.id, host.status, sub) {
        if (sub != null) return@LaunchedEffect
        extras = call { core.hostExtras(host.id) }.getOrDefault(emptyList())
        waiting = if ("plugins" in extras) call { core.plugins(host.id).waiting }.getOrDefault(0u) else 0u
        notify = call { core.canNotify(host.id) }.getOrDefault(false)
    }
    val connected = host.status is HostStatus.Connected
    val load = rememberLoad(host.id, on = connected && "system" in extras && (sub == null || sub == "overview")) {
        core.watchHost(host.id, host.name, it)
    }
    when (sub) {
        "overview" -> return LoadScreen(stringResource(R.string.overview), host.name, connected, load) { sub = null }
        "programs" -> return ProgramsScreen(core, host.id) { sub = null }
        "plugins" -> return PluginsScreen(core, host.id) { sub = null }
        "notify" -> return NotifyScreen(core, host.id) { sub = null }
    }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(host.name, onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            val status = host.status
            val (dot, said, bad) = hostState(host)
            // 缺插件的：写缺什么，下面是去处理的按钮
            val fix = if (lacking(host, hub) && hub != null) rememberFix(core, hub.id, host) else null
            val word = fix?.text ?: said
            val route = detail?.let { d ->
                when {
                    !d.hub -> stringResource(R.string.route_hub, d.via)
                    d.jump.isEmpty() -> stringResource(R.string.route_direct)
                    status is HostStatus.Connected -> if (status.jump) stringResource(R.string.route_via, d.jump) else stringResource(R.string.route_direct)
                    else -> stringResource(R.string.route_auto, d.jump)
                }
            }
            val color = when {
                bad -> p.red
                status is HostStatus.Connected -> p.green
                else -> p.mute
            }
            Row(
                Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Box(Modifier.size(9.dp).background(dot, CircleShape))
                Text(word, color = color, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            }
            val note = when (status) {
                // 「kuaid 版本 · 线路 · 用时」：连得慢时看慢在哪
                is HostStatus.Connected -> detail?.let { d ->
                    listOfNotNull(d.kuaid.takeIf { it.isNotEmpty() }?.let { "kuaid $it" }, route, d.took.takeIf { it.isNotEmpty() })
                        .joinToString(" · ")
                        .takeIf { it.isNotEmpty() }
                }
                is HostStatus.Failed -> if (fix != null) fix.error else listOfNotNull(status.reason, lastConnected(host.connectedAt)).joinToString(" · ")
                is HostStatus.KeyChanged -> stringResource(R.string.key_changed_body)
                is HostStatus.Revoked -> stringResource(R.string.revoked_body)
                is HostStatus.Unavailable -> hub?.let { h ->
                    when (h.status) {
                        is HostStatus.Revoked -> stringResource(R.string.revoked_title, h.name)
                        is HostStatus.Failed, is HostStatus.KeyChanged -> stringResource(R.string.unreachable_title, h.name)
                        else -> stringResource(R.string.connecting_to, h.name)
                    }
                }
                else -> null
            }
            note?.let { Text(it, color = p.mute, fontSize = 13.5.sp, modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp)) }
            if (status is HostStatus.Revoked) {
                Box(Modifier.padding(start = 20.dp, top = 14.dp)) { PrimaryButton(stringResource(R.string.scan_qr), onScan) }
            }
            if (fix != null) {
                if (fix.button.isNotEmpty()) Box(Modifier.padding(start = 20.dp, top = 14.dp)) { PrimaryButton(fix.button, fix.act) }
            } else if (status is HostStatus.Failed || status is HostStatus.Idle) {
                val again = if (status is HostStatus.Idle || host.off) R.string.connect else R.string.reconnect
                Box(Modifier.padding(start = 20.dp, top = 14.dp)) { PrimaryButton(stringResource(again)) { core.reconnect(host.id) } }
            }
            if ("system" in extras) {
                val info by load.info.collectAsState()
                SectionLabel(stringResource(R.string.overview), info?.brief ?: "")
                Group { LoadCard(load) { sub = "overview" } }
            }
            val d = detail
            if (d != null) {
                SectionLabel(stringResource(R.string.connection))
                Group {
                    if (d.rows.isEmpty()) {
                        Field(stringResource(R.string.host_address), d.address, mono = true)
                        if (d.user.isNotEmpty()) Field(stringResource(R.string.user_name), d.user, mono = true)
                    }
                    d.rows.forEach { row -> Field(row.name, row.value, note = row.from.ifEmpty { null }?.let { stringResource(R.string.value_from, it) }) }
                    Field(stringResource(R.string.route), route ?: "")
                    if (d.hub) Field(stringResource(R.string.host_key), d.hostKey, mono = true)
                }
                val (programs, plugins) = listOf("programs" in extras, "plugins" in extras)
                if (programs || plugins || notify) {
                    SectionLabel(stringResource(R.string.this_host))
                    Group {
                        if (programs) ValueRow(stringResource(R.string.ai_programs), "") { sub = "programs" }
                        if (programs && plugins) RowLine()
                        if (plugins) {
                            // 等着确认的插件有几个（未确认、文件变了）
                            ValueRow(stringResource(R.string.plugins), if (waiting > 0u) waiting.toString() else "", valueColor = p.waitText) { sub = "plugins" }
                        }
                        if (notify) {
                            if (programs || plugins) RowLine()
                            ValueRow(stringResource(R.string.notify), "") { sub = "notify" }
                        }
                    }
                }
                if (d.hub) {
                    Spacer(Modifier.height(12.dp))
                    Group {
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable { removing = true }.padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(stringResource(R.string.remove_host_ellipsis), color = p.red, fontSize = 16.sp)
                        }
                    }
                } else {
                    Row(
                        Modifier.padding(start = 20.dp, end = 20.dp, top = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Ico(R.drawable.ic_monitor, p.mute, size = 16.dp)
                        val source = host.way.source
                        Text(
                            if (source.isEmpty()) stringResource(R.string.managed_on_hub, d.via) else stringResource(R.string.listed_by, source),
                            color = p.mute,
                            fontSize = 13.sp,
                        )
                    }
                }
                ErrorLine(error)
            }
        }
    }
    if (removing) {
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

/** 一行设置：名称（下面可有一句说明）、右边的值；能点的带箭头（[icon] 换成别的图标，如打开网页的）。 */
@Composable
internal fun ValueRow(
    title: String,
    value: String,
    sub: String? = null,
    valueColor: Color? = null,
    icon: Int? = null,
    onClick: (() -> Unit)? = null,
) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(start = 16.dp, end = 12.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, color = p.fg, fontSize = 15.5.sp)
            if (sub != null) Text(sub, color = p.mute, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
        if (value.isNotEmpty()) Text(value, color = valueColor ?: p.mute, fontSize = 14.5.sp, maxLines = 1)
        if (onClick != null) Ico(icon ?: R.drawable.ic_chevron_right, p.mute, size = if (icon != null) 17.dp else 18.dp)
    }
}

/** 一行开关：名称，下面可有一句说明；点整行切换。 */
@Composable
internal fun SwitchRow(title: String, on: Boolean, sub: String? = null, onChange: (Boolean) -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .toggleable(value = on, role = Role.Switch, onValueChange = onChange)
            .padding(start = 16.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, color = p.fg, fontSize = 15.5.sp)
            if (sub != null) Text(sub, color = p.mute, fontSize = 12.5.sp, lineHeight = 18.sp, modifier = Modifier.padding(top = 2.dp))
        }
        Toggle(on, title, onChange = null)
    }
}

/** 一组里两行之间的分隔线，从 `start` 开始。 */
@Composable
internal fun RowLine(start: Dp = 16.dp) {
    Box(Modifier.fillMaxWidth().padding(start = start).height(1.dp).background(kuai.line))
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
    Group {
        if (on && !allowed) {
            ValueRow(stringResource(R.string.notify_when), stringResource(R.string.notify_blocked), valueColor = p.red) {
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
            RowLine()
            if (unrestricted) {
                ValueRow(stringResource(R.string.background_run), stringResource(R.string.background_allowed))
            } else {
                ValueRow(
                    stringResource(R.string.background_run),
                    stringResource(R.string.background_limited),
                    sub = stringResource(R.string.background_limited_sub),
                    valueColor = p.waitText,
                ) { SystemSide.askUnrestricted(context) }
            }
        }
        RowLine()
        ValueRow(stringResource(R.string.notify_sound), "") { SystemSide.openNotificationSettings(context) }
    }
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
 * 设置 → 显示：外观（跟随系统、浅色、深色）、语言（Android 13 起点了打开系统里本应用的语言设置）、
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
    Group {
        ValueRow(stringResource(R.string.appearance), appearanceName(appearance)) { picking = true }
        RowLine()
        val perApp = Build.VERSION.SDK_INT >= 33
        ValueRow(
            stringResource(R.string.language),
            appLanguage(context) ?: stringResource(R.string.follow_system),
            onClick = if (perApp) ({ SystemSide.openLanguageSettings(context) }) else null,
        )
        RowLine()
        Row(
            Modifier.fillMaxWidth().heightIn(min = 54.dp).padding(start = 16.dp, end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(stringResource(R.string.term_font_size), color = p.fg, fontSize = 15.5.sp, modifier = Modifier.weight(1f))
            fun step(by: Float) {
                font = (font.roundToInt() + by).coerceIn(Kuai.TERM_FONT_MIN, Kuai.TERM_FONT_MAX)
                app.setTermFont(font)
            }
            StepButton("−", stringResource(R.string.smaller), enabled = font > Kuai.TERM_FONT_MIN) { step(-1f) }
            Text(
                font.roundToInt().toString(),
                color = p.fg,
                fontSize = 15.5.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(min = 36.dp),
            )
            StepButton("+", stringResource(R.string.larger), enabled = font < Kuai.TERM_FONT_MAX) { step(1f) }
        }
        RowLine()
        ValueRow(stringResource(R.string.session_show), showName(show), sub = stringResource(R.string.session_show_sub)) { pickingShow = true }
        RowLine()
        SwitchRow(stringResource(R.string.keep_screen_on), keepOn, sub = stringResource(R.string.keep_screen_on_sub)) { app.setKeepOn(it) }
    }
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

/** 加减字号的圆钮：48 见方的触区。 */
@Composable
private fun StepButton(text: String, label: String, enabled: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .size(48.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (enabled) p.fg else p.mute.copy(alpha = 0.5f), fontSize = 20.sp)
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
    Group {
        SwitchRow(stringResource(R.string.app_lock), on, sub = stringResource(R.string.app_lock_sub)) { want ->
            error = null
            if (want) verify(title) else app.setLock(false)
        }
        if (on) {
            RowLine()
            ValueRow(stringResource(R.string.lock_after), lockAfterName(after)) { picking = true }
        }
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
    Group {
        UpdateCheckRow(updater, onUpdate)
        RowLine()
        ValueRow(stringResource(R.string.update_channel), name(preview)) { picking = true }
        RowLine()
        SwitchRow(stringResource(R.string.update_auto_check), auto, sub = stringResource(R.string.update_auto_check_sub)) { updater.setAutoCheck(it) }
        RowLine()
        SwitchRow(stringResource(R.string.update_wifi_download), wifi) { updater.setWifiDownload(it) }
    }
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
    val p = kuai
    val context = LocalContext.current
    SectionLabel(stringResource(R.string.about))
    Group {
        ValueRow(stringResource(R.string.version), updater.current)
        RowLine()
        ValueRow(stringResource(R.string.source_code), "GitHub", icon = R.drawable.ic_external_link) { openUrl(context, Updater.SOURCE) }
        RowLine()
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
            Text(stringResource(R.string.license), color = p.fg, fontSize = 15.5.sp)
            Text(
                stringResource(R.string.license_text),
                color = p.mute,
                fontSize = 12.5.sp,
                lineHeight = 18.sp,
                modifier = Modifier.padding(top = 2.dp),
            )
        }
    }
}

/** 设置：显示、通知、安全、此手机（名称、密钥指纹）、更新、关于。 */
@Composable
fun SettingsScreen(app: Kuai, core: Core, updater: Updater, notifier: Notifier, onUpdate: () -> Unit, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    var name by remember { mutableStateOf("") }
    var fingerprint by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        name = call { core.phoneName() }.getOrDefault("")
        fingerprint = call { core.keyFingerprint() }.getOrDefault("")
    }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(stringResource(R.string.settings), onBack)
        // 横屏时内容限宽居中，滑动仍是整个宽度
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState())) {
            Column(Modifier.wide()) {
                DisplaySection(app)
                NotifySection(notifier)
                SecuritySection(app)
                SectionLabel(stringResource(R.string.this_phone))
                Group {
                    if (name.isNotEmpty()) Field(stringResource(R.string.name), name)
                    Field(
                        stringResource(R.string.key_fingerprint),
                        fingerprint.ifEmpty { "—" },
                        mono = true,
                        note = stringResource(R.string.key_in_keystore),
                    )
                }
                UpdateSection(updater, onUpdate)
                AboutSection(updater)
                Spacer(Modifier.navigationBarsPadding().height(24.dp))
            }
        }
    }
}
