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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.pluralStringResource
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
import io.github.finmoor.kuai.core.RunState
import io.github.finmoor.kuai.core.RunView
import io.github.finmoor.kuai.core.TaskView
import kotlinx.coroutines.launch

/** 首页会话列表上面那一行：定时任务，有待查看的运行时写几次。 */
@Composable
fun TasksLine(unseen: Int, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(p.surf)
            .clickable(onClick = onClick)
            .heightIn(min = 58.dp)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            Modifier.size(40.dp).background(p.high, RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_clock, p.mute, size = 20.dp)
        }
        Text(
            stringResource(R.string.scheduled_tasks),
            color = p.fg,
            fontSize = 15.5.sp,
            fontWeight = FontWeight.Medium,
            modifier = Modifier.weight(1f),
        )
        if (unseen > 0) WaitPill(pluralStringResource(R.plurals.runs_unseen, unseen, unseen))
        Ico(R.drawable.ic_chevron_right, p.mute, size = 18.dp)
    }
}

/** 待查看的小标签。 */
@Composable
internal fun WaitPill(text: String) {
    val p = kuai
    Text(
        text,
        color = p.waitText,
        fontSize = 12.sp,
        fontWeight = FontWeight.SemiBold,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        modifier = Modifier
            .clip(RoundedCornerShape(999.dp))
            .background(p.waitBg)
            .padding(horizontal = 9.dp, vertical = 2.dp),
    )
}

/** 两行的顶栏：返回、标题、下面一行小字，右边可以放按钮。 */
@Composable
internal fun TitleBar(
    title: String,
    sub: String?,
    onBack: () -> Unit,
    trailing: @Composable () -> Unit = {},
) {
    val p = kuai
    val back = stringResource(R.string.back)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onBack).semantics { contentDescription = back },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_arrow_left, p.fg)
        }
        Column(Modifier.weight(1f)) {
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
        trailing()
    }
}

@Composable
private fun Toggle(on: Boolean, label: String, enabled: Boolean = true, onChange: (Boolean) -> Unit) {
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

/** 定时任务：卡片，点开看详情；开关启用、暂停。 */
@Composable
fun TasksScreen(core: Core, host: HostView, tasks: List<TaskView>?, onBack: () -> Unit, onOpen: (String) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    // 点了开关、主机还没推来新的：先照点的显示
    val pending = remember { mutableStateMapOf<String, Boolean>() }
    var error by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TitleBar(stringResource(R.string.scheduled_tasks), host.name, onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            when {
                tasks == null -> Box(Modifier.fillMaxWidth().padding(top = 64.dp), contentAlignment = Alignment.Center) { Spinner(22.dp) }
                tasks.isEmpty() -> Text(
                    stringResource(R.string.no_tasks),
                    color = p.mute,
                    fontSize = 14.5.sp,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(vertical = 64.dp),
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
            Spacer(Modifier.height(16.dp).navigationBarsPadding())
        }
    }
}

@Composable
private fun TaskCard(task: TaskView, onClick: () -> Unit, onToggle: (Boolean) -> Unit) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 12.dp, end = 12.dp, top = 10.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(p.surf)
            .clickable(onClick = onClick)
            .padding(start = 16.dp, end = 10.dp, top = 13.dp, bottom = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(task.name, color = p.fg, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (task.prompt.isNotEmpty()) {
                Text(task.prompt, color = p.mute, fontSize = 13.5.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Text(enabledText(task) + " · " + task.place, color = p.dim, fontSize = 12.5.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (task.unseen > 0u) {
                Text(
                    pluralStringResource(R.plurals.runs_unseen, task.unseen.toInt(), task.unseen.toInt()),
                    color = p.waitText,
                    fontSize = 12.5.sp,
                    fontWeight = FontWeight.Medium,
                )
            }
        }
        Toggle(task.enabled, stringResource(R.string.enable_task), onChange = onToggle)
    }
}

/** 一个任务：提示词、在哪运行、什么程序，「立即运行」，运行记录（点开进它的终端或最后的画面）。 */
@Composable
fun TaskScreen(core: Core, host: HostView, task: TaskView, onBack: () -> Unit, onRun: (RunView) -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TitleBar(task.name, enabledText(task), onBack)
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState())) {
            if (task.prompt.isNotEmpty()) {
                Text(
                    task.prompt,
                    color = p.fg,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 4.dp, bottom = 12.dp),
                )
            }
            Group {
                Field(stringResource(R.string.location), task.place + " · " + host.name)
                Field(stringResource(R.string.program), task.program.ifEmpty { "—" })
                if (task.next.isNotEmpty()) Field(stringResource(R.string.next_run), task.next)
            }
            Box(Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp)) {
                SecondaryButton(stringResource(R.string.run_now), busy = busy) {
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
                        RunLine(run) { onRun(run) }
                    }
                }
            }
            Spacer(Modifier.height(16.dp).navigationBarsPadding())
        }
    }
}

/** 浅底的按钮，占满一行。 */
@Composable
internal fun SecondaryButton(text: String, busy: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .fillMaxWidth()
            .height(48.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(p.surf)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) Spinner(18.dp) else Text(text, color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun RunLine(run: RunView, onClick: () -> Unit) {
    val p = kuai
    // 会话还开着进它的终端，结束了的看存下的画面；都没有的点不开
    val opens = run.term != null || run.screen
    Column(
        Modifier
            .fillMaxWidth()
            .then(if (opens) Modifier.clickable(onClick = onClick) else Modifier)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(run.at, color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f))
            RunStatus(run)
        }
        if (run.last.isNotEmpty()) {
            Text(run.last, color = p.mute, fontSize = 13.5.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun RunStatus(run: RunView) {
    val p = kuai
    val took = if (run.took.isEmpty()) "" else " · " + stringResource(R.string.took, run.took)
    when (run.state) {
        RunState.WAITING, RunState.UNSEEN -> Row(verticalAlignment = Alignment.CenterVertically) {
            WaitPill(run.label)
            if (took.isNotEmpty()) Text(took, color = p.mute, fontSize = 12.5.sp, maxLines = 1)
        }
        RunState.RUNNING -> Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Pulse(p.accText)
            Text(run.label, color = p.accText, fontSize = 12.5.sp, maxLines = 1)
        }
        else -> {
            val color = when (run.state) {
                RunState.FAILED -> p.red
                RunState.SEEN -> p.green
                RunState.PROXY -> p.waitText
                else -> p.mute
            }
            Text(run.label + took, color = color, fontSize = 12.5.sp, maxLines = 1)
        }
    }
}

/** 一次运行：会话还开着是它的终端（照常能输入），结束了的是存下的最后画面。 */
@Composable
fun RunScreen(core: Core, host: HostView, task: TaskView?, run: RunView, onBack: () -> Unit) {
    BackHandler(onBack = onBack)
    val p = kuai
    Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
        TitleBar(task?.name ?: "", run.at + " · " + run.label, onBack)
        // 打开时定下看哪个：看着的时候会话结束了，终端页自己写「已结束」，不换成存下的画面
        val term = remember(run.id) { run.term }
        if (term != null) TerminalBody(core, host.id, term) else RunScreenBody(core, host.id, run.id)
    }
}
