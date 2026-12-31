package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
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
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 没成的：失败的几种，还有等人回答等到了时限的。 */
private fun RunView.bad() = tone == "bad" || state == RunState.TIMEOUT

/** 状态的颜色：等人的琥珀，没成的红；自己会接着做的（等代理、等额度重置）和别的是次要文字。 */
@Composable
private fun RunView.color(): Color = when {
    bad() -> kuai.bad
    state == RunState.ASKING -> kuai.wait
    else -> kuai.mute
}

/** 「已完成 · 用时 6 分」这样的一句：状态，有用时的带上。 */
@Composable
private fun stateText(run: RunView): String =
    if (run.took.isEmpty()) run.label else run.label + " · " + stringResource(R.string.took, run.took)

/** 对任务做的两样：启用、暂停，立即运行。 */
private class TaskActs(private val core: Core, private val host: String, private val scope: CoroutineScope) {
    /** 点了开关、主机还没推来新的：先照点的显示 */
    private val wanted = mutableStateMapOf<String, Boolean>()

    /** 正在开始运行的那个 */
    var starting by mutableStateOf<String?>(null)
    var error by mutableStateOf<String?>(null)

    fun on(task: TaskView): Boolean = wanted[task.id] ?: task.enabled

    /** 主机推来新的了。 */
    fun settle(tasks: List<TaskView>) = tasks.forEach { if (wanted[it.id] == it.enabled) wanted.remove(it.id) }

    fun enable(id: String, want: Boolean) {
        wanted[id] = want
        error = null
        scope.launch {
            call { core.taskEnable(host, id, want) }.onFailure {
                wanted.remove(id)
                error = it.reason()
            }
        }
    }

    fun run(id: String) {
        starting = id
        error = null
        scope.launch {
            call { core.taskRunNow(host, id) }.onFailure { error = it.reason() }
            starting = null
        }
    }
}

@Composable
private fun rememberTaskActs(core: Core, host: String, tasks: List<TaskView>?): TaskActs {
    val scope = rememberCoroutineScope()
    val acts = remember(core, host) { TaskActs(core, host, scope) }
    LaunchedEffect(tasks) { acts.settle(tasks.orEmpty()) }
    return acts
}

/**
 * 首页「任务」标签：一个任务一行，要处理的排在前面（核心排好的）；按住立即运行、启用或暂停。
 * 任务在电脑版、网页版上添加、修改。
 */
@Composable
fun TasksTab(core: Core, host: HostView, tasks: List<TaskView>?, scroll: ScrollState, pad: PaddingValues, onOpen: (String) -> Unit) {
    val acts = rememberTaskActs(core, host.id, tasks)
    var menu by remember { mutableStateOf<String?>(null) }
    Rolling(pad, scroll) {
        when {
            tasks == null -> Waiting(stringResource(R.string.reading))
            tasks.isEmpty() -> Blank(R.drawable.ic_clock, stringResource(R.string.no_tasks))
            else -> tasks.forEach { task -> TaskLine(task, acts.on(task), onLong = { menu = task.id }) { onOpen(task.id) } }
        }
        ErrorLine(acts.error)
        if (tasks != null) Lead(stringResource(R.string.tasks_footer), Modifier.padding(top = 12.dp))
    }
    tasks?.firstOrNull { it.id == menu }?.let { task ->
        Sheet({ menu = null }, task.name) {
            MenuRow(R.drawable.ic_play, stringResource(R.string.run_now)) {
                menu = null
                acts.run(task.id)
            }
            SwitchRow(stringResource(R.string.enable_task), acts.on(task), icon = R.drawable.ic_power) { acts.enable(task.id, it) }
        }
    }
}

/**
 * 一个任务：名称，下面是什么时候运行、在哪；右边一格：要处理的、没成的写状态，在跑的是筷子，暂停的写「已暂停」，别的写下次什么时候。
 * 有没跑完的、要处理的运行时看它：接着聊的对话在等确认的那一次不一定是最后一次。
 */
@Composable
private fun TaskLine(task: TaskView, on: Boolean, onLong: () -> Unit, onClick: () -> Unit) {
    val p = kuai
    val last = task.runs.firstOrNull { it.going || it.attention } ?: task.runs.firstOrNull()
    RowItem(
        task.name,
        sub = task.schedule + " · " + task.place,
        off = !on,
        beside = task.runner?.let { { Box(Modifier.padding(start = 8.dp)) { RunnerIcon(it, p.dim) } } },
        onLong = onLong,
        onClick = onClick,
    ) {
        when {
            last?.state == RunState.RUNNING -> Sticks(modifier = Modifier.semantics { contentDescription = last.label })
            last?.state == RunState.ASKING -> Tail(last.label, p.wait)
            !on -> Tail(stringResource(R.string.task_paused))
            last?.going == true || last?.bad() == true -> Tail(last.label, last.color())
            else -> Tail(task.next)
        }
    }
}

/** 一个任务：启用、下次什么时候，运行什么、前后步骤和规则，运行记录（点开看那一次）；底下是「立即运行」。 */
@Composable
fun TaskScreen(core: Core, host: HostView, task: TaskView, onBack: () -> Unit, onRun: (RunView) -> Unit) {
    BackHandler(onBack = onBack)
    val acts = rememberTaskActs(core, host.id, remember(task) { listOf(task) })
    // 挂着触发器的：写成的一句、没生效的原因；隔一会儿再问（可能刚生效、刚失效）
    var trigger by remember(task.id) { mutableStateOf<TriggerInfo?>(null) }
    LaunchedEffect(host.id, host.status, task.id, task.event, task.enabled) {
        while (task.event) {
            call { core.taskTrigger(host.id, task.id) }.onSuccess { trigger = it }
            delay(20_000)
        }
        trigger = null
    }
    Page(
        head = { TopBar(task.name, onBack, sub = task.place + " · " + host.name) },
        foot = {
            FootColumn(error = acts.error) {
                Btn(stringResource(R.string.run_now), kind = Kind.MAIN, wide = true, busy = acts.starting != null) { acts.run(task.id) }
            }
        },
    ) { pad ->
        Rolling(pad) {
            TaskLacks(core, host.id, task)
            trigger?.error?.takeIf { it.isNotEmpty() && task.enabled }?.let { Notice(R.drawable.ic_triangle_alert, stringResource(R.string.trigger_error, it), kuai.bad) }
            val on = acts.on(task)
            SwitchRow(stringResource(R.string.enable_task), on, sub = if (on && task.next.isNotEmpty()) dotted(stringResource(R.string.task_next, task.next), task.nextHost) else null) {
                acts.enable(task.id, it)
            }
            SectionLabel(stringResource(R.string.task_content))
            Field(stringResource(R.string.task_when), task.schedule, note = dotted(task.scheduleHost, task.scheduleBy).ifEmpty { null })
            trigger?.let { Field(stringResource(R.string.trigger), it.text) }
            Field(stringResource(if (task.job.isEmpty()) R.string.program else R.string.type_label), task.program.ifEmpty { "—" })
            // 运行命令的写命令，别的种类写填了什么
            if (task.job.isNotEmpty() && task.command.isNotEmpty()) Field(stringResource(R.string.will_run), task.commandLine, mono = true)
            task.runner?.let { Field(stringResource(R.string.runner), it.tip) }
            task.facts.forEach { Field(it.label, it.value) }
            if (task.prompt.isNotEmpty()) Field(stringResource(R.string.task_prompt), task.prompt)
            StepsField(stringResource(R.string.before_run), task.chain.takeWhile { !it.core })
            StepsField(stringResource(R.string.after_run), task.chain.dropWhile { !it.core }.drop(1))
            task.rules.forEach { Field(it.label, it.value) }
            SectionLabel(stringResource(R.string.runs))
            if (task.runs.isEmpty()) Lead(stringResource(R.string.no_runs))
            task.runs.forEach { run -> RunLine(run, onClick = if (opens(run)) ({ onRun(run) }) else null) }
        }
    }
}

/** 几段用「 · 」连起来，空的不要。 */
private fun dotted(vararg parts: String) = parts.filter { it.isNotEmpty() }.joinToString(" · ")

/** 点得开的运行：开着终端的、读得到回答的、存着画面的、启动失败的（看原因），有步骤的、能停下的。跳过的、转成
 * 普通会话的没什么可看。 */
private fun opens(run: RunView): Boolean =
    run.term != null || run.answer || run.screen || run.state == RunState.FAILED || run.canContinue || run.chat != null ||
        run.action == "open" || run.action == "view" || run.cancel.isNotEmpty()

/** 一次运行：时刻、右边是状态（跑完的只写用了多久），下面是最后一行，有链接、要重试的再各写一行。 */
@Composable
private fun RunLine(run: RunView, onClick: (() -> Unit)?) {
    val p = kuai
    Column(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.rowTap(onClick = onClick) else Modifier)
            .heightIn(min = 48.dp)
            .padding(horizontal = EDGE, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
            Text(run.at, color = p.fg, modifier = Modifier.weight(1f))
            when (run.state) {
                RunState.RUNNING -> Sticks(modifier = Modifier.semantics { contentDescription = run.label })
                RunState.DONE, RunState.ENDED -> Tail(run.took.ifEmpty { run.label })
                else -> Tail(run.label, run.color())
            }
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
        if (run.retry.isNotEmpty()) Text(run.retry, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
    }
}

/**
 * 一次运行。还在运行、等待确认的是它的会话（照常能输入，确认可以直接答）：连着对话的和会话页一样按设置先看对话
 * 或终端，顶栏上切换（[rememberTalkShow]）；跑完了的先看 AI 的回答（Claude Code、Codex 自己存的对话），底下
 * 「终端画面」看电脑上的最后一屏，「继续对话」开对话会话接着说；读不到回答的看终端画面；启动失败的写原因。设了
 * 步骤的，各步在顶栏下面排成一排（[StepChips]），点一个看它的输出。
 *
 * 「继续对话」开的对话会话算这次运行的：这一页原地换成它（带输入框，也能切换），会话列表不列。在电脑上转成了普通
 * 会话的才在会话列表里，这里「打开对话」（[onChat]）去看它。[found]：从「搜索对话」来的，停在搜到的那一处。
 */
@OptIn(ExperimentalLayoutApi::class)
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
    val context = LocalContext.current
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var continuing by remember(run.id) { mutableStateOf(false) }
    var error by remember(run.id) { mutableStateOf<String?>(null) }
    // 这次运行接着聊的对话；转成了普通会话的那个
    val chat = run.chat
    val moved = run.movedChat
    // 对话开出来了（运行记录推过来了）：按钮不用再转
    LaunchedEffect(chat) { if (chat != null) continuing = false }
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
    var redoing by remember(run.id, run.redo) { mutableStateOf(false) }
    val redo = {
        redoing = true
        error = null
        scope.launch {
            call { core.taskRedo(host.id, run.id) }.onFailure {
                error = it.reason()
                redoing = false
            }
        }
        Unit
    }
    // 打开时定下看哪个：看着的时候程序停下了、会话结束了，不换掉正看着的。接着聊的对话结束了重新定一次
    // （打开时它可能正等确认，那时还不算读得到回答）；运行前的步骤做完了、刚开起终端的也是
    val live = remember(run.id, chat != null, run.term) { run.term != null && !run.answer && run.state != RunState.DONE }
    val answer = remember(run.id, chat != null) { run.answer }
    // 看着哪一步：点过的照点的。没点过的，运行内容还没开始时跟着做到的那步走，有可看的了就定下来：拦下的、失败的那步在前，
    // 接着聊的、从搜索来的看对话
    val main = run.steps.indexOfFirst { it.part == "run" }
    val has = chat != null || run.term != null || run.answer || run.screen || run.state == RunState.FAILED
    val first = remember(run.id, has, chat != null) { if (chat != null || found != null) main else run.look.toInt() }
    var picked by rememberSaveable(run.id) { mutableStateOf<Int?>(null) }
    val at = picked ?: if (has) first else run.look.toInt()
    val step = run.steps.getOrNull(at)?.takeIf { it.part != "run" }
    // 这一步的输出，给「复制」
    var text by remember(run.id, at) { mutableStateOf("") }
    // 还开着的会话：接着聊的对话，没有就是这次运行自己的终端
    val session = chat ?: run.term?.takeIf { live }
    val show = rememberTalkShow(host.id, session ?: "", session != null, run.liveTalk, run.liveSaved, chat != null, found)
    // 对话和终端换着看，两边没发的字都留着
    val kept = rememberSaveableStateHolder()
    // 链接在哪个会话里：开着的，别的是只看的这一次
    val place = session ?: run.term?.takeIf { !answer } ?: "run:${run.id}"
    val find = remember(place, found) { ChatFind(found) }
    var menu by remember(run.id) { mutableStateOf(false) }
    val exports = session != null && run.liveExport || run.answer
    // 下面是终端、对话：自己有输入框，停止放到顶栏上
    val typing = step == null && session != null
    val ends = run.cancel == "run" || run.cancel == "now" || run.cancel == "after"
    val endText = stringResource(
        when (run.cancel) {
            "run" -> R.string.cancel_run
            "now" -> R.string.stop_run
            else -> R.string.stop_steps
        },
    )
    // 正在做的停下来就接不上了，先问
    var sure by remember(run.id, run.cancel) { mutableStateOf(false) }
    val halt = { if (run.cancel == "now") sure = true else stop() }
    val head: @Composable () -> Unit = {
        Column {
            // 超时的带上等了多久（核心写成「· 1 小时内未回答」）
            val why = if (run.state == RunState.TIMEOUT && run.endedNote.isNotEmpty()) " " + run.endedNote else ""
            TopBar(task?.name ?: "", onBack, sub = dotted(run.at, run.atHost, stateText(run)) + why, mark = run.runner?.let { { RunnerIcon(it, p.mute, 16.dp) } }) {
                if (step != null && step.url.isNotEmpty()) BarButton(R.drawable.ic_external_link, stringResource(R.string.open_in_browser)) { openUrl(context, step.url) }
                if (text.isNotEmpty()) BarButton(R.drawable.ic_copy, stringResource(R.string.copy)) { copyText(clipboard, scope, text) }
                if (typing && show.switches) TalkSwitch(show.wants) { show.pick(!show.wants) }
                if (run.redo && typing) BarButton(R.drawable.ic_refresh_cw, stringResource(R.string.redo_step), busy = redoing, onClick = redo)
                if (ends && typing) BarButton(R.drawable.ic_square, endText, busy = stopping, onClick = halt)
                if (exports || find.ready) BarButton(R.drawable.ic_ellipsis, stringResource(R.string.more)) { menu = true }
            }
            if (!WindowInsets.isImeVisible) {
                if (run.notice.isNotEmpty()) {
                    Notice(R.drawable.ic_hourglass, run.notice, p.mute) {
                        if (run.cancel == "retry") {
                            if (stopping) Sticks(20.dp) else TextLink(stringResource(R.string.cancel_retry), onClick = stop)
                        }
                    }
                }
                StepChips(run, at) { picked = it }
            }
            if (typing) error?.let { Notice(R.drawable.ic_triangle_alert, it, p.bad) }
        }
    }
    val note = when {
        chat != null -> ""
        moved != null -> stringResource(R.string.run_continued)
        !live -> run.noContinue
        else -> ""
    }
    // 看着回答时可以另看终端画面；看着终端、接着聊的不用（对话页自己有输入框）
    val screen = chat == null && answer && run.state != RunState.FAILED
    val next = chat == null && (moved != null || run.canContinue)
    val foot: (@Composable () -> Unit)? = if (typing || !(ends || run.redo || screen || next || note.isNotEmpty() || error != null)) null else ({
        FootColumn(note, error) {
            if (run.redo) Btn(stringResource(R.string.redo_step), kind = Kind.SOFT, wide = true, busy = redoing, onClick = redo)
            if (ends) Btn(endText, kind = Kind.SOFT, wide = true, busy = stopping, onClick = halt)
            if (screen || next) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    if (screen) Btn(stringResource(R.string.run_screen), Modifier.weight(1f), Kind.SOFT, wide = true, onClick = onScreen)
                    if (next) {
                        Btn(stringResource(if (moved != null) R.string.open_chat else R.string.continue_chat), Modifier.weight(1f), Kind.MAIN, wide = true, busy = continuing) {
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
        }
    })
    if (sure) {
        Confirm(stringResource(R.string.stop_run_ask), stringResource(R.string.stop_run_note), stringResource(R.string.stop_run), onDismiss = { sure = false }) {
            sure = false
            stop()
        }
    }
    LinkHost(rememberFileNav(core, host, place)) {
        CompositionLocalProvider(LocalChatFind provides find) {
            val term = run.term
            when {
                step != null -> Page(head = head, foot = foot) { pad -> StepOutput(core, host.id, run.id, step, pad) { text = it.text } }
                session != null && run.liveTalk && show.wants -> kept.SaveableStateProvider("talk/$session") {
                    ChatBody(core, host.id, session, task?.tool, onTerminal = { show.pick(false) }, head = head)
                }
                session != null -> TermPage(head) {
                    kept.SaveableStateProvider("term/$session") { TerminalBody(core, host.id, session, chat = show.wants) }
                }
                run.state == RunState.FAILED -> Page(head = head, foot = foot) { pad ->
                    val why = listOf(run.last, stringResource(R.string.run_failed_sub)).filter { it.isNotEmpty() }.joinToString("\n")
                    Rolling(pad) { Empty(R.drawable.ic_circle_x, stringResource(R.string.run_failed), why, bad = true) }
                }
                answer -> ChatBody(core, host.id, "run:${run.id}", task?.tool, run = true, head = head, foot = foot)
                term != null -> TermPage(head, foot) { TerminalBody(core, host.id, term) }
                run.screen -> TermPage(head, foot) {
                    Box(if (foot == null) Modifier.navigationBarsPadding() else Modifier) { RunScreenBody(core, host.id, run.id) }
                }
                else -> Page(head = head, foot = foot) { pad ->
                    val core = run.steps.getOrNull(main)
                    val said = when {
                        core == null -> run.line.ifEmpty { run.label }
                        core.state == "wait" -> stringResource(R.string.run_waits)
                        core.text.isNotEmpty() -> core.text
                        core.state != "skip" && run.ended -> stringResource(R.string.run_no_screen)
                        else -> core.label
                    }
                    Below(pad) { Blank(0, said) }
                }
            }
        }
    }
    if (menu) RecordMenu(core, host.id, session?.takeIf { run.liveExport } ?: "run:${run.id}", find, exports) { menu = false }
}

/** 一次运行在电脑上的终端画面：会话还开着的是它的终端，结束了的是存下的最后一屏（照电脑的列数，可横着滑）。 */
@Composable
fun RunTermScreen(core: Core, host: HostView, task: TaskView?, run: RunView, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val term = remember(run.id) { run.term }
    LinkHost(rememberFileNav(core, host, term ?: "run:${run.id}")) {
        TermPage(head = { TopBar(stringResource(R.string.run_screen), onBack, sub = dotted(task?.name.orEmpty(), run.at, run.atHost)) }) {
            if (term != null) TerminalBody(core, host.id, term) else RunScreenBody(core, host.id, run.id)
        }
    }
}
