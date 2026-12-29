package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.SessionShow
import io.github.finmoor.kuai.Start
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.HostStatus
import io.github.finmoor.kuai.core.HostView
import io.github.finmoor.kuai.core.ModelChoices
import io.github.finmoor.kuai.core.NewForm
import io.github.finmoor.kuai.core.NewRequest
import io.github.finmoor.kuai.core.Pick
import io.github.finmoor.kuai.core.PresetView
import io.github.finmoor.kuai.core.QuotaView
import io.github.finmoor.kuai.core.RunnerNow
import io.github.finmoor.kuai.core.effortName
import io.github.finmoor.kuai.core.settlePick
import io.github.finmoor.kuai.front.Tool
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 模型列表：在读、读到了、没读到。 */
private sealed interface Models {
    data object Loading : Models
    class Ready(val list: ModelChoices) : Models
    class Failed(val reason: String) : Models
}

/** 点开的弹层。MODEL 里选模型和思考深度，对话的连程序一起选；PROGRAM 是终端的预设。 */
private enum class Pop { PROGRAM, MODEL, MODE, REPO, DIR, RUNNER }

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
 * 新建会话：顶上选对话还是终端（默认对话），中间是仓库或目录，底下是程序、模型、模式的小牌和首条消息（可留空，能带图片、文件）。
 * 都记住上次的（核心按主机记）。`start`：按了「开始」的那一次，开成了由外面打开（[Kuai.startSession]）。
 */
@Composable
internal fun NewSessionScreen(core: Core, host: HostView, start: Start?, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
    val p = kuai
    val app = LocalContext.current.applicationContext as Kuai
    // 插件带来的变了（启用、停用了一个）重新读；会话列表来了，预设、仓库才是全的
    val places by app.board.places.collectAsState()
    val turn = places[host.id]?.turn
    // 开成对话还是终端：打开时照设置，换了只管这一次（写到一半离开再回来还是换过的）
    val byChat = app.sessionShow.collectAsState().value == SessionShow.CHAT
    val fresh = remember(host.id, turn, host.listed, byChat) { if (host.listed) core.newForm(host.id, byChat) else null }
    // 断一下照上一份画，不收起
    val before = remember(host.id) { arrayOfNulls<NewForm>(1) }
    val form = fresh ?: before[0]
    SideEffect { before[0] = form }
    if (form == null) {
        Column(Modifier.fillMaxSize().background(p.bg).statusBarsPadding()) {
            TopBar(stringResource(R.string.new_session), onClose, close = true)
            Empty(icon = 0, title = stringResource(R.string.connecting_to, host.name))
        }
        return
    }
    var chat by rememberSaveable(host.id) { mutableStateOf(byChat) }
    var preset by rememberSaveable(host.id) { mutableStateOf(form.preset) }
    var dir by rememberSaveable(host.id) { mutableStateOf(form.dir) }
    var text by rememberSaveable(host.id) { mutableStateOf("") }
    // 随首条消息带的图片、文件：和写的字一起留着，开成了才清掉
    val picked = remember(host.id) { pickedOf("new/${host.id}") }
    // 拍不了照、选的读不了的说明
    var note by remember(host.id) { mutableStateOf<String?>(null) }
    // 选的正在读（云端的要先下载）：读完才能开始，不然漏了它
    var reading by remember(host.id) { mutableIntStateOf(0) }
    val scope = rememberCoroutineScope()
    val attach = rememberAttach({ note = it }) { uris, image ->
        note = null
        reading++
        scope.launch {
            pickInto(picked, app, uris, image) { note = it }
            reading--
        }
    }
    // 各预设改过的模型、思考深度、模式（对话、终端各一份）；没改过的照上次的
    val picks = rememberSaveable(host.id, saver = PicksSaver) { mutableStateMapOf() }
    // 运行环境：没动过是空的，照预设；按过「开始」以后才说哪一格没填对
    var box by rememberSaveable(host.id, stateSaver = RunnerSaver) { mutableStateOf<RunnerNow?>(null) }
    var tried by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<Pop?>(null) }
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
        suspend fun ask(wait: Boolean) =
            withContext(Dispatchers.IO) { runCatching { core.models(host.id, preset, asChat, wait) } }
        val first = ask(false)
        models = first.fold({ Models.Ready(it) }, { Models.Failed(it.reason()) })
        // 主机给的是存着的：等它重问完换上，没问成照旧
        if (first.getOrNull()?.stale == true) ask(true).onSuccess { models = Models.Ready(it) }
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
    fun begin() {
        if (starting) return
        // 用不了、没填对：打开它，那里写着原因、能去处理
        if (env.gone || env.problem.isNotEmpty() || env.missing.isNotEmpty()) {
            tried = true
            sheet = Pop.RUNNER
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
        note = null
        app.startSession(core, host.id, request, if (takesText) picked.toList() else emptyList())
    }

    // 第一句里打 `/`、`$`、`@`：开成对话的才有
    val tokens = rememberTyping(core, host.id, "", text, ready?.commands.orEmpty(), dir = dir, on = asChat)
    val hidden = headerHidden()
    // 正在开的对话：先摆出对话页。带着文件的要传一会儿，留在这一页看进度、能取消
    if (starting && asChat && start?.upload == null) {
        val place = if (dir.isEmpty()) stringResource(R.string.no_repo) else form.repos.firstOrNull { it.path == dir }?.name ?: dir
        return Opening(chosen?.program.orEmpty().ifEmpty { chosen?.name.orEmpty() }, "$place · ${host.name}", if (takesText) text.trim() else "", onClose)
    }
    Page(
        head = {
            if (!hidden) Row(
                Modifier.fillMaxWidth().padding(horizontal = 20.dp).heightIn(min = if (isLandscape()) 48.dp else 56.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RoundButton(R.drawable.ic_x, stringResource(R.string.close), onClick = onClose)
                Spacer(Modifier.weight(1f))
                val canChat = form.presets.any { it.chat } && noChat.isEmpty()
                Segments(
                    listOf(stringResource(R.string.kind_chat), stringResource(R.string.kind_term)),
                    if (asChat) 0 else 1,
                    glass = true,
                    enabled = { it == 1 || canChat },
                ) { setKind(it == 0) }
                Spacer(Modifier.weight(1f))
                Spacer(Modifier.width(48.dp))
            }
        },
        foot = {
            Column(Modifier.fillMaxWidth()) {
                // 选着对话、换进了开不成对话的运行环境
                if (chat && noChat.isNotEmpty()) Strip(R.drawable.ic_info, noChat, side = 0.dp)
                (note ?: start?.error)?.let { Strip(R.drawable.ic_triangle_alert, it, side = 0.dp) }
                start?.upload?.let { SendingStrip(it.now.collectAsState().value, side = 0.dp) { it.cancel() } }
                val menu = tokens.menu.collectAsState().value?.takeIf { WindowInsets.isImeVisible }
                if (menu != null) {
                    BackHandler { tokens.dismiss() }
                    TokenMenuView(menu, Modifier.weight(1f, fill = false).padding(bottom = 8.dp)) { item ->
                        tokens.take(menu, item, text)?.let { text = it }
                    }
                }
                if (!(menu != null && hidden)) Chips {
                    // 思考深度是默认的不写
                    val effort = if (look.send.effort.isEmpty()) "" else effortName(look.send.effort)
                    val model = listOf(look.model.ifEmpty { stringResource(R.string.default_model) }, effort).filter { it.isNotEmpty() }.joinToString(" · ")
                    val failed = models is Models.Failed
                    if (asChat && chosen != null) {
                        // 图标一样的有几个（同一家的几个预设、没有图标的程序）时写上名称
                        val alike = form.presets.count { it.chat && toolIcon(it.tool) == toolIcon(chosen.tool) } > 1
                        val name = listOf(if (alike) chosen.name else "", if (takesModel) model else "").filter { it.isNotEmpty() }.joinToString(" · ")
                        OptChip({ ToolIco(chosen.tool, 15.dp) }, name.ifEmpty { chosen.name }, busy = models is Models.Loading, bad = failed) { sheet = Pop.MODEL }
                    } else {
                        OptChip({ ToolIco(chosen?.tool ?: Tool.Shell, 15.dp) }, chosen?.name ?: stringResource(R.string.shell_only)) { sheet = Pop.PROGRAM }
                        if (takesModel) OptChip(null, model, busy = models is Models.Loading, bad = failed) { sheet = Pop.MODEL }
                    }
                    if (takesModel) look.mode?.let { mode ->
                        // 没读到、也没选过的，预设的命令里自己写着、对不上哪种的
                        OptChip({ Ico(modeIcon(mode.id), p.mute, 15.dp) }, mode.name.ifEmpty { stringResource(R.string.by_preset) }) { sheet = Pop.MODE }
                    }
                    if (env.shown) {
                        val bad = env.gone || env.problem.isNotEmpty() || (tried && env.missing.isNotEmpty())
                        OptChip({ MarkIcon(env.mark, "runner", if (bad) p.bad else p.mute, 15.dp) }, env.label.ifEmpty { env.name }, bad = bad) { sheet = Pop.RUNNER }
                    }
                }
                if (takesText) {
                    WriteBox(
                        tokens.value(text),
                        {
                            tokens.set(it)
                            text = it.text
                        },
                        stringResource(R.string.first_message_hint),
                        // 横屏打字时只剩一条缝：先让给写的字
                        above = { if (picked.isNotEmpty() && !hidden) Attached(picked, fixed = starting) },
                        lead = { PlusButton(stringResource(R.string.attach_any), !starting, onClick = attach) },
                    ) { SendButton(stringResource(R.string.start), enabled = reading == 0, busy = starting) { begin() } }
                } else {
                    Btn(stringResource(R.string.start), kind = Kind.MAIN, wide = true, busy = starting) { begin() }
                }
            }
        },
    ) { pad ->
        val at = form.repos.firstOrNull { it.path == dir }
        val name = when {
            dir.isEmpty() -> stringResource(R.string.no_repo)
            else -> at?.name ?: dir.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifEmpty { dir }
        }
        Place(name, if (dir.isEmpty()) stringResource(R.string.no_repo_hint) else dir, Modifier.padding(pad)) { sheet = Pop.REPO }
    }

    when (sheet) {
        Pop.PROGRAM -> PickSheet(stringResource(R.string.preset_label), onDismiss = { sheet = null }) {
            PickLine(stringResource(R.string.shell_only), on = preset.isEmpty(), icon = { Ico(R.drawable.ic_terminal, p.mute, size = 20.dp) }) {
                choose("")
                sheet = null
            }
            form.presets.forEach { item ->
                // 选着运行环境时，放不进去的写为什么
                val bound = if (inside && preset != item.id) item.bound else ""
                PickLine(
                    item.name,
                    on = preset == item.id,
                    sub = bound.ifEmpty { if (preset == item.id) quota?.let { quotaText(it) }?.text.orEmpty() else "" },
                    subLines = 2,
                    icon = { ToolIco(item.tool, 20.dp) },
                    trail = item.runner?.let { { RunnerIcon(it, p.mute, 16.dp) } },
                    enabled = bound.isEmpty(),
                ) {
                    choose(item.id)
                    sheet = null
                }
            }
        }
        Pop.MODEL -> PickSheet(stringResource(R.string.model), onDismiss = { sheet = null }, scroll = false, steady = true) {
            if (asChat) Programs(form.presets.filter { it.chat }, preset, inside) { choose(it) }
            quota?.let { quotaText(it) }?.let {
                Text(it, color = p.mute, fontSize = 14.sp, lineHeight = 21.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 2.dp, bottom = 10.dp))
            }
            if (takesModel) ModelList(models, pick.model, Modifier.weight(1f, fill = false), onRetry = { again++ }) { picks[pickKey] = pick.copy(model = it) }
            if (takesModel && look.efforts.isNotEmpty()) {
                SectionLabel(stringResource(R.string.effort), first = true)
                Levels(look.efforts.map { it to effortName(it) }, look.send.effort) { picks[pickKey] = pick.copy(effort = it) }
            }
        }
        Pop.MODE -> PickSheet(stringResource(R.string.mode), onDismiss = { sheet = null }) {
            Unread(models) { again++ }
            ready?.modes.orEmpty().forEach { m ->
                PickLine(m.name, on = look.mode?.id == m.id, sub = m.about, subLines = 2, icon = { Ico(modeIcon(m.id), p.mute, size = 20.dp) }) {
                    picks[pickKey] = pick.copy(mode = m.id)
                    sheet = null
                }
            }
        }
        Pop.REPO -> RepoSheet(form, dir, onDismiss = { sheet = null }, onOther = { sheet = Pop.DIR }) {
            dir = it
            sheet = null
        }
        Pop.DIR -> DirSheet(if (form.repos.any { it.path == dir }) "" else dir, onDismiss = { sheet = Pop.REPO }) {
            dir = it
            sheet = null
        }
        Pop.RUNNER -> RunnerSheet(core, host.id, env, box, form.boxes, tried, onChange = { box = it }) { sheet = null }
        null -> {}
    }
}

/** 中间：标志，仓库或目录（点了换），下面是路径。输入法弹着、横屏放不下时先去掉标志，再去掉路径。 */
@Composable
private fun Place(name: String, path: String, modifier: Modifier, onClick: () -> Unit) {
    val p = kuai
    BoxWithConstraints(modifier.fillMaxSize().padding(horizontal = 30.dp), contentAlignment = Alignment.Center) {
        val room = maxHeight / LocalDensity.current.fontScale
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            if (room > 210.dp) {
                Mark(80.dp)
                Spacer(Modifier.height(26.dp))
            }
            Row(
                Modifier.tap(shape = RoundedCornerShape(12.dp), onClick = onClick).padding(horizontal = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    name,
                    color = p.fg,
                    fontSize = 27.sp,
                    lineHeight = 36.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Ico(R.drawable.ic_chevron_down, p.mute, 20.dp, Modifier.padding(top = 3.dp))
            }
            if (room > 70.dp) {
                Text(
                    path,
                    color = p.mute,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }
}

/** 输入框上面一排小牌：放不下的往右滑，两头伸到屏幕边上。 */
@Composable
private fun Chips(content: @Composable RowScope.() -> Unit) {
    Row(
        Modifier.outdent(20.dp).fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 20.dp, end = 20.dp, bottom = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        content = content,
    )
}

/** 一个小牌：图标、现在选的；`busy`：在读；`bad`：没读到、用不了。 */
@Composable
private fun OptChip(icon: (@Composable () -> Unit)?, text: String, busy: Boolean = false, bad: Boolean = false, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier.tap(onClick = onClick).heightIn(min = 38.dp).well(CircleShape).padding(horizontal = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        if (busy) Sticks(16.dp) else icon?.invoke()
        Text(text, color = if (bad) p.bad else p.fg, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 240.dp))
    }
}

/** 弹层最上面横着一排程序，点了换；选着运行环境时放不进去的灰着。 */
@Composable
private fun Programs(presets: List<PresetView>, current: String, inside: Boolean, onPick: (String) -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 18.dp, end = 18.dp, bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        presets.forEach { item ->
            val on = item.id == current
            val can = !inside || on || item.bound.isEmpty()
            Column(
                Modifier
                    .selectable(on, remember { MutableInteractionSource() }, indication = null, enabled = can, role = Role.RadioButton) { onPick(item.id) }
                    .widthIn(min = 86.dp, max = 132.dp)
                    .heightIn(min = 70.dp)
                    .then(if (on) Modifier.pickedFace(RoundedCornerShape(20.dp)) else Modifier)
                    .padding(horizontal = 10.dp, vertical = 10.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(7.dp, Alignment.CenterVertically),
            ) {
                val color = if (!can) p.dim.copy(alpha = 0.5f) else if (on) p.act else p.mute
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    ToolIco(item.tool, 21.dp, faint = !can)
                    item.runner?.let { RunnerIcon(it, color, 14.dp) }
                }
                Text(item.name, color = color, fontSize = 12.5.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

/** 程序的额度写成一句：「5 小时 23% · 本周 40% · 18:00 重置」；没有的是空的。 */
@Composable
private fun quotaText(quota: QuotaView): AnnotatedString? {
    if (quota.windows.isEmpty()) return null
    val p = kuai
    val resets = if (quota.resets > 0uL) stringResource(R.string.resets_at, resetText(quota.resets)) else ""
    val (hot, full) = p.wait to p.bad
    return buildAnnotatedString {
        quota.windows.forEachIndexed { i, w ->
            if (i > 0) append(" · ")
            append(w.label + " ")
            val used = w.used.toInt()
            withStyle(SpanStyle(color = if (used >= 100) full else if (used >= 75) hot else p.fg)) { append("$used%") }
        }
        if (resets.isNotEmpty()) append(" · $resets")
    }
}

/** 重置的时刻：今天的写钟点，别的天写日期。 */
private fun resetText(secs: ULong): String {
    val at = Instant.ofEpochSecond(secs.toLong()).atZone(ZoneId.systemDefault())
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return if (at.toLocalDate() == LocalDate.now()) time else at.format(DateTimeFormatter.ofPattern("M/d ")) + time
}

// ---------- 弹层 ----------

/** 模型列表没读到：原因，能重试。 */
@Composable
private fun ModelsFailed(reason: String, modifier: Modifier, onRetry: () -> Unit) {
    Column(modifier.padding(bottom = 4.dp)) {
        // 「重试」自己有 10 的左边距
        Text(
            stringResource(R.string.models_failed, reason),
            color = kuai.bad,
            fontSize = 13.5.sp,
            lineHeight = 19.sp,
            modifier = Modifier.padding(start = 10.dp),
        )
        TextLink(stringResource(R.string.retry), onClick = onRetry)
    }
}

/** 弹层里模型列表还没读到的：在读，或者原因。 */
@Composable
private fun Unread(models: Models?, onRetry: () -> Unit) {
    when (models) {
        is Models.Loading, null -> Row(
            Modifier.padding(horizontal = EDGE, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Sticks(20.dp)
            Text(stringResource(R.string.loading_models), color = kuai.mute, fontSize = 15.sp)
        }
        is Models.Failed -> ModelsFailed(models.reason, Modifier.padding(start = 14.dp, end = 14.dp, top = 8.dp), onRetry)
        is Models.Ready -> {}
    }
}

/** 模型：默认在最前；多了可以搜。 */
@Composable
private fun ModelList(models: Models?, current: String, modifier: Modifier, onRetry: () -> Unit, onPick: (String) -> Unit) {
    var query by remember { mutableStateOf("") }
    val ready = models as? Models.Ready ?: return Unread(models, onRetry)
    val list = ready.list.models
    if (list.size > 8) SearchField(query, stringResource(R.string.search_models)) { query = it }
    val q = query.trim().lowercase()
    val shown = list.filter { q.isEmpty() || it.id.lowercase().contains(q) || it.name.lowercase().contains(q) }
    // 程序报了默认的模型（对话）就照列表选；没报的（终端）最前面加「默认」：命令里不带模型
    val hasDefault = list.any { it.default }
    LazyColumn(modifier.heightIn(max = 480.dp)) {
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

/** 仓库或目录：搜索、按工作区筛；不选仓库在临时目录里开；也可以填别的目录。 */
@Composable
private fun RepoSheet(form: NewForm, current: String, onDismiss: () -> Unit, onOther: () -> Unit, onPick: (String) -> Unit) {
    val p = kuai
    var query by remember { mutableStateOf("") }
    // 先列选着的仓库所在的那一组；没选仓库的是全部（空字符串）
    var group by remember { mutableStateOf(form.repos.firstOrNull { it.path == current }?.spaces?.firstOrNull() ?: "") }
    PickSheet(stringResource(R.string.repo_or_dir), onDismiss, scroll = false) {
        SearchField(query, stringResource(R.string.search_repos)) { query = it }
        if (form.spaces.isNotEmpty()) {
            // 工作区多了左右滑；选着的那个露着
            val row = rememberLazyListState(maxOf(0, form.spaces.indexOfFirst { it.key == group }))
            LazyRow(
                Modifier.padding(bottom = 6.dp),
                state = row,
                contentPadding = PaddingValues(horizontal = 18.dp),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                items(form.spaces, key = { it.key }) { one ->
                    Tag(one.name, group == one.key, Modifier.widthIn(max = 200.dp), trail = { Text(one.count.toString(), color = p.dim, fontSize = 13.sp) }) { group = one.key }
                }
            }
        }
        val q = query.trim().lowercase()
        val plain = q.isEmpty()
        val shown = form.repos.filter { r ->
            (group.isEmpty() || group in r.spaces) &&
                (q.isEmpty() || r.name.lowercase().contains(q) || r.path.lowercase().contains(q))
        }
        val other = current.isNotEmpty() && form.repos.none { it.path == current }
        // 换工作区、搜索时高度不变（按全部仓库的估）：不然标签跟着跳走
        val tall = if (form.spaces.isEmpty()) 0 else minOf(480, 62 * (form.repos.size + 2))
        LazyColumn(Modifier.heightIn(min = tall.dp, max = 480.dp)) {
            if (plain) {
                item(key = "~none") {
                    PickLine(
                        stringResource(R.string.no_repo),
                        on = current.isEmpty(),
                        sub = stringResource(R.string.no_repo_hint),
                        icon = { Ico(R.drawable.ic_message_square, p.mute, size = 20.dp) },
                    ) { onPick("") }
                }
            }
            items(shown, key = { it.path }) { r ->
                PickLine(r.name, on = current == r.path, sub = r.path, icon = { Ico(R.drawable.ic_folder, p.mute, size = 20.dp) }) {
                    onPick(r.path)
                }
            }
            if (shown.isEmpty() && !plain) {
                item(key = "~empty") {
                    Lead(stringResource(R.string.no_match_repos), Modifier.padding(top = 10.dp))
                }
            }
            if (plain) {
                item(key = "~other") {
                    PickLine(
                        stringResource(R.string.other_dir),
                        on = other,
                        sub = if (other) current else "",
                        icon = { Ico(R.drawable.ic_folder_search, p.mute, size = 20.dp) },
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
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.ok), Modifier.weight(1f), Kind.MAIN, enabled = value.isNotBlank()) { onPick(value.trim()) }
        }
    }
}
