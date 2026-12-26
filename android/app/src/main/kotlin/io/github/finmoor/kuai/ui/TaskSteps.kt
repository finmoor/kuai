package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.StepText
import io.github.finmoor.kuai.core.TaskLack
import io.github.finmoor.kuai.front.AnswerView
import io.github.finmoor.kuai.front.ChainStep
import io.github.finmoor.kuai.front.KindMark
import io.github.finmoor.kuai.front.RunStep
import io.github.finmoor.kuai.front.RunView
import io.github.finmoor.kuai.front.TaskView
import kotlinx.coroutines.delay

// 定时任务的运行内容、前后步骤、运行规则。各步怎么样、写什么由核心算（fr_front::task_run）。

/** 步骤、任务种类的图标；`kind` 是没有自己的图标时照哪一样画（`job`、`step`）。 */
@Composable
internal fun MarkIcon(mark: KindMark, kind: String, tint: Color, size: Dp) {
    val own = when (mark.name) {
        "prompt" -> R.drawable.ic_terminal
        "gitBranch" -> R.drawable.ic_git_branch
        "circleCheck" -> R.drawable.ic_circle_check
        "unplug" -> R.drawable.ic_unplug
        "bolt" -> R.drawable.ic_sparkles
        "monitor" -> R.drawable.ic_monitor
        "container" -> R.drawable.ic_container
        else -> null
    }
    if (own != null) Ico(own, tint, size) else PluginIcon(mark.svg, kind, tint, size)
}

/** 任务运行什么就画什么：AI 程序的标志，命令、插件的种类。 */
@Composable
internal fun TaskIcon(task: TaskView, tint: Color, size: Dp) {
    if (task.job.isEmpty()) Ico(toolIcon(task.tool), tint, size) else MarkIcon(task.mark, "job", tint, size)
}

/** 任务用着的插件停用、卸载了：写缺什么，右边去启用、去安装。 */
@Composable
internal fun TaskLacks(core: Core, host: String, task: TaskView) {
    LackLines(core, host, listOf(task.id) + task.lost.map { it.key }) {
        core.taskLacks(host, task.lost)
    }
}

/** 用着的插件停用、卸载了，一个一行：写缺什么，右边去启用、去安装。`keys` 变了、那台主机上的插件变了重新问。 */
@Composable
internal fun LackLines(core: Core, host: String, keys: List<String>, load: () -> List<TaskLack>) {
    val places by (LocalContext.current.applicationContext as Kuai).board.places.collectAsState()
    var lacks by remember(keys) { mutableStateOf<List<TaskLack>>(emptyList()) }
    var mending by remember(keys) { mutableStateOf<TaskLack?>(null) }
    var error by remember(keys) { mutableStateOf<String?>(null) }
    var round by remember(keys) { mutableIntStateOf(0) }
    LaunchedEffect(host, keys, places[host]?.turn, round) { lacks = call(load).getOrDefault(emptyList()) }
    lacks.forEach { one ->
        Notice(R.drawable.ic_unplug, one.lack.text) {
            if (one.lack.action.isNotEmpty()) {
                TextLink(one.lack.button) {
                    error = null
                    mending = one
                }
            }
        }
    }
    ErrorLine(error)
    mending?.let { one ->
        MendPlugin(core, host, one.plugin, one.lack.action) {
            mending = null
            error = it
            round++
        }
    }
}

/** 详情里的「运行前」「运行后」：一步一行，命令用等宽字。 */
@Composable
internal fun StepsField(label: String, steps: List<ChainStep>) {
    if (steps.isEmpty()) return
    val p = kuai
    Row(Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 5.dp), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        Text(label, color = p.mute, fontSize = 14.5.sp, lineHeight = 23.sp, modifier = Modifier.width(84.dp).alignByBaseline())
        Column(Modifier.weight(1f).alignByBaseline(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            steps.forEach { one ->
                Text(
                    if (one.code) one.name else one.tip.ifEmpty { one.name },
                    color = if (one.gone) p.wait else p.fg,
                    fontSize = if (one.code) 14.sp else 15.5.sp,
                    lineHeight = 23.sp,
                    fontFamily = if (one.code) FontFamily.Monospace else null,
                )
            }
        }
    }
}

/** 一步怎么样了：打勾、打叉、跳过、在做、在等人、还没轮到。 */
@Composable
private fun StepSign(state: String, size: Dp) {
    val p = kuai
    when (state) {
        "busy" -> Sticks(size)
        "fail" -> Ico(stepIcon(state), p.bad, size)
        "ask" -> Ico(stepIcon(state), p.wait, size)
        else -> Ico(stepIcon(state), if (state == "wait") p.dim else p.mute, size)
    }
}

private fun stepIcon(state: String): Int = when (state) {
    "ok" -> R.drawable.ic_check
    "fail" -> R.drawable.ic_circle_x
    "skip" -> R.drawable.ic_circle_minus
    "ask" -> R.drawable.ic_shield_alert
    else -> R.drawable.ic_circle
}

/** 各步排成一排小牌，点一个看它的；自动回答过的在最后。 */
@Composable
internal fun StepChips(run: RunView, at: Int, onPick: (Int) -> Unit) {
    if (run.steps.isEmpty() && run.answers.isEmpty()) return
    val p = kuai
    var answers by remember(run.id) { mutableStateOf(false) }
    val edge = with(LocalDensity.current) { 20.dp.toPx() }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, top = 2.dp, bottom = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        run.steps.forEachIndexed { i, one ->
            val view = remember { BringIntoViewRequester() }
            var size by remember { mutableStateOf(IntSize.Zero) }
            // 两边多让一截：不贴着屏幕边，也看得出旁边还有。
            if (i == at) LaunchedEffect(size) { if (size != IntSize.Zero) view.bringIntoView(Rect(-edge, 0f, size.width + edge, size.height.toFloat())) }
            StepChip(one.name, i == at, Modifier.bringIntoViewRequester(view).onSizeChanged { size = it }, one.code, { Box(Modifier.semantics { contentDescription = one.label }) { StepSign(one.state, 15.dp) } }) { onPick(i) }
        }
        val n = run.answers.size
        if (n > 0) StepChip(pluralStringResource(R.plurals.auto_answers, n, n), false, sign = { Ico(R.drawable.ic_shield_check, p.mute, 15.dp) }) { answers = true }
    }
    if (answers) AnswersSheet(run.answers) { answers = false }
}

@Composable
private fun StepChip(text: String, on: Boolean, modifier: Modifier = Modifier, code: Boolean = false, sign: @Composable () -> Unit, onClick: () -> Unit) {
    val p = kuai
    Row(
        modifier
            .selectable(on, remember { MutableInteractionSource() }, indication = null, role = Role.Tab, onClick = onClick)
            .heightIn(min = 34.dp)
            .background(if (on) p.f2 else p.f1, CircleShape)
            .padding(horizontal = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        sign()
        Text(
            text,
            color = if (on) p.fg else p.mute,
            fontSize = if (code) 13.sp else 13.5.sp,
            lineHeight = 19.sp,
            fontFamily = if (code) FontFamily.Monospace else null,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.widthIn(max = 200.dp),
        )
    }
}

/** 自动回答过的：什么时候、问的什么、怎么答的、照哪几条规则。 */
@Composable
private fun AnswersSheet(list: List<AnswerView>, onDismiss: () -> Unit) {
    val p = kuai
    Sheet(onDismiss, stringResource(R.string.auto_answer), scroll = true) {
        list.forEach { one ->
            Column(Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${one.at} · ${one.on}", color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, modifier = Modifier.weight(1f))
                    Text(one.said, color = if (one.denied) p.bad else p.fg, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                }
                Text(one.asked, color = p.fg, fontSize = 14.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace)
                if (one.rules.isNotEmpty()) Text(one.rules, color = p.mute, fontSize = 13.sp, lineHeight = 19.sp, fontFamily = FontFamily.Monospace)
            }
        }
    }
}

/** 一步的结果和输出：正在做的隔一会儿再读，停在最底下的跟着滚。 */
@Composable
internal fun StepOutput(core: Core, host: String, run: String, step: RunStep, pad: PaddingValues, onText: (StepText) -> Unit = {}) {
    val p = kuai
    var got by remember(run, step.index) { mutableStateOf<StepText?>(null) }
    var why by remember(run, step.index) { mutableStateOf<String?>(null) }
    val busy = step.state == "busy"
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(host, run, step.index, step.output, busy) {
        if (!step.output) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            do {
                call { core.taskStep(host, run, step) }.fold({
                    got = it
                    why = null
                    onText(it)
                }, { why = it.reason() })
                delay(1500)
            } while (busy)
        }
    }
    val now = got
    val failed = step.state == "fail"
    if (!step.output || now == null) {
        return Rolling(pad) {
            val error = why
            when {
                error != null -> Empty(R.drawable.ic_cloud_off, stringResource(R.string.read_failed, error))
                step.output -> Waiting(stringResource(R.string.reading))
                busy -> Empty(0, step.label, step.text)
                else -> Empty(stepIcon(step.state), step.label, listOf(step.text, step.took).filter { it.isNotEmpty() }.joinToString("\n"), bad = failed)
            }
        }
    }
    val lines = remember(now) { now.text.split('\n') }
    val list = rememberLazyListState()
    val bottom = remember(run, step.index) { mutableStateOf(true) }
    // 往上翻了就不再跟着
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress to list.canScrollForward }.collect { (moving, more) -> if (moving) bottom.value = !more }
    }
    LaunchedEffect(now) { if (bottom.value) list.scrollToItem(lines.size + 3) }
    SelectionContainer(Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), list, PaddingValues(EDGE, pad.calculateTopPadding(), EDGE, pad.calculateBottomPadding())) {
            item {
                Text(
                    // 失败的原因在输出末尾
                    listOf(step.label, if (failed) "" else step.text, step.took).filter { it.isNotEmpty() }.joinToString(" · "),
                    color = if (failed) p.bad else if (step.state == "ask") p.wait else p.mute,
                    fontSize = 14.5.sp,
                    lineHeight = 23.sp,
                    modifier = Modifier.padding(bottom = 10.dp),
                )
            }
            if (now.cut.isNotEmpty()) item { Said(now.cut, p.mute) }
            if (now.command.isNotEmpty()) item { Said(now.command, p.mute) }
            items(lines.size) { i -> Said(lines[i], p.fg) }
            if (now.end.isNotEmpty()) item { Said(now.end, p.bad) }
        }
    }
}

@Composable
private fun Said(text: String, color: Color) =
    Text(text, color = color, fontSize = 12.5.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
