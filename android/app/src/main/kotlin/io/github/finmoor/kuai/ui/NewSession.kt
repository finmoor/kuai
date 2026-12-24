package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.Start
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.ModelChoices
import io.github.finmoor.kuai.core.NewForm
import io.github.finmoor.kuai.core.NewRequest
import io.github.finmoor.kuai.core.Pick
import io.github.finmoor.kuai.core.QuotaView
import io.github.finmoor.kuai.core.RunnerNow
import io.github.finmoor.kuai.core.effortName
import io.github.finmoor.kuai.core.settlePick
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** 模型列表：在读、读到了、没读到。 */
private sealed interface Models {
    data object Loading : Models
    class Ready(val list: ModelChoices) : Models
    class Failed(val reason: String) : Models
}

private enum class Sheet { PROGRAM, MODEL, EFFORT, MODE, REPO, DIR, RUNNER }

/** 运行环境填到哪了，窗口重建时照样留着：没动过是空的，头一个是编号，后面一格两个（哪一格、写着的）。 */
private val RunnerSaver = listSaver<RunnerNow?, String>(
    save = { now -> if (now == null) emptyList() else listOf(now.key, if (now.typed == null) "" else "1") + now.typed.orEmpty().flatMap { listOf(it.key, it.value) } },
    restore = { kept ->
        if (kept.isEmpty()) null
        else RunnerNow(kept[0], if (kept[1].isEmpty()) null else kept.drop(2).chunked(2).associate { it[0] to it[1] })
    },
)

/** 各预设改过的模型、思考深度、模式。 */
private val PicksSaver = listSaver<SnapshotStateMap<String, Pick>, String>(
    save = { picks -> picks.flatMap { (at, pick) -> listOf(at, pick.model, pick.effort, pick.mode) } },
    restore = { kept -> mutableStateMapOf<String, Pick>().apply { kept.chunked(4).forEach { put(it[0], Pick(it[1], it[2], it[3])) } } },
)

/**
 * 新建会话（原型第三版的新建页，照电脑版）：先选对话还是终端（默认对话），再选程序、模型、思考深度、
 * 仓库或目录；首条消息可留空。都记住上次的（核心按主机记）。`start`：按了「开始」的那一次，开成了由外面打开
 * （[Kuai.startSession]）。
 */
@Composable
fun NewSessionScreen(core: Core, host: HostView, start: Start?, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
    val p = kuai
    val app = LocalContext.current.applicationContext as Kuai
    // 插件带来的变了（启用、停用了一个）重新读；会话列表来了，预设、仓库才是全的
    val places by app.board.places.collectAsState()
    val turn = places[host.id]?.turn
    val fresh = remember(host.id, turn, host.listed) { if (host.listed) core.newForm(host.id) else null }
    // 断一下照上一份画，不收起
    val before = remember(host.id) { arrayOfNulls<NewForm>(1) }
    val form = fresh ?: before[0]
    SideEffect { before[0] = form }
    if (form == null) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            Bar(onClose)
            Empty(icon = R.drawable.ic_cloud_off, title = stringResource(R.string.connecting_to, host.name))
        }
        return
    }
    var chat by rememberSaveable(host.id) { mutableStateOf(form.chat) }
    var preset by rememberSaveable(host.id) { mutableStateOf(form.preset) }
    var dir by rememberSaveable(host.id) { mutableStateOf(form.dir) }
    var text by rememberSaveable(host.id) { mutableStateOf("") }
    // 各预设改过的模型、思考深度、模式（对话、终端各一份）；没改过的照上次的
    val picks = rememberSaveable(host.id, saver = PicksSaver) { mutableStateMapOf() }
    // 运行环境：没动过是空的，照预设；按过「开始」以后才说哪一格没填对
    var box by rememberSaveable(host.id, stateSaver = RunnerSaver) { mutableStateOf<RunnerNow?>(null) }
    var tried by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<Sheet?>(null) }
    val starting = start?.busy == true

    val chosen = form.presets.firstOrNull { it.id == preset }
    // 写到一半离开，回来时选着的预设删了：换成上次的
    if (chosen == null && preset.isNotEmpty() && preset != form.preset) preset = form.preset
    val env = remember(host.id, turn, preset, box, dir) { core.newRunner(host.id, preset, box, dir) }
    val inside = env.key.isNotEmpty()
    // 在运行环境里开不成对话的程序：开成终端
    val noChat = if (inside) chosen?.noChat.orEmpty() else ""
    val asChat = chat && noChat.isEmpty()
    val pickKey = (if (asChat) "c:" else "t:") + preset
    val pick = picks[pickKey] ?: chosen?.let { if (asChat) it.chatPick else it.termPick } ?: Pick("", "")
    val takesModel = chosen != null && (if (asChat) chosen.chat else chosen.termModel)
    val takesText = chat || chosen != null

    // 换预设：两边有一个自己定了运行环境的照新的那个，都没有的留着选过的（同 `fr_front::runner::kept`）
    fun choose(id: String) {
        if (chosen?.runner != null || form.presets.any { it.id == id && it.runner != null }) box = null
        tried = false
        preset = id
    }

    // 对话只能选能开对话的程序：换成对话时选的不能开就换第一个能开的
    fun setKind(toChat: Boolean) {
        chat = toChat
        if (toChat && chosen?.chat != true) choose(form.presets.firstOrNull { it.chat }?.id ?: "")
    }

    var models by remember { mutableStateOf<Models?>(null) }
    // 读的是哪个预设的（开成对话没有）；点了几次重试
    var modelsOf by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var again by remember { mutableIntStateOf(0) }
    val live = host.status is HostStatus.Connected
    LaunchedEffect(preset, asChat, takesModel, live, again) {
        val of = preset to asChat
        // 断开又连上：读到了的不重读
        if (modelsOf == of && models is Models.Ready) return@LaunchedEffect
        modelsOf = of
        models = null
        if (!takesModel) return@LaunchedEffect
        models = Models.Loading
        models = withContext(Dispatchers.IO) {
            runCatching { core.models(host.id, preset, asChat) }
                .fold({ Models.Ready(it) }, { Models.Failed(it.reason()) })
        }
    }
    var quota by remember { mutableStateOf<QuotaView?>(null) }
    LaunchedEffect(preset) {
        quota = null
        if (preset.isEmpty()) return@LaunchedEffect
        quota = withContext(Dispatchers.IO) { runCatching { core.quota(host.id, preset) }.getOrNull() }
    }

    val ready = (models as? Models.Ready)?.list
    // 没读到的照记着的写、照记着的发
    val look = remember(pick, ready, asChat) { settlePick(pick, ready, asChat) }
    // 读取失败的：点了重读，不打开弹层
    val open = { to: Sheet -> if (models is Models.Failed) again++ else sheet = to }

    fun begin() {
        if (starting) return
        // 用不了、没填对：打开它，那里写着原因、能去处理
        if (env.gone || env.problem.isNotEmpty() || env.missing.isNotEmpty()) {
            tried = true
            sheet = Sheet.RUNNER
            return
        }
        val request = NewRequest(
            chat = asChat,
            preset = preset,
            model = if (takesModel) look.send.model else "",
            effort = if (takesModel) look.send.effort else "",
            mode = if (takesModel) look.send.mode else "",
            dir = dir,
            text = if (takesText) text.trim() else "",
            runner = box,
        )
        app.startSession(core, host.id, request)
    }

    // 第一句里打 `/`、`$`、`@`：开成对话的才有
    val tokens = rememberTyping(core, host.id, "", text, ready?.commands.orEmpty(), dir = dir, on = asChat)
    val typing = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    Column(
        Modifier
            .fillMaxSize()
            .background(p.bg)
            .statusBarsPadding()
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        Bar(onClose)
        KindSwitch(asChat, form.presets.any { it.chat } && noChat.isEmpty()) { setKind(it) }
        // 选着对话、换进了开不成对话的运行环境
        if (chat && noChat.isNotEmpty()) Strip(R.drawable.ic_info, noChat)
        if (takesText) {
            BasicTextField(
                value = tokens.value(text),
                onValueChange = {
                    tokens.set(it)
                    text = it.text
                },
                textStyle = TextStyle(color = p.fg, fontSize = 17.sp, lineHeight = 28.sp),
                cursorBrush = SolidColor(p.accText),
                modifier = Modifier.weight(1f).fillMaxWidth(),
                decorationBox = { inner ->
                    Box(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 8.dp)) {
                        if (text.isEmpty()) {
                            Text(stringResource(R.string.first_message_hint), color = p.mute, fontSize = 17.sp)
                        }
                        inner()
                    }
                },
            )
        } else {
            Spacer(Modifier.weight(1f))
        }
        val menu = tokens.menu.collectAsState().value
        if (menu != null && typing) {
            BackHandler { tokens.dismiss() }
            TokenMenuView(menu, Modifier.weight(1.4f, fill = false).padding(start = 12.dp, end = 12.dp, top = 4.dp, bottom = 10.dp)) { item ->
                tokens.take(menu, item, text)?.let { text = it }
            }
        }
        start?.error?.let { Strip(R.drawable.ic_triangle_alert, it) }
        Column(Modifier.fillMaxWidth()) {
            val first = stringResource(if (chat) R.string.program else R.string.preset_label)
            val labels = listOf(
                first,
                stringResource(R.string.model),
                stringResource(R.string.effort),
                stringResource(R.string.repo_or_dir),
                stringResource(R.string.mode),
                stringResource(R.string.runner),
            )
            val labelWidth = labelColumn(labels)
            // 打字时（键盘弹出）收起选项，只留「开始」：不然屏幕矮的手机上输入框被选项挤没
            if (!typing) {
                Line(p.line)
                FormRow(first, labelWidth, onClick = { sheet = Sheet.PROGRAM }) {
                    if (chosen != null) {
                        Ico(toolIcon(chosen.tool), p.mute, size = 18.dp)
                        Value(chosen.name)
                    } else {
                        Ico(R.drawable.ic_terminal, p.mute, size = 18.dp)
                        Value(stringResource(R.string.shell_only))
                    }
                }
                quota?.let { QuotaLine(it, labelWidth) }
                if (takesModel) {
                    Line(p.line)
                    FormRow(labels[1], labelWidth, onClick = { open(Sheet.MODEL) }) {
                        Value(look.model.ifEmpty { stringResource(R.string.by_default) })
                        if (models is Models.Loading) Spinner(14.dp)
                    }
                    (models as? Models.Failed)?.let { ModelsFailed(it.reason, Modifier.padding(start = 18.dp + labelWidth, end = 12.dp)) { again++ } }
                    if (look.efforts.isNotEmpty() || look.send.effort.isNotEmpty()) {
                        Line(p.line)
                        FormRow(labels[2], labelWidth, onClick = { open(Sheet.EFFORT) }) { Value(effortName(look.send.effort)) }
                    }
                    look.mode?.let { mode ->
                        Line(p.line)
                        FormRow(labels[4], labelWidth, onClick = { open(Sheet.MODE) }) {
                            Ico(modeIcon(mode.id), p.mute, size = 18.dp)
                            // 没读到、也没选过的，预设的命令里自己写着、对不上哪种的
                            Value(mode.name.ifEmpty { stringResource(R.string.by_preset) })
                        }
                    }
                }
                Line(p.line)
                FormRow(labels[3], labelWidth, onClick = { sheet = Sheet.REPO }) {
                    Value(
                        when {
                            dir.isEmpty() -> stringResource(R.string.no_repo)
                            else -> form.repos.firstOrNull { it.path == dir }?.name ?: dir
                        },
                    )
                }
                if (env.shown) {
                    Line(p.line)
                    val bad = env.gone || env.problem.isNotEmpty() || (tried && env.missing.isNotEmpty())
                    FormRow(labels[5], labelWidth, onClick = { sheet = Sheet.RUNNER }) {
                        MarkIcon(env.mark, "runner", if (bad) p.red else p.mute, 18.dp)
                        Value(env.label.ifEmpty { env.name }, bad)
                    }
                }
            }
            Line(p.line)
            Box(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 12.dp, bottom = 14.dp)) {
                StartButton(starting) { begin() }
            }
        }
    }

    when (sheet) {
        Sheet.PROGRAM -> PickSheet(
            title = stringResource(if (chat) R.string.program else R.string.preset_label),
            onDismiss = { sheet = null },
        ) {
            if (!chat) {
                PickLine(stringResource(R.string.shell_only), on = preset.isEmpty(), icon = { Ico(R.drawable.ic_terminal, p.mute, size = 22.dp) }) {
                    choose("")
                    sheet = null
                }
            }
            form.presets.filter { !chat || it.chat }.forEach { item ->
                // 选着运行环境时，放不进去的写为什么
                val bound = if (inside && preset != item.id) item.bound else ""
                PickLine(
                    item.name,
                    on = preset == item.id,
                    sub = bound,
                    subLines = 2,
                    icon = { Ico(toolIcon(item.tool), p.mute, size = 22.dp) },
                    trail = item.runner?.let { { RunnerIcon(it, p.mute, 16.dp) } },
                    enabled = bound.isEmpty(),
                ) {
                    choose(item.id)
                    sheet = null
                }
            }
        }
        Sheet.MODEL -> ModelSheet(models, pick.model, onRetry = { again++ }, onDismiss = { sheet = null }) { id ->
            picks[pickKey] = pick.copy(model = id)
            sheet = null
        }
        Sheet.EFFORT -> PickSheet(stringResource(R.string.effort), onDismiss = { sheet = null }) {
            Unread(models) { again++ }
            look.efforts.forEach { level ->
                PickLine(effortName(level), on = look.send.effort == level) {
                    picks[pickKey] = pick.copy(effort = level)
                    sheet = null
                }
            }
        }
        Sheet.MODE -> PickSheet(stringResource(R.string.mode), onDismiss = { sheet = null }) {
            Unread(models) { again++ }
            ready?.modes.orEmpty().forEach { m ->
                PickLine(m.name, on = look.mode?.id == m.id, sub = m.about, subLines = 2, icon = { Ico(modeIcon(m.id), p.mute, size = 22.dp) }) {
                    picks[pickKey] = pick.copy(mode = m.id)
                    sheet = null
                }
            }
        }
        Sheet.REPO -> RepoSheet(form, dir, onDismiss = { sheet = null }, onOther = { sheet = Sheet.DIR }) {
            dir = it
            sheet = null
        }
        Sheet.DIR -> DirSheet(if (form.repos.any { it.path == dir }) "" else dir, onDismiss = { sheet = Sheet.REPO }) {
            dir = it
            sheet = null
        }
        Sheet.RUNNER -> RunnerSheet(core, host.id, env, box, form.boxes, tried, onChange = { box = it }) { sheet = null }
        null -> {}
    }
}

@Composable
private fun Bar(onClose: () -> Unit) {
    val p = kuai
    val close = stringResource(R.string.close)
    Row(
        Modifier.fillMaxWidth().height(56.dp).padding(start = 4.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Box(
            Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClose).semantics { contentDescription = close },
            contentAlignment = Alignment.Center,
        ) {
            Ico(R.drawable.ic_x, p.fg)
        }
        Text(stringResource(R.string.new_session), color = p.fg, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** 对话 / 终端：分段控件，占满一行。 */
@Composable
private fun KindSwitch(chat: Boolean, canChat: Boolean, onPick: (Boolean) -> Unit) {
    val p = kuai
    Row(
        Modifier
            .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 6.dp)
            .fillMaxWidth()
            .background(p.surf, RoundedCornerShape(13.dp))
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        listOf(true to R.string.kind_chat, false to R.string.kind_term).forEach { (isChat, label) ->
            val on = chat == isChat
            Row(
                Modifier
                    .weight(1f)
                    .height(40.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(if (on) p.raised else p.surf)
                    .clickable(enabled = isChat.not() || canChat) { onPick(isChat) },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center,
            ) {
                Ico(if (isChat) R.drawable.ic_message_square else R.drawable.ic_terminal, if (on) p.fg else p.mute, size = 18.dp)
                Spacer(Modifier.width(8.dp))
                Text(
                    stringResource(label),
                    color = if (on) p.fg else p.mute,
                    fontSize = 14.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                )
            }
        }
    }
}

@Composable
private fun Line(color: androidx.compose.ui.graphics.Color) {
    Box(Modifier.fillMaxWidth().height(1.dp).background(color))
}

/** 表单左边一列的宽度：放得下最长的标签（字号调大、英文时也排在一行），96～160dp。 */
@Composable
private fun labelColumn(labels: List<String>): Dp {
    val measurer = rememberTextMeasurer()
    val style = LocalTextStyle.current.copy(fontSize = 15.sp)
    val widest = labels.maxOf { measurer.measure(it, style, maxLines = 1).size.width }
    return with(LocalDensity.current) { widest.toDp() + 1.dp }.coerceIn(96.dp, 160.dp)
}

@Composable
private fun FormRow(label: String, labelWidth: Dp, onClick: () -> Unit, value: @Composable () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 54.dp)
            .clickable(onClick = onClick)
            .padding(start = 16.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(label, color = p.mute, fontSize = 15.sp, modifier = Modifier.width(labelWidth))
        Row(
            Modifier.weight(1f),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) { value() }
        Ico(R.drawable.ic_chevron_right, p.mute, size = 18.dp)
    }
}

@Composable
private fun Value(text: String, bad: Boolean = false) {
    Text(text, color = if (bad) kuai.red else kuai.fg, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

/** 程序的额度：各档用了多少、最早什么时候重置。 */
@Composable
private fun QuotaLine(quota: QuotaView, labelWidth: Dp) {
    val p = kuai
    if (quota.windows.isEmpty()) return
    // 放不下（字号调大）时重置时刻换到下一行，不截断
    FlowRow(
        // 和上一行的值对齐：左边距 16、标签列、间距 12
        Modifier.fillMaxWidth().padding(start = 28.dp + labelWidth, end = 12.dp, bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        quota.windows.take(2).forEach { w ->
            val used = w.used.toInt()
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(w.label, color = p.mute, fontSize = 12.5.sp, maxLines = 1)
                Box(Modifier.width(24.dp).height(5.dp).background(p.high, RoundedCornerShape(3.dp))) {
                    Box(
                        Modifier
                            .fillMaxWidth(used.coerceIn(0, 100) / 100f)
                            .height(5.dp)
                            .background(if (used >= 100) p.red else if (used >= 75) p.wait else p.acc, RoundedCornerShape(3.dp)),
                    )
                }
                Text("$used%", color = p.fg, fontSize = 12.5.sp, fontWeight = FontWeight.Medium, maxLines = 1)
            }
        }
        if (quota.resets > 0uL) {
            Text(
                stringResource(R.string.resets_at, resetText(quota.resets)),
                color = p.mute,
                fontSize = 12.5.sp,
                maxLines = 1,
                softWrap = false,
                textAlign = TextAlign.End,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

/** 重置的时刻：今天的写钟点，别的天写日期。 */
private fun resetText(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return if (at.toLocalDate() == LocalDate.now()) time else at.format(DateTimeFormatter.ofPattern("M/d ")) + time
}

@Composable
private fun StartButton(busy: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .fillMaxWidth()
            .height(52.dp)
            .shadow(6.dp, RoundedCornerShape(14.dp), ambientColor = p.accGlow, spotColor = p.accGlow)
            .clip(RoundedCornerShape(14.dp))
            .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
            .clickable(enabled = !busy, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        if (busy) {
            Spinner(18.dp)
        } else {
            Text(stringResource(R.string.start), color = p.onAcc, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

// ---------- 弹层 ----------

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PickSheet(title: String, onDismiss: () -> Unit, color: Color = kuai.raised, content: @Composable () -> Unit) {
    val p = kuai
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = color,
        scrimColor = p.scrim,
        shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
        dragHandle = {
            Box(
                Modifier
                    .padding(top = 10.dp, bottom = 2.dp)
                    .width(36.dp)
                    .height(4.dp)
                    .background(p.line, RoundedCornerShape(2.dp)),
            )
        },
    ) {
        Column(Modifier.navigationBarsPadding().padding(bottom = 12.dp)) {
            Text(
                title,
                color = p.fg,
                fontSize = 18.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 6.dp),
            )
            content()
        }
    }
}

/** 弹层里的一项：图标、名字（`lines` 行）、下面一句（`subLines` 行，多了截断），右边的小图标，选中的打勾。选不了的（`enabled` 是
 * 假的）灰着。 */
@Composable
internal fun PickLine(
    title: String,
    on: Boolean,
    lines: Int = 1,
    sub: String = "",
    subLines: Int = 1,
    icon: (@Composable () -> Unit)? = null,
    trail: (@Composable () -> Unit)? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .background(if (on) p.sel else Color.Transparent)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        icon?.invoke()
        Column(Modifier.weight(1f)) {
            Text(title, color = if (enabled) p.fg else p.dim, fontSize = 16.sp, maxLines = lines, overflow = TextOverflow.Ellipsis)
            if (sub.isNotEmpty()) {
                Text(
                    sub,
                    color = p.mute,
                    fontSize = 13.sp,
                    lineHeight = 19.sp,
                    maxLines = subLines,
                    overflow = if (subLines == 1) TextOverflow.MiddleEllipsis else TextOverflow.Ellipsis,
                )
            }
        }
        trail?.invoke()
        if (on) Ico(R.drawable.ic_check, p.accText, size = 20.dp)
    }
}

/** 搜索框：仓库、模型多时用。 */
@Composable
internal fun SearchField(value: String, hint: String, icon: Int = R.drawable.ic_search, onChange: (String) -> Unit) {
    val p = kuai
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = true,
        textStyle = TextStyle(color = p.fg, fontSize = 15.sp),
        cursorBrush = SolidColor(p.accText),
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 8.dp).fillMaxWidth(),
        decorationBox = { inner ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .height(48.dp)
                    .border(1.dp, p.line, RoundedCornerShape(12.dp))
                    .background(p.bg, RoundedCornerShape(12.dp))
                    .padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Ico(icon, p.mute, size = 20.dp)
                Box(Modifier.weight(1f)) {
                    if (value.isEmpty()) Text(hint, color = p.mute, fontSize = 15.sp)
                    inner()
                }
            }
        },
    )
}

/** 模型列表没读到：原因，能重试。 */
@Composable
private fun ModelsFailed(reason: String, modifier: Modifier, onRetry: () -> Unit) {
    Column(modifier.padding(bottom = 4.dp)) {
        // 「重试」自己有 10 的左边距
        Text(
            stringResource(R.string.models_failed, reason),
            color = kuai.red,
            fontSize = 13.sp,
            lineHeight = 19.sp,
            modifier = Modifier.padding(start = 10.dp),
        )
        TextLink(stringResource(R.string.retry), onRetry)
    }
}

/** 弹层里模型列表还没读到的：在读，或者原因。 */
@Composable
private fun Unread(models: Models?, onRetry: () -> Unit) {
    when (models) {
        is Models.Loading, null -> Row(Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Spinner(16.dp)
            Text(stringResource(R.string.loading_models), color = kuai.mute, fontSize = 14.sp)
        }
        is Models.Failed -> ModelsFailed(models.reason, Modifier.padding(start = 6.dp, end = 16.dp, top = 8.dp), onRetry)
        is Models.Ready -> {}
    }
}

/** 模型：默认在最前；多了可以搜。 */
@Composable
private fun ModelSheet(models: Models?, current: String, onRetry: () -> Unit, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    var query by remember { mutableStateOf("") }
    PickSheet(stringResource(R.string.model), onDismiss) {
        when (models) {
            is Models.Loading, is Models.Failed, null -> Unread(models, onRetry)
            is Models.Ready -> {
                val list = models.list.models
                if (list.size > 8) SearchField(query, stringResource(R.string.search_models)) { query = it }
                val q = query.trim().lowercase()
                val shown = list.filter { q.isEmpty() || it.id.lowercase().contains(q) || it.name.lowercase().contains(q) }
                // 程序报了默认的模型（对话）就照列表选；没报的（终端）最前面加「默认」：命令里不带模型
                val hasDefault = list.any { it.default }
                LazyColumn(Modifier.heightIn(max = 480.dp)) {
                    if (q.isEmpty() && !hasDefault) {
                        item(key = "~default") {
                            PickLine(stringResource(R.string.by_default), on = current.isEmpty()) { onPick("") }
                        }
                    }
                    items(shown, key = { it.id }) { m ->
                        val on = current == m.id || (current.isEmpty() && m.default)
                        PickLine(m.name, on = on, sub = if (m.name != m.id) m.id else m.detail) { onPick(m.id) }
                    }
                }
            }
        }
    }
}

/** 仓库或目录：搜索、按工作区筛；不选仓库在临时目录里开；也可以填别的目录。 */
@Composable
private fun RepoSheet(form: NewForm, current: String, onDismiss: () -> Unit, onOther: () -> Unit, onPick: (String) -> Unit) {
    val p = kuai
    var query by remember { mutableStateOf("") }
    // 空字符串是全部，"~" 是未加入
    var group by remember { mutableStateOf("") }
    val all = stringResource(R.string.all)
    val unbound = stringResource(R.string.unbound)
    PickSheet(stringResource(R.string.repo_or_dir), onDismiss) {
        SearchField(query, stringResource(R.string.search_repos)) { query = it }
        if (form.workspaces.isNotEmpty()) {
            Row(
                Modifier.horizontalScroll(rememberScrollState()).padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                (listOf("" to all) + form.workspaces.map { it to it } + listOf("~" to unbound)).forEach { (key, label) ->
                    val on = group == key
                    Box(
                        Modifier
                            .height(34.dp)
                            .clip(RoundedCornerShape(17.dp))
                            .background(if (on) p.sel else p.raised)
                            .border(1.dp, if (on) p.sel else p.line, RoundedCornerShape(17.dp))
                            .clickable { group = key }
                            .padding(horizontal = 14.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(label, color = if (on) p.fg else p.mute, fontSize = 14.sp)
                    }
                }
            }
        }
        val q = query.trim().lowercase()
        val plain = q.isEmpty() && group.isEmpty()
        val shown = form.repos.filter { r ->
            (group.isEmpty() || (group == "~" && r.workspace.isEmpty()) || r.workspace == group) &&
                (q.isEmpty() || r.name.lowercase().contains(q) || r.path.lowercase().contains(q))
        }
        val other = current.isNotEmpty() && form.repos.none { it.path == current }
        LazyColumn(Modifier.heightIn(max = 480.dp)) {
            if (plain) {
                item(key = "~none") {
                    PickLine(
                        stringResource(R.string.no_repo),
                        on = current.isEmpty(),
                        sub = stringResource(R.string.no_repo_hint),
                        icon = { Ico(R.drawable.ic_message_square, p.mute, size = 22.dp) },
                    ) { onPick("") }
                }
            }
            items(shown, key = { it.path }) { r ->
                PickLine(r.name, on = current == r.path, sub = r.path, icon = { Ico(R.drawable.ic_folder, p.mute, size = 22.dp) }) {
                    onPick(r.path)
                }
            }
            if (shown.isEmpty() && !plain) {
                item(key = "~empty") {
                    Text(
                        stringResource(R.string.no_match_repos),
                        color = p.mute,
                        fontSize = 14.sp,
                        modifier = Modifier.fillMaxWidth().padding(28.dp),
                    )
                }
            }
            if (plain) {
                item(key = "~other") {
                    PickLine(
                        stringResource(R.string.other_dir),
                        on = other,
                        sub = if (other) current else "",
                        icon = { Ico(R.drawable.ic_folder_search, p.mute, size = 22.dp) },
                    ) { onOther() }
                }
            }
        }
    }
}

/** 其他目录：主机上的路径（可以用 ~）。 */
@Composable
private fun DirSheet(current: String, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    val p = kuai
    var value by remember { mutableStateOf(current) }
    PickSheet(stringResource(R.string.other_dir_title), onDismiss) {
        SearchField(value, stringResource(R.string.other_dir_hint), icon = R.drawable.ic_folder) { value = it }
        Row(
            Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                Modifier
                    .weight(1f)
                    .height(46.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(p.high)
                    .clickable(onClick = onDismiss),
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.cancel), color = p.fg, fontSize = 15.sp)
            }
            Box(
                Modifier
                    .weight(1f)
                    .height(46.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
                    .clickable { if (value.isNotBlank()) onPick(value.trim()) },
                contentAlignment = Alignment.Center,
            ) {
                Text(stringResource(R.string.ok), color = p.onAcc, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
            }
        }
    }
}
