package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostLoad
import io.github.finmoor.kuai.core.HostSource
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.LoadsListener
import io.github.finmoor.kuai.front.InfoView
import io.github.finmoor.kuai.front.RemoteLack
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow

/** 主机：最上面是当前这台的占用，点开看全部；别的一行一台，点了切换，点右边的占用图标、按住都是看那台。插件自动列出的
 * 一个来源（[sources]）一段。主机在电脑版中添加、移除、停用：停用了的不列（当前这台除外）。 */
@Composable
fun HostSheet(
    core: Core,
    all: List<HostView>,
    sources: List<HostSource>,
    current: String?,
    onPick: (String) -> Unit,
    onInfo: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val hosts = all.filter { it.id == current || it.status !is HostStatus.Disabled }
    val hub = hosts.firstOrNull { it.hub }
    val me = hosts.firstOrNull { it.id == current }
    val others = hosts.filter { it != me && it.way.sourceId.isEmpty() }
    val loads = rememberLoads(core, on = hub?.status is HostStatus.Connected && hosts.size > 1)
    var setting by remember { mutableStateOf<HostSource?>(null) }
    val line = @Composable { host: HostView -> HostLine(host, hub, loads[host.id], onInfo = { onInfo(host.id) }) { onPick(host.id) } }
    Sheet(onDismiss, stringResource(R.string.hosts), scroll = true) {
        if (me != null) Current(core, me) { onInfo(me.id) }
        if (me != null && hosts.size > 1) MenuSep()
        others.forEach { line(it) }
        sources.forEach { source ->
            SourceHead(source, on = hub?.status is HostStatus.Connected) { setting = source }
            hosts.filter { it != me && it.way.sourceId == source.id }.forEach { line(it) }
        }
        if (hub != null) {
            Text(
                stringResource(R.string.hosts_synced, hub.name),
                color = kuai.mute,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                modifier = Modifier.padding(start = EDGE, end = EDGE, top = 14.dp),
            )
        }
    }
    // 来源、插件都在电脑上
    setting?.let { source -> if (hub != null) SourceSettings(core, hub.id, source.id) { setting = null } }
}

/** 各台主机的占用：弹层开着、App 在前台时读着。 */
@Composable
private fun rememberLoads(core: Core, on: Boolean): Map<String, InfoView> {
    val feed = remember { MutableStateFlow<Map<String, InfoView>>(emptyMap()) }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(core, on) {
        if (!on) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            val watch = core.watchHosts(object : LoadsListener {
                override fun changed(loads: List<HostLoad>) {
                    feed.value = loads.associate { it.id to it.info }
                }
            })
            try {
                awaitCancellation()
            } finally {
                watch.stop()
            }
        }
    }
    return feed.collectAsState().value
}

/** 会话菜单里的「主机」：名称、占用图标，点了进主机页。 */
@Composable
internal fun HostLine(core: Core, host: HostView, onClick: () -> Unit) {
    val feed = rememberLoad(host.id, on = hasLoad(core, host)) { core.watchHost(host.id, host.name, it) }
    val load = feed.info.collectAsState().value
    RowItem(stringResource(R.string.host), icon = R.drawable.ic_monitor, onClick = onClick) {
        Tail(host.name)
        if (load != null) LoadBars(load.cpu?.toInt(), load.mem.percent?.toInt(), load.disk?.percent?.toInt(), load.mem.high, load.disk?.high == true)
    }
}

/** 连着、主机上的 kuaid 读得出占用。 */
@Composable
private fun hasLoad(core: Core, host: HostView): Boolean {
    val connected = host.status is HostStatus.Connected
    var can by remember(host.id) { mutableStateOf(false) }
    LaunchedEffect(host.id, connected) { can = connected && "system" in call { core.hostExtras(host.id) }.getOrDefault(emptyList()) }
    return can
}

/** 当前这台：名称、系统，各项占用一项一行；点了看全部。没连着的写状态。 */
@Composable
private fun Current(core: Core, host: HostView, onClick: () -> Unit) {
    val p = kuai
    val connected = host.status is HostStatus.Connected
    val system = hasLoad(core, host)
    val feed = rememberLoad(host.id, on = system) { core.watchHost(host.id, host.name, it) }
    val info by feed.info.collectAsState()
    val (said, bad) = hostState(host)
    Column(Modifier.fillMaxWidth().rowTap(onClick = onClick).padding(start = EDGE, end = EDGE, top = 6.dp, bottom = 12.dp)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 34.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(host.name, color = p.fg, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Text(
                if (connected) info?.brief.orEmpty() else said,
                color = if (bad) p.bad else p.mute,
                fontSize = 13.5.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.atMost(0.62f),
            )
            Ico(R.drawable.ic_chevron_right, p.dim, 16.dp)
        }
        if (system) LoadLines(info)
    }
}

/** 各项占用一项一行；还没读到的先占着地方，不然下面的会跳一下。 */
@Composable
internal fun LoadLines(info: InfoView?) {
    val gpu = info?.gpus?.firstOrNull()
    val names = listOf("CPU", stringResource(R.string.memory), stringResource(R.string.disk)) + listOfNotNull(gpu?.let { stringResource(R.string.gpu) })
    val measurer = rememberTextMeasurer()
    val style = LocalTextStyle.current.copy(fontSize = 15.sp)
    // 名称一列按最长的那个：英文、大字号也对得齐
    val density = LocalDensity.current
    fun widest(texts: List<String>, style: TextStyle) = with(density) { texts.maxOf { measurer.measure(it, style, maxLines = 1).size.width }.toDp() + 1.dp }
    val wide = widest(names, style)
    val sizes = listOf(info?.cores.orEmpty(), info?.mem?.pair.orEmpty(), info?.disk?.pair.orEmpty())
    val last = widest(sizes, style.copy(fontSize = 13.5.sp, fontFeatureSettings = "tnum")).coerceIn(76.dp, 140.dp)
    Column {
        LoadLine(names[0], info?.cpu, false, kuai.cpu, sizes[0], wide, last)
        LoadLine(names[1], info?.mem?.percent, info?.mem?.high == true, kuai.mem, sizes[1], wide, last)
        LoadLine(names[2], info?.disk?.percent, info?.disk?.high == true, kuai.disk, sizes[2], wide, last)
        if (gpu != null) LoadLine(names[3], gpu.percent, false, kuai.gpu, gpu.temp, wide, last)
    }
}

/** 一项占用：名称、横条、百分比、用了多少。 */
@Composable
private fun LoadLine(name: String, part: UInt?, high: Boolean, color: Color, size: String, wide: Dp, last: Dp) {
    val p = kuai
    val digits = TextStyle(fontFeatureSettings = "tnum")
    Row(
        Modifier.fillMaxWidth().heightIn(min = 32.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(name, color = p.mute, fontSize = 15.sp, lineHeight = 22.sp, maxLines = 1, modifier = Modifier.width(wide))
        UsedBar(part?.toInt(), if (high) p.wdot else color, Modifier.weight(1f))
        Text(
            if (part == null) "—" else "$part%",
            color = if (high) p.wait else p.fg,
            fontSize = 15.sp,
            lineHeight = 22.sp,
            textAlign = TextAlign.End,
            maxLines = 1,
            style = digits,
            modifier = Modifier.widthIn(min = 40.dp),
        )
        Text(
            size,
            color = p.mute,
            fontSize = 13.5.sp,
            textAlign = TextAlign.End,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            style = digits,
            modifier = Modifier.width(last),
        )
    }
}

/** 自动列出的一段的标题，右边是来源的设置；没列成、一台也没有的下面写一句。 */
@Composable
private fun SourceHead(source: HostSource, on: Boolean, onSettings: () -> Unit) {
    SectionLabel(source.name, stringResource(R.string.auto_listed)) {
        RoundButton(R.drawable.ic_settings, stringResource(R.string.source_settings), Modifier.offset(x = 9.dp), Round.BARE, 36.dp, 18.dp, enabled = on, onClick = onSettings)
    }
    if (source.note.isNotEmpty()) Lead(source.note)
}

/** 状态的字、是不是出错了。缺插件的写缺哪个，来源说没开着的写「离线」。 */
@Composable
fun hostState(host: HostView): Pair<String, Boolean> {
    val status = host.status
    val still = status is HostStatus.Idle || status is HostStatus.Failed
    // 缺插件的隔一阵自己再试一次，那一下不闪成「正在连接」
    if ((still || status is HostStatus.Connecting) && host.way.missing.isNotEmpty()) {
        return stringResource(R.string.need_plugin, host.way.missing) to true
    }
    // 在连的、连上了的照实写：来源的消息可能晚一步
    if (still && host.off) return stringResource(R.string.offline) to false
    return when (status) {
        is HostStatus.Connected -> stringResource(R.string.host_connected) to false
        is HostStatus.Failed -> stringResource(R.string.host_unreachable) to true
        is HostStatus.Closed -> stringResource(R.string.daemon_off) to false
        is HostStatus.KeyChanged -> stringResource(R.string.host_key_changed) to true
        is HostStatus.Revoked -> stringResource(R.string.host_revoked) to true
        is HostStatus.Disabled -> stringResource(R.string.host_disabled) to false
        is HostStatus.Idle -> stringResource(R.string.not_connected) to false
        is HostStatus.Unavailable -> stringResource(R.string.host_unavailable) to false
        is HostStatus.Connecting -> stringResource(R.string.host_connecting) to false
    }
}

/** 接入它要的插件电脑上没有、停用了。 */
internal fun lacking(host: HostView, hub: HostView?) =
    host.way.missing.isNotEmpty() && host.status !is HostStatus.Connected && hub?.status is HostStatus.Connected

/** 缺插件的主机写的话，和去处理的按钮（没有能做的是空的）。 */
internal class HostFix(val text: String, val button: String, val error: String?, val act: () -> Unit)

/** [host] 缺的插件怎么办：插件装在电脑（[hub]）上。 */
@Composable
internal fun rememberFix(core: Core, hub: String, host: HostView): HostFix {
    val name = host.way.missing
    var lack by remember(host.id) { mutableStateOf<RemoteLack?>(null) }
    var mending by remember(host.id) { mutableStateOf(false) }
    var error by remember(host.id) { mutableStateOf<String?>(null) }
    var round by remember(host.id) { mutableIntStateOf(0) }
    LaunchedEffect(host.id, name, round) { lack = call { core.hostLack(host.id) }.getOrNull() }
    val now = lack
    if (mending && now != null) {
        MendPlugin(core, hub, name, now.action) {
            mending = false
            error = it
            round++
        }
    }
    val text = now?.text.orEmpty().ifEmpty { stringResource(R.string.need_plugin, name) }
    return HostFix(text, now?.button.orEmpty(), error) {
        error = null
        mending = true
    }
}

/** 主机的图标：电脑、照接入方式的；缺插件的是断开的插头。 */
@Composable
internal fun HostIcon(host: HostView, tint: Color, size: Dp) {
    when {
        host.hub -> Ico(R.drawable.ic_monitor, tint, size)
        host.way.missing.isNotEmpty() -> Ico(R.drawable.ic_unplug, tint, size)
        host.way.id.isEmpty() -> Ico(R.drawable.ic_server, tint, size)
        else -> PluginIcon(host.way.icon, "reach", tint, size)
    }
}

/** 一行主机：名称、后面一个点（要处理的琥珀，有新回复的蓝），右边是它的占用；没连着的画为什么。`hub` 是电脑。 */
@Composable
private fun HostLine(host: HostView, hub: HostView?, load: InfoView?, onInfo: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val status = host.status
    val (words, bad) = hostState(host)
    val live = status is HostStatus.Connected || status is HostStatus.Connecting
    val cut = !host.hub && hub != null && !live
    RowItem(
        host.name,
        off = cut || bad,
        onLong = onInfo,
        onClick = onClick,
        beside = when {
            host.waiting > 0u -> ({ Dot(p.wdot, stringResource(R.string.waiting_count, host.waiting.toInt()), modifier = Modifier.padding(start = 10.dp)) })
            host.unread > 0u -> ({
                Dot(p.ndot, pluralStringResource(R.plurals.new_replies, host.unread.toInt(), host.unread.toInt()), modifier = Modifier.padding(start = 10.dp))
            })
            else -> null
        },
    ) {
        // 连不上、停用的只看图标；要人处理的（缺插件、主机密钥变了）写出来
        if (bad && (status !is HostStatus.Failed || host.way.missing.isNotEmpty())) Tail(words, p.bad)
        val label = stringResource(R.string.host_info) + " · " + words
        Box(Modifier.offset(x = 9.dp).tap(label, onClick = onInfo).size(36.dp, 44.dp), contentAlignment = Alignment.Center) {
            when {
                status is HostStatus.Connecting && host.way.missing.isEmpty() -> Sticks(20.dp)
                load != null && live -> LoadBars(load.cpu?.toInt(), load.mem.percent?.toInt(), load.disk?.percent?.toInt(), load.mem.high, load.disk?.high == true)
                bad -> Ico(R.drawable.ic_cloud_off, p.bad, 18.dp)
                !live -> Ico(R.drawable.ic_power, p.dim, 18.dp)
                else -> Ico(R.drawable.ic_info, p.dim, 18.dp)
            }
        }
    }
}
