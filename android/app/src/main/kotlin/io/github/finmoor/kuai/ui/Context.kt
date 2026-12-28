package io.github.finmoor.kuai.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.front.ChatInfo
import io.github.finmoor.kuai.front.ContextRow
import io.github.finmoor.kuai.front.ContextView
import java.util.Locale
import kotlin.math.roundToInt

/** 上下文用了百分之几；程序没报的是空的。 */
internal fun contextUsed(info: ChatInfo): Int? =
    if (info.contextMax == 0uL) null else (info.contextUsed.toDouble() * 100 / info.contextMax.toDouble()).roundToInt().coerceIn(0, 100)

/** 多少 token（同电脑版 `tokens_label`）。 */
private fun tokens(n: ULong): String = when {
    n < 1000uL -> n.toString()
    n < 1_000_000uL -> "${(n + 500uL) / 1000uL}k"
    else -> String.format(Locale.ROOT, "%.1fM", n.toDouble() / 1_000_000)
}

/** 上下文用了多少，程序说得出的（[ChatInfo.parts]）列用在了哪些地方；压缩对话（程序有这个命令时）。 */
@Composable
internal fun ContextSheet(core: Core, host: String, id: String, info: ChatInfo?, onCompact: () -> Unit, onDismiss: () -> Unit) {
    val used = info?.let(::contextUsed) ?: return
    var view by remember { mutableStateOf<ContextView?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(info.parts, info.contextUsed, info.busy) {
        if (info.parts) call { core.chatContext(host, id) }.fold({ view = it; error = null }, { error = it.reason() })
    }
    Sheet(onDismiss, stringResource(R.string.context), steady = true) {
        val now = view
        if (info.parts) {
            ContextHead(now?.used ?: tokens(info.contextUsed), now?.max ?: tokens(info.contextMax), now?.percent?.toInt() ?: used)
            when {
                now != null -> ContextParts(now)
                error != null -> ErrorLine(error)
                else -> Notice(0, stringResource(R.string.reading), spin = true)
            }
        } else {
            Row(
                Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                UsedBar(used, usedMark(used, kuai.pri), Modifier.weight(1f))
                Text("$used%", color = usedColor(used, kuai.fg), fontSize = 15.sp, lineHeight = 22.sp)
            }
            Text(
                tokens(info.contextUsed) + " / " + tokens(info.contextMax),
                color = kuai.mute,
                fontSize = 14.5.sp,
                lineHeight = 22.sp,
                modifier = Modifier.padding(start = EDGE, end = EDGE, top = 6.dp, bottom = 4.dp),
            )
        }
        if (info.commands.any { it.name == "compact" && !it.skill }) {
            Btns {
                Btn(stringResource(R.string.compact), Modifier.weight(1f), enabled = !info.busy) {
                    onDismiss()
                    onCompact()
                }
            }
        }
    }
}

@Composable
private fun ContextHead(used: String, max: String, percent: Int) {
    Row(Modifier.fillMaxWidth().padding(horizontal = EDGE), horizontalArrangement = Arrangement.SpaceBetween) {
        Text("$used / $max", color = kuai.mute, fontSize = 15.sp, lineHeight = 22.sp)
        Text("$percent%", color = usedColor(percent, kuai.fg), fontSize = 15.sp, lineHeight = 22.sp)
    }
}

/** 一条按各项颜色分段的条，下面一项一行；空着的隔一条线排在后面。 */
@Composable
private fun ColumnScope.ContextParts(view: ContextView) {
    val p = kuai
    val (filled, rest) = remember(view) { view.rows.partition { it.used } }
    var open by remember { mutableStateOf("") }
    val colors = filled.map { toneOf(it.color, p) ?: p.mute }
    Canvas(Modifier.fillMaxWidth().padding(start = EDGE, end = EDGE, top = 8.dp, bottom = 8.dp).height(6.dp).clip(CircleShape)) {
        drawRect(p.rail)
        val gap = 1.dp.toPx()
        var x = 0f
        filled.forEachIndexed { i, row ->
            val wide = size.width * row.part.toInt() / 1000f
            if (wide > 0) drawRect(colors[i], Offset(x, 0f), Size((wide - gap).coerceAtLeast(gap), size.height))
            x += wide
        }
    }
    Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
        filled.forEachIndexed { i, row -> ContextLine(row, colors[i], open == row.id) { open = if (open == row.id) "" else row.id } }
        if (rest.isNotEmpty() && filled.isNotEmpty()) MenuSep()
        rest.forEach { row -> ContextLine(row, toneOf(row.color, p) ?: p.mute, open == row.id) { open = if (open == row.id) "" else row.id } }
    }
}

/** 一项：色点、名字、多少、百分比；有明细的点开看。 */
@Composable
private fun ContextLine(row: ContextRow, color: Color, open: Boolean, onClick: () -> Unit) {
    val p = kuai
    val more = row.more.isNotEmpty()
    Row(
        Modifier.fillMaxWidth().then(if (more) Modifier.rowTap(onClick = onClick) else Modifier).heightIn(min = 38.dp).padding(horizontal = EDGE),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.size(11.dp).background(color, RoundedCornerShape(3.5.dp)))
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(row.label, color = p.fg, fontSize = 15.sp, lineHeight = 21.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
            if (more) Ico(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.dim, 15.dp)
        }
        Tail(row.tokens)
        Text(row.share, color = p.fg, fontSize = 14.sp, lineHeight = 20.sp, textAlign = TextAlign.End, maxLines = 1, modifier = Modifier.widthIn(min = 52.dp))
    }
    if (open) row.more.forEach { one ->
        Row(Modifier.fillMaxWidth().padding(start = EDGE + 23.dp, end = EDGE, top = 4.dp, bottom = 4.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(one.name, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis, modifier = Modifier.weight(1f))
            Tail(one.tokens)
        }
    }
}
