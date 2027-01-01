package io.github.finmoor.kuai.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.HostStatus

// 设置各台共用，各台自有的（程序自带的技能、自行配置的 MCP 服务，项目的记忆）按主机列：一排小牌选主机，「全部」一台一组。
// 技能、MCP、记忆三页共用（同电脑版 by_host.rs）。

/** 一台主机，和它上面的那一份 [desk]。断开以后留着上次读到的。 */
@Stable
internal class HostDesk<D>(val id: String, val desk: D) {
    var name by mutableStateOf("")
    var live by mutableStateOf(false)
}

/** 一台上的几行：[count] 照实数（几个画成一行的算几个），[trail] 在这台的标题右边。 */
internal class HostPart(val count: Int, val trail: (@Composable () -> Unit)? = null, val rows: @Composable () -> Unit)

/** 选着哪台，空着是全部；换页还在。 */
private var pickedHost by mutableStateOf("")

/** 电脑 [hub] 在前，别的主机在后；连着、认得这一页的（[able]）就读，同步过来新的再读。 */
@Composable
internal fun <D : Any> rememberDesks(hub: String, able: (String) -> Boolean, make: (String) -> D, load: suspend (D) -> Unit): List<HostDesk<D>> {
    val all by (LocalContext.current.applicationContext as Kuai).board.hosts.collectAsState()
    val kept = remember(hub) { HashMap<String, HostDesk<D>>() }
    val of = { id: String -> kept.getOrPut(id) { HostDesk(id, make(id)) } }
    val desks = remember(hub, all) {
        val hosts = all.orEmpty()
        val order = listOf(hub) + hosts.map { it.id }.filter { it != hub }
        order.map { id ->
            of(id).apply {
                val host = hosts.firstOrNull { it.id == id }
                name = host?.name.orEmpty()
                live = host?.status is HostStatus.Connected && (id == hub || able(id))
            }
        }
    }
    desks.forEach { one ->
        key(one.id) {
            val turn = syncTurn(one.id)
            LaunchedEffect(one, one.live, turn) { if (one.live) load(one.desk) }
        }
    }
    return desks
}

/**
 * 按主机列的一段。[part] 画一台上的，还没读到的回 null；[rest] 是「全部」时列在末尾的一组和它的标题，[top] 在那排小牌下面。
 * 哪台都没有的整段不画，[stays] 的写 [none]。
 */
@Composable
internal fun <D> ByHost(
    desks: List<HostDesk<D>>,
    title: String,
    none: String,
    stays: Boolean = false,
    rest: Pair<String, HostPart>? = null,
    top: @Composable () -> Unit = {},
    part: @Composable (HostDesk<D>) -> HostPart?,
) {
    val many = desks.size > 1
    val parts = desks.map { one -> key(one.id) { one to part(one) } }
    if (!stays && rest == null && parts.all { (_, part) -> part == null || part.count == 0 }) return
    val one = if (many) parts.firstOrNull { it.first.id == pickedHost } else parts.first()
    val shown = if (one != null) listOf(one) else parts.filter { (_, part) -> part != null && part.count > 0 }
    val extra = rest?.takeIf { one == null }
    val total = shown.sumOf { it.second?.count ?: 0 } + (extra?.second?.count ?: 0)
    SectionLabel(title, note = if (total > 0) total.toString() else "", trail = one?.second?.trail)
    if (many) {
        val tag = @Composable { id: String, name: String, count: Int ->
            val trail = @Composable { Text(count.toString(), color = kuai.mute, fontSize = 13.5.sp, maxLines = 1) }
            Tag(name, id == one?.first?.id.orEmpty(), trail = trail.takeIf { count > 0 }) { pickedHost = id }
        }
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 14.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            tag("", stringResource(R.string.notify_all), 0)
            parts.forEach { (host, part) -> key(host.id) { tag(host.id, host.name, part?.count ?: 0) } }
        }
    }
    top()
    shown.forEach { (host, part) ->
        key(host.id) {
            if (one == null) HostHead(host.name, part?.trail, if (host.live) "" else stringResource(R.string.not_connected))
            when {
                part == null -> if (host.live) Waiting(stringResource(R.string.reading)) else Lead(stringResource(R.string.not_connected))
                part.count == 0 -> Lead(none)
                else -> part.rows()
            }
        }
    }
    extra?.let { (title, part) ->
        HostHead(title, null, "")
        part.rows()
    }
    if (shown.isEmpty() && extra == null) Lead(none)
}

/** 「全部」时一台的标题，[note] 是「未连接」。 */
@Composable
private fun HostHead(text: String, trail: (@Composable () -> Unit)?, note: String) {
    Row(Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 12.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            text,
            color = kuai.fg,
            fontSize = 14.5.sp,
            lineHeight = 20.sp,
            fontWeight = FontWeight.Medium,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false).semantics { heading() },
        )
        if (note.isNotEmpty()) Text(note, color = kuai.mute, fontSize = 13.5.sp, maxLines = 1, modifier = Modifier.padding(start = 8.dp))
        Spacer(Modifier.weight(1f))
        trail?.invoke()
    }
}
