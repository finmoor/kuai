package io.github.finmoor.kuai.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.RunnerNow
import io.github.finmoor.kuai.front.RunnerLook
import io.github.finmoor.kuai.front.RunnerMark

// 运行环境（插件带来的：把程序放进容器这样的地方运行）：新建会话时选，会话、归档、任务、一次运行上标出来。有哪几种、
// 写什么由核心算（fr_front::runner）。

/** 小图标：标题旁边、行尾，在哪种运行环境里；读屏念是哪种、哪一个。 */
@Composable
internal fun RunnerIcon(runner: RunnerMark, tint: Color = kuai.dim, size: Dp = 14.dp) {
    Box(Modifier.semantics { contentDescription = runner.tip }) { MarkIcon(runner.mark, "runner", tint, size) }
}

/** 一行标题，后面标着在哪种运行环境里：标题长了省略，图标照画。 */
@Composable
internal fun TitleMark(title: String, size: TextUnit, runner: RunnerMark?, weight: FontWeight = FontWeight.SemiBold) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(
            title,
            color = kuai.fg,
            fontSize = size,
            fontWeight = weight,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (runner != null) RunnerIcon(runner, kuai.mute, 15.dp)
    }
}

/** 会话「⋯」最上面的一行：哪种运行环境、哪一个；带来它的插件停用、卸载了的，下面写原因、去处理。 */
@Composable
internal fun RunnerLine(core: Core, host: String, runner: RunnerMark) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        MarkIcon(runner.mark, "runner", p.mute, 22.dp)
        Column {
            Text(runner.name, color = p.fg, fontSize = 16.sp)
            if (runner.label.isNotEmpty() && runner.label != runner.name) {
                Text(runner.label, color = p.mute, fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    LackLines(core, host, listOf(runner.key), Modifier.padding(start = 18.dp, end = 18.dp, bottom = 6.dp)) { listOfNotNull(core.runnerLack(host, runner.key)) }
}

/**
 * 新建会话的「运行环境」：头一个是主机，下面各种运行环境，要填的紧跟着选中的那一种。[now] 是没动过的（照预设）为空，
 * [boxes] 是上次在各种里填的，换过去先填上；[tried] 是按过「开始」，没填对的这时才说。
 */
@Composable
internal fun RunnerSheet(
    core: Core,
    host: String,
    look: RunnerLook,
    now: RunnerNow?,
    boxes: Map<String, Map<String, String>>,
    tried: Boolean,
    onChange: (RunnerNow?) -> Unit,
    onDismiss: () -> Unit,
) {
    val p = kuai
    // 底下要填的格子是浮起来的一层：弹层照页面的底色
    PickSheet(stringResource(R.string.runner), onDismiss, color = p.bg) {
        Column(Modifier.imePadding()) {
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                look.choices.forEach { one ->
                    val on = one.key == look.key
                    // 只能在主机上运行的：别的灰着
                    val off = look.blocked.isNotEmpty() && one.key.isNotEmpty() && !on
                    PickLine(one.name, on = on, icon = { MarkIcon(one.mark, "runner", if (off) p.dim else p.mute, 22.dp) }, enabled = !off) {
                        // 选回预设的那一种就是照预设
                        if (!on) onChange(if (one.key == look.own) null else RunnerNow(one.key, boxes[one.key]))
                        if (one.key.isEmpty()) onDismiss()
                    }
                    if (on && one.key.isNotEmpty()) RunnerFields(core, host, look, now, tried, onChange)
                }
                if (look.key.isEmpty() && look.blocked.isNotEmpty()) Note(look.blocked)
            }
            if (look.key.isNotEmpty()) {
                Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp)) { AccentButton(stringResource(R.string.done), onClick = onDismiss) }
            }
        }
    }
}

/** 选中的那一种要填的，和里面看得到主机上的哪些地方；插件停用、卸载了的写原因、去处理。 */
@Composable
private fun RunnerFields(core: Core, host: String, look: RunnerLook, now: RunnerNow?, tried: Boolean, onChange: (RunnerNow?) -> Unit) {
    Column(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 6.dp)) {
        if (look.gone) {
            LackLines(core, host, listOf(look.key), Modifier.padding(top = 10.dp)) { listOfNotNull(core.runnerLack(host, look.key)) }
        } else if (look.cells.isNotEmpty()) {
            PluginForm(
                look.cells,
                now?.typed ?: typedOf(look.cells),
                errors = if (tried && look.missing.isNotEmpty()) mapOf(look.missingAt to look.missing) else emptyMap(),
                side = FormSide(core, host, from = fieldsOf("runner", look.key, ""), latin = true),
            ) { onChange(RunnerNow(look.key, it)) }
        }
    }
    if (look.problem.isNotEmpty()) Note(look.problem, bad = true) else if (look.note.isNotEmpty()) Note(look.note)
}

@Composable
private fun Note(text: String, bad: Boolean = false) {
    Text(
        text,
        color = if (bad) kuai.red else kuai.mute,
        fontSize = 13.sp,
        lineHeight = 19.sp,
        modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 4.dp),
    )
}
