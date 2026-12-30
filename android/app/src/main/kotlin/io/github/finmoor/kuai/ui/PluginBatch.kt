package io.github.finmoor.kuai.ui

import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.front.BatchBar
import io.github.finmoor.kuai.front.BatchConfirm
import io.github.finmoor.kuai.front.BatchItem
import io.github.finmoor.kuai.front.BatchNote
import io.github.finmoor.kuai.front.StorePick

/** 勾选框；不能勾的画淡一点。点按归它那一行。 */
@Composable
internal fun PickMark(pick: StorePick, modifier: Modifier = Modifier) = CheckMark(pick.on, pick.act.isNotEmpty(), modifier)

/** 同 [PickMark]，`can`：能勾、能去掉。 */
@Composable
internal fun CheckMark(on: Boolean, can: Boolean = true, modifier: Modifier = Modifier) {
    val p = kuai
    val state = if (on) ToggleableState.On else ToggleableState.Off
    val shape = RoundedCornerShape(6.dp)
    Box(
        modifier
            .size(20.dp)
            .border(if (on) 6.dp else 1.6.dp, if (on) p.pri else if (can) p.dim else p.line, shape)
            .semantics { toggleableState = state },
    )
}

/** 做完以后列表上面的一条：哪几个没成，哪几个还没填设置（点了去填）。 */
@Composable
internal fun BatchNotice(note: BatchNote, onSettings: (String) -> Unit, onShut: () -> Unit) {
    val p = kuai
    val bad = note.lines.isNotEmpty()
    val text = if (bad) note.lines.joinToString("\n") else note.lacksText
    Notice(R.drawable.ic_triangle_alert, text, if (bad) p.bad else p.wait, lines = 12) {
        BarButton(R.drawable.ic_x, stringResource(R.string.close), onClick = onShut)
    }
    note.lacks.forEach { name -> ValueRow(name, if (bad) note.lacksText else "") { onSettings(name) } }
}

/** 底部：正在做时写做到第几个；勾着几个时是「安装并启用…」「仅安装」。`onStart`：装完接着启用，还是只装。 */
@Composable
internal fun BatchFoot(bar: BatchBar, on: Boolean, onStart: (Boolean) -> Unit) {
    if (bar.busy) return Btn(bar.text, Modifier.fillMaxWidth(), Kind.SOFT, wide = true, enabled = false, busy = true) {}
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (bar.only.isNotEmpty()) Btn(bar.only, Modifier.weight(1f), Kind.SOFT, wide = true, enabled = on) { onStart(false) }
        Btn(bar.main, Modifier.weight(1.3f), Kind.MAIN, wide = true, enabled = on) { onStart(true) }
    }
}

/** 启用前的确认：逐个列出能做什么、怎么运行、从哪来。 */
@Composable
internal fun BatchSheet(ask: BatchConfirm, onDismiss: () -> Unit, onEnable: () -> Unit) {
    Sheet(onDismiss, ask.title, scroll = true) {
        if (ask.lead.isNotEmpty()) SheetText(ask.lead)
        ask.items.forEachIndexed { index, item ->
            if (index > 0) HorizontalDivider(Modifier.padding(horizontal = EDGE, vertical = 8.dp), color = kuai.line)
            BatchLine(item)
        }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(ask.button, Modifier.weight(1f), Kind.MAIN, onClick = onEnable)
        }
    }
}

@Composable
private fun BatchLine(item: BatchItem) {
    val p = kuai
    Row(Modifier.padding(horizontal = EDGE, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Ico(PLUGIN_ICONS[item.icon] ?: R.drawable.ic_package, p.mute, 20.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(item.name, color = p.fg, fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Text(item.version, color = p.dim, fontSize = 13.sp)
            }
            if (item.lead.isNotEmpty()) Text(item.lead, color = p.mute, fontSize = 14.5.sp, lineHeight = 22.sp)
            item.points.forEach { point ->
                Row(horizontalArrangement = Arrangement.spacedBy(9.dp)) {
                    Text("•", color = p.dim, fontSize = 14.5.sp, lineHeight = 22.sp)
                    Text(point, color = p.fg, fontSize = 14.5.sp, lineHeight = 22.sp, modifier = Modifier.weight(1f))
                }
            }
            listOf(item.run, item.source).filter { it.isNotEmpty() }.forEach { Text(it, color = p.mute, fontSize = 13.sp, lineHeight = 19.sp, fontFamily = FontFamily.Monospace) }
        }
    }
}
