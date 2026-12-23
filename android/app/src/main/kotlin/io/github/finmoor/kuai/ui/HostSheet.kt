package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostSource
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.front.RemoteLack

/** 切换主机：电脑在前，经它连接的列在下面，插件自动列出的一个来源（[sources]）一段；各台的状态、别的主机上有几个待查看
 * 和新回复。主机在电脑版中添加、移除。 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostSheet(
    core: Core,
    hosts: List<HostView>,
    sources: List<HostSource>,
    current: String?,
    onPick: (String) -> Unit,
    onInfo: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val p = kuai
    val hub = hosts.firstOrNull { it.hub }
    val others = hosts.filter { !it.hub && it.way.sourceId.isEmpty() }
    var setting by remember { mutableStateOf<HostSource?>(null) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = p.raised,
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
        Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp).verticalScroll(rememberScrollState())) {
            Text(
                stringResource(R.string.hosts),
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 6.dp),
            )
            if (hub != null) {
                HostLine(hub, null, hub.id == current, onInfo = { onInfo(hub.id) }) { onPick(hub.id) }
                if (others.isNotEmpty()) {
                    Row(Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 4.dp)) { HeadText(stringResource(R.string.via_hub, hub.name)) }
                }
            }
            others.forEach { host ->
                HostLine(host, hub, host.id == current, onInfo = { onInfo(host.id) }) { onPick(host.id) }
            }
            sources.forEach { source ->
                SourceLine(source, on = hub?.status is HostStatus.Connected) { setting = source }
                hosts.filter { it.way.sourceId == source.id }.forEach { host ->
                    HostLine(host, hub, host.id == current, onInfo = { onInfo(host.id) }) { onPick(host.id) }
                }
            }
            if (hub != null) {
                Text(
                    stringResource(R.string.hosts_synced, hub.name),
                    color = p.mute,
                    fontSize = 13.sp,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp),
                )
            }
        }
    }
    // 来源、插件都在电脑上
    setting?.let { source -> if (hub != null) SourceSettings(core, hub.id, source.id) { setting = null } }
}

@Composable
private fun HeadText(text: String, modifier: Modifier = Modifier) {
    Text(text, color = kuai.mute, fontSize = 13.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = modifier)
}

/** 自动列出的一段的标题，右边是来源的设置；没列成、一台也没有的下面写一句。 */
@Composable
private fun SourceLine(source: HostSource, on: Boolean, onSettings: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            HeadText(source.name, Modifier.weight(1f, fill = false))
            Text(
                stringResource(R.string.auto_listed),
                color = p.mute,
                fontSize = 11.5.sp,
                maxLines = 1,
                modifier = Modifier.background(p.high, RoundedCornerShape(6.dp)).padding(horizontal = 6.dp, vertical = 1.dp),
            )
        }
        HeadButton(R.drawable.ic_settings, stringResource(R.string.source_settings), on = on, size = 44.dp, onClick = onSettings)
    }
    if (source.note.isNotEmpty()) {
        Text(source.note, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp))
    }
}

/** 状态点的颜色、状态的字、是不是出错了。缺插件的写缺哪个，来源说没开着的写「离线」。 */
@Composable
fun hostState(host: HostView): Triple<Color, String, Boolean> {
    val p = kuai
    val status = host.status
    val still = status is HostStatus.Idle || status is HostStatus.Failed
    // 缺插件的隔一阵自己再试一次，那一下不闪成「正在连接」
    if ((still || status is HostStatus.Connecting) && host.way.missing.isNotEmpty()) {
        return Triple(p.red, stringResource(R.string.need_plugin, host.way.missing), true)
    }
    // 在连的、连上了的照实写：来源的消息可能晚一步
    if (still && host.off) return Triple(p.dim, stringResource(R.string.offline), false)
    return when (status) {
        is HostStatus.Connected -> Triple(p.green, stringResource(R.string.host_connected), false)
        is HostStatus.Failed -> Triple(p.red, stringResource(R.string.host_unreachable), true)
        is HostStatus.KeyChanged -> Triple(p.red, stringResource(R.string.host_key_changed), true)
        is HostStatus.Revoked -> Triple(p.red, stringResource(R.string.host_revoked), true)
        is HostStatus.Disabled -> Triple(p.dim, stringResource(R.string.host_disabled), false)
        is HostStatus.Idle -> Triple(p.dim, stringResource(R.string.not_connected), false)
        is HostStatus.Unavailable -> Triple(p.dim, stringResource(R.string.host_unavailable), false)
        is HostStatus.Connecting -> Triple(p.dim, stringResource(R.string.host_connecting), false)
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

/** 一行主机。`hub` 是电脑（经它连接的主机才给）：它连不上、这台没开着时淡一些。 */
@Composable
private fun HostLine(host: HostView, hub: HostView?, on: Boolean, onInfo: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val status = host.status
    val (dot, words, bad) = hostState(host)
    val waiting = stringResource(R.string.waiting_count, host.waiting.toInt())
    val unread = pluralStringResource(R.plurals.new_replies, host.unread.toInt(), host.unread.toInt())
    // 电脑连着时写线路：直连还是经跳板机
    val route = (status as? HostStatus.Connected)?.takeIf { host.hub }?.let {
        stringResource(if (it.jump) R.string.route_via_jump else R.string.route_direct)
    }
    val sub = buildAnnotatedString {
        withStyle(SpanStyle(color = if (bad) p.red else p.mute)) { append(if (route != null) "$words · $route" else words) }
        if (!on && status is HostStatus.Connected) {
            // 要处理的、新回复各写几个
            for ((n, text, color) in listOf(Triple(host.waiting, waiting, p.waitText), Triple(host.unread, unread, p.accText))) {
                if (n == 0u) continue
                withStyle(SpanStyle(color = p.mute)) { append(" · ") }
                withStyle(SpanStyle(color = color)) { append(text) }
            }
        }
    }
    val live = status is HostStatus.Connected || status is HostStatus.Connecting
    val cut = hub != null && (status is HostStatus.Unavailable || (host.off && !live))
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 62.dp)
            .background(if (on) p.sel else p.raised)
            .clickable(onClick = onClick)
            .padding(start = 14.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(34.dp).alpha(if (cut) 0.55f else 1f)) {
            Box(
                Modifier.size(34.dp).background(p.high, RoundedCornerShape(10.dp)),
                contentAlignment = Alignment.Center,
            ) {
                HostIcon(host, p.mute, 20.dp)
            }
            Box(
                Modifier
                    .align(Alignment.BottomEnd)
                    .offset(3.dp, 3.dp)
                    .size(11.dp)
                    .background(dot, CircleShape)
                    .border(2.dp, if (on) p.sel else p.raised, CircleShape),
            )
        }
        Column(Modifier.weight(1f).alpha(if (cut) 0.55f else 1f)) {
            Text(host.name, color = p.fg, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(sub, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (on) Ico(R.drawable.ic_check, p.accText, size = 20.dp)
        val info = stringResource(R.string.host_info)
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onInfo).semantics { contentDescription = info },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_info, p.mute, size = 20.dp)
        }
    }
}
