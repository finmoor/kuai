package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.Updater
import io.github.finmoor.kuai.core.ArchivedRow
import io.github.finmoor.kuai.core.ChangedView
import io.github.finmoor.kuai.core.GroupKind
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.RowState
import io.github.finmoor.kuai.core.SessionGroup
import io.github.finmoor.kuai.core.SessionRow
import io.github.finmoor.kuai.core.Tool
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter

@Composable
fun App(app: Kuai) {
    val loaded by app.board.hosts.collectAsState()
    // 核心还在启动：先只画底色
    val hosts = loaded ?: run {
        Box(Modifier.fillMaxSize().background(kuai.bg))
        return
    }
    val sessions by app.board.sessions.collectAsState()
    val tasks by app.board.tasks.collectAsState()
    val sshPages by app.board.ssh.collectAsState()
    val prompts by app.board.prompts.collectAsState()
    val picked by app.current.collectAsState()
    val host = hosts.firstOrNull { it.id == picked } ?: hosts.firstOrNull()
    // 手机登录的电脑：别的主机都经它连接
    val hub = hosts.firstOrNull { it.hub }
    var sheet by remember { mutableStateOf(false) }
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
    // 点开的那条归档
    var archived by remember { mutableStateOf<ArchivedRow?>(null) }
    // 会话的「查看改动」开着：哪台主机、哪个目录、仓库的名字，点开的文件
    var changesHost by rememberSaveable { mutableStateOf<String?>(null) }
    var changesDir by rememberSaveable { mutableStateOf<String?>(null) }
    var changesName by rememberSaveable { mutableStateOf("") }
    var diffFile by remember { mutableStateOf<ChangedView?>(null) }
    // 定时任务页开着（哪台主机），点开的任务、运行
    var tasksOn by rememberSaveable { mutableStateOf<String?>(null) }
    var taskOpen by rememberSaveable { mutableStateOf<String?>(null) }
    var runOpen by rememberSaveable { mutableStateOf<String?>(null) }
    // 首页在 SSH 标签；添加主机页开着（在哪台主机上、搜索框带过来的地址）；打开着的 SSH 终端
    var sshTab by rememberSaveable { mutableStateOf(false) }
    var sshAddOn by rememberSaveable { mutableStateOf<String?>(null) }
    var sshPrefill by rememberSaveable { mutableStateOf("") }
    var sshTermHost by rememberSaveable { mutableStateOf<String?>(null) }
    var sshTermId by rememberSaveable { mutableStateOf<String?>(null) }
    val core = app.core
    Box(Modifier.fillMaxSize().background(kuai.bg)) {
        val id = openId
        when {
            pairing && core != null -> PairScreen(app) { pairing = false }
            settings && core != null -> SettingsScreen(core, app.updater) { settings = false }
            host == null -> NoHosts(app.updater, legacy = core?.legacyHosts() == true) { pairing = true }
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
                    ChangesScreen(core, host.id, dir, changesName, onBack = { changesDir = null }) { diffFile = it }
                }
            }
            core != null && id != null && openHost == host.id -> SessionScreen(
                core,
                host,
                id,
                sessions[host.id],
                onChanges = { dir, name ->
                    changesHost = host.id
                    changesDir = dir
                    changesName = name
                    diffFile = null
                },
            ) {
                openId = null
            }
            core != null && newOn == host.id -> NewSessionScreen(
                core,
                host,
                onClose = { newOn = null },
                onStarted = {
                    newOn = null
                    openHost = host.id
                    openId = it
                },
            )
            core != null && tasksOn == host.id -> {
                val list = tasks[host.id]
                val task = list?.firstOrNull { it.id == taskOpen }
                val run = task?.runs?.firstOrNull { it.id == runOpen }
                when {
                    task != null && run != null -> RunScreen(core, host, task, run) { runOpen = null }
                    task != null -> TaskScreen(core, host, task, onBack = { taskOpen = null }) { runOpen = it.id }
                    else -> TasksScreen(core, host, list, onBack = { tasksOn = null }) {
                        taskOpen = it
                        runOpen = null
                    }
                }
            }
            core != null && sshAddOn == host.id -> SshAddScreen(
                core,
                host,
                sshPages[host.id],
                sshPrefill,
                onClose = { sshAddOn = null },
            ) {
                sshAddOn = null
                sshTermHost = host.id
                sshTermId = it
            }
            core != null && sshTermId != null && sshTermHost == host.id -> SshTermScreen(
                core,
                host,
                sshTermId!!,
                sshPages[host.id],
                onSwitch = { sshTermId = it },
            ) {
                sshTermId = null
            }
            else -> Home(
                host = host,
                hub = hub,
                updater = app.updater,
                ssh = sshTab,
                onTab = { sshTab = it },
                sshContent = core?.let { c ->
                    { modifier ->
                        SshHome(
                            c,
                            host,
                            sshPages[host.id],
                            modifier,
                            onTerm = {
                                sshTermHost = host.id
                                sshTermId = it
                            },
                            onAdd = {
                                sshPrefill = it
                                sshAddOn = host.id
                            },
                        )
                    }
                },
                others = hosts.any { it.id != host.id && it.waiting > 0u },
                groups = sessions[host.id],
                unseenRuns = tasks[host.id]?.sumOf { it.unseen.toInt() } ?: 0,
                onTasks = {
                    tasksOn = host.id
                    taskOpen = null
                    runOpen = null
                },
                onHosts = { sheet = true },
                onReconnect = { app.core?.reconnect(it) },
                onScan = { pairing = true },
                onOpen = {
                    openHost = host.id
                    openId = it
                },
                onNew = { newOn = host.id },
                onArchived = { archived = it },
                onHostInfo = { hostPage = host.id },
                onSettings = { settings = true },
            )
        }
        val row = archived
        if (row != null && core != null && host != null) {
            ArchiveSheet(
                core,
                host.id,
                row,
                onDismiss = { archived = null },
                onOpen = {
                    archived = null
                    openHost = host.id
                    openId = it
                },
            )
        }
        // kuaid 替 ssh 问的话（主机密钥、密码）：一次一个，先来的先问
        val prompt = prompts.firstOrNull()
        if (prompt != null && core != null) {
            PromptDialog(prompt, host?.name ?: "") { app.board.answer(core, prompt.id, it) }
        }
        if (sheet) {
            HostSheet(
                hosts = hosts,
                current = host?.id,
                onPick = {
                    app.select(it)
                    sheet = false
                },
                onInfo = {
                    sheet = false
                    hostPage = it
                },
                onDismiss = { sheet = false },
            )
        }
    }
}

/** 还没有主机。`legacy`：存着旧版逐台添加的主机，要在电脑上移除此手机后重新添加。 */
@Composable
private fun NoHosts(updater: Updater, legacy: Boolean, onScan: () -> Unit) {
    Column(Modifier.fillMaxSize().statusBarsPadding()) {
        UpdateCard(updater, home = true, modifier = Modifier.padding(top = 12.dp))
        Empty(
            icon = R.drawable.ic_monitor,
            title = stringResource(R.string.no_hosts),
            body = stringResource(if (legacy) R.string.legacy_hosts_body else R.string.no_hosts_body),
            action = stringResource(R.string.scan_qr),
            onAction = onScan,
        )
    }
}

/** 电脑连不上、此手机的公钥被移除时的提示（电脑和经它连接的主机共用）。 */
@Composable
private fun HubDown(hub: HostView, onReconnect: (String) -> Unit, onScan: () -> Unit, onHostInfo: () -> Unit) {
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
            action = stringResource(R.string.host_info),
            onAction = onHostInfo,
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
    ssh: Boolean,
    onTab: (Boolean) -> Unit,
    sshContent: (@Composable (Modifier) -> Unit)?,
    others: Boolean,
    groups: List<SessionGroup>?,
    unseenRuns: Int,
    onTasks: () -> Unit,
    onHosts: () -> Unit,
    onReconnect: (String) -> Unit,
    onScan: () -> Unit,
    onOpen: (String) -> Unit,
    onNew: () -> Unit,
    onArchived: (ArchivedRow) -> Unit,
    onHostInfo: () -> Unit,
    onSettings: () -> Unit,
) {
    val p = kuai
    val open = remember { mutableStateMapOf<String, Boolean>() }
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
            HostButton(host.name, host.hub, others, onHosts)
            Spacer(Modifier.weight(1f))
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
        val tabs = connected && sshContent != null
        if (tabs) HomeTabs(ssh, onTab)
        // SSH 标签下按返回先回到会话
        BackHandler(enabled = tabs && ssh) { onTab(false) }
        UpdateCard(updater, home = true)
        when {
            tabs && ssh -> sshContent!!(Modifier.weight(1f))
            // 重连时先显示上次的列表
            groups != null && (connected || status is HostStatus.Connecting) -> Box(Modifier.weight(1f)) {
                Column {
                    if (!connected) Banner(stringResource(R.string.connecting_to, host.name))
                    Sessions(groups, open, onOpen, onArchived) { TasksLine(unseenRuns, onTasks) }
                }
                if (connected) NewButton(Modifier.align(Alignment.BottomEnd), onClick = onNew)
            }
            status is HostStatus.Connecting || connected -> Connecting(host.name)
            // 电脑连不上：它自己和经它连接的主机都显示电脑的情况
            hub != null && (host.hub || status is HostStatus.Unavailable) &&
                hub.status !is HostStatus.Connected -> HubDown(hub, onReconnect, onScan, onHostInfo)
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

@Composable
private fun lastConnected(at: ULong): String? =
    if (at == 0uL) null else stringResource(R.string.last_connected, whenText(at))

@Composable
private fun HostButton(name: String, hub: Boolean, others: Boolean, onClick: () -> Unit) {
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
            Ico(if (hub) R.drawable.ic_monitor else R.drawable.ic_server, p.accText, size = 20.dp)
            Text(
                name,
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

@Composable
private fun Sessions(
    groups: List<SessionGroup>,
    open: MutableMap<String, Boolean>,
    onOpen: (String) -> Unit,
    onArchived: (ArchivedRow) -> Unit,
    header: @Composable () -> Unit,
) {
    val p = kuai
    if (groups.isEmpty()) {
        Column {
            header()
            Text(
                stringResource(R.string.no_sessions),
                color = p.mute,
                fontSize = 14.5.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
            )
        }
        return
    }
    LazyColumn(Modifier.fillMaxSize()) {
        item(key = "header") { header() }
        items(groups, key = { it.kind.name + it.key }) { group ->
            GroupHeader(group)
            Column(
                Modifier
                    .padding(horizontal = 12.dp)
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(20.dp))
                    .background(p.surf),
            ) {
                group.sessions.forEachIndexed { i, row ->
                    if (i > 0) Divider(66.dp)
                    SessionLine(row) { onOpen(row.id) }
                }
                if (group.archived.isNotEmpty()) {
                    val key = group.kind.name + group.key
                    val unfolded = open[key] == true
                    if (group.sessions.isNotEmpty()) Divider(16.dp)
                    ArchiveFold(group.archived.size, unfolded) { open[key] = !unfolded }
                    if (unfolded) {
                        group.archived.forEach { row ->
                            Divider(66.dp)
                            ArchivedLine(row) { onArchived(row) }
                        }
                    }
                }
            }
        }
        item { Spacer(Modifier.height(96.dp).navigationBarsPadding()) }
    }
}

@Composable
private fun Divider(inset: androidx.compose.ui.unit.Dp) {
    Box(Modifier.fillMaxWidth().padding(start = inset).height(1.dp).background(kuai.line))
}

@Composable
private fun GroupHeader(group: SessionGroup) {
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
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 20.dp, bottom = 8.dp),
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
    }
}

@Composable
private fun SessionLine(row: SessionRow, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 66.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ToolTile(row.tool, row.state, terminal = !row.chat && row.tool != Tool.SHELL)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.title,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = if (row.state == RowState.WAITING) FontWeight.SemiBold else FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.size(8.dp))
                StateText(row)
            }
            if (row.preview.isNotEmpty()) {
                Text(
                    row.preview,
                    color = p.mute,
                    fontSize = 13.5.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun StateText(row: SessionRow) {
    val p = kuai
    when (row.state) {
        RowState.WAITING -> Text(
            row.status,
            color = p.waitText,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            modifier = Modifier
                .clip(RoundedCornerShape(999.dp))
                .background(p.waitBg)
                .padding(horizontal = 9.dp, vertical = 2.dp),
        )
        RowState.RUNNING -> Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Pulse(p.accText)
            Text(row.status, color = p.accText, fontSize = 12.5.sp, maxLines = 1)
        }
        RowState.ASLEEP, RowState.WAKING -> Text(row.status, color = p.dim, fontSize = 12.5.sp, maxLines = 1)
        else -> Text(row.status, color = p.mute, fontSize = 12.5.sp, maxLines = 1)
    }
}

@Composable
private fun ArchiveFold(count: Int, open: Boolean, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 42.dp)
            .clickable(onClick = onClick)
            .padding(start = 18.dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_archive, p.mute, size = 16.dp)
        Text(stringResource(R.string.archived_count, count), color = p.mute, fontSize = 13.sp)
        Ico(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 16.dp)
    }
}

@Composable
private fun ArchivedLine(row: ArchivedRow, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 58.dp)
            .clickable(onClick = onClick)
            .padding(start = 18.dp, end = 14.dp, top = 9.dp, bottom = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        ToolTile(row.tool, null, terminal = !row.chat && row.tool != Tool.SHELL, radius = 10.dp)
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    row.title,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.size(8.dp))
                Text(whenText(row.ended), color = p.mute, fontSize = 12.5.sp, maxLines = 1)
            }
            if (row.reason.isNotEmpty()) {
                Text(row.reason, color = p.mute, fontSize = 13.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

/** 时刻写短：今天的写时分，昨天的写「昨天 时分」，更早的写月日。 */
@Composable
fun whenText(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val today = LocalDate.now()
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return when (at.toLocalDate()) {
        today -> time
        today.minusDays(1) -> stringResource(R.string.yesterday_at, time)
        else -> at.format(DateTimeFormatter.ofPattern("MM-dd"))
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
