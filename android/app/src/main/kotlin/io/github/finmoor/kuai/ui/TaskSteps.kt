package io.github.finmoor.kuai.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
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
    val used = task.chain.filter { it.gone }.map { it.key } + listOfNotNull(task.missing, task.runner?.key)
    LackLines(core, host, listOf(task.id) + used, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 10.dp)) {
        if (used.all { it.isEmpty() }) emptyList() else core.taskLacks(host, task.id)
    }
}

/** 用着的插件停用、卸载了，一个一行：写缺什么，右边去启用、去安装。`keys` 变了、那台主机上的插件变了重新问。 */
@Composable
internal fun LackLines(core: Core, host: String, keys: List<String>, modifier: Modifier, load: () -> List<TaskLack>) {
    val p = kuai
    val places by (LocalContext.current.applicationContext as Kuai).board.places.collectAsState()
    var lacks by remember(keys) { mutableStateOf<List<TaskLack>>(emptyList()) }
    var mending by remember(keys) { mutableStateOf<TaskLack?>(null) }
    var error by remember(keys) { mutableStateOf<String?>(null) }
    var round by remember(keys) { mutableIntStateOf(0) }
    LaunchedEffect(host, keys, places[host]?.turn, round) { lacks = call(load).getOrDefault(emptyList()) }
    lacks.forEach { one ->
        Row(
            modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .background(p.waitBg)
                .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Ico(R.drawable.ic_unplug, p.waitText, size = 17.dp)
            Text(one.lack.text, color = p.fg, fontSize = 14.sp, modifier = Modifier.weight(1f).padding(vertical = 6.dp))
            if (one.lack.action.isNotEmpty()) {
                TextButton(one.lack.button) {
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

/** 行里的文字按钮。 */
@Composable
private fun TextButton(text: String, busy: Boolean = false, onClick: () -> Unit) {
    Box(
        Modifier.clip(RoundedCornerShape(8.dp)).clickable(enabled = !busy, onClick = onClick).padding(horizontal = 8.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) Spinner(16.dp) else Text(text, color = kuai.accText, fontSize = 13.5.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** 详情里的「运行前」「运行后」：一步一行，命令用等宽字。 */
@Composable
internal fun StepsField(label: String, steps: List<ChainStep>) {
    if (steps.isEmpty()) return
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, color = p.mute, fontSize = 13.sp)
        steps.forEach { one ->
            Text(
                if (one.code) one.name else one.tip.ifEmpty { one.name },
                color = if (one.gone) p.waitText else p.fg,
                fontSize = if (one.code) 14.sp else 15.5.sp,
                lineHeight = if (one.code) 20.sp else 22.sp,
                fontFamily = if (one.code) FontFamily.Monospace else null,
            )
        }
    }
}

/** 一步怎么样了：打勾、打叉、跳过、在做、在等人、还没轮到。 */
@Composable
private fun StepSign(state: String, size: Dp = 18.dp) {
    val p = kuai
    when (state) {
        "ok" -> Ico(R.drawable.ic_circle_check, p.green, size)
        "fail" -> Ico(R.drawable.ic_circle_x, p.red, size)
        "skip" -> Ico(R.drawable.ic_circle_minus, p.mute, size)
        "ask" -> Ico(R.drawable.ic_shield_alert, p.waitText, size)
        "busy" -> Box(Modifier.size(size), contentAlignment = Alignment.Center) { Spinner(size - 3.dp) }
        else -> Ico(R.drawable.ic_circle, p.dim, size)
    }
}

/** 几步合起来画哪个，先后同核心写的那一句（`steps_text`）。 */
private fun allState(steps: List<RunStep>): String =
    listOf("fail", "ask", "busy", "wait", "skip").firstOrNull { state -> steps.any { it.state == state } } ?: "ok"

/** 一次运行要提醒的一句：等到什么时候、什么时候重试。 */
@Composable
internal fun RunNotice(run: RunView, busy: Boolean, onStop: () -> Unit) {
    if (run.notice.isEmpty()) return
    val p = kuai
    Row(
        Modifier.fillMaxWidth().background(p.waitBg).padding(start = 16.dp, end = 8.dp, top = 3.dp, bottom = 3.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(R.drawable.ic_hourglass, p.waitText, size = 16.dp)
        Text(run.notice, color = p.fg, fontSize = 13.5.sp, modifier = Modifier.weight(1f).padding(vertical = 7.dp))
        if (run.cancel == "retry") TextButton(stringResource(R.string.cancel_retry), busy, onStop)
    }
}

/**
 * 一次运行顶上的一块：各步合起来的一句（点了收起、展开），能停的带「取消运行」「停止步骤」；展开是各步的结果，
 * 看得到输出的点了看；自动回答过的在最下面。没有步骤、没有可停的、没回答过的不画；输入法弹出着时让开。
 * `live`：下面是开着的终端、对话。各步从底下弹出来，不挤它：终端的行数跟着手机上的大小走，挤到只剩几行，程序的
 * 确认框就认不全了。
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun RunSteps(
    run: RunView,
    live: Boolean,
    busy: Boolean,
    onStep: (RunStep) -> Unit,
    onStop: () -> Unit,
) {
    val p = kuai
    val stops = run.cancel == "run" || run.cancel == "after"
    if (run.steps.isEmpty() && !stops && run.answers.isEmpty() || WindowInsets.isImeVisible) return
    var answers by remember(run.id) { mutableStateOf(false) }
    var sheet by remember(run.id, live) { mutableStateOf(false) }
    // 横屏的下面没多少地方，先收着
    var unfold by rememberSaveable(run.id) { mutableStateOf<Boolean?>(null) }
    val open = !live && (unfold ?: !isLandscape())
    val fold = stringResource(if (open) R.string.collapse else R.string.expand)
    Column(
        Modifier
            .wide()
            .padding(start = 16.dp, end = 16.dp, top = 6.dp, bottom = 8.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(p.surf),
    ) {
        if (run.steps.isNotEmpty() || stops) {
            Row(
                Modifier
                    .fillMaxWidth()
                    .then(if (run.steps.isEmpty()) Modifier else Modifier.clickable { if (live) sheet = true else unfold = !open }.semantics { contentDescription = fold })
                    .heightIn(min = 48.dp)
                    .padding(start = 16.dp, end = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                StepSign(if (run.steps.isEmpty()) "busy" else allState(run.steps))
                Text(
                    run.stepsText.ifEmpty { run.label },
                    color = p.fg,
                    fontSize = 15.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f).padding(vertical = 10.dp),
                )
                if (stops) TextButton(stringResource(if (run.cancel == "run") R.string.cancel_run else R.string.stop_steps), busy, onStop)
                val arrow = if (live) R.drawable.ic_chevron_right else if (open) R.drawable.ic_chevron_up else R.drawable.ic_chevron_down
                if (run.steps.isNotEmpty()) Ico(arrow, p.mute, size = if (live) 16.dp else 18.dp)
            }
        }
        if (open && run.steps.isNotEmpty()) {
            // 步骤多的在块里滚，下面留给回答、画面
            val most = (LocalConfiguration.current.screenHeightDp * 0.42f).dp
            Column(Modifier.heightIn(max = most).verticalScroll(rememberScrollState())) {
                run.steps.forEach { one ->
                    Line()
                    StepRow(one) { onStep(one) }
                }
            }
        }
        if (run.answers.isNotEmpty()) {
            if (run.steps.isNotEmpty() || stops) Line()
            Row(
                Modifier.fillMaxWidth().clickable { answers = true }.heightIn(min = 46.dp).padding(start = 16.dp, end = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Ico(R.drawable.ic_shield_check, p.mute, size = 18.dp)
                val n = run.answers.size
                Text(pluralStringResource(R.plurals.auto_answers, n, n), color = p.fg, fontSize = 14.5.sp, modifier = Modifier.weight(1f))
                Ico(R.drawable.ic_chevron_right, p.mute, size = 16.dp)
            }
        }
    }
    if (answers) AnswersSheet(run.answers) { answers = false }
    if (sheet) {
        Sheet({ sheet = false }) {
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                SheetTitle(run.stepsText)
                run.steps.forEachIndexed { i, one ->
                    if (i > 0) Line()
                    StepRow(one) {
                        sheet = false
                        onStep(one)
                    }
                }
            }
        }
    }
}

@Composable
private fun SheetTitle(text: String) = Text(
    text,
    color = kuai.fg,
    fontSize = 18.sp,
    fontWeight = FontWeight.SemiBold,
    maxLines = 2,
    overflow = TextOverflow.Ellipsis,
    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 6.dp, bottom = 6.dp),
)

@Composable
private fun Line() = Box(Modifier.fillMaxWidth().padding(start = 46.dp).height(1.dp).background(kuai.line))

/** 一步：名字、一句结果和用时，有网页的右边去浏览器。 */
@Composable
private fun StepRow(one: RunStep, onClick: () -> Unit) {
    val p = kuai
    val context = LocalContext.current
    Row(
        Modifier
            .fillMaxWidth()
            .then(if (one.output) Modifier.clickable(onClick = onClick) else Modifier)
            .heightIn(min = 48.dp)
            .padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.semantics { contentDescription = one.label }) { StepSign(one.state) }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(1.dp)) {
            Text(
                one.name,
                color = if (one.state == "skip" || one.state == "wait") p.mute else p.fg,
                fontSize = if (one.code) 13.5.sp else 14.5.sp,
                fontFamily = if (one.code) FontFamily.Monospace else null,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // 失败的原因写全些，用时另起一行；别的一行写完，用时不截掉
            val bad = one.state == "fail" && one.text.isNotEmpty()
            if (bad) Text(one.text, color = p.red, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 3, overflow = TextOverflow.Ellipsis)
            Row {
                if (one.text.isNotEmpty() && !bad) {
                    Text(
                        one.text,
                        color = p.mute,
                        fontSize = 13.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                }
                if (one.took.isNotEmpty()) {
                    val dot = if (one.text.isEmpty() || bad) "" else " · "
                    Text(dot + one.took, color = p.mute, fontSize = 13.sp, maxLines = 1, softWrap = false)
                }
            }
        }
        if (one.url.isNotEmpty()) BarButton(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) { openUrl(context, one.url) }
        if (one.output) Box(Modifier.padding(end = 5.dp)) { Ico(R.drawable.ic_chevron_right, p.mute, size = 16.dp) }
    }
}

/** 自动回答过的：什么时候、问的什么、怎么答的、照哪几条规则。 */
@Composable
private fun AnswersSheet(list: List<AnswerView>, onDismiss: () -> Unit) {
    val p = kuai
    Sheet(onDismiss) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            SheetTitle(stringResource(R.string.auto_answer))
            list.forEachIndexed { i, one ->
                if (i > 0) Box(Modifier.fillMaxWidth().padding(start = 20.dp).height(1.dp).background(p.line))
                Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 11.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("${one.at} · ${one.on}", color = p.mute, fontSize = 13.sp, modifier = Modifier.weight(1f))
                        Text(one.said, color = if (one.denied) p.red else p.fg, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                    }
                    Text(one.asked, color = p.fg, fontSize = 14.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace)
                    if (one.rules.isNotEmpty()) Text(one.rules, color = p.mute, fontSize = 12.5.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
                }
            }
        }
    }
}

/** 一步的输出，占一整页。 */
@Composable
internal fun StepScreen(core: Core, host: String, run: RunView, index: UInt, onBack: () -> Unit) {
    val step = run.steps.firstOrNull { it.index == index } ?: return
    val p = kuai
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var got by remember { mutableStateOf<StepText?>(null) }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        val sub = listOf(step.label, step.took).filter { it.isNotEmpty() }.joinToString(" · ")
        TitleBar(step.name, sub, onBack, leading = { Box(Modifier.padding(start = 2.dp)) { StepSign(step.state, 20.dp) } }) {
            if (step.url.isNotEmpty()) BarButton(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) { openUrl(context, step.url) }
            val text = got?.text.orEmpty()
            if (text.isNotEmpty()) BarButton(R.drawable.ic_copy, stringResource(R.string.copy)) { copyText(clipboard, scope, text) }
        }
        StepOutput(core, host, run.id, step) { got = it }
    }
}

/** 一步的输出：正在做的隔一会儿再读，停在最底下的跟着滚。没有输出的写它的结果。 */
@Composable
internal fun StepOutput(core: Core, host: String, run: String, step: RunStep, onText: (StepText) -> Unit = {}) {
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
    if (!step.output || now == null) {
        Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
            val said = why ?: if (step.output) null else step.text.ifEmpty { step.label }
            if (said == null) {
                Spinner(20.dp)
            } else {
                val bad = why != null || step.state == "fail"
                Text(said, color = if (bad) p.red else p.mute, fontSize = 14.5.sp, textAlign = TextAlign.Center)
            }
        }
        return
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
        LazyColumn(Modifier.fillMaxSize().background(p.termBg), list, PaddingValues(horizontal = 14.dp, vertical = 10.dp)) {
            if (now.cut.isNotEmpty()) item { Said(now.cut, p.mute) }
            if (now.command.isNotEmpty()) item { Said(now.command, p.mute) }
            items(lines.size) { i -> Said(lines[i], p.fg) }
            if (now.end.isNotEmpty()) item { Said(now.end, p.red) }
            item { Spacer(Modifier.navigationBarsPadding()) }
        }
    }
}

@Composable
private fun Said(text: String, color: Color) =
    Text(text, color = color, fontSize = 12.5.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace)
