package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.front.FormCell

/** 打开时各格里写着的（编号 → 文字，开关是 true、false）。 */
internal fun typedOf(cells: List<FormCell>): Map<String, String> = cells.associate { it.id to it.text }

/**
 * 插件要人填的几样画成表单（同电脑版 plugin_form.rs）：一栏一行，通知渠道、插件的设置共用。有哪几格、写什么由
 * 核心算；[typed] 是各格里写着的，存的时候整份交给核心收。
 */
@Composable
internal fun PluginForm(cells: List<FormCell>, typed: Map<String, String>, onChange: (Map<String, String>) -> Unit) {
    var picking by remember { mutableStateOf<FormCell?>(null) }
    Column(Modifier.fillMaxWidth()) {
        cells.forEach { cell ->
            val value = typed[cell.id].orEmpty()
            val set = { next: String -> onChange(typed + (cell.id to next)) }
            val label = if (cell.required) cell.label + " *" else cell.label
            val note = cell.hint.ifEmpty { null }
            when (cell.kind) {
                "bool" -> Box(Modifier.padding(top = 14.dp).clip(RoundedCornerShape(14.dp)).background(kuai.surf)) {
                    SwitchRow(cell.label, value == "true", sub = note) { set(it.toString()) }
                }
                "choice" -> ChoiceField(
                    label,
                    cell.options.firstOrNull { it.value == value }?.label ?: cell.placeholder,
                    note,
                ) { picking = cell }
                else -> FormField(
                    label,
                    value,
                    set,
                    hint = cell.placeholder,
                    mono = cell.kind == "text",
                    number = cell.kind == "number",
                    secret = cell.kind == "secret",
                    note = note,
                )
            }
        }
    }
    picking?.let { cell ->
        PickSheet(cell.label, onDismiss = { picking = null }) {
            cell.options.forEach { option ->
                PickLine(option.label, on = option.value == typed[cell.id].orEmpty()) {
                    picking = null
                    onChange(typed + (cell.id to option.value))
                }
            }
        }
    }
}

/** 选一样的一格：样子同输入框，右边一个箭头，点开选。 */
@Composable
internal fun ChoiceField(label: String, value: String, note: String? = null, onClick: () -> Unit) {
    val p = kuai
    Column(Modifier.padding(top = 14.dp)) {
        Text(label, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp, bottom = 6.dp))
        Row(
            Modifier
                .fillMaxWidth()
                .height(50.dp)
                .clip(RoundedCornerShape(14.dp))
                .background(p.surf)
                .clickable(onClick = onClick)
                .padding(start = 14.dp, end = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(value, color = p.fg, fontSize = 15.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Ico(R.drawable.ic_chevron_down, p.mute, size = 18.dp)
        }
        if (note != null) Text(note, color = p.mute, fontSize = 12.5.sp, modifier = Modifier.padding(start = 4.dp, top = 6.dp))
    }
}
