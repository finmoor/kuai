package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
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
import io.github.finmoor.kuai.front.RollView
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow

/** 切换主机：一台一张，点了切换；当前这台打勾、写着占用，点了看全部。点右边的占用图标、按住都是看那台。插件自动列出的一个
 * 来源（[sources]）一段。停用了的不列（当前这台除外）。最后是「添加主机」：加进电脑的名单（[roll]）。 */
@Composable
fun HostSheet(
    core: Core,
    all: List<HostView>,
    sources: List<HostSource>,
    current: String?,
    roll: RollView?,
    onPick: (String) -> Unit,
    onInfo: (String) -> Unit,
    onAdd: () -> Unit,
    onDismiss: () -> Unit,
) {
    // 电脑不可连接其他主机的：只列它自己
    val shut = roll?.can == false
    val hosts = all.filter { it.id == current || it.hub || !shut && it.status !is HostStatus.Disabled }
    val hub = hosts.firstOrNull { it.hub }
    val loads = rememberLoads(core, on = hub?.status is HostStatus.Connected && hosts.size > 1)
    var setting by remember { mutableStateOf<HostSource?>(null) }
    val card = @Composable { host: HostView ->
        when (host.id) {
            current -> Current(core, host) { onInfo(host.id) }
            else -> Other(host, hub, loads[host.id], onInfo = { onInfo(host.id) }) { onPick(host.id) }
        }
    }
    Sheet(onDismiss, stringResource(R.string.hosts), scroll = true, ground = kuai.ground) {
        hosts.filter { it.way.sourceId.isEmpty() }.forEach { key(it.id) { card(it) } }
        sources.forEach { source ->
            SourceHead(source, on = hub?.status is HostStatus.Connected) { setting = source }
            hosts.filter { it.way.sourceId == source.id }.forEach { key(it.id) { card(it) } }
        }
        if (roll?.can == true && hub?.status is HostStatus.Connected) {
            MenuRow(R.drawable.ic_plus, stringResource(R.string.add_host), onClick = onAdd)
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

/** 一台主机：前面是系统标志，名称下面一行小字，右边是勾或占用。当前这台（[on]）淡紫底。 */
@Composable
private fun HostRow(host: HostView, on: Boolean, off: Boolean, sub: AnnotatedString, onLong: (() -> Unit)? = null, onClick: () -> Unit, trail: @Composable () -> Unit) {
    val p = kuai
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val focused by source.collectIsFocusedAsState()
    Row(
        Modifier
            .fillMaxWidth()
            .padding(start = 14.dp, end = 14.dp, bottom = 8.dp)
            .clip(RoundedCornerShape(20.dp))
            .background(if (on) p.here else p.card)
            .then(if (pressed || focused) Modifier.background(p.hov) else Modifier)
            .combinedClickable(source, indication = null, role = Role.Button, onLongClick = onLong, onClick = onClick)
            .semantics { selected = on }
            .heightIn(min = 68.dp)
            .padding(start = 12.dp, end = 16.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        HostMark(host, 44.dp, off = off)
        Column(Modifier.weight(1f)) {
            Text(
                host.name,
                color = if (off) p.dim else p.fg,
                fontSize = 17.sp,
                lineHeight = 23.sp,
                fontWeight = if (off) FontWeight.Medium else FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (sub.isNotEmpty()) {
                Text(
                    sub,
                    color = p.mute,
                    fontSize = 13.5.sp,
                    lineHeight = 19.sp,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    style = TextStyle(fontFeatureSettings = "tnum"),
                )
            }
        }
        trail()
    }
}

/** 弹层的底、一台的底、当前这台的底：系统标志有自己的颜色，底要分得开又不抢。 */
private val Palette.ground get() = if (dark) Color(0xFF242422) else Color(0xFFF1EFEA)
private val Palette.card get() = if (dark) Color(0xFF30302D) else Color.White
private val Palette.here get() = if (dark) Color(0xFF38334A) else Color(0xFFECE7FC)

/** 当前这台：下面写占用，点了看全部。没连着的写状态。 */
@Composable
private fun Current(core: Core, host: HostView, onClick: () -> Unit) {
    val p = kuai
    val feed = rememberLoad(host.id, on = hasLoad(core, host)) { core.watchHost(host.id, host.name, it) }
    val info by feed.info.collectAsState()
    val connected = host.status is HostStatus.Connected
    val (words, bad) = hostState(host)
    val names = listOf("CPU", stringResource(R.string.memory), stringResource(R.string.disk))
    val load = info?.takeIf { connected && it.cpu != null }
    val sub = buildAnnotatedString {
        if (load != null) {
            val parts = listOf(load.cpu to false, load.mem.percent to load.mem.high, load.disk?.percent to (load.disk?.high == true))
            names.zip(parts).filter { it.second.first != null }.forEachIndexed { i, (name, part) ->
                append((if (i > 0) " · " else "") + name + " ")
                if (part.second) withStyle(SpanStyle(color = p.wait)) { append("${part.first}%") } else append("${part.first}%")
            }
        } else if (connected) {
            append(host.os.name)
        } else {
            withStyle(SpanStyle(color = if (bad) p.bad else p.mute)) { append(words) }
        }
    }
    HostRow(host, on = true, off = false, sub, onClick = onClick) { Ico(R.drawable.ic_check, p.act, 24.dp) }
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

/** 别的一台：下面写要处理的、有新回复的、没连着的原因，都没有时写系统；右边是它的占用。`hub` 是电脑。 */
@Composable
private fun Other(host: HostView, hub: HostView?, load: InfoView?, onInfo: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val status = host.status
    val (words, bad) = hostState(host)
    val live = status is HostStatus.Connected || status is HostStatus.Connecting
    val off = bad || !host.hub && hub != null && !live
    val (text, color) = when {
        host.waiting > 0u -> stringResource(R.string.waiting_count, host.waiting.toInt()) to p.wait
        host.unread > 0u -> pluralStringResource(R.plurals.new_replies, host.unread.toInt(), host.unread.toInt()) to p.new
        bad -> words to p.bad
        status is HostStatus.Connected && host.os.name.isNotEmpty() -> host.os.name to p.mute
        else -> words to p.mute
    }
    HostRow(host, on = false, off, AnnotatedString(text, SpanStyle(color = color)), onLong = onInfo, onClick = onClick) {
        val label = stringResource(R.string.host_info) + " · " + host.name
        Box(Modifier.offset(x = 9.dp).tap(label, onClick = onInfo).size(36.dp, 44.dp), contentAlignment = Alignment.Center) {
            when {
                status is HostStatus.Connecting && host.way.missing.isEmpty() -> Sticks(20.dp)
                load != null && live -> LoadBars(load.cpu?.toInt(), load.mem.percent?.toInt(), load.disk?.percent?.toInt(), load.mem.high, load.disk?.high == true)
                else -> Ico(R.drawable.ic_info, p.dim, 18.dp)
            }
        }
    }
}
