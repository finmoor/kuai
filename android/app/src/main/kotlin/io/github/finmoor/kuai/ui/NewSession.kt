package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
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
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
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
import io.github.finmoor.kuai.core.NewForm
import io.github.finmoor.kuai.core.NewRequest
import io.github.finmoor.kuai.core.Pick
import io.github.finmoor.kuai.core.QuotaView
import io.github.finmoor.kuai.core.RunnerNow
import io.github.finmoor.kuai.core.beltFaces
import io.github.finmoor.kuai.core.beltTiles
import io.github.finmoor.kuai.core.settleMode
import io.github.finmoor.kuai.front.AiNow
import io.github.finmoor.kuai.front.Tile
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 点开的弹层。MODEL 里选预设、模型、思考深度、速度。 */
private enum class Pop { MODEL, MODE, REPO, DIR, RUNNER }

/** 运行环境填到哪了，窗口重建时照样留着：没动过是空的，头一个是编号，后面一格两个（哪一格、写着的）。 */
private val RunnerSaver = listSaver<RunnerNow?, String>(
    save = { now -> if (now == null) emptyList() else listOf(now.key, if (now.typed == null) "" else "1") + now.typed.orEmpty().flatMap { listOf(it.key, it.value) } },
    restore = { kept ->
        if (kept.isEmpty()) null
        else RunnerNow(kept[0], if (kept[1].isEmpty()) null else kept.drop(2).chunked(2).associate { it[0] to it[1] })
    },
)

/** 各预设改过的模型、思考深度、模式、速度。 */
private val PicksSaver = listSaver<SnapshotStateMap<String, Pick>, String>(
    save = { picks -> picks.flatMap { (at, pick) -> listOf(at, pick.model, pick.effort, pick.mode, pick.tier) } },
    restore = { kept -> mutableStateMapOf<String, Pick>().apply { kept.chunked(5).forEach { put(it[0], Pick(it[1], it[2], it[3], it[4])) } } },
)

/**
 * 新建会话：顶上选对话还是终端（默认对话），中间是转台（[BeltView]，左右划换仓库）和名称、目录，底下是预设和模型、模式的小牌
 * 和首条消息（可留空，能带图片、文件）。都记住上次的（核心按主机记）。`start`：按了「开始」的那一次，开成了由外面打开
 * （[Kuai.startSession]）。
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
    // 带着目录进来的、「其他目录…」选的：总在转台上
    var extra by rememberSaveable(host.id) { mutableStateOf(ArrayList(listOf(form.dir).filter { it.isNotEmpty() })) }
    // 打开时选着的排正中间；页面开着时先后不变
    val first = rememberSaveable(host.id, extra, form.repos.isNotEmpty()) { dir }
    val tiles = remember(form.repos, form.recent, first, extra) {
        beltTiles(form.repos, form.recent + extra.filter { it !in form.recent }, "", first, extra)
    }
    val faces = remember(form.repos, extra) { beltFaces(form.repos, extra) }
    // 目录的名称和方块；临时会话是空的
    fun face(path: String): Tile = faces.firstOrNull { it.path == path }
        ?: Tile(path, path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\').ifEmpty { path }, "", "", "", emptyList())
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
    val asChat = chat && chosen?.chat == true && noChat.isEmpty()
    val pickKey = (if (asChat) "c:" else "t:") + preset
    val pick = picks[pickKey] ?: chosen?.let { if (asChat) it.chatPick else it.termPick } ?: Pick("", "")
    val takesModel = chosen != null && (asChat || chosen.termModel)
    val takesText = chosen != null

    // 换预设：两边有一个自己定了运行环境的照新的那个，都没有的留着选过的（同 `fr_front::runner::kept`）
    fun choose(id: String) {
        if (chosen?.runner != null || form.presets.any { it.id == id && it.runner != null }) box = null
        tried = false
        preset = id
    }

    // 换成对话时选着的开不成对话：换第一个能开的
    fun setKind(toChat: Boolean) {
        chat = toChat
        if (toChat && chosen?.chat != true) choose(form.presets.firstOrNull { it.chat }?.id ?: "")
    }

    // 点了几次重试
    var again by remember { mutableIntStateOf(0) }
    val models = rememberModels(
        if (takesModel) preset to asChat else null,
        host.status is HostStatus.Connected,
        again,
        known = { core.modelsKnown(host.id, preset, asChat) },
    ) { refresh, wait -> core.models(host.id, preset, asChat, refresh, wait) }
    var quota by remember { mutableStateOf<QuotaView?>(null) }
    LaunchedEffect(preset) {
        quota = null
        if (preset.isEmpty()) return@LaunchedEffect
        quota = withContext(Dispatchers.IO) { runCatching { core.quota(host.id, preset) }.getOrNull() }
    }

    val ready = (models as? Models.Ready)?.got
    val now = remember(models, pick, preset, asChat) { settled(models, NEW_RULE, AiNow(preset, pick.model, pick.effort, if (asChat) pick.tier else "")) }
    // 没读到的照记着的写、照记着的发
    val mode = remember(pick.mode, ready) { settleMode(pick.mode, ready) }
    val seats = remember(host.id, turn, chat, inside, fresh) { core.newSeats(host.id, chat, inside) }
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
            model = if (takesModel) now.model else "",
            effort = if (takesModel) now.effort else "",
            mode = if (asChat) mode.send else "",
            tier = if (asChat) now.tier else "",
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
        val place = if (dir.isEmpty()) stringResource(R.string.no_repo) else face(dir).name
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
                    val seat = seats.firstOrNull { it.id == preset }
                    OptChip(
                        { if (seat != null) SeatIco(seat, 15.dp) },
                        aiText(seat, models, NEW_RULE, now).ifEmpty { stringResource(R.string.shell_only) },
                        busy = models is Models.Loading,
                        bad = models is Models.Failed,
                    ) { sheet = Pop.MODEL }
                    if (asChat) mode.shown?.let { mode ->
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
        val name = if (dir.isEmpty()) stringResource(R.string.no_repo) else face(dir).name
        val path = if (dir.isEmpty()) stringResource(R.string.no_repo_hint) else dir
        Place(tiles, dir, name, path, Modifier.padding(pad), onPick = { dir = it }) { sheet = Pop.REPO }
    }

    when (sheet) {
        Pop.MODEL -> PickSheet(stringResource(R.string.preset_label), onDismiss = { sheet = null }, scroll = false, steady = true) {
            AiPanel(
                seats,
                now,
                models,
                NEW_RULE,
                note = quota?.let { quotaText(it) }?.let {
                    { Text(it, color = p.mute, fontSize = 14.sp, lineHeight = 21.sp, modifier = Modifier.padding(start = EDGE, end = EDGE, top = 2.dp, bottom = 6.dp)) }
                },
                onSeat = { choose(it) },
                onPick = { next -> settled(models, NEW_RULE, next).let { picks[pickKey] = pick.copy(model = it.model, effort = it.effort, tier = it.tier) } },
                onReload = { again++ },
            )
        }
        Pop.MODE -> PickSheet(stringResource(R.string.mode), onDismiss = { sheet = null }) {
            Unread(models) { again++ }
            ready?.modes.orEmpty().forEach { m ->
                PickLine(m.name, on = mode.shown?.id == m.id, sub = m.about, subLines = 2, icon = { Ico(modeIcon(m.id), p.mute, size = 20.dp) }) {
                    picks[pickKey] = pick.copy(mode = m.id)
                    sheet = null
                }
            }
        }
        Pop.REPO -> RepoSheet(form, dir, ::face, onDismiss = { sheet = null }, onOther = { sheet = Pop.DIR }) {
            // 收在项目里的目录单独选了：转台上从这时起摆着它
            if (it.isNotEmpty() && tiles.none { tile -> tile.path == it }) extra = ArrayList(extra - it + it)
            dir = it
            sheet = null
        }
        Pop.DIR -> DirSheet(if (form.repos.any { it.path == dir }) "" else dir, onDismiss = { sheet = Pop.REPO }) {
            // 同一个只留一份：转台照它摆
            extra = ArrayList(extra - it + it)
            dir = it
            sheet = null
        }
        Pop.RUNNER -> RunnerSheet(core, host.id, env, box, form.boxes, tried, onChange = { box = it }) { sheet = null }
        null -> {}
    }
}

/** 中间：转台，下面是名称（点了列出全部仓库）、目录。键盘弹着只留名称；矮到放不下的收起转台，再矮去掉目录。 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Place(tiles: List<Tile>, dir: String, name: String, path: String, modifier: Modifier, onPick: (String) -> Unit, onClick: () -> Unit) {
    val p = kuai
    val typing = WindowInsets.isImeVisible
    BoxWithConstraints(modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        val room = maxHeight / LocalDensity.current.fontScale
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            if (!typing && room > BELT_HEIGHT + 90.dp) BeltView(tiles, dir, stringResource(R.string.repo_or_dir), onPick)
            Row(
                Modifier.padding(horizontal = 30.dp).tap(shape = RoundedCornerShape(22.dp), onClick = onClick).heightIn(min = 44.dp).padding(horizontal = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    name,
                    color = p.fg,
                    fontSize = 23.sp,
                    lineHeight = 32.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false),
                )
                Ico(R.drawable.ic_chevron_down, p.mute, 17.dp, Modifier.padding(top = 3.dp))
            }
            if (!typing && room > 70.dp) {
                Text(
                    path,
                    color = p.mute,
                    fontSize = 14.sp,
                    lineHeight = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = Modifier.padding(start = 30.dp, end = 30.dp, top = 2.dp),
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
    val at = wallAt(secs)
    val time = at.format(DateTimeFormatter.ofPattern("HH:mm"))
    return if (at.toLocalDate() == today()) time else at.format(DateTimeFormatter.ofPattern("M/d ")) + time
}

// ---------- 弹层 ----------

/** 仓库或目录：搜索（不分工作区）、按工作区筛；临时会话在临时目录里开；也可以填别的目录。 */
@Composable
private fun RepoSheet(form: NewForm, current: String, face: (String) -> Tile, onDismiss: () -> Unit, onOther: () -> Unit, onPick: (String) -> Unit) {
    val at = form.offer.items.firstOrNull { it.id == current }
    PickSheet(stringResource(R.string.repo_or_dir), onDismiss, scroll = isLandscape()) {
        ItemPick(
            form.offer,
            if (current.isEmpty()) emptyList() else listOf(current),
            hint = stringResource(R.string.search_repos),
            one = true,
            none = stringResource(R.string.no_repo) to stringResource(R.string.no_repo_hint),
            // 先列选着的仓库所在的那一组；临时会话是全部
            group = at?.groups?.firstOrNull().orEmpty(),
            everywhere = true,
            mark = { TileChip(face(it)) },
        ) { onPick(it.firstOrNull().orEmpty()) }
        MenuSep()
        val other = current.isNotEmpty() && at == null
        PickLine(
            stringResource(R.string.other_dir),
            on = other,
            sub = if (other) current else "",
            icon = { Ico(R.drawable.ic_folder_search, kuai.mute, size = 20.dp) },
        ) { onOther() }
    }
}

/** 其他目录：主机上的路径（可以用 ~）。 */
@Composable
private fun DirSheet(current: String, onDismiss: () -> Unit, onPick: (String) -> Unit) {
    val p = kuai
    var value by remember { mutableStateOf(current) }
    PickSheet(stringResource(R.string.other_dir_title), onDismiss) {
        SearchField(value, stringResource(R.string.other_dir_hint), icon = R.drawable.ic_folder, type = KeyboardType.Uri) { value = it }
        Btns {
            Btn(stringResource(R.string.cancel), Modifier.weight(1f), onClick = onDismiss)
            Btn(stringResource(R.string.ok), Modifier.weight(1f), Kind.MAIN, enabled = value.isNotBlank()) { onPick(value.trim()) }
        }
    }
}
