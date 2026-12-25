package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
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
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.TriggerInfo
import io.github.finmoor.kuai.front.RowState
import io.github.finmoor.kuai.front.RunState
import io.github.finmoor.kuai.front.RunView
import io.github.finmoor.kuai.front.TaskView
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** 待查看的小标签。 */
@Composable
internal fun WaitPill(text: String, bad: Boolean = false) {
    val p = kuai
    Text(
        text,
        color = if (bad) p.red else p.waitText,
        fontSize = 12.sp,
        fontWeight = FontWeight.SemiBold,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .clip(RoundedCornerShape(999.dp))
            .background(if (bad) p.red.copy(alpha = 0.14f) else p.waitBg)
            .padding(horizontal = 9.dp, vertical = 2.dp),
    )
}

/** 两行的顶栏：返回、标题、下面一行小字，左边可放程序图标，右边可以放按钮。横屏时矮一些、标题和小字排在一行，
 * 输入法弹出着时收起。 */
@Composable
internal fun TitleBar(
    title: String,
    sub: String?,
    onBack: () -> Unit,
    leading: (@Composable () -> Unit)? = null,
    trailing: @Composable () -> Unit = {},
) {
    if (headerHidden()) return
    val p = kuai
    val back = stringResource(R.string.back)
    val land = isLandscape()
    Row(
        Modifier.fillMaxWidth().heightIn(min = if (land) 48.dp else 56.dp).padding(start = 4.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            Modifier.size(if (land) 44.dp else 48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_left, p.fg)
        }
        leading?.invoke()
        val start = if (leading != null) 4.dp else 0.dp
        if (land) {
            Row(Modifier.weight(1f).padding(start = start), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    title,
                    color = p.fg,
                    fontSize = 15.5.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.alignByBaseline().weight(1f, fill = false),
                )
                if (!sub.isNullOrEmpty()) {
                    Text(
                        sub,
                        color = p.mute,
                        fontSize = 12.5.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.alignByBaseline().weight(1f, fill = false),
                    )
                }
            }
        } else {
            Column(Modifier.weight(1f).padding(start = start)) {
                Text(
                    title,
                    color = p.fg,
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!sub.isNullOrEmpty()) {
                    Text(sub, color = p.mute, fontSize = 12.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        trailing()
    }
}

@Composable
internal fun Toggle(on: Boolean, label: String, enabled: Boolean = true, onChange: ((Boolean) -> Unit)?) {
    val p = kuai
    Switch(
        checked = on,
        onCheckedChange = onChange,
        enabled = enabled,
        modifier = Modifier.semantics { contentDescription = label },
        colors = SwitchDefaults.colors(
            checkedThumbColor = p.onAcc,
            checkedTrackColor = p.accFill,
            checkedBorderColor = p.accFill,
            uncheckedThumbColor = p.mute,
            uncheckedTrackColor = p.high,
            uncheckedBorderColor = p.line,
        ),
    )
}

@Composable
private fun enabledText(task: TaskView): String =
    stringResource(if (task.enabled) R.string.task_enabled else R.string.task_paused) + " · " + task.schedule

/** 没成的（启动失败、步骤失败、运行失败…）。 */
private fun RunView.bad() = tone == "bad"

/** 状态的颜色：在跑的蓝、等人的黄、没成的红，别的灰。 */
@Composable
private fun RunView.color(): Color = when (tone) {
    "acc" -> kuai.accText
    "warn" -> kuai.waitText
    "bad" -> kuai.red
    else -> kuai.mute
}

/** 「已完成 · 用时 6 分」这样的一句：状态，有用时的带上。 */
@Composable
private fun stateText(run: RunView): String =
    if (run.took.isEmpty()) run.label else run.label + " · " + stringResource(R.string.took, run.took)

/**
 * 首页「任务」标签：一个任务一张卡片，写最后一次运行，要处理的排在前面（核心排好的）；开关启用、暂停。
 * 任务在电脑版、网页版上添加、修改。
 */
@Composable
fun TasksTab(core: Core, host: HostView, tasks: List<TaskView>?, modifier: Modifier, onOpen: (String) -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    // 点了开关、主机还没推来新的：先照点的显示
    val pending = remember { mutableStateMapOf<String, Boolean>() }
    var error by remember { mutableStateOf<String?>(null) }
    Column(modifier.fillMaxWidth().verticalScroll(rememberScrollState()).wide()) {
        when {
            tasks == null -> Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) { Spinner(22.dp) }
            tasks.isEmpty() -> Text(
                stringResource(R.string.no_tasks),
                color = p.mute,
                fontSize = 14.5.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(top = 56.dp, bottom = 16.dp),
            )
            else -> tasks.forEach { task ->
                if (pending[task.id] == task.enabled) pending.remove(task.id)
                val on = pending[task.id] ?: task.enabled
                TaskCard(task.copy(enabled = on), onClick = { onOpen(task.id) }) { want ->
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
        if (tasks != null) {
            Text(
                stringResource(R.string.tasks_footer),
                color = p.mute,
                fontSize = 13.sp,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, top = 14.dp, bottom = 24.dp),
            )
        }
        Spacer(Modifier.navigationBarsPadding())
    }
}

/**
 * 一张任务卡片：运行什么、名字；什么时候运行、在哪；最后一次运行（要处理的标出来）；右边开关。有没跑完的、
 * 要处理的运行时写它：接着聊的对话在等确认的那一次不一定是最后一次。
 */
@Composable
private fun TaskCard(task: TaskView, onClick: () -> Unit, onToggle: (Boolean) -> Unit) {
    val p = kuai
    val last = task.runs.firstOrNull { it.going || it.attention } ?: task.runs.firstOrNull()
    val shape = RoundedCornerShape(20.dp)
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 10.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(p.surf)
            .clickable(onClick = onClick)
            .padding(start = 16.dp, end = 10.dp, top = 13.dp, bottom = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        val dim = if (task.enabled) 1f else 0.62f
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TaskIcon(task, p.fg.copy(alpha = dim), size = 18.dp)
                Text(
                    task.name,
                    color = p.fg.copy(alpha = dim),
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            val whenText = if (task.enabled) {
                if (task.next.isEmpty()) task.schedule else stringResource(R.string.task_when_next, task.schedule, task.next)
            } else {
                stringResource(R.string.task_paused) + " · " + task.schedule
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    whenText + " · " + task.place,
                    color = p.mute.copy(alpha = dim),
                    fontSize = 13.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                task.runner?.let { RunnerIcon(it, p.mute.copy(alpha = dim)) }
            }
            if (last == null) {
                Text(stringResource(R.string.no_runs), color = p.mute.copy(alpha = dim), fontSize = 13.5.sp)
            } else {
                val color = if (last.bad() || last.tone == "warn") last.color() else p.mute.copy(alpha = dim)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (last.attention) Ico(if (last.bad()) R.drawable.ic_circle_x else R.drawable.ic_shield, color, size = 14.dp)
                    val what = when {
                        last.failed.isNotEmpty() -> last.label + " · " + last.failed
                        last.bad() || last.state == RunState.SKIPPED ->
                            listOf(last.label, last.line).filter { it.isNotEmpty() }.joinToString(" · ")
                        else -> stateText(last)
                    }
                    Text(
                        last.at + " · " + what,
                        color = color,
                        fontSize = 13.5.sp,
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
        TitleBar(task.name, enabledText(task), onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).wide()) {
            if (task.prompt.isNotEmpty()) {
                Text(
                    task.prompt,
                    color = p.fg,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 12.dp),
                )
            }
            TaskLacks(core, host.id, task)
            Group {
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
            }
            trigger?.error?.takeIf { it.isNotEmpty() && task.enabled }?.let { ErrorLine(stringResource(R.string.trigger_error, it)) }
            Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp)) {
                SecondaryButton(stringResource(R.string.run_now), icon = R.drawable.ic_play, busy = busy) {
                    if (busy) return@SecondaryButton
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
                Text(
                    stringResource(R.string.no_runs),
                    color = p.mute,
                    fontSize = 14.sp,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                )
            } else {
                Group {
                    task.runs.forEachIndexed { i, run ->
                        if (i > 0) Box(Modifier.fillMaxWidth().padding(start = 16.dp).height(1.dp).background(p.line))
                        RunLine(run, onClick = if (opens(run)) ({ onRun(run) }) else null)
                    }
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

/** 浅底的按钮，占满一行。`tall`：和 [WideButton] 摆在一起，一样高；`fill`：弹层里底色和 `surf` 一样，另给一个。 */
@Composable
internal fun SecondaryButton(text: String, icon: Int? = null, busy: Boolean = false, tall: Boolean = false, fill: Color = kuai.surf, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .height(if (tall) 52.dp else 48.dp)
            .clip(RoundedCornerShape(if (tall) 16.dp else 14.dp))
            .background(fill)
            .clickable(onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (busy) {
            Spinner(18.dp)
        } else {
            if (icon != null) {
                Ico(icon, p.fg, size = 17.dp)
                Spacer(Modifier.size(8.dp))
            }
            Text(text, color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun RunLine(run: RunView, onClick: (() -> Unit)?) {
    val p = kuai
    Column(
        Modifier
            .fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(run.at, color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
            RunStatus(run)
        }
        // 哪一步失败了写在原因前面；最后一行是程序的状态栏时核心给别的
        val line = if (run.failed.isEmpty()) run.line else listOf(run.failed, run.line).filter { it.isNotEmpty() }.joinToString(" · ")
        if (line.isNotEmpty()) {
            Text(line, color = p.mute, fontSize = 13.5.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        val context = LocalContext.current
        if (run.linkUrl.isNotEmpty()) {
            Row(
                Modifier.clip(RoundedCornerShape(8.dp)).clickable { openUrl(context, run.linkUrl) }.padding(vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Ico(R.drawable.ic_external_link, p.accText, size = 14.dp)
                Text(run.link, color = p.accText, fontSize = 13.5.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (run.retry.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Ico(R.drawable.ic_hourglass, p.mute, size = 13.dp)
                Text(run.retry, color = p.mute, fontSize = 13.sp)
            }
        }
    }
}

@Composable
private fun RunStatus(run: RunView) {
    val p = kuai
    when {
        run.attention -> WaitPill(run.label, bad = run.bad())
        run.state == RunState.RUNNING -> Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Pulse(p.accText)
            Text(stateText(run), color = p.accText, fontSize = 12.5.sp, maxLines = 1)
        }
        else -> Text(stateText(run), color = run.color(), fontSize = 12.5.sp, maxLines = 1)
    }
}

/** 运行页、终端画面页顶栏左边的程序图标。 */
@Composable
private fun RunTile(task: TaskView?, run: RunView) {
    val state = when (run.state) {
        RunState.RUNNING -> RowState.RUNNING
        RunState.ASKING -> RowState.WAITING
        else -> null
    }
    // 这次运行的不一定是任务现在的内容（后来改过）
    val mark = if (run.ai || task == null) null else run.steps.firstOrNull { it.part == "run" }?.mark ?: task.mark
    ToolTile(
        task?.tool ?: io.github.finmoor.kuai.front.Tool.Shell,
        state,
        terminal = false,
        size = 34.dp,
        radius = 10.dp,
        icon = mark?.let { { tint -> MarkIcon(it, "job", tint, 17.dp) } },
    )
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
            TitleBar(task?.name ?: "", run.at + " · " + stateText(run) + why, onBack, leading = { RunTile(task, run) }) {
                run.runner?.let { Box(Modifier.padding(end = 8.dp)) { RunnerIcon(it, p.mute, 18.dp) } }
                if (exports || find.ready) BarButton(R.drawable.ic_ellipsis_vertical, stringResource(R.string.more)) { menu = true }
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
                    val color = if (main?.state == "fail") p.red else p.mute
                    Text(said, color = color, fontSize = 14.5.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp))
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
                    fontSize = 13.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 18.dp, vertical = 8.dp),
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
                        .padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 14.dp)
                        .navigationBarsPadding()
                        .wide(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (screen) {
                        Box(Modifier.weight(1f)) {
                            SecondaryButton(stringResource(R.string.run_screen), icon = R.drawable.ic_terminal, onClick = onScreen)
                        }
                    }
                    if (next) {
                        Box(Modifier.weight(1f)) {
                            AccentButton(
                                stringResource(if (moved != null) R.string.open_chat else R.string.continue_chat),
                                icon = R.drawable.ic_message_square,
                                busy = continuing,
                            ) {
                                if (moved != null) return@AccentButton onChat(moved)
                                if (continuing) return@AccentButton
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
            .padding(horizontal = 16.dp, vertical = 14.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(p.red.copy(alpha = 0.09f))
            .padding(horizontal = 16.dp, vertical = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Ico(R.drawable.ic_circle_x, p.red, size = 22.dp, modifier = Modifier.padding(top = 1.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.run_failed), color = p.red, fontSize = 15.5.sp, fontWeight = FontWeight.SemiBold)
            if (reason.isNotEmpty()) Text(reason, color = p.fg, fontSize = 14.5.sp, lineHeight = 23.sp)
            Text(stringResource(R.string.run_failed_sub), color = p.mute, fontSize = 13.5.sp, lineHeight = 21.sp, modifier = Modifier.padding(top = 2.dp))
        }
    }
}

/** 主色渐变的按钮，占满所在的格子。 */
@Composable
internal fun AccentButton(text: String, icon: Int? = null, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(14.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .height(48.dp)
            .shadow(6.dp, shape, ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(shape)
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
            .clickable(onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center,
    ) {
        if (busy) {
            Spinner(18.dp)
        } else {
            if (icon != null) {
                Ico(icon, p.onAcc, size = 18.dp)
                Spacer(Modifier.size(8.dp))
            }
            Text(text, color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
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
            TitleBar(stringResource(R.string.run_screen), listOfNotNull(task?.name, run.at).joinToString(" · "), onBack)
            Box(Modifier.weight(1f)) {
                if (term != null) TerminalBody(core, host.id, term) else RunScreenBody(core, host.id, run.id)
            }
        }
    }
}
