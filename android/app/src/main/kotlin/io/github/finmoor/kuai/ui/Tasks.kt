package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.TriggerInfo
import io.github.finmoor.kuai.front.RunState
import io.github.finmoor.kuai.front.RunView
import io.github.finmoor.kuai.front.TaskView
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

@Composable
private fun enabledText(task: TaskView): String =
    stringResource(if (task.enabled) R.string.task_enabled else R.string.task_paused) + " · " + task.schedule

/** 没成的（启动失败、步骤失败、运行失败…）。 */
private fun RunView.bad() = tone == "bad"

/** 状态的颜色：等人的琥珀、没成的红，别的是次要文字。 */
@Composable
private fun RunView.color(): Color = when (tone) {
    "warn" -> kuai.wait
    "bad" -> kuai.bad
    else -> kuai.mute
}

/** 「已完成 · 用时 6 分」这样的一句：状态，有用时的带上。 */
@Composable
private fun stateText(run: RunView): String =
    if (run.took.isEmpty()) run.label else run.label + " · " + stringResource(R.string.took, run.took)

/**
 * 首页「任务」标签：一个任务一行，写最后一次运行，要处理的排在前面（核心排好的）；开关启用、暂停。
 * 任务在电脑版、网页版上添加、修改。
 */
@Composable
fun TasksTab(core: Core, host: HostView, tasks: List<TaskView>?, scroll: ScrollState, pad: PaddingValues, onOpen: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    // 点了开关、主机还没推来新的：先照点的显示
    val pending = remember { mutableStateMapOf<String, Boolean>() }
    var error by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize().verticalScroll(scroll).padding(pad).wide()) {
        when {
            tasks == null -> Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) { Sticks(34.dp) }
            tasks.isEmpty() -> Blank(R.drawable.ic_clock, stringResource(R.string.no_tasks))
            else -> tasks.forEach { task ->
                if (pending[task.id] == task.enabled) pending.remove(task.id)
                val on = pending[task.id] ?: task.enabled
                TaskLine(task.copy(enabled = on), onClick = { onOpen(task.id) }) { want ->
                    pending[task.id] = want
                    error = null
                    scope.launch {
                        call { core.taskEnable(host.id, task.id, want) }.onFailure {
                            pending.remove(task.id)
                            error = it.reason()
                        }
                    }
                }
            }
        }
        ErrorLine(error)
        if (tasks != null) Lead(stringResource(R.string.tasks_footer), Modifier.padding(top = 18.dp))
    }
}

/**
 * 一个任务：名称，下面是什么时候运行、在哪，再下面是最后一次运行（要处理的标出来）；右边开关。有没跑完的、要处理的运行时写
 * 它：接着聊的对话在等确认的那一次不一定是最后一次。
 */
@Composable
private fun TaskLine(task: TaskView, onClick: () -> Unit, onToggle: (Boolean) -> Unit) {
    val p = kuai
    val last = task.runs.firstOrNull { it.going || it.attention } ?: task.runs.firstOrNull()
    Row(
        Modifier.fillMaxWidth().rowTap(onClick = onClick).padding(horizontal = EDGE, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(task.name, color = if (task.enabled) p.fg else p.dim, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val time = if (task.enabled) {
                if (task.next.isEmpty()) task.schedule else stringResource(R.string.task_when_next, task.schedule, task.next)
            } else {
                stringResource(R.string.task_paused) + " · " + task.schedule
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    time + " · " + task.place,
                    color = p.mute,
                    fontSize = 13.5.sp,
                    lineHeight = 19.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                task.runner?.let { RunnerIcon(it, p.dim) }
            }
            if (last == null) {
                Text(stringResource(R.string.no_runs), color = p.dim, fontSize = 13.5.sp, lineHeight = 19.sp)
            } else {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (last.state == RunState.RUNNING) Sticks(16.dp)
                    val what = when {
                        last.failed.isNotEmpty() -> last.label + " · " + last.failed
                        last.bad() || last.state == RunState.SKIPPED ->
                            listOf(last.label, last.line).filter { it.isNotEmpty() }.joinToString(" · ")
                        else -> stateText(last)
                    }
                    Text(
                        last.at + " · " + what,
                        color = if (last.bad() || last.tone == "warn") last.color() else p.dim,
                        fontSize = 13.5.sp,
                        lineHeight = 19.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Toggle(task.enabled, stringResource(R.string.enable_task), onChange = onToggle)
    }
}

/** 一个任务：提示词、在哪运行、运行什么、前后步骤和规则，「立即运行」，运行记录（点开看那一次）。 */
@Composable
fun TaskScreen(core: Core, host: HostView, task: TaskView, onBack: () -> Unit, onRun: (RunView) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    // 挂着触发器的：写成的一句、没生效的原因；隔一会儿再问（可能刚生效、刚失效）
    var trigger by remember(task.id) { mutableStateOf<TriggerInfo?>(null) }
    LaunchedEffect(host.id, host.status, task.id, task.event, task.enabled) {
        while (task.event) {
            call { core.taskTrigger(host.id, task.id) }.onSuccess { trigger = it }
            delay(20_000)
        }
        trigger = null
    }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TopBar(task.name, onBack, sub = enabledText(task))
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            if (task.prompt.isNotEmpty()) {
                Text(
                    task.prompt,
                    color = p.fg,
                    fontSize = 16.sp,
                    lineHeight = 26.sp,
                    modifier = Modifier.padding(start = EDGE, end = EDGE, top = 4.dp, bottom = 14.dp),
                )
            }
            TaskLacks(core, host.id, task)
            Field(stringResource(R.string.location), task.place + " · " + host.name)
            Field(stringResource(if (task.job.isEmpty()) R.string.program else R.string.task_content), task.program.ifEmpty { "—" })
            // 运行命令的写命令，别的种类写填了什么
            if (task.job.isNotEmpty() && task.command.isNotEmpty()) Field(stringResource(R.string.will_run), task.commandLine, mono = true)
            task.runner?.let { Field(stringResource(R.string.runner), it.tip) }
            task.facts.forEach { Field(it.label, it.value) }
            StepsField(stringResource(R.string.before_run), task.chain.takeWhile { !it.core })
            StepsField(stringResource(R.string.after_run), task.chain.dropWhile { !it.core }.drop(1))
            task.rules.forEach { Field(it.label, it.value) }
            if (task.next.isNotEmpty()) Field(stringResource(R.string.next_run), task.next)
            trigger?.let { Field(stringResource(R.string.trigger), it.text) }
            trigger?.error?.takeIf { it.isNotEmpty() && task.enabled }?.let { ErrorLine(stringResource(R.string.trigger_error, it)) }
            Box(Modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp)) {
                Btn(stringResource(R.string.run_now), kind = Kind.MAIN, wide = true, busy = busy, icon = R.drawable.ic_play) {
                    busy = true
                    error = null
                    scope.launch {
                        call { core.taskRunNow(host.id, task.id) }.onFailure { error = it.reason() }
                        busy = false
                    }
                }
            }
            ErrorLine(error)
            SectionLabel(stringResource(R.string.runs))
            if (task.runs.isEmpty()) {
                Lead(stringResource(R.string.no_runs))
            } else {
                task.runs.forEach { run ->
                    RunLine(run, onClick = if (opens(run)) ({ onRun(run) }) else null)
                }
            }
            Spacer(Modifier.height(16.dp).navigationBarsPadding())
        }
    }
}

/** 点得开的运行：开着终端的、读得到回答的、存着画面的、启动失败的（看原因），有步骤的、能停下的。跳过的、转成
 * 普通会话的没什么可看。 */
private fun opens(run: RunView): Boolean =
    run.term != null || run.answer || run.screen || run.state == RunState.FAILED || run.canContinue || run.chat != null ||
        run.action == "open" || run.action == "view" || run.cancel.isNotEmpty()

/** 一次运行：时刻、右边是状态，下面是最后一行，有链接、要重试的再各写一行。 */
@Composable
private fun RunLine(run: RunView, onClick: (() -> Unit)?) {
    val p = kuai
    Column(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.rowTap(onClick = onClick) else Modifier)
            .padding(horizontal = EDGE, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(run.at, color = p.fg, fontSize = 16.sp, lineHeight = 24.sp, modifier = Modifier.weight(1f))
            if (run.state == RunState.RUNNING) Sticks(18.dp)
            Tail(if (run.attention) run.label else stateText(run), run.color())
        }
        // 哪一步失败了写在原因前面；最后一行是程序的状态栏时核心给别的
        val line = if (run.failed.isEmpty()) run.line else listOf(run.failed, run.line).filter { it.isNotEmpty() }.joinToString(" · ")
        if (line.isNotEmpty()) {
            Text(line, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        val context = LocalContext.current
        if (run.linkUrl.isNotEmpty()) {
            Row(
                Modifier.tap(shape = RoundedCornerShape(8.dp)) { openUrl(context, run.linkUrl) }.padding(vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(7.dp),
            ) {
                Ico(R.drawable.ic_external_link, p.mute, size = 15.dp)
                Text(run.link, color = p.fg, fontSize = 14.sp, textDecoration = TextDecoration.Underline, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (run.retry.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                Ico(R.drawable.ic_hourglass, p.mute, size = 14.dp)
                Text(run.retry, color = p.mute, fontSize = 13.5.sp)
            }
        }
    }
}

/**
 * 一次运行。还在运行、等待确认的是它的终端（照常能输入，确认可以直接答）；跑完了的先看 AI 的回答（Claude Code、
 * Codex 自己存的对话），底下「终端画面」看电脑上的最后一屏，「继续对话」开对话会话接着说；读不到回答的
 * 看终端画面；启动失败的写原因。设了步骤的，各步的结果在最上面（[RunSteps]），点了看那一步的输出；运行内容还没
 * 开始、没有开始的，下面是先该看的那一步的输出。
 *
 * 「继续对话」开的对话会话算这次运行的：这一页原地换成它（带输入框），会话列表不列。在电脑上转成了普通
 * 会话的才在会话列表里，这里「打开对话」（[onChat]）去看它。[found]：从「搜索对话」来的，停在搜到的那一处。
 */
@Composable
fun RunScreen(
    core: Core,
    host: HostView,
    task: TaskView?,
    run: RunView,
    found: Found?,
    onBack: () -> Unit,
    onScreen: () -> Unit,
    onChat: (String) -> Unit,
) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var continuing by remember(run.id) { mutableStateOf(false) }
    var error by remember(run.id) { mutableStateOf<String?>(null) }
    // 这次运行接着聊的对话；转成了普通会话的那个
    val chat = run.chat
    val moved = run.movedChat
    // 对话开出来了（运行记录推过来了）：按钮不用再转
    LaunchedEffect(chat) { if (chat != null) continuing = false }
    // 看着哪一步的输出
    var step by rememberSaveable(run.id) { mutableStateOf<Int?>(null) }
    var stopping by remember(run.id, run.cancel) { mutableStateOf(false) }
    val stop = {
        stopping = true
        error = null
        scope.launch {
            call { core.taskRunStop(host.id, run.id) }.onFailure {
                error = it.reason()
                stopping = false
            }
        }
        Unit
    }
    // 打开时定下看哪个：看着的时候程序停下了、会话结束了，不换掉正看着的。接着聊的对话结束了重新定一次
    // （打开时它可能正等确认，那时还不算读得到回答）；运行前的步骤做完了、刚开起终端的也是
    val live = remember(run.id, chat != null, run.term) { run.term != null && !run.answer && run.state != RunState.DONE }
    val answer = remember(run.id, chat != null) { run.answer }
    // 链接在哪个会话里：接着聊的、还开着的终端，别的是只看的这一次
    val place = chat ?: run.term?.takeIf { live || !answer } ?: "run:${run.id}"
    val find = remember(place, found) { ChatFind(found) }
    var menu by remember(run.id) { mutableStateOf(false) }
    val exports = chat != null && run.chatExport || run.answer
    LinkHost(rememberFileNav(core, host, place)) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            // 超时的带上等了多久（核心写成「· 1 小时内未回答」）
            val why = if (run.state == RunState.TIMEOUT && run.endedNote.isNotEmpty()) " " + run.endedNote else ""
            TopBar(task?.name ?: "", onBack, sub = run.at + " · " + stateText(run) + why, mark = run.runner?.let { { RunnerIcon(it, p.mute, 16.dp) } }) {
                if (exports || find.ready) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
            }
            val term = run.term
            RunNotice(run, stopping, stop)
            RunSteps(run, chat != null || term != null && (live || !answer), stopping, { step = it.index?.toInt() }, stop)
            // 运行内容没什么可看的，看拦下它的、正在做的那一步
            val main = run.steps.firstOrNull { it.part == "run" }
            val look = run.steps.getOrNull(run.look.toInt())?.takeIf { it.part != "run" && it.output }
            CompositionLocalProvider(LocalChatFind provides find) { when {
                chat != null && run.chatTerm -> Box(Modifier.weight(1f)) { TerminalBody(core, host.id, chat, chat = true) }
                chat != null -> Box(Modifier.weight(1f)) { ChatBody(core, host.id, chat, task?.tool) }
                live && term != null -> Box(Modifier.weight(1f)) { TerminalBody(core, host.id, term) }
                run.state == RunState.FAILED -> Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
                    FailBlock(run.last)
                }
                answer -> Box(Modifier.weight(1f)) {
                    ChatBody(core, host.id, "run:${run.id}", task?.tool, run = true)
                }
                term != null -> Box(Modifier.weight(1f)) { TerminalBody(core, host.id, term) }
                run.screen -> Box(Modifier.weight(1f)) { RunScreenBody(core, host.id, run.id) }
                look != null -> Box(Modifier.weight(1f)) { StepOutput(core, host.id, run.id, look) }
                else -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    val said = when {
                        main == null -> run.line.ifEmpty { run.label }
                        main.state == "wait" -> stringResource(R.string.run_waits)
                        // 前面拦下了：写拦下它的那步的话
                        main.state == "skip" -> run.steps[run.look.toInt()].text.ifEmpty { main.label }
                        main.text.isNotEmpty() -> main.text
                        run.ended -> stringResource(R.string.run_no_screen)
                        else -> main.label
                    }
                    val color = if (main?.state == "fail") p.bad else p.mute
                    Text(said, color = color, fontSize = 15.sp, lineHeight = 23.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(30.dp))
                }
            } }
            val note = when {
                chat != null -> null
                moved != null -> stringResource(R.string.run_continued)
                run.noContinue.isNotEmpty() && !live -> run.noContinue
                else -> null
            }
            if (note != null) {
                Text(
                    note,
                    color = p.mute,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = EDGE, vertical = 8.dp),
                )
            }
            ErrorLine(error)
            // 看着回答时可以另看终端画面；看着终端、接着聊的不用（对话页自己有输入框）
            val screen = chat == null && answer && run.state != RunState.FAILED
            val next = chat == null && (moved != null || run.canContinue)
            if (chat != null) {
                // 对话页、终端的输入框自己让开导航栏
            } else if (screen || next) {
                Row(
                    Modifier
                        .fillMaxWidth()
                        .background(p.bg)
                        .padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 16.dp)
                        .navigationBarsPadding()
                        .wide(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (screen) {
                        Box(Modifier.weight(1f)) {
                            Btn(stringResource(R.string.run_screen), kind = Kind.SOFT, wide = true, icon = R.drawable.ic_terminal, onClick = onScreen)
                        }
                    }
                    if (next) {
                        Box(Modifier.weight(1f)) {
                            Btn(stringResource(if (moved != null) R.string.open_chat else R.string.continue_chat), kind = Kind.MAIN, wide = true, busy = continuing, icon = R.drawable.ic_message_square) {
                                if (moved != null) return@Btn onChat(moved)
                                continuing = true
                                error = null
                                scope.launch {
                                    // 开好了不换页：运行记录推过来，这一页原地换成对话
                                    call { core.taskContinue(host.id, run.id) }.onFailure {
                                        error = it.reason()
                                        continuing = false
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                Spacer(Modifier.navigationBarsPadding())
            }
        }
    }
    if (menu) RecordMenu(core, host.id, chat ?: "run:${run.id}", find, exports) { menu = false }
    step?.let { index ->
        FullPage({ step = null }) { StepScreen(core, host.id, run, index.toUInt()) { step = null } }
    }
}

/** 启动失败：原因，没有开终端。 */
@Composable
private fun FailBlock(reason: String) {
    val p = kuai
    Row(
        Modifier
            .padding(horizontal = 20.dp, vertical = 14.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(well)
            .padding(horizontal = 18.dp, vertical = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Ico(R.drawable.ic_circle_x, p.bad, size = 20.dp, modifier = Modifier.padding(top = 2.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.run_failed), color = p.fg, fontSize = 16.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold)
            if (reason.isNotEmpty()) Text(reason, color = p.fg, fontSize = 15.sp, lineHeight = 24.sp)
            Text(stringResource(R.string.run_failed_sub), color = p.mute, fontSize = 14.sp, lineHeight = 21.sp, modifier = Modifier.padding(top = 2.dp))
        }
    }
}

/** 一次运行在电脑上的终端画面：会话还开着的是它的终端，结束了的是存下的最后一屏（照电脑的列数，可横着滑）。 */
@Composable
fun RunTermScreen(core: Core, host: HostView, task: TaskView?, run: RunView, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val term = remember(run.id) { run.term }
    LinkHost(rememberFileNav(core, host, term ?: "run:${run.id}")) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            TopBar(stringResource(R.string.run_screen), onBack, sub = listOfNotNull(task?.name, run.at).joinToString(" · "))
            Box(Modifier.weight(1f)) {
                if (term != null) TerminalBody(core, host.id, term) else RunScreenBody(core, host.id, run.id)
            }
        }
    }
}
