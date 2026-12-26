package io.github.finmoor.kuai.ui

import android.content.ClipData
import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.format.DateUtils
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.DrawableRes
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.Kuai
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ChatHandle
import io.github.finmoor.kuai.core.ChatListener
import io.github.finmoor.kuai.core.CommandOn
import io.github.finmoor.kuai.core.CommandPlace
import io.github.finmoor.kuai.core.Core
import io.github.finmoor.kuai.core.MdBlock
import io.github.finmoor.kuai.core.TermPhase
import io.github.finmoor.kuai.core.effortName
import io.github.finmoor.kuai.core.recorded
import io.github.finmoor.kuai.front.Activity
import io.github.finmoor.kuai.front.ActivityKind
import io.github.finmoor.kuai.front.AskView
import io.github.finmoor.kuai.front.AskViewKind
import io.github.finmoor.kuai.front.ChatChange
import io.github.finmoor.kuai.front.ChatInfo
import io.github.finmoor.kuai.front.ChatRow
import io.github.finmoor.kuai.front.ChoiceView
import io.github.finmoor.kuai.front.FileView
import io.github.finmoor.kuai.front.FindLook
import io.github.finmoor.kuai.front.ImageInput
import io.github.finmoor.kuai.front.ImageRef
import io.github.finmoor.kuai.front.LineView
import io.github.finmoor.kuai.front.StepDetail
import io.github.finmoor.kuai.front.StepIcon
import io.github.finmoor.kuai.front.StepView
import io.github.finmoor.kuai.front.TodoMark
import io.github.finmoor.kuai.front.Tool
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 没做成的一句话；`swap`：换个提供方可能就行。不是 data class：同一句再来一次也要重新计时。 */
private class Failure(val text: String, val swap: Boolean)

/** 核心推来的行、状态、连接（在 Rust 的线程上写）。主机 [host] 上会话 [id] 的一页用一份。 */
private class ChatFeed(private val app: Kuai, private val host: String, private val id: String) : ChatListener {
    val rows = MutableStateFlow<List<ChatRow>>(emptyList())
    val info = MutableStateFlow<ChatInfo?>(null)
    val phase = MutableStateFlow<TermPhase>(TermPhase.Connecting)
    val error = MutableStateFlow<Failure?>(null)
    /** 「在此对话中搜索」：查找栏上画的，有匹配的各条 */
    val finds = MutableStateFlow<Pair<FindLook, Set<String>>?>(null)

    // 以下只在主线程上动
    private val main = Handler(Looper.getMainLooper())
    /** 这一页关掉了：没做成的写在应用的提示里 */
    var gone = false
    private var turns = 0u
    /** 交出去、还不知道成没成的：第几次 → 带的图片 */
    private val sending = HashMap<UInt, List<Picked>>()

    // 发消息、回答：没成的，写的字和图片退回草稿里（这一页关掉了也退）
    fun send(handle: ChatHandle, text: String, images: List<Picked>) {
        val turn = ++turns
        sending[turn] = images
        handle.send(turn, text, images.map { it.input })
    }

    fun answer(handle: ChatHandle, ask: String, choice: String, text: String) = handle.answer(++turns, ask, choice, text)

    /** [typed]：里面在输入框写的。 */
    fun answer(handle: ChatHandle, ask: String, answers: List<List<String>>, typed: String) = handle.answerQuestions(++turns, ask, answers, typed)

    override fun rowsChanged(from: UInt, rows: List<ChatRow>) {
        this.rows.update { it.take(from.toInt()) + rows }
    }

    override fun infoChanged(info: ChatInfo) {
        this.info.value = info
    }

    override fun phaseChanged(phase: TermPhase) {
        this.phase.value = phase
    }

    override fun failed(message: String, swap: Boolean) {
        main.post { say(message, swap) }
    }

    override fun taken(turn: UInt) {
        main.post { sending.remove(turn) }
    }

    override fun unsent(turn: UInt, text: String, message: String, swap: Boolean) {
        main.post {
            if (text.isNotEmpty()) ChatDrafts.restore("$host/$id", text)
            sending.remove(turn)?.let { imagesOf("$host/$id").addAll(0, it) }
            say(message, swap, text)
        }
    }

    /** 写原因；这一页关掉了就写在应用的提示里，能点回会话。会话已经不在的给复制 [lost]：退回去也看不到了。 */
    private fun say(message: String, swap: Boolean, lost: String = "") {
        if (!gone) {
            error.value = Failure(message, swap)
            return
        }
        val title = app.board.titleOf(host, id)
        app.note.value = when (title) {
            null -> DeskNote(host, message, bad = true, copy = lost)
            else -> DeskNote(host, title, message, bad = true, follow = Follow.Session(host, id))
        }
    }

    override fun findChanged(look: FindLook, items: List<String>) {
        finds.value = look to items.toSet()
    }
}

private val ChatRow.key: String
    get() = when (this) {
        is ChatRow.User -> key
        is ChatRow.Fold -> key
        is ChatRow.Step -> key
        is ChatRow.Run -> key
        is ChatRow.Shots -> key
        is ChatRow.Answer -> key
        is ChatRow.Plan -> key
        is ChatRow.Copy -> key
        is ChatRow.Changes -> key
        is ChatRow.Notice -> key
        is ChatRow.Error -> key
        is ChatRow.Limit -> key
        is ChatRow.Queued -> key
        is ChatRow.Pending -> key
    }

private val StepView.key: String
    get() = when (this) {
        is StepView.Line -> key
        is StepView.Say -> key
        is StepView.Note -> key
    }

/**
 * 确认刚来、刚收起、刚换了一件的半秒里，发送、停止和卡片上的按钮不收点击：手指是冲着原来在那儿的去的（同网页）。
 * 按下的时候还没换的，松手也不收。
 */
private class Calm {
    private var ask: String? = null
    private var since = 0L
    private var down = 0L

    /** 现在等的是哪一件确认，没有是空的。 */
    fun see(now: String?) {
        if (now == ask) return
        ask = now
        since = SystemClock.uptimeMillis()
    }

    /** 记下手指是什么时候按下的。 */
    val watch = Modifier.pointerInput(Unit) {
        awaitEachGesture {
            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            down = SystemClock.uptimeMillis()
            while (awaitPointerEvent(PointerEventPass.Final).changes.any { it.pressed }) Unit
            down = 0
        }
    }

    /** 点了：收的才做。不是手指点的（读屏）看现在。 */
    fun take(act: () -> Unit) {
        val at = if (down > 0) down else SystemClock.uptimeMillis()
        if (at - since >= 500) act()
    }
}

/** 各会话输入框旁没发出去的图片（主机/会话 → 图片）。 */
private val pendingImages = HashMap<String, SnapshotStateList<Picked>>()

private fun imagesOf(key: String) = pendingImages.getOrPut(key) { mutableStateListOf() }

/**
 * 列表里的一项：一行，或回答里的一块（段落、列表项、代码块……）。回答整段放成一项时，滑进屏幕要一次
 * 排完，长回答在手机上就掉帧；拆成一块一项，每帧只排进来的那一两块，预取也能分开做。
 */
private sealed interface Entry {
    val key: String
    /** 同类的项复用组合（[LazyColumn] 的 contentType） */
    val type: Int
}

private class RowEntry(val row: ChatRow) : Entry {
    override val key: String get() = row.key
    override val type: Int
        get() = when (row) {
            is ChatRow.User -> 1
            is ChatRow.Pending -> 2
            is ChatRow.Queued -> 3
            is ChatRow.Fold -> 4
            is ChatRow.Step -> 5
            is ChatRow.Run -> 6
            is ChatRow.Answer -> 7
            is ChatRow.Plan -> 8
            is ChatRow.Copy -> 9
            is ChatRow.Changes -> 10
            is ChatRow.Notice -> 11
            is ChatRow.Error -> 12
            is ChatRow.Limit -> 13
            is ChatRow.Shots -> 14
        }
}

/**
 * 回答（或计划卡片）的一块；`first`、`last`：头一块、末一块（上下多留一点）。`card`：计划卡片里的，
 * 接着卡片头画同一块底色，末一块收圆角。`item`：是哪一条回答的（计划卡片不能搜，是空的），这一块是它的第
 * `skip` 段字起的 `pieces` 段（[piecesOf]）。
 */
private class BlockEntry(
    override val key: String,
    val block: MdBlock,
    val first: Boolean,
    val last: Boolean,
    val card: Boolean,
    val item: String?,
    val skip: Int,
    val pieces: Int,
) : Entry {
    override val type: Int get() = (if (card) 40 else 20) + block.kind.ordinal
}

/** 计划卡片的头：图标和「计划」，下面各块是 [BlockEntry]。`item`：是哪一条。 */
private class PlanHeadEntry(override val key: String, val item: String) : Entry {
    override val type: Int get() = 30
}

private fun entries(rows: List<ChatRow>): List<Entry> {
    val out = ArrayList<Entry>(rows.size * 2)
    fun blocks(key: String, md: String, card: Boolean) {
        val blocks = mdBlocks(md)
        val last = blocks.lastIndex
        var skip = 0
        blocks.forEachIndexed { index, block ->
            val pieces = pieceCount(block)
            out += BlockEntry("$key#$index", block, index == 0, index == last, card, key.takeIf { !card }, skip, pieces)
            skip += pieces
        }
    }
    for (row in rows) {
        when {
            row is ChatRow.Answer && row.md.isNotEmpty() -> blocks(row.key, row.md, card = false)
            row is ChatRow.Plan && row.md.isNotEmpty() -> {
                out += PlanHeadEntry("${row.key}#h", row.key)
                blocks(row.key, row.md, card = true)
            }
            else -> out += RowEntry(row)
        }
    }
    return out
}

private fun List<StepView>.say(item: String) = firstNotNullOfOrNull { (it as? StepView.Say)?.takeIf { say -> say.key == item } }

/** 能搜的一条（用户的话、回答）画在这一项里的是哪条；收着的过程、别的是 null。 */
private fun Entry.item(open: Map<String, Boolean>): String? = when (this) {
    is BlockEntry -> item
    is PlanHeadEntry -> null
    is RowEntry -> when (row) {
        is ChatRow.User -> row.key
        is ChatRow.Step -> (row.step as? StepView.Say)?.key
        is ChatRow.Fold -> row.steps.takeIf { open[row.key] == true }?.firstNotNullOfOrNull { (it as? StepView.Say)?.key }
        is ChatRow.Run -> row.steps.takeIf { open[row.key] == true }?.firstNotNullOfOrNull { (it as? StepView.Say)?.key }
        else -> null
    }
}

/** 收着的过程（折起来的一轮、连着的几次调用）里有 `item` 这一条的，给它的键：要先展开。 */
private fun Entry.folds(item: String): String? = when (val row = (this as? RowEntry)?.row) {
    is ChatRow.Fold -> row.key.takeIf { row.steps.say(item) != null }
    is ChatRow.Run -> row.key.takeIf { row.steps.say(item) != null }
    else -> null
}

/** `item` 那一条画出来的各段字。 */
private fun textsOf(rows: List<ChatRow>, item: String): List<String> {
    for (row in rows) {
        val md = when (row) {
            is ChatRow.User -> if (row.key == item) return listOf(row.text) else null
            is ChatRow.Answer -> row.md.takeIf { row.key == item }
            is ChatRow.Step -> listOf(row.step).say(item)?.md
            is ChatRow.Fold -> row.steps.say(item)?.md
            is ChatRow.Run -> row.steps.say(item)?.md
            else -> null
        }
        if (md != null) return mdBlocks(md).flatMap(::piecesOf)
    }
    return emptyList()
}

/** 对话顶上一条：程序的界面认不出了，要到终端操作（同电脑版）。 */
@Composable
private fun UnseenBar(onSwap: (() -> Unit)?, onTerminal: (() -> Unit)?) {
    val p = kuai
    Column(Modifier.fillMaxWidth().background(p.surf).padding(start = 16.dp, end = 8.dp, top = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Ico(R.drawable.ic_triangle_alert, p.waitText, size = 16.dp)
            Text(
                stringResource(R.string.screen_unseen),
                color = p.fg,
                fontSize = 13.5.sp,
                lineHeight = 19.sp,
                modifier = Modifier.weight(1f).padding(end = 8.dp),
            )
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
            if (onSwap != null) {
                TextButton(onClick = onSwap) { Text(stringResource(R.string.swap_provider), color = p.fg) }
            }
            if (onTerminal != null) {
                TextButton(onClick = onTerminal) { Text(stringResource(R.string.switch_to_terminal), color = p.accText) }
            }
        }
    }
}

/** 选好的一张图：发出去的字节、预览。 */
private class Picked(val input: ImageInput, val thumb: ImageBitmap)

/** 输入框上方选择器点开的弹层。 */
private enum class ChatSheet { MODEL, MODE }

/** 一个对话：对话、要回答的事、输入框。离开时算看过。`tool`：程序的图标（列表还没到时不知道）。
 * `run`：`id` 是定时任务的一次运行（`run:` 加编号），看的是它的对话，读不到的写原因；`asleep`：`id` 是休眠的、归档的终端，看的是里面
 * 那个 AI 程序存的对话，盖在终端存下的画面上（读到了才画，读不出就不画，底下的画面照旧）；`outside`：外部对话
 * （[io.github.finmoor.kuai.core.OutsideTalk.talk]），读不到的写原因。这三种只看，没有输入框。`onTerminal`：换成看终端（会话页里才有）。 */
@Composable
fun ChatBody(
    core: Core,
    host: String,
    id: String,
    tool: Tool?,
    run: Boolean = false,
    asleep: Boolean = false,
    outside: String? = null,
    onTerminal: (() -> Unit)? = null,
) {
    val p = kuai
    val app = LocalContext.current.applicationContext as Kuai
    val feed = remember(host, id) { ChatFeed(app, host, id) }
    val handle = remember(host, id) {
        when {
            outside != null -> core.openOutsideChat(host, outside, feed)
            run || asleep -> core.openTermChat(host, id, feed)
            else -> core.openChat(host, id, feed)
        }
    }
    val still = run || asleep || outside != null
    KeepAwake(!still)
    DisposableEffect(handle) {
        onDispose {
            feed.gone = true
            handle.close()
            if (!still) core.see(host, id)
        }
    }
    val rows by feed.rows.collectAsState()
    val info by feed.info.collectAsState()
    val phase by feed.phase.collectAsState()
    val error by feed.error.collectAsState()
    // 点开了的（折叠的过程、一步的明细、改动）
    val open = remember(host, id) { mutableStateMapOf<String, Boolean>() }
    val shots = remember(handle) { Shots(handle) }
    LaunchedEffect(shots, phase is TermPhase.Live) { if (phase is TermPhase.Live) shots.turn++ }
    var draft by rememberSaveable(host, id) { mutableStateOf("") }
    // 没发的图片：离开会话再回来还在（只在内存里，不进保存的状态：图片大）
    val images = remember(host, id) { imagesOf("$host/$id") }
    val desk = LocalDesk.current
    // 插件的命令正在做：不再发
    var working by remember(host, id) { mutableStateOf(false) }
    val typing = if (still) null else rememberTyping(core, host, id, draft, info?.commands.orEmpty(), asking = info?.asks?.isNotEmpty() == true)
    // 别处往输入框里改的（插件接的字、没发成退回来的）
    if (!still) {
        DisposableEffect(host, id) {
            val edit = { change: (String) -> String -> draft = change(draft) }
            ChatDrafts.attach("$host/$id", edit)
            onDispose { ChatDrafts.detach("$host/$id", edit) }
        }
    }
    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    // 在最下面时，新内容来了跟着滚到底
    var stick by remember(host, id) { mutableStateOf(true) }
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress }.collect { scrolling ->
            if (!scrolling) stick = !list.canScrollForward
        }
    }
    suspend fun toBottom() {
        if (stick && list.layoutInfo.totalItemsCount > 0) {
            list.scrollToItem(list.layoutInfo.totalItemsCount - 1)
            list.scrollBy(100_000f)
        }
    }
    val activity = info?.activity
    val entries = remember(rows) { entries(rows) }
    LaunchedEffect(entries, activity) { toBottom() }
    // 读到更早的一页：停在原来最上面那一句（新读到的在它上面），不跳到新一页的开头
    var anchor by remember(host, id) { mutableStateOf<Pair<String, Int>?>(null) }
    LaunchedEffect(entries) {
        val (key, top) = anchor ?: return@LaunchedEffect
        val index = entries.indexOfFirst { it.key == key }
        if (index <= 0) return@LaunchedEffect
        anchor = null
        list.scrollToItem(index + if (feed.info.value?.older == true) 1 else 0)
        val now = list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == key }?.offset ?: return@LaunchedEffect
        list.scrollBy((now - top).toFloat())
    }
    val loadOlder = {
        entries.firstOrNull()?.key?.let { key ->
            anchor = key to (list.layoutInfo.visibleItemsInfo.firstOrNull { it.key == key }?.offset ?: 0)
        }
        handle.loadOlder()
    }
    // 键盘弹出、收起：原来在最下面的仍停在最下面
    LaunchedEffect(list) {
        snapshotFlow { list.layoutInfo.viewportSize.height }.collect { toBottom() }
    }
    LaunchedEffect(error) {
        error?.let {
            // 带按钮的多留一会儿
            delay(if (it.swap) 15_000 else 5000)
            feed.error.value = null
        }
    }
    val live = phase is TermPhase.Live
    val ask = info?.asks?.firstOrNull()
    val calm = remember(host, id) { Calm() }
    calm.see(ask?.id)
    var sheet by remember(host, id) { mutableStateOf<ChatSheet?>(null) }
    // 一条消息、回复的菜单；只看的记录没有插件的命令
    val session = if (outside != null || recorded(id)) "" else id
    var said by remember(host, id) { mutableStateOf<Said?>(null) }
    val says = Says(rememberCommands(core, host, CommandPlace.MESSAGE).isNotEmpty() && session.isNotEmpty()) { said = it }
    // 「更换提供方」：叠着打开「AI 程序」页（对话照常连着）
    var swapping by remember(host, id) { mutableStateOf(false) }
    if (swapping) FullPage({ swapping = false }) { ProgramsScreen(core, host, point = info?.program) { swapping = false } }

    // 盖在终端画面上的：读到了才画
    val hidden = asleep && (rows.isEmpty() || phase is TermPhase.Lost)
    // 在此对话中搜索
    val find = LocalChatFind.current
    val findable = rows.isNotEmpty() && !hidden
    DisposableEffect(find, findable) {
        find?.ready = findable
        onDispose { find?.ready = false }
    }
    if (hidden) return
    val finds by feed.finds.collectAsState()
    val look = finds?.first?.takeIf { find?.open == true }
    val jump = remember(handle, find?.turn) { FindJump() }
    val finding = remember(look, finds, rows, jump) { look?.let { Finding(it, finds!!.second, textsOf(rows, it.item), jump) } }
    // 停的那一处换了：滚到那一条（收着的过程先展开），里面的字排好以后再滚到中间（[marked]）
    LaunchedEffect(look, entries, jump) {
        if (look == null || look.item.isEmpty() || jump.ready == look.turn.toInt()) return@LaunchedEffect
        stick = false
        // 还没读到：核心在往前读，读到了再来
        if (look.reach) return@LaunchedEffect
        val piece = finding?.piece ?: 0
        val at = entries.indexOfFirst { entry ->
            when (entry) {
                is BlockEntry -> entry.item == look.item && (piece < entry.skip + entry.pieces || entry.last)
                else -> entry.item(emptyMap()) == look.item || entry.folds(look.item) != null
            }
        }
        if (at < 0) return@LaunchedEffect
        entries[at].folds(look.item)?.let { open[it] = true }
        val index = at + if (feed.info.value?.older == true) 1 else 0
        if (list.layoutInfo.visibleItemsInfo.none { it.index == index }) {
            list.scrollToItem(index, -list.layoutInfo.viewportSize.height / 3)
        }
        jump.ready = look.turn.toInt()
    }
    Column(
        Modifier
            .fillMaxSize()
            .then(if (asleep) Modifier.background(p.bg) else Modifier)
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.ime)),
    ) {
        if (find?.open == true) {
            key(handle, find.turn == 0) {
                FindBar(
                    find,
                    handle,
                    look,
                    from = {
                        val top = list.layoutInfo.visibleItemsInfo.firstOrNull { it.offset + it.size > 0 }?.key
                        val at = entries.indexOfFirst { it.key == top }.coerceAtLeast(0)
                        entries.drop(at).firstNotNullOfOrNull { it.item(open) } ?: ""
                    },
                    onEnd = { feed.finds.value = null },
                )
            }
        }
        when (phase) {
            is TermPhase.Connecting -> if (!asleep) Strip(null, stringResource(R.string.term_connecting), spin = true)
            is TermPhase.Exited -> Strip(R.drawable.ic_square, stringResource(R.string.chat_ended))
            // 读不出这次运行的、外部的对话：写原因
            is TermPhase.Lost -> Strip(
                R.drawable.ic_cloud_off,
                (phase as TermPhase.Lost).reason.takeIf { (run || outside != null) && it.isNotEmpty() } ?: stringResource(R.string.chat_lost),
            )
            is TermPhase.Live -> {}
        }
        if (live && !still && info?.unseen == true) {
            UnseenBar(onSwap = if (info?.swap == true) ({ swapping = true }) else null, onTerminal = onTerminal)
        }
        // 横屏时内容限宽居中，滑动仍是整个宽度
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val side = sideOf(maxWidth)
            val density = LocalDensity.current
            val spec = LocalBringIntoViewSpec.current
            val center = remember(density) { FindCenter(with(density) { 48.dp.toPx() }) }
            CompositionLocalProvider(
                LocalFinding provides finding,
                LocalBringIntoViewSpec provides if (finding == null) spec else center,
                LocalShots provides shots,
            ) { LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp + side, end = 16.dp + side, top = 8.dp, bottom = 16.dp),
            ) {
                // 打开时只取最近的部分：滑到顶上点了再取一页
                val older = info
                if (older != null && older.older) {
                    item(key = "~older") { OlderButton(older.loadingOlder, loadOlder) }
                }
                items(entries, key = { it.key }, contentType = { it.type }) { entry ->
                    val mark = LocalFinding.current?.mark(entry.item(emptyMap()), (entry as? BlockEntry)?.skip ?: 0)
                    CompositionLocalProvider(LocalFindMark provides mark) {
                        when (entry) {
                            is RowEntry -> ChatRowView(entry.row, open, says)
                            is PlanHeadEntry -> PlanHead(if (says.commands) ({ said = Said(entry.item, handle.said(entry.item)) }) else null)
                            is BlockEntry -> if (entry.card) {
                                PlanBlock(entry)
                            } else {
                                SelectableBlock(
                                    entry.block,
                                    Modifier.padding(top = if (entry.first) 6.dp else 8.dp, bottom = if (entry.last) 6.dp else 0.dp),
                                )
                            }
                        }
                    }
                }
                if (activity != null) {
                    item(key = "~activity") { ActivityLine(activity, handle, onTerminal) }
                }
            } }
            if (live && rows.isEmpty() && activity == null) {
                Text(
                    stringResource(R.string.no_messages),
                    color = p.mute,
                    fontSize = 14.sp,
                    modifier = Modifier.align(Alignment.Center),
                )
            }
        }
        error?.let {
            Strip(
                R.drawable.ic_triangle_alert,
                it.text,
                action = if (it.swap) stringResource(R.string.swap_provider) else null,
                onAction = { swapping = true },
            )
        }
        // 光标在查找栏里、输入法弹着：输入框收起，留给对话
        if (still || find?.typing == true && WindowInsets.isImeVisible) return@Column
        // 横屏时和对话一样限宽居中
        Column(Modifier.wide().then(calm.watch)) {
            if (ask != null && info != null) {
                // 换了一件：确认框、点开的都不留给它
                key(ask.id) { AskDock(ask, info!!.agent, live, draft, feed, handle, calm, onTerminal) { draft = "" } }
            }
            // 等确认时收起：输入框这时用来写拒绝的说明
            val now = info
            val menu = typing?.menu?.collectAsState()?.value
            // 横屏打字时只剩一条缝：有候选的先让给候选
            if (live && ask == null && now != null && !(menu != null && headerHidden())) {
                SetRow(now, tool, onModel = { sheet = ChatSheet.MODEL }, onMode = { sheet = ChatSheet.MODE })
            }
            if (menu != null && live) {
                BackHandler { typing.dismiss() }
                TokenMenuView(menu, Modifier.weight(1f, fill = false).padding(start = 12.dp, end = 12.dp, top = 4.dp)) { item ->
                    typing.take(menu, item, draft)?.let { draft = it }
                }
            }
            Composer(
                info = info,
                ask = ask,
                enabled = live,
                field = typing?.value(draft) ?: TextFieldValue(draft),
                onField = {
                    typing?.set(it)
                    draft = it.text
                },
                images = images,
                busy = working,
                onSend = { calm.take(send@{
                    val said = draft.trim()
                    // 插件的命令：不发给程序，做成了清掉这一条，没成的留着
                    val typed = if (ask == null && desk != null && said.startsWith("/")) {
                        core.typedCommand(host, said, info?.commands.orEmpty())
                    } else {
                        null
                    }
                    if (typed != null && desk != null) {
                        working = true
                        val clear = { if (draft.trim() == said) draft = "" }
                        desk.run(typed.command.name, before = clear) {
                            core.runCommand(host, typed.command, CommandOn.Input(id, typed.text))
                        }.invokeOnCompletion { working = false }
                        return@send
                    }
                    // 让人选一样的卡片（登录、打开链接）：输入框照常发消息，不当拒绝的原因
                    val deny = (ask?.kind as? AskViewKind.Approve)?.takeUnless { it.custom }?.deny
                    if (ask != null && deny != null && draft.isNotBlank()) {
                        feed.answer(handle, ask.id, deny.id, draft.trim())
                    } else {
                        feed.send(handle, draft.trim(), images.toList())
                        images.clear()
                    }
                    draft = ""
                    stick = true
                    scope.launch {
                        if (list.layoutInfo.totalItemsCount > 0) list.scrollToItem(list.layoutInfo.totalItemsCount - 1)
                    }
                }) },
                onStop = { calm.take { handle.stop() } },
            )
        }
    }
    when (sheet) {
        ChatSheet.MODEL -> ModelSettings(handle, info) { sheet = null }
        ChatSheet.MODE -> ModeSettings(handle, info) { sheet = null }
        null -> {}
    }
    said?.let { MessageSheet(core, host, session, it) { said = null } }
}

// ---------- 模型、思考深度、速度、模式（同电脑版对话输入框旁的） ----------

/** 输入框上方：左边模型和思考深度，右边模式（程序能切两种以上时）。点了换。 */
@Composable
private fun SetRow(info: ChatInfo, tool: Tool?, onModel: () -> Unit, onMode: () -> Unit) {
    val effort = if (info.effort.isEmpty()) "" else effortName(info.effort)
    val model = listOf(info.model, effort, info.tier).filter { it.isNotEmpty() }.joinToString(" · ")
    BoxWithConstraints(Modifier.fillMaxWidth().background(kuai.bg).padding(start = 12.dp, end = 12.dp, top = 6.dp)) {
        val wide = maxWidth
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
            // 模式名短，先按它自己的宽度（最多一半），剩下的给模型
            SetChip(tool?.let { toolIcon(it) }, model, Modifier.weight(1f, fill = false).padding(end = 8.dp), onModel)
            info.mode?.let { mode -> SetChip(modeIcon(mode.id), mode.name, Modifier.widthIn(max = wide * 0.5f), onMode) }
        }
    }
}

@Composable
private fun SetChip(@DrawableRes icon: Int?, text: String, modifier: Modifier, onClick: () -> Unit) {
    val p = kuai
    Row(
        modifier
            .heightIn(min = 32.dp)
            .clip(RoundedCornerShape(16.dp))
            .background(p.surf)
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (icon != null) Ico(icon, p.mute, size = 15.dp)
        Text(text, color = p.mute, fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
        Ico(R.drawable.ic_chevron_down, p.mute, size = 14.dp)
    }
}

/** 正在干活时换：写明下一次请求起生效。 */
@Composable
private fun BusyHint(info: ChatInfo?) {
    if (info?.busy != true) return
    Text(
        stringResource(R.string.busy_hint),
        color = kuai.waitText,
        fontSize = 13.sp,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
    )
}

@Composable
private fun SubLabel(text: String) {
    Text(
        text,
        color = kuai.mute,
        fontSize = 13.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp, bottom = 8.dp),
    )
}

/** 一排可选的（思考深度、速度）：`items` 是（编号，名字）。 */
@Composable
private fun ChoiceChips(items: List<Pair<String, String>>, current: String, onPick: (String) -> Unit) {
    val p = kuai
    FlowRow(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        items.forEach { (id, label) ->
            val on = id == current
            Box(
                Modifier
                    .heightIn(min = 36.dp)
                    .clip(RoundedCornerShape(18.dp))
                    .background(if (on) p.sel else p.raised)
                    .border(1.dp, if (on) p.sel else p.line, RoundedCornerShape(18.dp))
                    .clickable { onPick(id) }
                    .padding(horizontal = 16.dp, vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(label, color = if (on) p.fg else p.mute, fontSize = 14.sp)
            }
        }
    }
}

/** 模型（点了关上）、思考深度、速度（点了留着，接着选）。 */
@Composable
private fun ModelSettings(handle: ChatHandle, info: ChatInfo?, onDismiss: () -> Unit) {
    val settings = remember(info) { handle.settings() }
    PickSheet(stringResource(R.string.model), onDismiss) {
        BusyHint(info)
        LazyColumn(Modifier.heightIn(max = 320.dp)) {
            items(settings.models, key = { it.id }) { m ->
                PickLine(m.name, on = m.id == settings.model, sub = if (m.name != m.id) m.id else m.detail) {
                    handle.set(ChatChange.Model(m.id))
                    onDismiss()
                }
            }
        }
        if (settings.efforts.isNotEmpty()) {
            SubLabel(stringResource(R.string.effort))
            ChoiceChips(settings.efforts.map { it to effortName(it) }, settings.effort) { handle.set(ChatChange.Effort(it)) }
        }
        if (settings.tiers.isNotEmpty()) {
            SubLabel(stringResource(R.string.speed))
            ChoiceChips(settings.tiers.map { it.id to it.name }, settings.tier) { handle.set(ChatChange.Tier(it)) }
        }
    }
}

/** 模式：名字和说明（照各家自己的客户端）。 */
@Composable
private fun ModeSettings(handle: ChatHandle, info: ChatInfo?, onDismiss: () -> Unit) {
    val p = kuai
    val settings = remember(info) { handle.settings() }
    PickSheet(stringResource(R.string.mode), onDismiss) {
        BusyHint(info)
        settings.modes.forEach { m ->
            PickLine(m.name, on = m.id == settings.mode, sub = m.about, subLines = 2, icon = { Ico(modeIcon(m.id), p.mute, size = 22.dp) }) {
                handle.set(ChatChange.Mode(m.id))
                onDismiss()
            }
        }
    }
}

/** 列表最上面：还有更早的对话时点了再取一页。 */
@Composable
private fun OlderButton(loading: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(Modifier.fillMaxWidth().padding(top = 2.dp, bottom = 4.dp), contentAlignment = Alignment.Center) {
        Row(
            Modifier
                .heightIn(min = 36.dp)
                .clip(RoundedCornerShape(18.dp))
                .clickable(enabled = !loading, onClick = onClick)
                .padding(horizontal = 14.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (loading) Spinner(14.dp) else Ico(R.drawable.ic_chevron_up, p.mute, size = 16.dp)
            Text(stringResource(R.string.show_older), color = p.mute, fontSize = 13.5.sp)
        }
    }
}

// ---------- 一行行 ----------

@Composable
private fun ChatRowView(row: ChatRow, open: MutableMap<String, Boolean>, says: Says) {
    val p = kuai
    when (row) {
        is ChatRow.User -> Bubble(
            row.text,
            row.images,
            Modifier.padding(top = 18.dp, bottom = 10.dp),
            note = if (row.undelivered) stringResource(R.string.not_delivered) else null,
            bad = true,
        ) { says.show(Said(row.key, row.text)) }
        is ChatRow.Pending -> Bubble(row.text, emptyList(), Modifier.padding(top = 18.dp, bottom = 10.dp).alpha(0.55f))
        // 新建对话的第一句：照发出去的画，最下面一行写着在启动、没起来
        is ChatRow.Queued -> if (row.first) {
            Bubble(row.text, emptyList(), Modifier.padding(top = 18.dp, bottom = 10.dp))
        } else {
            Bubble(row.text, emptyList(), Modifier.padding(top = 10.dp), dashed = true, note = stringResource(R.string.queued))
        }
        is ChatRow.Fold -> {
            val expanded = open[row.key] == true
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 34.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(enabled = row.steps.isNotEmpty()) { open[row.key] = !expanded }
                    .padding(vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(row.label, color = if (row.failed) p.red else p.mute, fontSize = 14.sp)
                if (row.steps.isNotEmpty()) {
                    Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 15.dp)
                }
            }
            if (expanded) {
                Column(Modifier.padding(bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    row.steps.forEach { StepItem(it, open) }
                }
            }
        }
        is ChatRow.Step -> StepItem(row.step, open)
        is ChatRow.Run -> {
            val expanded = open[row.key] == true
            LineRow(row.line, expandable = true, expanded = expanded) { open[row.key] = !expanded }
            if (expanded) {
                Column(Modifier.padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    row.steps.forEach { StepItem(it, open) }
                }
            }
        }
        is ChatRow.Shots -> ShotStrip(row.images, row.hidden.toInt())
        is ChatRow.Answer -> Markdown(row.md, modifier = Modifier.padding(vertical = 6.dp))
        is ChatRow.Plan -> Card(Modifier.padding(vertical = 6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Ico(R.drawable.ic_list_todo, p.accText, size = 16.dp)
                Text(stringResource(R.string.plan), color = p.fg, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            }
            Spacer(Modifier.height(8.dp))
            Markdown(row.md, size = 14.sp)
        }
        is ChatRow.Copy -> Row(verticalAlignment = Alignment.CenterVertically) {
            CopyButton(row.text)
            if (says.commands) SaidButton { says.show(Said(row.item, row.text, copies = false)) }
        }
        is ChatRow.Changes -> ChangesCard(row, open)
        is ChatRow.Notice -> NoteLine(row.text, if (row.warn) p.waitText else p.mute, if (row.warn) R.drawable.ic_triangle_alert else R.drawable.ic_info)
        is ChatRow.Error -> ErrorLine(row)
        is ChatRow.Limit -> LimitLine(row)
    }
}

/** 一条话的菜单怎么开。`commands`：有插件的命令，回复下面才有「⋯」；用户自己的话长按就有（只有复制也给）。 */
private class Says(val commands: Boolean, val show: (Said) -> Unit)

/** 回复下面、计划卡片头上的「⋯」：[MessageSheet]。 */
@Composable
private fun SaidButton(onClick: () -> Unit) {
    val label = stringResource(R.string.more)
    Box(
        Modifier.size(36.dp).clip(CircleShape).clickable(onClick = onClick).semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) { Ico(R.drawable.ic_ellipsis_vertical, kuai.mute, size = 16.dp) }
}

/** 用户的话：靠右的气泡，长按出菜单，附的图排在上面。排着队的是虚线框。`note`：写在下面的（「排队中」「未送达」），`bad` 用红字。 */
@Composable
private fun Bubble(
    text: String,
    images: List<ImageRef>,
    modifier: Modifier,
    dashed: Boolean = false,
    note: String? = null,
    bad: Boolean = false,
    onLong: (() -> Unit)? = null,
) {
    val p = kuai
    // 最宽占八成四：按比例限宽用测量时的约束算，不用 BoxWithConstraints（每次测量都要另起一次组合）
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Column(Modifier.maxWidthFraction(0.84f), horizontalAlignment = Alignment.End) {
            val shape = RoundedCornerShape(18.dp)
            val line = p.line
            val touch = remember { MutableInteractionSource() }
            if (images.isNotEmpty()) ShotRow(images, Modifier.padding(bottom = if (text.isEmpty()) 0.dp else 6.dp), end = true)
            if (text.isNotEmpty() || images.isEmpty()) Column(
                Modifier
                    .clip(shape)
                    .then(if (onLong == null) Modifier else Modifier.combinedClickable(touch, indication = null, onLongClick = onLong) {})
                    .then(
                        if (dashed) {
                            Modifier.drawBehind {
                                drawRoundRect(
                                    color = line,
                                    style = Stroke(width = 1.5.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(10f, 8f))),
                                    cornerRadius = CornerRadius(18.dp.toPx()),
                                )
                            }
                        } else {
                            Modifier.background(p.raised)
                        },
                    )
                    .padding(horizontal = 16.dp, vertical = 10.dp),
            ) {
                if (text.isNotEmpty()) {
                    val shown = marked(remember(text) { AnnotatedString(text) })
                    Text(
                        shown.text,
                        color = if (dashed) p.mute else p.fg,
                        fontSize = 15.sp,
                        lineHeight = 24.sp,
                        onTextLayout = shown.onLayout,
                        modifier = shown.modifier,
                    )
                }
            }
            if (note != null) {
                Text(note, color = if (bad) p.red else p.mute, fontSize = 12.sp, modifier = Modifier.padding(end = 2.dp, top = 4.dp, bottom = 4.dp))
            }
        }
    }
}

/** 计划卡片的头：同 [Card] 的上半截（底色、上圆角），下面接 [PlanBlock]。 */
@Composable
private fun PlanHead(onMore: (() -> Unit)?) {
    val p = kuai
    Row(
        Modifier
            .padding(top = 6.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp))
            .background(p.surf)
            .padding(start = 14.dp, end = if (onMore == null) 14.dp else 6.dp, top = if (onMore == null) 14.dp else 6.dp, bottom = if (onMore == null) 8.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_list_todo, p.accText, size = 16.dp)
        Text(stringResource(R.string.plan), color = p.fg, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        if (onMore != null) SaidButton(onMore)
    }
}

/** 计划卡片里的一块：接着卡片头的底色，末一块收下圆角。 */
@Composable
private fun PlanBlock(entry: BlockEntry) {
    val p = kuai
    val shape = if (entry.last) RoundedCornerShape(bottomStart = 14.dp, bottomEnd = 14.dp) else RectangleShape
    SelectableBlock(
        entry.block,
        Modifier
            .padding(bottom = if (entry.last) 6.dp else 0.dp)
            .fillMaxWidth()
            .clip(shape)
            .background(p.surf)
            .padding(start = 14.dp, end = 14.dp, top = if (entry.first) 0.dp else 8.dp, bottom = if (entry.last) 14.dp else 0.dp),
        size = 14.sp,
    )
}

/** 宽度最多占可用宽度的 `fraction`，内容窄时照内容。 */
private fun Modifier.maxWidthFraction(fraction: Float): Modifier = layout { measurable, constraints ->
    val max = if (constraints.hasBoundedWidth) (constraints.maxWidth * fraction).toInt() else constraints.maxWidth
    val placeable = measurable.measure(constraints.copy(minWidth = 0, maxWidth = max))
    layout(placeable.width, placeable.height) { placeable.place(0, 0) }
}

@Composable
private fun StepItem(step: StepView, open: MutableMap<String, Boolean>) {
    val p = kuai
    when (step) {
        is StepView.Line -> {
            val detail = step.detail
            val expanded = detail != null && open[step.key] == true
            LineRow(step.line, expandable = detail != null, expanded = expanded, onTarget = fileOpener(step.line)) { open[step.key] = !expanded }
            if (expanded && detail != null) Detail(detail, step.key, open)
        }
        is StepView.Say -> CompositionLocalProvider(LocalFindMark provides LocalFinding.current?.mark(step.key)) {
            Markdown(step.md, size = 14.sp, modifier = Modifier.padding(vertical = 6.dp))
        }
        is StepView.Note -> NoteLine(
            step.text,
            if (step.error) p.red else if (step.warn) p.waitText else p.mute,
            if (step.error) R.drawable.ic_circle_x else R.drawable.ic_info,
        )
    }
}

@DrawableRes
private fun stepIcon(icon: StepIcon): Int = when (icon) {
    StepIcon.FILE_TEXT -> R.drawable.ic_file_text
    StepIcon.SEARCH -> R.drawable.ic_search
    StepIcon.FOLDER_SEARCH -> R.drawable.ic_folder_search
    StepIcon.GLOBE -> R.drawable.ic_globe
    StepIcon.WRENCH -> R.drawable.ic_wrench
    StepIcon.FILE_PLUS -> R.drawable.ic_file_plus
    StepIcon.FILE_MINUS -> R.drawable.ic_file_minus
    StepIcon.ARROW_RIGHT_LEFT -> R.drawable.ic_arrow_right_left
    StepIcon.PENCIL -> R.drawable.ic_pencil
    StepIcon.TERMINAL -> R.drawable.ic_terminal
    StepIcon.LIST_TODO -> R.drawable.ic_list_todo
    StepIcon.BRAIN -> R.drawable.ic_brain
    StepIcon.BOT -> R.drawable.ic_bot
    StepIcon.PLUG -> R.drawable.ic_plug
    StepIcon.SHIELD_ALERT -> R.drawable.ic_shield_alert
    StepIcon.CIRCLE -> R.drawable.ic_circle
}

/** 步骤对着的是路径、在会话页中（能打开文件）时：点文件名打开它。 */
@Composable
private fun fileOpener(line: LineView): (() -> Unit)? {
    val nav = LocalFileNav.current ?: return null
    if (!line.path || line.target.isEmpty()) return null
    return { nav.openText(line.target) }
}

/** 过程里一步的一行：图标、做的事、对着什么，右边加减的行数、小字、牌子；能点开的带箭头。`onTarget` 不为空时
 * 对着的路径能点（打开文件），点别处照常展开。 */
@Composable
private fun LineRow(line: LineView, expandable: Boolean, expanded: Boolean, onTarget: (() -> Unit)? = null, onClick: () -> Unit) {
    val p = kuai
    val accent = if (line.waiting) p.waitText else p.mute
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 32.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = expandable, onClick = onClick)
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (line.busy) Spinner(14.dp) else Ico(stepIcon(line.icon), accent, size = 16.dp)
        if (line.verb.isNotEmpty()) Text(line.verb, color = accent, fontSize = 13.5.sp, maxLines = 1)
        if (onTarget != null) {
            // 只有文件名那一段能点，右边的空处照常展开
            Box(Modifier.weight(1f)) {
                Text(
                    line.target,
                    color = if (line.waiting) p.waitText else p.accText,
                    fontSize = if (line.mono) 12.5.sp else 13.5.sp,
                    fontFamily = if (line.mono) FontFamily.Monospace else null,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                    modifier = Modifier.clip(RoundedCornerShape(4.dp)).clickable(onClick = onTarget),
                )
            }
        } else {
            Text(
                line.target,
                color = if (line.waiting) p.waitText else p.fg,
                fontSize = if (line.mono) 12.5.sp else 13.5.sp,
                fontFamily = if (line.mono) FontFamily.Monospace else null,
                maxLines = 1,
                overflow = if (line.path) TextOverflow.StartEllipsis else TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
        }
        if (line.added > 0u) Text("+${line.added}", color = p.green, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
        if (line.removed > 0u) Text("−${line.removed}", color = p.red, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
        if (line.note.isNotEmpty()) Text(line.note, color = p.mute, fontSize = 12.sp, maxLines = 1)
        line.chip?.let { Chip(it) }
        if (expandable) Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 15.dp)
    }
}

@Composable
private fun Chip(text: String) {
    val p = kuai
    Text(
        text,
        color = p.red,
        fontSize = 11.5.sp,
        fontWeight = FontWeight.Medium,
        maxLines = 1,
        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(p.red.copy(alpha = 0.12f)).padding(horizontal = 6.dp, vertical = 1.dp),
    )
}

/** 一步点开看的：命令和输出、思考、计划、对比、每次读取、待办。 */
@Composable
private fun Detail(detail: StepDetail, key: String, open: MutableMap<String, Boolean>) {
    val p = kuai
    Column(Modifier.fillMaxWidth().padding(start = 24.dp, top = 2.dp, bottom = 8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        when (detail) {
            is StepDetail.Output -> {
                if (detail.command.isNotEmpty()) CodeBox(detail.command)
                if (detail.output.isNotBlank()) OutputBox(detail.output)
                if (detail.note.isNotEmpty()) Text(detail.note, color = p.mute, fontSize = 12.5.sp)
                if (detail.images.isNotEmpty()) ShotRow(detail.images)
            }
            is StepDetail.Text -> Text(detail.text, color = p.mute, fontSize = 13.5.sp, lineHeight = 21.sp)
            is StepDetail.Markdown -> Markdown(detail.md, size = 14.sp)
            is StepDetail.Agent -> {
                if (detail.note.isNotEmpty()) Text(detail.note, color = p.mute, fontSize = 12.5.sp)
                detail.lines.forEach { LineRow(it, expandable = false, expanded = false) {} }
                if (detail.md.isNotBlank()) Markdown(detail.md, size = 14.sp)
            }
            is StepDetail.Diff -> detail.files.forEachIndexed { index, file ->
                FileDiff(file, header = detail.files.size > 1, key = "$key/$index", open = open)
            }
            is StepDetail.Lines -> detail.lines.forEach { LineRow(it, expandable = false, expanded = false) {} }
            is StepDetail.Todos -> detail.todos.forEach { todo ->
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    val (mark, color) = when (todo.state) {
                        TodoMark.DONE -> "☑" to p.green
                        TodoMark.ACTIVE -> "◐" to p.accText
                        TodoMark.PENDING -> "☐" to p.mute
                    }
                    Text(mark, color = color, fontSize = 14.sp)
                    Text(todo.text, color = if (todo.state == TodoMark.DONE) p.mute else p.fg, fontSize = 13.5.sp)
                }
            }
        }
    }
}

/** 命令、工具的输出：等宽、淡一点，长行横着滑。 */
@Composable
private fun OutputBox(text: String) {
    val p = kuai
    Box(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(p.surf)
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        Text(text, color = p.mute, fontSize = 12.sp, lineHeight = 18.sp, fontFamily = FontFamily.Monospace, softWrap = false)
    }
}

/** 一个文件的对比。`header`：上面写文件名、加减了几行，点了才展开。 */
@Composable
private fun FileDiff(file: FileView, header: Boolean, key: String, open: MutableMap<String, Boolean>) {
    val p = kuai
    val expanded = !header || open[key] == true
    if (header) {
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 32.dp)
                .clip(RoundedCornerShape(8.dp))
                .clickable(enabled = file.lines.isNotEmpty()) { open[key] = !expanded },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Ico(stepIcon(file.icon), p.mute, size = 16.dp)
            val nav = LocalFileNav.current
            // 删掉的文件没得看；能看的文件名点了打开，别处照常展开对比
            if (nav != null && file.icon != StepIcon.FILE_MINUS) {
                Box(Modifier.weight(1f)) {
                    Text(
                        file.path,
                        color = p.accText,
                        fontSize = 12.5.sp,
                        fontFamily = FontFamily.Monospace,
                        maxLines = 1,
                        overflow = TextOverflow.StartEllipsis,
                        modifier = Modifier.clip(RoundedCornerShape(4.dp)).clickable { nav.openText(file.path) },
                    )
                }
            } else {
                Text(
                    file.path,
                    color = p.fg,
                    fontSize = 12.5.sp,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.StartEllipsis,
                    modifier = Modifier.weight(1f),
                )
            }
            if (file.added > 0u) Text("+${file.added}", color = p.green, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
            if (file.removed > 0u) Text("−${file.removed}", color = p.red, fontSize = 12.5.sp, fontFamily = FontFamily.Monospace)
            if (file.lines.isNotEmpty()) Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 15.dp)
        }
    }
    if (!expanded || file.lines.isEmpty()) return
    val digits = remember(file.lines) { digitsOf(file.lines) }
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(p.surf).padding(vertical = 6.dp)) {
        for (line in file.lines) DiffRow(line, digits, size = 12.sp)
    }
    if (file.more > 0u) {
        Text(stringResource(R.string.more_lines, file.more.toInt()), color = p.mute, fontSize = 12.sp, modifier = Modifier.padding(start = 10.dp))
    }
}

/** 这一轮改了的文件：一张卡片，点开列出各个文件和对比。 */
@Composable
private fun ChangesCard(row: ChatRow.Changes, open: MutableMap<String, Boolean>) {
    val p = kuai
    val expanded = open[row.key] == true
    val added = row.files.sumOf { it.added.toInt() }
    val removed = row.files.sumOf { it.removed.toInt() }
    Column(
        Modifier
            .padding(vertical = 8.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(p.surf),
    ) {
        Row(
            Modifier.fillMaxWidth().clickable {
                open[row.key] = !expanded
                // 只改了一个文件：顺带展开它
                if (!expanded && row.files.size == 1) open["${row.key}/0"] = true
            }.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Ico(R.drawable.ic_file_diff, p.mute, size = 16.dp)
            Text(pluralStringResource(R.plurals.files_count, row.files.size, row.files.size), color = p.fg, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            if (added > 0) Text("+$added", color = p.green, fontSize = 13.sp, fontFamily = FontFamily.Monospace)
            if (removed > 0) Text("−$removed", color = p.red, fontSize = 13.sp, fontFamily = FontFamily.Monospace)
            Spacer(Modifier.weight(1f))
            Text(stringResource(if (expanded) R.string.hide_changes else R.string.view_changes), color = p.accText, fontSize = 13.5.sp)
        }
        if (expanded) {
            Column(Modifier.padding(start = 10.dp, end = 10.dp, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                row.files.forEachIndexed { index, file ->
                    FileDiff(file, header = true, key = "${row.key}/$index", open = open)
                }
            }
        }
    }
}

@Composable
internal fun CopyButton(text: String) {
    val p = kuai
    val clipboard = LocalClipboard.current
    val scope = rememberCoroutineScope()
    var copied by remember { mutableStateOf(false) }
    val label = stringResource(R.string.copy)
    LaunchedEffect(copied) {
        if (copied) {
            delay(2000)
            copied = false
        }
    }
    Box(
        Modifier
            .size(36.dp)
            .clip(CircleShape)
            .clickable {
                scope.launch { clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("Kuai", text))) }
                copied = true
            }
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(if (copied) R.drawable.ic_check else R.drawable.ic_copy, p.mute, size = 16.dp)
    }
}

@Composable
private fun NoteLine(text: String, color: Color, @DrawableRes icon: Int) {
    Row(
        Modifier.fillMaxWidth().padding(vertical = 6.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(icon, color, size = 15.dp, modifier = Modifier.offset(y = 2.dp))
        Text(text, color = color, fontSize = 13.5.sp, lineHeight = 20.sp)
    }
}

/** 出错：先写原因，原话在下面一行。没归类的照原话。 */
@Composable
private fun ErrorLine(row: ChatRow.Error) {
    val p = kuai
    if (row.title.isEmpty()) {
        NoteLine(row.text, p.red, R.drawable.ic_circle_x)
        return
    }
    Row(
        Modifier.fillMaxWidth().padding(vertical = 6.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_circle_x, p.red, size = 15.dp, modifier = Modifier.offset(y = 2.dp))
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(row.title.ifEmpty { row.text }, color = p.red, fontSize = 13.5.sp, lineHeight = 20.sp)
            if (row.title.isNotEmpty()) Text(row.text, color = p.mute, fontSize = 12.sp, lineHeight = 18.sp)
        }
    }
}

/** 用量到上限：哪一项，什么时候重置。 */
@Composable
private fun LimitLine(row: ChatRow.Limit) {
    val p = kuai
    val resets = row.resets
    val text = if (resets != null) stringResource(R.string.limit_resets, row.head, clock(resets)) else row.head
    Row(
        Modifier.fillMaxWidth().padding(vertical = 6.dp),
        verticalAlignment = Alignment.Top,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(R.drawable.ic_clock, p.waitText, size = 15.dp, modifier = Modifier.offset(y = 2.dp))
        Text(text, color = p.waitText, fontSize = 13.5.sp, lineHeight = 20.sp, modifier = Modifier.weight(1f, fill = false))
    }
}

/** 主机报的时刻（1970 年以来的秒数）：今天的只写几点，别的带上日期。 */
private fun clock(at: ULong): String {
    val date = Date(at.toLong() * 1000)
    val today = DateUtils.isToday(date.time)
    return when (today) {
        true -> DateFormat.getTimeInstance(DateFormat.SHORT).format(date)
        false -> DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(date)
    }
}

@Composable
private fun Card(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val p = kuai
    Column(modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(p.surf).padding(14.dp)) { content() }
}

/** 最下面进行中的那一行：「正在处理 · 12 秒」后面「停止」；在等人、出了问题时用提醒的颜色。没起来的、在运行环境
 * 里启动的另有按钮（[StartLine]）。 */
@Composable
private fun ActivityLine(activity: Activity, handle: ChatHandle, onTerminal: (() -> Unit)?) {
    if (activity.again.isNotEmpty() || activity.terminal) return StartLine(activity, handle, onTerminal)
    val p = kuai
    val proxy = activity.kind == ActivityKind.PROXY
    val waiting = activity.kind in setOf(ActivityKind.WAITING, ActivityKind.ANSWER, ActivityKind.PLAN, ActivityKind.ALERT)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 34.dp).padding(top = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (activity.kind) {
            ActivityKind.ALERT -> Ico(R.drawable.ic_triangle_alert, p.waitText, size = 16.dp)
            ActivityKind.ANSWER -> Ico(R.drawable.ic_message_square, p.waitText, size = 16.dp)
            ActivityKind.PLAN -> Ico(R.drawable.ic_list_todo, p.waitText, size = 16.dp)
            ActivityKind.WAITING -> Ico(R.drawable.ic_shield_alert, p.waitText, size = 16.dp)
            else -> Spinner(14.dp)
        }
        Text(
            activity.text,
            color = if (waiting) p.waitText else p.mute,
            fontSize = 13.5.sp,
            // 代理的地址不截断：等不到时要看写得对不对
            maxLines = if (proxy) 3 else 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (activity.stop || proxy) {
            Text(
                stringResource(if (proxy) R.string.cancel else R.string.stop),
                color = p.fg,
                fontSize = 13.5.sp,
                modifier = Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable { if (proxy) handle.cancelLaunch() else handle.stop() }
                    .padding(horizontal = 6.dp, vertical = 4.dp),
            )
        }
    }
}

/** 没起来的、第一句话没交成的：原因，「重新启动」「重新发送」「切换到终端」。在运行环境里启动的（多半在下载镜像）
 * 也能去终端看。 */
@Composable
private fun StartLine(activity: Activity, handle: ChatHandle, onTerminal: (() -> Unit)?) {
    val p = kuai
    val failed = activity.kind == ActivityKind.FAIL
    Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        // 对着第一行字
        Box(Modifier.height(with(LocalDensity.current) { 20.sp.toDp() }), contentAlignment = Alignment.Center) {
            if (failed) Ico(R.drawable.ic_circle_x, p.red, size = 16.dp) else Spinner(14.dp)
        }
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(activity.text, color = if (failed) p.red else p.mute, fontSize = 13.5.sp, lineHeight = 20.sp)
            if (activity.note.isNotEmpty()) Text(activity.note, color = p.mute, fontSize = 12.5.sp, lineHeight = 18.sp)
            FlowRow(
                Modifier.padding(top = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (activity.again.isNotEmpty()) LineButton(activity.again) { handle.restart() }
                if (activity.terminal && onTerminal != null) LineButton(stringResource(R.string.switch_to_terminal), onTerminal)
            }
        }
    }
}

/** 对话里一行下面的按钮。 */
@Composable
private fun LineButton(text: String, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .heightIn(min = 40.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(p.high)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 6.dp),
        contentAlignment = Alignment.Center,
    ) { Text(text, color = p.fg, fontSize = 14.sp, fontWeight = FontWeight.Medium) }
}

// ---------- 要回答的 ----------

/** 输入框上方的确认卡：批准一次工具调用、批准计划、回答提问。 */
@Composable
private fun AskDock(
    ask: AskView,
    agent: String,
    enabled: Boolean,
    draft: String,
    feed: ChatFeed,
    handle: ChatHandle,
    calm: Calm,
    onTerminal: (() -> Unit)?,
    onAnswered: () -> Unit,
) {
    val p = kuai
    // 提问选了的：第几题 → 选项（null 是「其他」，用输入框里的字）
    val picks = remember(ask.id) { mutableStateMapOf<Int, List<String?>>() }
    val fileOpen = remember(ask.id) { mutableStateMapOf<String, Boolean>() }
    val answer = { choice: ChoiceView -> calm.take { feed.answer(handle, ask.id, choice.id, "") } }
    // 浮在对话上的一张卡片：等待色的边，外面一圈淡淡的光
    val card = RoundedCornerShape(22.dp)
    Column(
        Modifier
            .padding(start = 8.dp, end = 8.dp, top = 4.dp)
            .fillMaxWidth()
            .heightIn(max = 388.dp)
            .border(4.dp, if (ask.own) Color.Transparent else p.wait.copy(alpha = 0.08f), RoundedCornerShape(26.dp))
            .padding(4.dp)
            .shadow(10.dp, card)
            .clip(card)
            .background(p.raised)
            .border(1.dp, if (ask.own) p.line else p.waitLine, card)
            .verticalScroll(rememberScrollState())
            .padding(start = 14.dp, end = 14.dp, top = 14.dp, bottom = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        when (val kind = ask.kind) {
            is AskViewKind.Approve -> {
                if (ask.own) {
                    // 人自己打开的面板：不是程序在等
                    AskHead(R.drawable.ic_terminal, p.dim, p.high, kind.title)
                } else {
                    AskHead(R.drawable.ic_shield_alert, p.waitText, p.waitBg, kind.title, stringResource(R.string.agent_waiting, agent))
                }
                if (kind.what.isNotEmpty()) if (kind.shell) CommandBox(kind.what) else CodeBox(kind.what)
                kind.files.forEachIndexed { index, file ->
                    FileDiff(file, header = kind.files.size > 1, key = "${ask.id}/$index", open = fileOpen)
                }
                if (kind.detail.isNotEmpty()) Text(kind.detail, color = p.mute, fontSize = 13.sp)
                if (kind.options.isNotEmpty()) {
                    if (kind.row) LevelRow(kind.options, enabled, answer) else kind.options.forEach { PickRow(it, enabled) { answer(it) } }
                }
                if (kind.terminal) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        kind.deny?.let { Button(it.label, primary = false, enabled = enabled, modifier = Modifier.weight(1f)) { answer(it) } }
                        if (onTerminal != null) {
                            Button(stringResource(R.string.switch_to_terminal), primary = true, enabled = true, modifier = Modifier.weight(1f), onClick = onTerminal)
                        }
                    }
                } else {
                    Choices(kind.allow, kind.deny, kind.others, enabled, answer)
                }
            }
            is AskViewKind.Plan -> {
                AskHead(R.drawable.ic_list_todo, p.accText, p.tonal, stringResource(R.string.plan_title))
                Markdown(kind.md, size = 14.sp)
                Choices(kind.allow, kind.deny, kind.others, enabled, answer)
            }
            is AskViewKind.Question -> {
                AskHead(R.drawable.ic_message_square, p.accText, p.tonal, kind.title)
                kind.questions.forEachIndexed { q, question ->
                    if (question.header.isNotEmpty()) Text(question.header, color = p.dim, fontSize = 12.sp)
                    Text(question.text, color = p.fg, fontSize = 14.5.sp, lineHeight = 22.sp)
                    val picked = picks[q].orEmpty()
                    val pick = { label: String? ->
                        picks[q] = when {
                            !question.multi -> listOf(label)
                            label in picked -> picked - label
                            else -> picked + label
                        }
                    }
                    question.options.forEach { option ->
                        OptionRow(option.label, option.detail, option.label in picked, question.multi) { pick(option.label) }
                    }
                    if (question.other && question.options.isNotEmpty()) {
                        OptionRow(stringResource(R.string.other_answer), stringResource(R.string.other_hint), null in picked, question.multi) { pick(null) }
                    }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(stringResource(R.string.skip), primary = false, enabled = enabled, modifier = Modifier.weight(1f)) {
                        calm.take { feed.answer(handle, ask.id, kind.questions.map { emptyList() }, "") }
                    }
                    Button(stringResource(R.string.submit), primary = true, enabled = enabled, modifier = Modifier.weight(1f)) {
                        calm.take {
                            val said = draft.trim()
                            val answers = kind.questions.indices.map { q ->
                                val picked = picks[q].orEmpty()
                                when {
                                    picked.isNotEmpty() -> picked.map { it ?: said }
                                    // 没有选项、只能自己写的题：输入框里的字
                                    kind.questions[q].options.isEmpty() && said.isNotEmpty() -> listOf(said)
                                    else -> emptyList()
                                }
                            }
                            val used = answers.any { list -> said in list }
                            feed.answer(handle, ask.id, answers, if (used) said else "")
                            if (used) onAnswered()
                        }
                    }
                }
            }
        }
    }
}

/** 确认卡的头：带底色的图标块、标题，右边「X 正在等待」。 */
@Composable
private fun AskHead(icon: Int, tint: Color, tile: Color, title: String, note: String? = null) {
    val p = kuai
    Row(
        Modifier.padding(bottom = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.clip(RoundedCornerShape(10.dp)).background(tile).padding(6.dp)) { Ico(icon, tint, size = 18.dp) }
        Text(title, color = p.fg, fontSize = 16.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        if (note != null) Text(note, color = p.mute, fontSize = 12.sp, maxLines = 1)
    }
}

/** 要运行的命令：终端的底色，前面一个暗色的 `$`，长的折行。 */
@Composable
private fun CommandBox(command: String) {
    val p = kuai
    val text = remember(command, p) {
        buildAnnotatedString {
            withStyle(SpanStyle(color = p.termDim)) { append("$ ") }
            append(command.trimEnd())
        }
    }
    Text(
        text,
        color = p.termBright,
        fontSize = 13.5.sp,
        lineHeight = 21.sp,
        fontFamily = FontFamily.Monospace,
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(p.termBg)
            .padding(horizontal = 14.dp, vertical = 12.dp),
    )
}

@Composable
private fun Choices(allow: ChoiceView?, deny: ChoiceView?, others: List<ChoiceView>, enabled: Boolean, onPick: (ChoiceView) -> Unit) {
    val p = kuai
    // 选了以后不再询问的：先确认一次（手机上容易点错）
    var asking by remember { mutableStateOf<ChoiceView?>(null) }
    val pick = { choice: ChoiceView -> if (choice.lasting != null) asking = choice else onPick(choice) }
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        allow?.let { Button(it.label, primary = true, enabled = enabled, modifier = Modifier.weight(1f)) { pick(it) } }
        deny?.let { Button(it.label, primary = false, enabled = enabled, modifier = Modifier.weight(1f)) { pick(it) } }
    }
    others.forEach { choice ->
        Column {
            Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 46.dp)
                    .clickable(enabled = enabled) { pick(choice) }
                    .padding(horizontal = 2.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(choice.label, color = p.mute, fontSize = 14.sp, modifier = Modifier.weight(1f))
                Ico(R.drawable.ic_chevron_right, p.mute.copy(alpha = 0.7f), size = 16.dp)
            }
        }
    }
    asking?.let { choice ->
        val lasting = choice.lasting ?: return@let
        Confirm(lasting.title, lasting.body, lasting.action, danger = false, onDismiss = { asking = null }) {
            asking = null
            onPick(choice)
        }
    }
}

@Composable
private fun Button(text: String, primary: Boolean, enabled: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val p = kuai
    Box(
        modifier
            .height(48.dp)
            .clip(RoundedCornerShape(14.dp))
            .then(
                if (primary) {
                    Modifier.background(Brush.verticalGradient(listOf(p.accHigh, p.accFill)))
                } else {
                    Modifier.background(p.high)
                },
            )
            .clickable(enabled = enabled, onClick = onClick)
            .alpha(if (enabled) 1f else 0.5f),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (primary) p.onAcc else p.fg, fontSize = 15.5.sp, fontWeight = FontWeight.Medium, maxLines = 1)
    }
}

/** 程序的菜单里的一项：名字、说明，现在用着的写「当前」，点一下就答。 */
@Composable
private fun PickRow(choice: ChoiceView, enabled: Boolean, onClick: () -> Unit) {
    val p = kuai
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 46.dp)
            .clip(shape)
            .border(1.dp, p.line, shape)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(choice.label, color = p.fg, fontSize = 14.5.sp)
            if (choice.detail.isNotEmpty()) Text(choice.detail, color = p.mute, fontSize = 12.5.sp)
        }
        if (choice.current) Text(stringResource(R.string.current), color = p.accText, fontSize = 12.5.sp)
    }
}

/** 从低到高的几档（思考深度）排成一行，现在的那一档填色，点一下就换。 */
@Composable
private fun LevelRow(levels: List<ChoiceView>, enabled: Boolean, onPick: (ChoiceView) -> Unit) {
    val p = kuai
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(p.high).padding(3.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            levels.forEach { level ->
                Box(
                    Modifier
                        .weight(1f)
                        .height(42.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(if (level.current) p.accFill else Color.Transparent)
                        .clickable(enabled = enabled) { onPick(level) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        level.label,
                        color = if (level.current) p.onAcc else p.mute,
                        fontSize = 13.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(stringResource(R.string.faster), color = p.dim, fontSize = 12.sp)
            Text(stringResource(R.string.smarter), color = p.dim, fontSize = 12.sp)
        }
    }
}

@Composable
private fun OptionRow(label: String, detail: String, on: Boolean, multi: Boolean, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .border(1.dp, if (on) p.acc else p.line, RoundedCornerShape(10.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        val shape = if (multi) RoundedCornerShape(4.dp) else CircleShape
        Box(Modifier.size(16.dp).clip(shape).border(1.5.dp, if (on) p.acc else p.mute, shape).background(if (on) p.acc else Color.Transparent))
        Column(Modifier.weight(1f)) {
            Text(label, color = p.fg, fontSize = 14.5.sp)
            if (detail.isNotEmpty()) Text(detail, color = p.mute, fontSize = 12.5.sp)
        }
    }
}

// ---------- 输入框 ----------

@Composable
private fun Composer(
    info: ChatInfo?,
    ask: AskView?,
    enabled: Boolean,
    field: TextFieldValue,
    onField: (TextFieldValue) -> Unit,
    images: MutableList<Picked>,
    // 插件的命令正在做：发送那儿转圈
    busy: Boolean,
    onSend: () -> Unit,
    onStop: () -> Unit,
) {
    val p = kuai
    val draft = field.text
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(4)) { uris ->
        scope.launch {
            for (uri in uris) {
                val picked = withContext(Dispatchers.IO) { load(context, uri) }
                if (picked != null) images.add(picked)
            }
        }
    }
    val approve = (ask?.kind as? AskViewKind.Approve)?.takeUnless { it.custom }
    val hint = when {
        approve?.deny != null -> stringResource(R.string.chat_hint_deny)
        else -> stringResource(R.string.chat_hint)
    }
    val running = info?.busy == true
    val empty = draft.isBlank() && images.isEmpty()
    Column(Modifier.background(p.bg).padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 10.dp)) {
        if (images.isNotEmpty()) {
            Row(Modifier.padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                images.forEachIndexed { index, image ->
                    Box {
                        Image(
                            image.thumb,
                            contentDescription = null,
                            contentScale = ContentScale.Crop,
                            modifier = Modifier.size(56.dp).clip(RoundedCornerShape(10.dp)),
                        )
                        Box(
                            Modifier
                                .align(Alignment.TopEnd)
                                .offset(6.dp, (-6).dp)
                                .size(22.dp)
                                .clip(CircleShape)
                                .background(p.raised)
                                .clickable { images.removeAt(index) },
                            contentAlignment = Alignment.Center,
                        ) {
                            Ico(R.drawable.ic_x, p.fg, size = 13.dp)
                        }
                    }
                }
            }
        }
        Row(
            Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(26.dp))
                .background(p.surf)
                .border(1.dp, p.line, RoundedCornerShape(26.dp))
                .padding(start = 4.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.Bottom,
        ) {
            val attach = stringResource(R.string.attach_image)
            Box(
                Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .clickable(enabled = enabled && approve == null) {
                        pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                    }
                    .semantics { contentDescription = attach },
                contentAlignment = Alignment.Center,
            ) {
                Ico(R.drawable.ic_paperclip, p.mute, size = 20.dp)
            }
            // 整块都是输入框（点留白也能打字），占位的字画在里面
            BasicTextField(
                value = field,
                onValueChange = onField,
                enabled = enabled,
                maxLines = 6,
                textStyle = TextStyle(color = p.fg, fontSize = 15.sp, lineHeight = 22.sp),
                cursorBrush = SolidColor(p.acc),
                modifier = Modifier.weight(1f).heightIn(min = 40.dp).padding(start = 4.dp, end = 8.dp),
                decorationBox = { field ->
                    Box(Modifier.heightIn(min = 40.dp).padding(vertical = 9.dp), contentAlignment = Alignment.CenterStart) {
                        if (draft.isEmpty()) Text(hint, color = p.mute, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        field()
                    }
                },
            )
            when {
                approve?.deny != null && draft.isNotBlank() -> Box(
                    Modifier
                        .height(40.dp)
                        .clip(RoundedCornerShape(20.dp))
                        .background(p.accFill)
                        .clickable(enabled = enabled, onClick = onSend)
                        .padding(horizontal = 14.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(stringResource(R.string.deny_and_send), color = p.onAcc, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
                }
                busy -> Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) { Spinner(18.dp) }
                running && empty && approve == null -> RoundButton(R.drawable.ic_square, stringResource(R.string.stop), true, enabled, onStop)
                else -> RoundButton(R.drawable.ic_arrow_up, stringResource(R.string.send), !empty, enabled && !empty && approve == null, onSend)
            }
        }
    }
}

@Composable
private fun RoundButton(@DrawableRes icon: Int, label: String, filled: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val p = kuai
    Box(
        Modifier
            .size(40.dp)
            .clip(CircleShape)
            .background(if (filled && enabled) p.accFill else p.high)
            .clickable(enabled = enabled, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(icon, if (filled && enabled) p.onAcc else p.mute, size = 20.dp)
    }
}

/** 读一张选好的图（太大的、程序不认的格式已转成 JPEG，见 [readImage]），做个预览；读不了的不要。 */
private fun load(context: Context, uri: Uri): Picked? = runCatching {
    val image = readImage(context, uri) ?: return null
    val bytes = image.bytes
    // 转过的那张已经缩小过，照它现在的大小算预览缩几倍
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / sample > 256) sample *= 2
    val thumb = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return null
    val name = uri.lastPathSegment.orEmpty().substringAfterLast('/')
    Picked(ImageInput(image.mime, bytes, name), thumb.asImageBitmap())
}.getOrNull()
