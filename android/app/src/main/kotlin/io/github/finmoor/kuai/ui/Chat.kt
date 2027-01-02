package io.github.finmoor.kuai.ui

import android.content.ClipData
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import androidx.activity.compose.BackHandler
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
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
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
import io.github.finmoor.kuai.core.ModelChoices
import io.github.finmoor.kuai.core.TermPhase
import io.github.finmoor.kuai.core.askSaid
import io.github.finmoor.kuai.core.effortName
import io.github.finmoor.kuai.core.recorded
import io.github.finmoor.kuai.front.Activity
import io.github.finmoor.kuai.front.ActivityKind
import io.github.finmoor.kuai.front.AiNow
import io.github.finmoor.kuai.front.AsideBox
import io.github.finmoor.kuai.front.AskPick
import io.github.finmoor.kuai.front.AskView
import io.github.finmoor.kuai.front.AskViewKind
import io.github.finmoor.kuai.front.AwaitRow
import io.github.finmoor.kuai.front.ChatChange
import io.github.finmoor.kuai.front.ChatInfo
import io.github.finmoor.kuai.front.ChatRow
import io.github.finmoor.kuai.front.ChatStatus
import io.github.finmoor.kuai.front.ChoiceView
import io.github.finmoor.kuai.front.FileView
import io.github.finmoor.kuai.front.FindLook
import io.github.finmoor.kuai.front.ImageRef
import io.github.finmoor.kuai.front.LineView
import io.github.finmoor.kuai.front.StepDetail
import io.github.finmoor.kuai.front.StepIcon
import io.github.finmoor.kuai.front.StepView
import io.github.finmoor.kuai.front.StepsView
import io.github.finmoor.kuai.front.SubRow
import io.github.finmoor.kuai.front.TodoMark
import io.github.finmoor.kuai.front.TodoView
import io.github.finmoor.kuai.front.Tool
import java.time.format.DateTimeFormatter
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** 没做成的一句话；`swap`：换个提供方可能就行。不是 data class：同一句再来一次也要重新计时。 */
private class Failure(val text: String, val swap: Boolean)

/** 核心推来的行、状态、连接（在 Rust 的线程上写）。主机 [host] 上会话 [id]（[sub] 不空的是它的子任务）的一页用一份。 */
private class ChatFeed(
    private val app: Kuai,
    private val host: String,
    private val id: String,
    private val sub: String,
    /** 没发出去的退回这里 */
    private val draft: Draft,
) : ChatListener {
    val rows = MutableStateFlow<List<ChatRow>>(emptyList())
    val info = MutableStateFlow<ChatInfo?>(null)
    val phase = MutableStateFlow<TermPhase>(TermPhase.Connecting)
    val error = MutableStateFlow<Failure?>(null)
    /** 「在此对话中搜索」：查找栏上画的，有匹配的各条 */
    val finds = MutableStateFlow<Pair<FindLook, Set<String>>?>(null)

    /** 正在传的按它存 */
    private val box = boxOf(host, id, sub)

    // 以下只在主线程上动
    private val main = Handler(Looper.getMainLooper())
    /** 这一页关掉了：没做成的写在应用的提示里 */
    var gone = false
    private var turns = 0u
    /** 交出去、还不知道成没成的：第几次 → 哪一条 */
    private val sending = HashMap<UInt, Draft.Handed>()
    /** 正在发的带文件的一条 */
    @Volatile private var upload: Upload? = null
    /** 文件还在打开：这一页关掉了，交给核心以后才放下对话 */
    private var opening = false

    // 发消息、回答：没成的，写的字和图片、文件退回草稿里（这一页关掉了也退）
    fun send(handle: ChatHandle, text: String, picked: List<Picked>) {
        val turn = ++turns
        sending[turn] = draft.hand(text, picked)
        val images = picked.filterIsInstance<Picked.Image>().map { it.input }
        val docs = picked.filterIsInstance<Picked.Doc>()
        if (docs.isEmpty()) {
            handle.send(turn, text, images, emptyList())
            return
        }
        val upload = Upload(turn, docs).also { this.upload = it }
        uploads[box] = upload
        opening = true
        CoroutineScope(Dispatchers.Main).launch {
            val (files, broken) = withContext(Dispatchers.IO) { upload.open(app) }
            opening = false
            when (files) {
                null -> unsent(turn, text, broken?.let { app.getString(R.string.attach_unreadable, it) }.orEmpty(), false)
                else -> upload.begun(handle.send(turn, text, images, files))
            }
            if (gone) handle.close()
        }
    }

    /** 这一页关掉了。 */
    fun leave(handle: ChatHandle) {
        gone = true
        if (!opening) handle.close()
    }

    /** 第 [turn] 次交出去的不在传了。 */
    private fun uploaded(turn: UInt) {
        if (upload?.turn == turn && uploads[box] === upload) uploads.remove(box)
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
        main.post { sending.remove(turn)?.let { draft.settle(it, back = false) } }
    }

    override fun uploading(turn: UInt, index: UInt, sent: ULong, total: ULong) {
        // 传完了：不能再取消
        if (upload?.progress(index.toInt(), sent.toLong(), total.toLong()) != true) main.post { uploaded(turn) }
    }

    override fun unsent(turn: UInt, text: String, message: String, swap: Boolean) {
        main.post {
            if (text.isNotEmpty()) draft.restore(text)
            sending.remove(turn)?.let { draft.settle(it, back = true) }
            uploaded(turn)
            // 自己取消的没有原因
            if (message.isNotEmpty()) say(message, swap, text)
        }
    }

    /** 拍不了照、选的读不了的说明 */
    fun note(text: String) = say(text, false)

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
        is ChatRow.Mail -> key
        is ChatRow.Fold -> key
        is ChatRow.Step -> key
        is ChatRow.Run -> key
        is ChatRow.Shots -> key
        is ChatRow.Sent -> key
        is ChatRow.Noted -> key
        is ChatRow.Answer -> key
        is ChatRow.Plan -> key
        is ChatRow.End -> key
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
        is StepView.Run -> key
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

/** 主机 [host] 上会话 [id] 正在传的按哪个键存；[sub] 不空的是它的子任务的，各存各的。 */
private fun boxOf(host: String, id: String, sub: String) = if (sub.isEmpty()) "$host/$id" else "$host/$id/$sub"

/** 各会话正在发的带文件的那一条（[boxOf] →）：离开这一页接着传，回来还看得到。只在主线程上动。 */
private val uploads = mutableStateMapOf<String, Upload>()

/**
 * 列表里的一项：一行，或回答里的一块（段落、列表项、代码块……）。回答整段放成一项时，滑进屏幕要一次
 * 排完，长回答在手机上就掉帧；拆成一块一项，每帧只排进来的那一两块，预取也能分开做。
 */
private sealed interface Entry {
    val key: String
    /** 同类的项复用组合（[LazyColumn] 的 contentType） */
    val type: Int
    /** 上面空多少（dp） */
    val top: Int
}

private class RowEntry(val row: ChatRow, override val top: Int) : Entry {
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
            is ChatRow.End -> 9
            is ChatRow.Changes -> 10
            is ChatRow.Notice -> 11
            is ChatRow.Error -> 12
            is ChatRow.Limit -> 13
            is ChatRow.Shots -> 14
            is ChatRow.Sent -> 15
            is ChatRow.Noted -> 17
            is ChatRow.Mail -> 16
        }
}

/**
 * 回答（或计划）的一块；`last`：末一块。`card`：计划里的，接着头画同一块底色，末一块收圆角。`item`：是哪一条回答的
 * （计划不能搜，是空的），这一块是它的第 `skip` 段字起的 `pieces` 段（[piecesOf]）。
 */
private class BlockEntry(
    override val key: String,
    override val top: Int,
    val block: MdBlock,
    val last: Boolean,
    val card: Boolean,
    val item: String?,
    val skip: Int,
    val pieces: Int,
) : Entry {
    override val type: Int get() = (if (card) 40 else 20) + block.kind.ordinal
}

/** 计划的头：「计划」，下面各块是 [BlockEntry]。`item`：是哪一条。 */
private class PlanHeadEntry(override val key: String, override val top: Int, val item: String) : Entry {
    override val type: Int get() = 30
}

/** 别的会话发来的那张卡片的头：是哪个会话，下面各块是 [BlockEntry]。 */
private class MailHeadEntry(override val key: String, override val top: Int, val row: ChatRow.Mail) : Entry {
    override val type: Int get() = 31
}

/** 一行上面空多少（dp）：一轮和一轮之间宽，一轮里面的过程紧，正文和步骤之间上下一样宽。 */
private fun space(row: ChatRow, before: ChatRow?): Int {
    val said = before is ChatRow.Answer || (before as? ChatRow.Step)?.step is StepView.Say
    val own = when (row) {
        is ChatRow.User, is ChatRow.Mail, is ChatRow.Pending -> 26
        is ChatRow.Queued -> if (before is ChatRow.Queued) 10 else 26
        is ChatRow.Fold -> 18
        is ChatRow.Step -> when (row.step) {
            is StepView.Say -> SAID
            is StepView.Note -> 10
            is StepView.Line, is StepView.Run -> if (said) SAID else 0
        }
        is ChatRow.Run -> if (said) SAID else 0
        is ChatRow.Answer, is ChatRow.Sent, is ChatRow.Noted -> SAID
        is ChatRow.End -> 2
        is ChatRow.Shots -> 10
        is ChatRow.Changes -> 14
        is ChatRow.Notice -> 16
        is ChatRow.Plan, is ChatRow.Error, is ChatRow.Limit -> 18
    }
    return when (before) {
        null -> 8
        is ChatRow.User, is ChatRow.Mail -> maxOf(own, 18)
        is ChatRow.Shots -> maxOf(own, 14)
        else -> own
    }
}

/** 正文和它上面、下面的步骤隔多少（dp） */
private const val SAID = 14

private fun entries(rows: List<ChatRow>): List<Entry> {
    val out = ArrayList<Entry>(rows.size * 2)
    fun blocks(key: String, top: Int, md: String, card: Boolean) {
        val blocks = mdBlocks(md)
        val last = blocks.lastIndex
        var skip = 0
        blocks.forEachIndexed { index, block ->
            val pieces = pieceCount(block)
            out += BlockEntry("$key#$index", if (index == 0) top else if (card) 0 else 10, block, index == last, card, key.takeIf { !card }, skip, pieces)
            skip += pieces
        }
    }
    var before: ChatRow? = null
    for (row in rows) {
        val top = space(row, before)
        before = row
        when {
            row is ChatRow.Answer && row.md.isNotEmpty() -> blocks(row.key, top, row.md, card = false)
            row is ChatRow.Plan && row.md.isNotEmpty() -> {
                out += PlanHeadEntry("${row.key}#h", top, row.key)
                blocks(row.key, 0, row.md, card = true)
            }
            row is ChatRow.Mail && row.md.isNotEmpty() -> {
                out += MailHeadEntry("${row.key}#h", top, row)
                blocks(row.key, 0, row.md, card = true)
            }
            else -> out += RowEntry(row, top)
        }
    }
    return out
}

private fun List<StepView>.say(item: String) = firstNotNullOfOrNull { (it as? StepView.Say)?.takeIf { say -> say.key == item } }

/** 能搜的一条（用户的话、回答）画在这一项里的是哪条；收着的过程、别的是 null。 */
private fun Entry.item(open: Map<String, Boolean>): String? = when (this) {
    is BlockEntry -> item
    is PlanHeadEntry, is MailHeadEntry -> null
    is RowEntry -> when (row) {
        is ChatRow.User -> row.key
        is ChatRow.Step -> (row.step as? StepView.Say)?.key
        is ChatRow.Fold -> row.steps.takeIf { open[row.key] ?: row.fresh }?.firstNotNullOfOrNull { (it as? StepView.Say)?.key }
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
    Column(Modifier.wide().fillMaxWidth()) {
        Notice(R.drawable.ic_triangle_alert, stringResource(R.string.screen_unseen), lines = 4)
        Row(Modifier.fillMaxWidth().padding(end = EDGE - 10.dp), horizontalArrangement = Arrangement.End) {
            if (onSwap != null) TextLink(stringResource(R.string.swap_provider), onClick = onSwap)
            if (onTerminal != null) TextLink(stringResource(R.string.switch_to_terminal), onClick = onTerminal)
        }
    }
}

/** 输入框里那一排点开的弹层。 */
private enum class ChatSheet { MODEL, MODE, CONTEXT }

/** 一个对话：对话、要回答的事、输入框。离开时算看过。`tool`：程序的图标（列表还没到时不知道）。
 * `run`：`id` 是定时任务的一次运行（`run:` 加编号），看的是它的对话，读不到的写原因；`asleep`：`id` 是休眠的、归档的终端，看的是里面
 * 那个 AI 程序存的对话，盖在终端存下的画面上（读到了才画，读不出就不画，底下的画面照旧）；`outside`：外部对话
 * （[io.github.finmoor.kuai.core.OutsideTalk.talk]），读不到的写原因。这三种只看，没有输入框。`onTerminal`：换成看终端（会话页里才有）。
 * `head`：这一页的顶栏，浮在对话上面；没给的是放在别的页里，顶栏归那一页。`foot`：只看的，底部浮着的按钮。`sub`：看的是它派出去的
 * 哪个子会话，空着是它自己；开着的会话的边做边更新，程序让的话能发话、能停（同电脑版 `side.rs`）。 */
@Composable
fun ChatBody(
    core: Core,
    host: String,
    id: String,
    tool: Tool?,
    run: Boolean = false,
    asleep: Boolean = false,
    outside: String? = null,
    sub: String = "",
    onTerminal: (() -> Unit)? = null,
    head: (@Composable () -> Unit)? = null,
    foot: (@Composable () -> Unit)? = null,
) {
    val p = kuai
    val app = LocalContext.current.applicationContext as Kuai
    val still = run || asleep || outside != null
    // 输入框里没发出去的
    val kept = remember(host, id, sub) { if (still) Draft() else app.drafts.of(host, id, sub) }
    val feed = remember(host, id, sub) { ChatFeed(app, host, id, sub, kept) }
    val handle = remember(host, id, sub) {
        when {
            outside != null -> core.openOutsideChat(host, outside, sub, feed)
            run || asleep -> core.openTermChat(host, id, sub, feed)
            else -> core.openChat(host, id, sub, feed)
        }
    }
    val main = sub.isEmpty()
    val box = boxOf(host, id, sub)
    // 看着子任务时主对话还在下面，这两样归它
    KeepAwake(!still && main)
    DisposableEffect(handle) {
        onDispose {
            feed.leave(handle)
            if (!still && main) core.see(host, id)
        }
    }
    val rows by feed.rows.collectAsState()
    val info by feed.info.collectAsState()
    val phase by feed.phase.collectAsState()
    val error by feed.error.collectAsState()
    // 点开了的（折叠的过程、一步的明细、改动）
    val open = remember(host, id) { mutableStateMapOf<String, Boolean>() }
    val shots = remember(handle) { Shots(handle::image) }
    LaunchedEffect(shots, phase is TermPhase.Live) { if (phase is TermPhase.Live) shots.turn++ }
    var draft by kept::text
    val picked = kept.picked
    val upload = uploads[box]
    val desk = LocalDesk.current
    // 插件的命令正在做：不再发
    var working by remember(host, id) { mutableStateOf(false) }
    // 子任务的对话里没有命令：都是对主对话的
    val commands = if (main) info?.commands.orEmpty() else emptyList()
    val typing = if (still) null else rememberTyping(core, host, id, draft, commands, asking = !main || info?.asks?.isNotEmpty() == true)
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
    LaunchedEffect(entries, activity, shots.came) { toBottom() }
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
    // 键盘弹出、收起，输入框上面多了确认：原来在最下面的仍停在最下面
    LaunchedEffect(list) {
        snapshotFlow { list.layoutInfo.run { viewportSize.height - beforeContentPadding - afterContentPadding } }.collect { toBottom() }
    }
    LaunchedEffect(error) {
        error?.let {
            // 带按钮的多留一会儿
            delay(if (it.swap) 15_000 else 5000)
            feed.error.value = null
        }
    }
    val live = phase is TermPhase.Live
    val first = info?.asks?.firstOrNull()
    // 程序没停下来等的提问能先收起来（记着是哪几题），输入框照常发消息；正写着话时来的先收着
    val later = first?.later.orEmpty()
    var away by rememberSaveable(host, id) { mutableStateOf(emptyList<String>()) }
    var met by remember(host, id) { mutableStateOf(emptyList<String>()) }
    LaunchedEffect(later) {
        if (later.any { it !in met && it !in away } && (draft.isNotBlank() || picked.isNotEmpty())) away = later
        met = later
    }
    val tucked = later.isNotEmpty() && away.containsAll(later)
    val ask = first?.takeUnless { tucked }
    // 提问选了的：第几题 → 选项（null 是「其他」）；自己写的
    val picks = remember(ask?.id) { mutableStateMapOf<Int, List<String?>>() }
    val owns = remember(ask?.id) { mutableStateMapOf<Int, String>() }
    // 差自己写的是第几题：光标放过去
    val lacks = remember(ask?.id) { mutableStateOf<Int?>(null) }
    // 输入框里的字是给提问的；程序没停下来等的不是，照常发消息
    val replies = ask?.kind is AskViewKind.Question && later.isEmpty()
    val submit = submit@{
        val kind = ask?.kind as? AskViewKind.Question ?: return@submit
        val all = kind.questions.mapIndexed { q, question ->
            val chosen = picks[q].orEmpty()
            AskPick(chosen.filterNotNull(), null in chosen, question.options.isEmpty(), owns[q].orEmpty())
        }
        val said = askSaid(all, draft, later.isNotEmpty())
        if (said.why.isNotEmpty()) {
            feed.note(said.why)
            lacks.value = said.at?.toInt()
            return@submit
        }
        feed.answer(handle, ask.id, said.answers, if (said.used) draft.trim() else "")
        if (said.used) draft = ""
    }
    val calm = remember(host, id) { Calm() }
    calm.see(ask?.id)
    var sheet by remember(host, id) { mutableStateOf<ChatSheet?>(null) }
    // 一条消息、回复的菜单；只看的记录、子任务的对话没有插件的命令
    val session = if (outside != null || recorded(id) || sub.isNotEmpty()) "" else id
    var said by remember(host, id) { mutableStateOf<Said?>(null) }
    val says = Says(rememberCommands(core, host, CommandPlace.MESSAGE).isNotEmpty() && session.isNotEmpty(), { calm.take { handle.push() } }, { handle.goOn(it) }) { said = it }
    // 「更换提供方」：叠着打开「AI 程序」页（对话照常连着）
    var swapping by remember(host, id) { mutableStateOf(false) }
    if (swapping) FullPage({ swapping = false }) { ProgramsScreen(core, host, point = info?.program) { swapping = false } }

    // 打开着「恢复会话」：命令后面带的字
    var resuming by remember(host, id) { mutableStateOf<String?>(null) }
    // 盖在终端画面上的：读到了才画
    val hidden = asleep && sub.isEmpty() && (rows.isEmpty() || phase is TermPhase.Lost)
    // 在此对话中搜索
    val find = LocalChatFind.current
    val findable = rows.isNotEmpty() && !hidden
    DisposableEffect(find, findable) {
        find?.ready = findable
        onDispose { find?.ready = false }
    }
    if (hidden) return
    // 看着它派出去的子会话：整页换成它，返回以后这里照旧，那边没发的留着
    var watching by rememberSaveable(host, id, stateSaver = SideSaver) { mutableStateOf<Side?>(null) }
    val sides = rememberSaveableStateHolder()
    watching?.let {
        BackHandler { watching = null }
        sides.SaveableStateProvider(it.id) {
            CompositionLocalProvider(LocalChatFind provides null) {
                ChatBody(
                    core,
                    host,
                    id,
                    tool,
                    run,
                    asleep,
                    outside,
                    sub = it.id,
                    onTerminal = onTerminal,
                    head = { TopBar(it.name, { watching = null }, sub = it.title.ifEmpty { null }) },
                )
            }
        }
        return
    }
    // 「恢复会话」、「详情」里点开的一页：同样整页换成它
    resuming?.let { words ->
        ResumeScreen(core, host, id, info?.program.orEmpty(), words, live) { resuming = null }
        return
    }
    val details = LocalDetails.current?.takeIf { !still && main }
    DisposableEffect(details, live) {
        details?.ready = live
        onDispose { details?.ready = false }
    }
    val noting = rememberCoroutineScope()
    SideEffect {
        details?.seeNote = { row ->
            noting.launch {
                details.page = if (row.project.isNotEmpty()) {
                    DetailPage.Mind(project = row.project, note = row.name)
                } else {
                    val place = details.place ?: call { core.sessionPlace(host, id) }.getOrNull() ?: return@launch
                    details.place = place
                    DetailPage.Mind(dir = place.home, note = row.name)
                }
            }
        }
    }
    if (details != null) when (val page = details.page) {
        DetailPage.Rules -> return RulesScreen(core, host, details.about?.rules.orEmpty(), live) { details.page = null }
        DetailPage.Memories -> return MemoriesScreen(core, host, id, details.mind, live) { details.page = null }
        is DetailPage.Mind -> {
            val board = (LocalContext.current.applicationContext as Kuai).board
            val from = remember(id) { MemFrom(id, board.titleOf(host, id).orEmpty()) }
            return MindScreen(core, host, from, page, live) { details.page = null }
        }
        is DetailPage.Diff -> return DiffScreen(core, host, page.dir, page.file) { details.page = null }
        null -> {}
    }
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
    // 写到一半、发的时候子任务结束了：字、附件留在输入框里，能复制，发不了
    val stranded = !still && !main && info?.say == false && ask == null && (upload != null || draft.isNotBlank() || picked.isNotEmpty())
    // 有输入框：能发话，有要回答的事，或者里面留着没发的。光标在查找栏里、输入法弹着时收起，留给对话
    val writes = !still && (main || info?.say == true || ask != null || stranded)
    val dock = writes && !(find?.typing == true && WindowInsets.isImeVisible)
    // 恢复会话的命令（/resume）由 Kuai 接着，不发给程序；附着图片、文件的照常发
    val takeResume = { text: String ->
        val words = if (main && ask == null && picked.isEmpty()) info?.let { core.resumeWords(host, it.program, text) } else null
        if (words != null) {
            resuming = words
            draft = ""
        }
        words != null
    }
    val send = { calm.take(send@{
        val said = draft.trim()
        if (replies) return@send submit()
        if (takeResume(said)) return@send
        // 插件的命令：不发给程序，做成了清掉这一条，没成的留着
        val typed = if (main && ask == null && desk != null && said.startsWith("/")) {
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
            // 上一条的文件还在传：传完再发，不抢到它前面
            if (upload != null || info?.say == false) return@send
            // 读不回来的不悄悄少掉：重新选，或者去掉以后再发
            picked.firstNotNullOfOrNull { it as? Picked.Lost }?.let { return@send feed.note(app.getString(R.string.attach_unreadable, it.name)) }
            feed.send(handle, draft.trim(), picked.toList())
            picked.clear()
        }
        draft = ""
        stick = true
        scope.launch {
            if (list.layoutInfo.totalItemsCount > 0) list.scrollToItem(list.layoutInfo.totalItemsCount - 1)
        }
    }) }
    Page(
        head = {
            Column {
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
                } else {
                    head?.invoke()
                }
                when (val now = phase) {
                    // 刚开的已经画着第一句话、「正在启动」
                    is TermPhase.Connecting -> if ((!asleep || sub.isNotEmpty()) && info?.status != ChatStatus.STARTING) Strip(null, stringResource(R.string.term_connecting), spin = true)
                    is TermPhase.Exited -> Strip(R.drawable.ic_square, stringResource(R.string.chat_ended))
                    // 读不出这次运行的、外部的对话：写原因
                    is TermPhase.Lost -> Strip(
                        R.drawable.ic_cloud_off,
                        now.reason.takeIf { (run || outside != null || sub.isNotEmpty()) && it.isNotEmpty() } ?: stringResource(R.string.chat_lost),
                    )
                    is TermPhase.Live -> {}
                }
                // 有画面能照着按键的，卡片里说了
                val shown = (ask?.kind as? AskViewKind.Approve)?.screen != null
                if (live && !still && info?.unseen == true && (!shown || info?.swap == true)) {
                    UnseenBar(onSwap = if (info?.swap == true) ({ swapping = true }) else null, onTerminal = onTerminal)
                }
            }
        },
        foot = if (!dock) {
            val why = info?.mute.orEmpty()
            when {
                still -> foot
                writes || error == null && why.isEmpty() -> null
                else -> ({
                    Column(Modifier.fillMaxWidth()) {
                        error?.let { FailureStrip(it) { swapping = true } }
                        if (why.isNotEmpty()) MuteLine(why)
                    }
                })
            }
        } else ({
            Column(Modifier.fillMaxWidth().then(calm.watch)) {
                error?.let { FailureStrip(it) { swapping = true } }
                if (stranded && error == null) {
                    Strip(R.drawable.ic_triangle_alert, info?.mute.orEmpty().ifEmpty { stringResource(R.string.side_over) }, side = 0.dp)
                }
                upload?.let { SendingStrip(it.now.collectAsState().value, side = 0.dp) { it.cancel() } }
                val now = info
                if (live && ask == null && !WindowInsets.isImeVisible) now?.let { Subs(it.steps, it.subs, it.awaits) { one -> watching = Side(one.id, one.name, one.title) } }
                if (live && main && !headerHidden()) now?.aside?.let {
                    AsideCard(it, ask?.id.orEmpty(), Modifier.weight(1f, fill = false), { word -> draft = word }) { fork -> handle.asideDone(fork) }
                }
                // 横屏打字时只剩一条缝：横条先让开
                if (live && ask == null && now != null && !headerHidden()) ModBand(now.band)
                if (ask != null && now != null) {
                    // 换了一件：确认框、点开的都不留给它
                    key(ask.id) {
                        AskDock(ask, live, picks, owns, lacks, feed, handle, calm, onTerminal, Modifier.weight(1f, fill = false), submit) { away = later }
                    }
                }
                if (tucked && live) Tucked(later.size) { calm.take { away = emptyList() } }
                val menu = typing?.menu?.collectAsState()?.value
                if (menu != null && live) {
                    BackHandler { typing.dismiss() }
                    TokenMenuView(menu, Modifier.weight(1f, fill = false).padding(bottom = 8.dp)) { item ->
                        typing.take(menu, item, draft)?.let { if (!takeResume(it)) draft = it }
                    }
                }
                Composer(
                    info = info,
                    main = main,
                    ask = ask,
                    replies = replies,
                    enabled = live,
                    field = typing?.value(draft) ?: TextFieldValue(draft),
                    onField = {
                        typing?.set(it)
                        draft = it.text
                    },
                    picked = picked,
                    onPick = { uris, image -> scope.launch { pickInto(picked, app, uris, image, feed::note) } },
                    onNote = feed::note,
                    // 文件在传：没写下一句、程序在干活时那儿仍是停止
                    busy = working || upload != null && !(now?.busy == true && now.stop && draft.isBlank() && picked.isEmpty()),
                    // 模型、模式、上下文都是主对话的。等确认时收起：输入框这时用来写拒绝的说明。横屏打字时只剩一条缝，也收起。
                    // 没读到、没连上时那一排照样留着，不跳
                    set = if (main && ask == null && !headerHidden()) ({ if (now != null) Sets(now, tool, live) { sheet = it } }) else null,
                    context = if (main && live && ask == null) now?.let(::contextUsed) else null,
                    tool = tool,
                    onContext = { sheet = ChatSheet.CONTEXT },
                    onSend = send,
                    onStop = { calm.take { handle.stop() } },
                )
            }
        }),
        over = if (rows.isEmpty() || find?.open == true || stick) null else ({ pad ->
            Jumps(
                list,
                asked = remember(entries, info?.older) {
                    val before = if (info?.older == true) 1 else 0
                    entries.indices.filter { (entries[it] as? RowEntry)?.row is ChatRow.User }.map { it + before }
                },
                pad,
            ) {
                stick = true
                scope.launch { toBottom() }
            }
        }),
    ) { pad ->
        // 横屏时内容限宽居中，滑动仍是整个宽度
        BoxWithConstraints(Modifier.fillMaxSize()) {
            val side = sideOf(maxWidth) + 22.dp
            val density = LocalDensity.current
            val spec = LocalBringIntoViewSpec.current
            val (above, below) = pad.calculateTopPadding() to pad.calculateBottomPadding()
            val center = remember(density, above, below) { with(density) { FindCenter(48.dp.toPx(), above.toPx(), below.toPx()) } }
            val across = remember(density) { with(density) { FindCenter(48.dp.toPx()) } }
            CompositionLocalProvider(
                LocalFinding provides finding,
                LocalBringIntoViewSpec provides if (finding == null) spec else center,
                LocalShots provides shots,
                LocalSide provides { watching = it },
            ) { LazyColumn(
                state = list,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = side, end = side, top = above, bottom = below),
            ) {
                // 打开时只取最近的部分：滑到顶上点了再取一页
                val older = info
                if (older != null && older.older) {
                    item(key = "~older") { OlderButton(older.loadingOlder, loadOlder) }
                }
                items(entries, key = { it.key }, contentType = { it.type }) { entry ->
                    val mark = LocalFinding.current?.mark(entry.item(emptyMap()), (entry as? BlockEntry)?.skip ?: 0)
                    CompositionLocalProvider(LocalFindMark provides mark, LocalBringIntoViewSpec provides if (finding == null) spec else across) {
                        Column(Modifier.padding(top = entry.top.dp)) {
                            when (entry) {
                                is RowEntry -> ChatRowView(entry.row, open, says)
                                is PlanHeadEntry -> PlanHead(if (says.commands) ({ said = Said(entry.item, handle.said(entry.item)) }) else null)
                                is MailHeadEntry -> MailHead(entry.row)
                                is BlockEntry -> if (entry.card) PlanBlock(entry) else SelectableBlock(entry.block)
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
                    modifier = Modifier.align(Alignment.Center),
                )
            }
        }
    }
    when (sheet) {
        ChatSheet.MODEL -> ModelSettings(core, host, id, handle, info, told = session.isNotEmpty() && rows.isNotEmpty()) { sheet = null }
        ChatSheet.MODE -> ModeSettings(handle, info) { sheet = null }
        ChatSheet.CONTEXT -> ContextSheet(core, host, id, info, onCompact = { feed.send(handle, "/compact", emptyList()) }) { sheet = null }
        null -> {}
    }
    said?.let { MessageSheet(core, host, session, it) { said = null } }
    info?.let { if (details?.open == true) DetailsSheet(core, host, id, it, live, details) }
}

/** 没做成的那一句，能换提供方的给「更换提供方」。 */
@Composable
private fun FailureStrip(failure: Failure, onSwap: () -> Unit) = Strip(
    R.drawable.ic_triangle_alert,
    failure.text,
    action = if (failure.swap) stringResource(R.string.swap_provider) else null,
    side = 0.dp,
    onAction = onSwap,
)

/** 程序不让给这个子任务发话：输入框的地方写原因。 */
@Composable
private fun MuteLine(why: String) {
    Text(why, color = kuai.mute, fontSize = 14.sp, lineHeight = 20.sp, textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(vertical = 4.dp))
}

/** 看着的一个子会话。 */
private data class Side(val id: String, val name: String, val title: String)

private val SideSaver = listSaver<Side?, String>(
    save = { if (it == null) emptyList() else listOf(it.id, it.name, it.title) },
    restore = { (id, name, title) -> Side(id, name, title) },
)

/** 打开一个子会话。 */
private val LocalSide = compositionLocalOf<(Side) -> Unit> { {} }

/** 程序列的步骤，这一轮做到哪了：一行，点开是整份清单（同电脑版）。 */
@Composable
private fun StepsRow(steps: StepsView, open: Boolean, onToggle: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().tap(onClick = onToggle).heightIn(min = 42.dp).padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Ico(R.drawable.ic_list_todo, p.mute, size = 18.dp)
        // 点开的清单里标着正在做的那步，这里不再写一遍
        val title = if (open) stringResource(R.string.steps) else steps.now
        Text(title, color = p.fg, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        if (steps.note.isNotEmpty()) Text(steps.note, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1)
        Text(steps.count, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1)
        Ico(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 15.dp)
    }
    if (!open) return
    val list = rememberLazyListState()
    val at = steps.todos.indexOfFirst { it.state == TodoMark.ACTIVE }
    // 做到下一步了、刚点开：正在做的那步滚到看得见的地方，上面留一步
    LaunchedEffect(at) { if (at >= 0) list.animateScrollToItem((at - 1).coerceAtLeast(0)) }
    LazyColumn(
        Modifier.fillMaxWidth().heightIn(max = 200.dp).padding(horizontal = 16.dp),
        state = list,
        verticalArrangement = Arrangement.spacedBy(9.dp),
        contentPadding = PaddingValues(top = 4.dp, bottom = 8.dp),
    ) {
        items(steps.todos) { TodoRow(it) }
    }
}

/** 输入框上面的卡片：这一轮做到哪一步了，几个还在跑的子会话（点了看它的对话），在等的回复（同电脑版）。 */
@Composable
private fun Subs(steps: StepsView?, rows: List<SubRow>, awaits: List<AwaitRow>, onOpen: (SubRow) -> Unit) {
    var listed by rememberSaveable { mutableStateOf(false) }
    if (steps == null && rows.isEmpty() && awaits.isEmpty()) return
    val p = kuai
    val go = LocalGo.current
    var all by remember { mutableStateOf(false) }
    // 只多一个的直接列出来
    val shown = if (all || rows.size <= SUBS_FIRST + 1) rows else rows.take(SUBS_FIRST)
    Column(Modifier.fillMaxWidth().padding(bottom = 8.dp).glass(RoundedCornerShape(22.dp)).padding(vertical = 4.dp)) {
        steps?.let { StepsRow(it, listed) { listed = !listed } }
        shown.forEach { row ->
            Row(
                Modifier.fillMaxWidth().tap { onOpen(row) }.heightIn(min = 42.dp).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Sticks(18.dp)
                Text(
                    listOf(row.name, row.title).filter { it.isNotEmpty() }.joinToString(" · "),
                    color = p.fg,
                    fontSize = 14.5.sp,
                    lineHeight = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(row.note, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1)
                Ico(R.drawable.ic_chevron_right, p.mute, size = 15.dp)
            }
        }
        if (shown.size < rows.size) {
            val rest = rows.size - shown.size
            Text(
                pluralStringResource(R.plurals.more_subs, rest, rest),
                color = p.mute,
                fontSize = 14.sp,
                lineHeight = 20.sp,
                modifier = Modifier.fillMaxWidth().tap { all = true }.padding(horizontal = 16.dp, vertical = 10.dp),
            )
        }
        // 发给别的会话、在等回复的
        awaits.forEach { row ->
            Row(
                Modifier.fillMaxWidth().tap { go?.number?.invoke(row.number) }.heightIn(min = 42.dp).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (row.queued) Ico(R.drawable.ic_clock, p.mute, size = 17.dp) else Sticks(18.dp)
                Text(
                    listOf(row.number, row.name).filter { it.isNotEmpty() }.joinToString(" · "),
                    color = p.fg,
                    fontSize = 14.5.sp,
                    lineHeight = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(row.note, color = p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1)
                Ico(R.drawable.ic_chevron_right, p.mute, size = 15.dp)
            }
        }
    }
}

/** 旁问（/btw）的答案，在输入框上方（同电脑版）。[asking]：主对话在等的确认，开着时收成一行。 */
@Composable
private fun AsideCard(box: AsideBox, asking: String, modifier: Modifier, onMore: (String) -> Unit, onDone: (fork: Boolean) -> Unit) {
    val p = kuai
    val last = box.rows.lastIndex
    // 又问了一条就回到最新的
    var at by remember(box.rows[last].id) { mutableIntStateOf(last) }
    var over by remember { mutableStateOf("") }
    val row = box.rows[at.coerceAtMost(last)]
    val tucked = asking.isNotEmpty() && over != asking
    Column(modifier.fillMaxWidth().padding(bottom = 8.dp).glass(RoundedCornerShape(22.dp))) {
        Row(
            Modifier.fillMaxWidth().then(if (tucked) Modifier.tap { over = asking } else Modifier).heightIn(min = 46.dp).padding(start = 18.dp, end = if (tucked) 18.dp else 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(box.word, color = p.act, fontSize = 14.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace)
            Text(
                row.ask,
                color = p.fg,
                fontSize = 14.5.sp,
                lineHeight = 20.sp,
                fontWeight = if (tucked) FontWeight.Normal else FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f).padding(start = 10.dp),
            )
            if (tucked) {
                Ico(R.drawable.ic_chevron_up, p.mute, size = 15.dp)
            } else {
                if (last > 0) {
                    AsideIcon(R.drawable.ic_chevron_left, R.string.aside_prev, at > 0) { at-- }
                    Text("${at + 1}/${last + 1}", color = p.mute, fontSize = 13.sp, lineHeight = 18.sp)
                    AsideIcon(R.drawable.ic_chevron_right, R.string.aside_next, at < last) { at++ }
                }
                AsideIcon(R.drawable.ic_x, R.string.close) { onDone(false) }
            }
        }
        if (tucked) return@Column
        if (row.busy || row.error.isNotEmpty()) {
            Row(
                Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, bottom = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (row.busy) Sticks(17.dp) else Ico(R.drawable.ic_triangle_alert, p.mute, size = 17.dp)
                Text(if (row.busy) stringResource(R.string.aside_busy) else row.error, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp)
            }
        } else {
            Column(Modifier.weight(1f, fill = false).heightIn(max = 280.dp).verticalScroll(rememberScrollState()).padding(horizontal = 18.dp)) {
                Markdown(row.md, size = 15.5.sp)
            }
        }
        if (!row.busy) {
            Row(
                Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 4.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                TextLink(stringResource(R.string.aside_more)) { onMore("${box.word} ") }
                if (box.fork && at == last && row.md.isNotEmpty()) TextLink(stringResource(R.string.aside_fork)) { onDone(true) }
                Spacer(Modifier.weight(1f))
                if (row.md.isNotEmpty()) CopyButton(row.md)
            }
        }
    }
}

@Composable
private fun AsideIcon(icon: Int, label: Int, enabled: Boolean = true, onClick: () -> Unit) {
    val name = stringResource(label)
    Box(
        Modifier.size(38.dp).clip(CircleShape).clickable(enabled, onClick = onClick).semantics { contentDescription = name },
        contentAlignment = Alignment.Center,
    ) { Ico(icon, if (enabled) kuai.mute else kuai.dim, size = 17.dp) }
}

/** 先列几个，多的点开再列 */
private const val SUBS_FIRST = 2

/** 往回翻着时浮着的两个按钮：顶上到上一条自己说的话（`asked` 是它们在列表里的位置），底下回到最下面。 */
@Composable
private fun BoxScope.Jumps(list: LazyListState, asked: List<Int>, pad: PaddingValues, onBottom: () -> Unit) {
    val p = kuai
    val scope = rememberCoroutineScope()
    val before by remember(list, asked) {
        derivedStateOf {
            val seen = list.layoutInfo.visibleItemsInfo
            val top = seen.firstOrNull { it.offset >= 0 }?.index ?: seen.lastOrNull()?.let { it.index + 1 } ?: 0
            asked.lastOrNull { it < top }
        }
    }
    val down by remember(list) { derivedStateOf { list.canScrollForward } }
    before?.let { index ->
        Row(
            Modifier
                .align(Alignment.TopCenter)
                .padding(top = pad.calculateTopPadding() + 4.dp)
                .tap { scope.launch { list.animateScrollToItem(index) } }
                .glass(CircleShape)
                .heightIn(min = 40.dp)
                .padding(start = 14.dp, end = 18.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Ico(R.drawable.ic_arrow_up, p.fg, size = 17.dp)
            Text(stringResource(R.string.prev_message), color = p.fg, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1)
        }
    }
    if (down) {
        RoundButton(
            R.drawable.ic_arrow_down,
            stringResource(R.string.to_bottom),
            Modifier.align(Alignment.BottomCenter).padding(bottom = pad.calculateBottomPadding() + 14.dp),
            size = 42.dp,
            iconSize = 19.dp,
            onClick = onBottom,
        )
    }
}

// ---------- 模型、思考深度、速度、模式（同电脑版对话输入框旁的） ----------

/** 输入框下面一排、「+」右边：模型和思考深度，模式的图标（程序能切两种以上时）。点了换。 */
@Composable
private fun RowScope.Sets(info: ChatInfo, tool: Tool?, enabled: Boolean, onOpen: (ChatSheet) -> Unit) {
    val p = kuai
    val more = listOf(if (info.effort.isEmpty()) "" else effortName(info.effort), info.tier).filter { it.isNotEmpty() }
    val model = info.model.ifEmpty { stringResource(R.string.model) }
    val text = buildAnnotatedString {
        append(model)
        if (more.isNotEmpty()) withStyle(SpanStyle(color = p.mute)) { append(" " + more.joinToString(" · ")) }
    }
    Row(
        Modifier
            .weight(1f, fill = false)
            .tap(enabled = enabled) { onOpen(ChatSheet.MODEL) }
            .heightIn(min = BUTTON_LOW)
            .background(p.hov, CircleShape)
            .padding(horizontal = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        if (tool != null) ToolIco(tool, 15.dp)
        Text(text, color = p.fg, fontSize = 14.5.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
    }
    info.mode?.let { mode ->
        Box(
            Modifier
                .tap(stringResource(R.string.mode) + " · " + mode.name, enabled) { onOpen(ChatSheet.MODE) }
                .size(BUTTON_LOW)
                .background(p.hov, CircleShape),
            contentAlignment = Alignment.Center,
        ) { Ico(modeIcon(mode.id), p.fg, size = 18.dp) }
    }
}

/** 发送按钮左边的圆环：上下文用了多少，点开看明细。 */
@Composable
private fun ContextRing(used: Int, tool: Tool?, onOpen: () -> Unit) {
    Box(Modifier.tap(stringResource(R.string.context_used, used), onClick = onOpen).size(38.dp, BUTTON_LOW), contentAlignment = Alignment.Center) {
        Ring(used, tool?.let { toolTint(it) } ?: kuai.mute)
    }
}

/** 正在干活时换：写明下一次请求起生效。 */
@Composable
private fun BusyHint(info: ChatInfo?) {
    if (info?.busy != true) return
    Text(
        stringResource(R.string.busy_hint),
        color = kuai.mute,
        fontSize = 14.sp,
        lineHeight = 20.sp,
        modifier = Modifier.padding(start = EDGE, end = EDGE, bottom = 8.dp),
    )
}

/** 模型、思考深度、速度：换自己的立即生效；点另一家先不换，下面换成那一家的，按「转交」才开新会话，关掉就算了。[told]：聊过了，
 * 能转交。 */
@Composable
private fun ModelSettings(core: Core, host: String, id: String, handle: ChatHandle, info: ChatInfo?, told: Boolean, onDismiss: () -> Unit) {
    val go = LocalGo.current
    val settings = remember(info) { handle.settings() }
    val row = remember(host, id, info?.program) { core.talkSeats(host, id, info?.program.orEmpty()) }
    val own = AiNow(row.own, settings.model, settings.effort, settings.tier)
    // 点了、程序还没换过来的：照点的写，换过来了、没换成都不留
    var asked by remember(own) { mutableStateOf<AiNow?>(null) }
    // 干活时 info 每秒变一次：一样的不重建，列表不跳回去
    val source = remember(settings) { handle.models() }
    val live = remember(source) { Models.Ready(source, NO_CHOICES) }
    var to by remember { mutableStateOf<AiNow?>(null) }
    val seen = remember { HashMap<String, AiNow>() }
    var round by remember { mutableIntStateOf(0) }
    val target = to
    val others = rememberModels(target?.seat, true, round, known = { core.modelsKnown(host, target?.seat.orEmpty(), true) }) { refresh, wait ->
        core.models(host, target?.seat.orEmpty(), true, refresh, wait)
    }
    val next = target?.let { settled(others, NEW_RULE, it) }
    // 本周额度已用多少，照预设：要问主机，先列着再补上
    var used by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var hands by remember { mutableStateOf(false) }
    LaunchedEffect(host, id, told) {
        hands = told && call { core.sessionActions(host, id) }.getOrNull()?.handoff == true
        if (hands) call { core.handoffChoices(host, true) }.onSuccess { list -> used = list.associate { it.id to it.used } }
    }
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    PickSheet(stringResource(R.string.model), onDismiss, scroll = false, steady = true) {
        AiPanel(
            if (hands && row.seats.size > 1) row.seats else emptyList(),
            next ?: asked ?: own,
            if (next == null) live else others,
            if (next == null) TALK_RULE else NEW_RULE,
            enabled = !busy,
            note = if (next == null) ({ BusyHint(info) }) else null,
            onSeat = { seat ->
                target?.let { seen[it.seat] = it }
                error = null
                to = if (seat == row.own) null else seen[seat] ?: core.keptPick(host, seat).let { AiNow(seat, it.model, it.effort, it.tier) }
            },
            onPick = { now ->
                if (next != null) {
                    to = settled(others, NEW_RULE, now)
                } else {
                    val was = asked ?: own
                    asked = now
                    if (now.model != was.model) handle.set(ChatChange.Model(now.model))
                    if (now.effort != was.effort) handle.set(ChatChange.Effort(now.effort))
                    if (now.tier != was.tier) handle.set(ChatChange.Tier(now.tier))
                }
            },
            onReload = { round++ },
            foot = if (next == null) null else ({
                MenuSep()
                Lead(listOf(used[next.seat].orEmpty(), stringResource(R.string.handoff_note)).filter { it.isNotEmpty() }.joinToString("\n"))
                ErrorLine(error)
                Btns {
                    Btn(stringResource(R.string.handoff_to, row.seats.firstOrNull { it.id == next.seat }?.name.orEmpty()), Modifier.weight(1f), Kind.MAIN, busy = busy) {
                        busy = true
                        error = null
                        scope.launch {
                            call { core.handOff(host, id, next.seat, next) }.fold({
                                onDismiss()
                                go?.session(it)
                            }, { error = it.reason() })
                            busy = false
                        }
                    }
                }
            }),
        )
    }
}

/** 会话自己报的模型：模式、命令另外有 */
private val NO_CHOICES = ModelChoices("", emptyList(), "", emptyList(), false)

/** 模式：名字和说明（照各家自己的客户端）。 */
@Composable
private fun ModeSettings(handle: ChatHandle, info: ChatInfo?, onDismiss: () -> Unit) {
    val p = kuai
    val settings = remember(info) { handle.settings() }
    PickSheet(stringResource(R.string.mode), onDismiss) {
        BusyHint(info)
        settings.modes.forEach { m ->
            PickLine(m.name, on = m.id == settings.mode, sub = m.about, subLines = 2, icon = { Ico(modeIcon(m.id), p.mute, size = 20.dp) }) {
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
    Box(Modifier.fillMaxWidth().padding(top = 6.dp), contentAlignment = Alignment.Center) {
        Row(
            Modifier
                .heightIn(min = 36.dp)
                .clip(RoundedCornerShape(18.dp))
                .clickable(enabled = !loading, onClick = onClick)
                .padding(horizontal = 14.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (loading) Sticks(18.dp) else Ico(R.drawable.ic_chevron_up, p.mute, size = 16.dp)
            Text(stringResource(R.string.show_older), color = p.mute, fontSize = 14.5.sp)
        }
    }
}

// ---------- 一行行 ----------

@Composable
private fun ChatRowView(row: ChatRow, open: MutableMap<String, Boolean>, says: Says) {
    val p = kuai
    when (row) {
        is ChatRow.User -> Bubble(row.text, row.images, undelivered = row.undelivered) { says.show(Said(row.key, row.text, at = row.at)) }
        is ChatRow.Mail -> MailHead(row, last = true)
        is ChatRow.Pending -> Bubble(row.text, emptyList(), Modifier.alpha(0.55f))
        // 新建对话的第一句：照发出去的画，最下面一行写着在启动、没起来
        is ChatRow.Queued -> Bubble(row.text, row.images, waits = !row.first, onPush = says.push.takeIf { row.push })
        is ChatRow.Fold -> {
            val expanded = open[row.key] ?: row.fresh
            val steps = row.count.toInt()
            Row(
                Modifier
                    .fillMaxWidth()
                    .heightIn(min = 32.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(enabled = steps > 0) { open[row.key] = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(row.label, color = if (row.failed) p.bad else p.mute, fontSize = 14.5.sp, lineHeight = 22.sp, modifier = Modifier.weight(1f, fill = false))
                if (steps > 0) {
                    Text(pluralStringResource(R.plurals.steps_count, steps, steps), color = p.dim, fontSize = 14.5.sp, lineHeight = 22.sp, maxLines = 1)
                    Arrow(expanded, 5.dp)
                }
            }
            if (expanded) Steps(row.steps, open)
        }
        is ChatRow.Step -> StepItem(row.step, open)
        is ChatRow.Run -> {
            val expanded = open[row.key] == true
            LineRow(row.line, expandable = true, expanded = expanded) { open[row.key] = !expanded }
            if (expanded) Steps(row.steps, open)
        }
        is ChatRow.Shots -> ShotStrip(row.images)
        is ChatRow.Sent -> Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (row.md.isNotBlank()) Markdown(row.md)
            if (row.images.isNotEmpty()) SentShots(row.images)
            row.files.forEach { SentCard(it) }
        }
        is ChatRow.Noted -> NotedLine(row)
        is ChatRow.Answer -> Markdown(row.md)
        is ChatRow.Plan -> Face(radius = 26.dp) {
            Text(
                stringResource(R.string.plan),
                color = p.fg,
                fontSize = 16.5.sp,
                lineHeight = 25.sp,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 16.dp, bottom = 8.dp),
            )
            Markdown(row.md, size = 15.5.sp, modifier = Modifier.padding(start = 18.dp, end = 18.dp, bottom = 18.dp))
        }
        // 一轮的最下面：左边几点做完的，右边复制；图标的右沿对齐上面的字
        is ChatRow.End -> Row(Modifier.fillMaxWidth().heightIn(min = 36.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                row.label,
                color = p.mute,
                fontSize = 13.5.sp,
                lineHeight = 20.sp,
                style = LocalTextStyle.current.copy(fontFeatureSettings = "tnum"),
                modifier = Modifier.weight(1f),
            )
            Row(Modifier.offset(x = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                if (row.text.isNotEmpty()) CopyButton(row.text)
                if (says.commands && row.item.isNotEmpty()) SaidButton { says.show(Said(row.item, row.text, copies = false)) }
            }
        }
        is ChatRow.Changes -> ChangesList(row, open)
        is ChatRow.Notice -> NoteLine(row.text, if (row.warn) p.wait else p.mute, warn = row.warn)
        is ChatRow.Error -> ErrorLine(row)
        is ChatRow.Limit -> {
            val resets = row.resets
            Column {
                NoteLine(if (resets != null) stringResource(R.string.limit_resets, row.head, clock(resets)) else row.head, p.bad, warn = true)
                row.goOn?.let { on ->
                    val label = stringResource(R.string.limit_go_on)
                    // 对齐上面的字
                    Row(
                        Modifier.fillMaxWidth().padding(start = 25.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(label, Modifier.clearAndSetSemantics {}, color = p.mute, fontSize = 14.5.sp)
                        Toggle(on, label, onChange = says.goOn)
                    }
                }
            }
        }
    }
}

/** 点开的过程：和外面的行一样靠左，中间说的话上面空开。 */
@Composable
private fun Steps(steps: List<StepView>, open: MutableMap<String, Boolean>) {
    Column(Modifier.fillMaxWidth()) {
        steps.forEachIndexed { at, step ->
            val after = at > 0 && steps[at - 1] is StepView.Say
            Column(Modifier.padding(top = if ((step is StepView.Line || step is StepView.Run) && !after) 0.dp else SAID.dp)) { StepItem(step, open) }
        }
    }
}

/** 一条话的菜单怎么开。`commands`：有插件的命令，回复下面才有「⋯」；用户自己的话长按就有（只有复制也给）。
 *  `push`：排着队的话马上交给程序。 */
private class Says(val commands: Boolean, val push: () -> Unit, val goOn: (Boolean) -> Unit, val show: (Said) -> Unit)

/** 回复下面、计划卡片头上的「⋯」：[MessageSheet]。 */
@Composable
private fun SaidButton(onClick: () -> Unit) {
    RoundButton(R.drawable.ic_ellipsis, stringResource(R.string.more), kind = Round.BARE, size = 40.dp, iconSize = 17.dp, onClick = onClick)
}

/** 用户的话：靠右的气泡，长按出菜单，附的图排在上面。`waits`：排着队的，只描边、下面写着「排队中」；`onPush`：
 *  带着「立即发送」。 */
@Composable
private fun Bubble(
    text: String,
    images: List<ImageRef>,
    modifier: Modifier = Modifier,
    waits: Boolean = false,
    undelivered: Boolean = false,
    onPush: (() -> Unit)? = null,
    onLong: (() -> Unit)? = null,
) {
    val p = kuai
    // 最宽占八成四：按比例限宽用测量时的约束算，不用 BoxWithConstraints（每次测量都要另起一次组合）
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Column(Modifier.maxWidthFraction(0.84f), horizontalAlignment = Alignment.End) {
            val shape = RoundedCornerShape(23.dp, 23.dp, 6.dp, 23.dp)
            val touch = remember { MutableInteractionSource() }
            if (images.isNotEmpty()) ShotRow(images, Modifier.padding(bottom = if (text.isEmpty()) 0.dp else 6.dp), end = true)
            if (text.isNotEmpty() || images.isEmpty()) Column(
                Modifier
                    .clip(shape)
                    .then(if (onLong == null) Modifier else Modifier.combinedClickable(touch, indication = null, onLongClick = onLong) {})
                    .then(if (waits) Modifier.border(1.dp, p.fg.copy(alpha = 0.17f), shape) else Modifier.background(p.bub))
                    .padding(horizontal = 17.dp, vertical = 11.dp),
            ) {
                if (text.isNotEmpty()) {
                    val shown = marked(remember(text) { AnnotatedString(text) })
                    Text(
                        shown.text,
                        color = if (waits) p.mute else p.fg,
                        fontSize = 16.5.sp,
                        lineHeight = 25.sp,
                        onTextLayout = shown.onLayout,
                        modifier = shown.modifier,
                    )
                }
                if (waits) Text(stringResource(R.string.queued), color = p.dim, fontSize = 13.sp, lineHeight = 18.sp)
            }
            if (onPush != null) TextLink(stringResource(R.string.send_now), onClick = onPush)
            if (undelivered) {
                Text(stringResource(R.string.not_delivered), color = p.bad, fontSize = 13.sp, lineHeight = 18.sp, modifier = Modifier.padding(end = 2.dp, top = 4.dp))
            }
        }
    }
}

/** 计划的头，下面接 [PlanBlock]：合起来是一块圆角的面。 */
@Composable
private fun PlanHead(onMore: (() -> Unit)?) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .slab(first = true, last = false, radius = 26.dp)
            .padding(start = 18.dp, end = if (onMore == null) 18.dp else 8.dp, top = if (onMore == null) 16.dp else 8.dp, bottom = if (onMore == null) 8.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(stringResource(R.string.plan), color = p.fg, fontSize = 16.5.sp, lineHeight = 25.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        if (onMore != null) SaidButton(onMore)
    }
}

/** 别的会话发来的：头上写是哪个会话，点了打开它。 */
@Composable
private fun MailHead(row: ChatRow.Mail, last: Boolean = false) {
    val p = kuai
    val go = LocalGo.current
    Row(
        Modifier
            .fillMaxWidth()
            .slab(first = true, last = last, radius = 26.dp)
            .then(if (row.number.isEmpty() || go == null) Modifier else Modifier.tap { go.number(row.number) })
            .padding(start = 18.dp, end = 18.dp, top = 14.dp, bottom = if (last) 14.dp else 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Ico(if (row.reply) R.drawable.ic_corner_down_right else R.drawable.ic_message_square, p.mute, size = 16.dp)
        if (row.number.isNotEmpty()) Text(row.number, color = p.act, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1)
        Text(row.name, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        Text(row.tail, color = if (row.failed) p.bad else p.mute, fontSize = 13.sp, lineHeight = 18.sp, maxLines = 1)
    }
}

/** 计划里的一块：接着头的底色，末一块收下圆角。 */
@Composable
private fun PlanBlock(entry: BlockEntry) {
    SelectableBlock(
        entry.block,
        Modifier
            .fillMaxWidth()
            .slab(first = false, last = entry.last, radius = 26.dp)
            .padding(start = 18.dp, end = 18.dp, bottom = if (entry.last) 18.dp else 8.dp),
        size = 15.5.sp,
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
            if (expanded && detail != null) Detail(detail, step.key, step.line.target, open)
        }
        is StepView.Run -> {
            val expanded = open[step.key] == true
            LineRow(step.line, expandable = true, expanded = expanded) { open[step.key] = !expanded }
            if (expanded) Steps(step.steps, open)
        }
        is StepView.Say -> CompositionLocalProvider(LocalFindMark provides LocalFinding.current?.mark(step.key)) { Markdown(step.md) }
        is StepView.Note -> NoteLine(step.text, if (step.error) p.bad else if (step.warn) p.wait else p.mute, warn = step.error || step.warn)
    }
}

/** 步骤对着的是路径、在会话页中（能打开文件）时：点文件名打开它。 */
@Composable
private fun fileOpener(line: LineView): (() -> Unit)? {
    val nav = LocalFileNav.current ?: return null
    if (!line.path || line.target.isEmpty()) return null
    return { nav.openText(line.target) }
}

/** 过程里一步的一行：做的事、对着什么，后面紧跟加减的行数、小字、牌子；能点开的最后一个箭头。`onTarget` 不为空时对着的路径能点
 * （打开文件），点别处照常展开。 */
@Composable
private fun LineRow(line: LineView, expandable: Boolean, expanded: Boolean, onTarget: (() -> Unit)? = null, onClick: () -> Unit) {
    val p = kuai
    // 整行次要的颜色，不抢正文
    val color = if (line.waiting) p.wait else p.mute
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 34.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(enabled = expandable, onClick = onClick)
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (line.verb.isNotEmpty()) Text(line.verb, color = color, fontSize = 14.5.sp, lineHeight = 22.sp, maxLines = 1)
        if (line.target.isNotEmpty()) Box(Modifier.weight(1f, fill = false)) {
            Text(
                line.target,
                color = if (onTarget != null && !line.waiting) p.act else color,
                fontSize = if (line.mono) 13.sp else 14.5.sp,
                lineHeight = 22.sp,
                fontFamily = if (line.mono) FontFamily.Monospace else null,
                maxLines = 1,
                overflow = if (line.path) TextOverflow.StartEllipsis else TextOverflow.Ellipsis,
                // 只有文件名那一段能点，右边的空处照常展开
                modifier = if (onTarget != null) Modifier.clip(RoundedCornerShape(4.dp)).clickable(onClick = onTarget).underlined() else Modifier,
            )
        }
        Counts(line.added, line.removed)
        if (line.note.isNotEmpty()) Text(line.note, color = p.mute, fontSize = 13.sp, maxLines = 1)
        line.chip?.let { Chip(it) }
        if (expandable) Arrow(expanded, 7.dp)
    }
}

/** 展开、收起的箭头，紧跟着前面的字：图标两边是空的，往回收一点。 */
@Composable
private fun Arrow(expanded: Boolean, back: Dp) {
    Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, kuai.mute, size = 15.dp, modifier = Modifier.offset(x = -back))
}

@Composable
private fun Chip(text: String) {
    val p = kuai
    Text(
        text,
        color = p.bad,
        fontSize = 13.sp,
        maxLines = 1,
    )
}

/** 一步点开看的：命令和输出、计划、对比、每次读取、待办。`name`：那一行写的是什么（子任务：派它做什么）。 */
@Composable
private fun Detail(detail: StepDetail, key: String, name: String, open: MutableMap<String, Boolean>) {
    val p = kuai
    val inner = Modifier.fillMaxWidth().padding(start = 14.dp, bottom = 8.dp)
    when (detail) {
        is StepDetail.Output -> Column(Modifier.padding(bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            OutputBox(detail.command, detail.output)
            if (detail.note.isNotEmpty()) Text(detail.note, color = p.mute, fontSize = 13.5.sp, lineHeight = 20.sp)
            if (detail.images.isNotEmpty()) ShotRow(detail.images)
        }
        is StepDetail.Markdown -> Markdown(detail.md, size = 15.sp, modifier = inner)
        is StepDetail.Agent -> Column(inner) {
            if (detail.note.isNotEmpty()) Text(detail.note, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp)
            detail.lines.forEach { LineRow(it, expandable = false, expanded = false) {} }
            if (detail.sub.isNotEmpty()) {
                val show = LocalSide.current
                val title = name.ifEmpty { stringResource(R.string.sub_task) }
                Box(Modifier.offset(x = (-10).dp)) { TextLink(stringResource(R.string.whole_talk)) { show(Side(detail.sub, title, "")) } }
            }
            if (detail.md.isNotBlank()) Markdown(detail.md, size = 15.sp, modifier = Modifier.padding(top = 6.dp))
        }
        is StepDetail.Diff -> Column(Modifier.padding(start = if (detail.files.size > 1) 14.dp else 0.dp, bottom = 10.dp)) {
            detail.files.forEachIndexed { index, file ->
                FileDiff(file, header = detail.files.size > 1, key = "$key/$index", open = open)
            }
        }
        is StepDetail.Lines -> Column(inner) { detail.lines.forEach { LineRow(it, expandable = false, expanded = false) {} } }
        is StepDetail.Todos -> Column(Modifier.padding(top = 4.dp, bottom = 12.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            detail.todos.forEach { TodoRow(it) }
        }
    }
}

/** 待办的一项（同电脑版）：做完的打勾，在做的是筷子，没做的是点，跳过的划掉，没做成的打叉。 */
@Composable
private fun TodoRow(todo: TodoView) {
    val p = kuai
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(Modifier.size(18.dp, with(LocalDensity.current) { 24.sp.toDp() }), contentAlignment = Alignment.Center) {
            when (todo.state) {
                TodoMark.DONE -> Ico(R.drawable.ic_check, p.mute, size = 18.dp)
                TodoMark.ACTIVE -> Sticks(18.dp)
                TodoMark.PENDING -> Dot(p.dim, size = 6.dp)
                TodoMark.SKIPPED -> Ico(R.drawable.ic_minus, p.mute, size = 18.dp)
                TodoMark.FAILED -> Ico(R.drawable.ic_x, p.bad, size = 18.dp)
            }
        }
        val color = when (todo.state) {
            TodoMark.DONE, TodoMark.SKIPPED, TodoMark.FAILED -> p.mute
            TodoMark.ACTIVE -> p.fg
            TodoMark.PENDING -> p.dim
        }
        val line = if (todo.state == TodoMark.SKIPPED) TextDecoration.LineThrough else null
        Text(todo.text, color = color, fontSize = 15.5.sp, lineHeight = 24.sp, textDecoration = line)
    }
}

/** 命令和它的输出（工具的输出）合成一块面：命令折行，输出淡一点，长行横着滑。 */
@Composable
private fun OutputBox(command: String, output: String) {
    val p = kuai
    val style = TextStyle(fontSize = 12.5.sp, lineHeight = 20.sp, fontFamily = FontFamily.Monospace)
    if (command.isBlank() && output.isBlank()) return
    Column(
        Modifier.fillMaxWidth().sheetFace(RoundedCornerShape(16.dp)).padding(vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (command.isNotBlank()) SelectionContainer { Text(command.trimEnd(), color = p.fg, style = style, modifier = Modifier.padding(horizontal = 14.dp)) }
        if (output.isNotBlank()) {
            Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 14.dp)) {
                SelectionContainer { Text(output, color = p.mute, style = style, softWrap = false) }
            }
        }
    }
}

/** 一个文件的对比。`header`：上面一行是文件名、目录、加减了几行，点了才展开；新建、删除、移动的写在后面。 */
@Composable
internal fun FileDiff(file: FileView, header: Boolean, key: String, open: MutableMap<String, Boolean>) {
    val p = kuai
    val expanded = !header || open[key] == true
    if (header) {
        val at = maxOf(file.path.lastIndexOf('/'), file.path.lastIndexOf('\\'))
        val (dir, name) = file.path.take(at.coerceAtLeast(0)) to file.path.drop(at + 1)
        val nav = LocalFileNav.current
        // 删掉的文件没得看；能看的文件名点了打开，别处照常展开对比
        val opens = nav != null && file.icon != StepIcon.FILE_MINUS
        Row(
            Modifier
                .fillMaxWidth()
                .heightIn(min = 40.dp)
                .clip(RoundedCornerShape(8.dp))
                .clickable(enabled = file.lines.isNotEmpty()) { open[key] = !expanded },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            // 目录放不下时让给文件名
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    name,
                    color = if (opens) p.act else p.fg,
                    fontSize = 15.sp,
                    lineHeight = 22.sp,
                    maxLines = 1,
                    overflow = TextOverflow.MiddleEllipsis,
                    modifier = if (opens) Modifier.clip(RoundedCornerShape(4.dp)).clickable { nav.openText(file.path) }.underlined() else Modifier,
                )
                Text(dir, color = p.mute, fontSize = 13.sp, lineHeight = 22.sp, maxLines = 1, overflow = TextOverflow.StartEllipsis, modifier = Modifier.weight(1f))
            }
            fileVerb(file.icon)?.let { Text(stringResource(it), color = p.mute, fontSize = 13.sp, maxLines = 1) }
            Counts(file.added, file.removed)
            if (file.lines.isNotEmpty()) Ico(if (expanded) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, p.mute, size = 15.dp)
        }
    }
    if (!expanded || file.lines.isEmpty()) return
    val digits = remember(file.lines) { digitsOf(file.lines) }
    Column(Modifier.padding(bottom = if (header) 8.dp else 0.dp)) {
        Column(Modifier.fillMaxWidth().sheetFace(RoundedCornerShape(16.dp)).padding(vertical = 8.dp)) {
            for (line in file.lines) DiffRow(line, digits, size = 12.sp)
        }
        if (file.more > 0u) {
            Text(stringResource(R.string.more_lines, file.more.toInt()), color = p.mute, fontSize = 13.sp, lineHeight = 20.sp, modifier = Modifier.padding(start = 14.dp, top = 4.dp))
        }
    }
}

/** 不是修改的写出来：新建、删除、移动。 */
private fun fileVerb(icon: StepIcon): Int? = when (icon) {
    StepIcon.FILE_PLUS -> R.string.file_added
    StepIcon.FILE_MINUS -> R.string.file_deleted
    StepIcon.ARROW_RIGHT_LEFT -> R.string.file_moved
    else -> null
}

/** 一轮改了很多文件时先列几个 */
private const val CHANGES_FIRST = 8

/** 这一轮改了的文件：一共几个、加减几行，下面一个文件一行，点开看对比。 */
@Composable
private fun ChangesList(row: ChatRow.Changes, open: MutableMap<String, Boolean>) {
    val p = kuai
    val files = row.files
    val shown = if (files.size <= CHANGES_FIRST + 1 || open[row.key] == true) files else files.take(CHANGES_FIRST)
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.heightIn(min = 36.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Ico(R.drawable.ic_file_diff, p.mute, size = 17.dp)
            Text(pluralStringResource(R.plurals.files_count, files.size, files.size), color = p.fg, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            Counts(files.sumOf { it.added }, files.sumOf { it.removed })
        }
        shown.forEachIndexed { index, file -> FileDiff(file, header = true, key = "${row.key}/$index", open = open) }
        if (shown.size < files.size) {
            val rest = files.size - shown.size
            Box(Modifier.offset(x = (-10).dp)) {
                TextLink(pluralStringResource(R.plurals.files_rest, rest, rest)) { open[row.key] = true }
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

/** 一句提示；`warn`：要人看的、出错的，前面一个三角。 */
@Composable
private fun NoteLine(text: String, color: Color, warn: Boolean) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(9.dp)) {
        if (warn) LeadIcon(R.drawable.ic_triangle_alert, color)
        Text(text, color = color, fontSize = 14.5.sp, lineHeight = 22.sp)
    }
}

/** 对着第一行字的图标。 */
@Composable
private fun LeadIcon(@DrawableRes icon: Int, color: Color) {
    Box(Modifier.height(with(LocalDensity.current) { 22.sp.toDp() }), contentAlignment = Alignment.Center) { Ico(icon, color, size = 16.dp) }
}

/** 出错：先写原因，原话在下面一行。没归类的照原话。 */
@Composable
private fun ErrorLine(row: ChatRow.Error) {
    val p = kuai
    if (row.title.isEmpty()) return NoteLine(row.text, p.bad, warn = true)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(9.dp)) {
        LeadIcon(R.drawable.ic_triangle_alert, p.bad)
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(row.title, color = p.bad, fontSize = 15.sp, lineHeight = 22.sp)
            Text(row.text, color = p.mute, fontSize = 14.sp, lineHeight = 21.sp)
        }
    }
}

/** 主机报的时刻（1970 年以来的秒数）：今天的只写几点，别的带上日期。 */
private fun clock(at: ULong): String {
    val date = wallAt(at)
    return date.format(DateTimeFormatter.ofPattern(if (date.toLocalDate() == today()) "HH:mm" else "MM-dd HH:mm"))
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
        Modifier.fillMaxWidth().padding(top = 16.dp).heightIn(min = 34.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (activity.kind) {
            ActivityKind.ALERT -> Ico(R.drawable.ic_triangle_alert, p.wait, size = 16.dp)
            ActivityKind.ANSWER -> Ico(R.drawable.ic_message_square, p.wait, size = 16.dp)
            ActivityKind.PLAN -> Ico(R.drawable.ic_list_todo, p.wait, size = 16.dp)
            ActivityKind.WAITING -> Ico(R.drawable.ic_shield_alert, p.wait, size = 16.dp)
            else -> Sticks(18.dp)
        }
        Text(
            activity.text,
            color = if (waiting) p.wait else p.mute,
            fontSize = 15.sp,
            lineHeight = 24.sp,
            // 代理的地址不截断：等不到时要看写得对不对
            maxLines = if (proxy) 3 else 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        if (activity.stop || proxy) {
            TextLink(stringResource(if (proxy) R.string.cancel else R.string.stop)) { if (proxy) handle.cancelLaunch() else handle.stop() }
        }
    }
}

/** 正在开的对话，还没有编号：先摆出对话页，写的第一句话已经在上面。 */
@Composable
internal fun Opening(name: String, place: String, text: String, onBack: () -> Unit) {
    val p = kuai
    Page(
        head = { TopBar(name, onBack, sub = place) },
        foot = {
            WriteBox(TextFieldValue(""), {}, stringResource(R.string.chat_hint)) { SendButton(stringResource(R.string.send), enabled = false) {} }
        },
    ) { pad ->
        Column(Modifier.fillMaxSize().padding(pad).padding(horizontal = 22.dp)) {
            if (text.isNotEmpty()) Bubble(text, emptyList())
            Row(Modifier.padding(top = 18.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Sticks(18.dp)
                Text(stringResource(R.string.starting_program, name), color = p.mute, fontSize = 15.sp, lineHeight = 24.sp)
            }
        }
    }
}

/** 没起来的、第一句话没交成的：原因，「重新启动」「重新发送」「切换到终端」。在运行环境里启动的（多半在下载镜像）
 * 也能去终端看。 */
@Composable
private fun StartLine(activity: Activity, handle: ChatHandle, onTerminal: (() -> Unit)?) {
    val p = kuai
    val failed = activity.kind == ActivityKind.FAIL
    Row(Modifier.fillMaxWidth().padding(top = 18.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        // 对着第一行字
        Box(Modifier.height(with(LocalDensity.current) { 24.sp.toDp() }), contentAlignment = Alignment.Center) {
            if (failed) Ico(R.drawable.ic_triangle_alert, p.bad, size = 16.dp) else Sticks(18.dp)
        }
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(activity.text, color = if (failed) p.bad else p.mute, fontSize = 15.sp, lineHeight = 24.sp)
            if (activity.note.isNotEmpty()) Text(activity.note, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp)
            FlowRow(
                Modifier.padding(top = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (activity.again.isNotEmpty()) Btn(activity.again) { handle.restart() }
                if (activity.terminal && onTerminal != null) Btn(stringResource(R.string.switch_to_terminal), onClick = onTerminal)
            }
        }
    }
}

// ---------- 要回答的 ----------

/** 输入框上面单独的一张卡片：批准一次工具调用、批准计划、回答提问。高了里面滚。 */
@Composable
private fun AskDock(
    ask: AskView,
    enabled: Boolean,
    picks: MutableMap<Int, List<String?>>,
    owns: MutableMap<Int, String>,
    lacks: MutableState<Int?>,
    feed: ChatFeed,
    handle: ChatHandle,
    calm: Calm,
    onTerminal: (() -> Unit)?,
    modifier: Modifier,
    onSubmit: () -> Unit,
    // 程序没停下来等的：先收起来
    onLater: () -> Unit,
) {
    val p = kuai
    val fileOpen = remember(ask.id) { mutableStateMapOf<String, Boolean>() }
    val answer = { choice: ChoiceView -> calm.take { feed.answer(handle, ask.id, choice.id, "") } }
    // 人自己打开的面板：不是程序在等
    val waits = (ask.kind as? AskViewKind.Approve)?.custom != true || !ask.own
    Column(
        modifier
            .padding(bottom = 10.dp)
            .fillMaxWidth()
            .heightIn(max = 460.dp)
            .glass(RoundedCornerShape(30.dp), waits = waits)
            .padding(top = 18.dp, bottom = 14.dp),
    ) {
        // 内容高了自己滚，按钮一直看得见
        val body: @Composable (@Composable ColumnScope.() -> Unit) -> Unit = { content ->
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()).padding(horizontal = 18.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                content = content,
            )
        }
        when (val kind = ask.kind) {
            is AskViewKind.Approve -> {
                body {
                    AskHead(kind.title, waits = waits, copy = kind.screen?.text)
                    kind.screen?.let { TermShot(it) { keys, text -> if (enabled) handle.touch(ask.id, keys, text) } }
                    if (kind.what.isNotEmpty()) if (kind.shell) Command(kind.what) else CodeBox(kind.what)
                    kind.files.forEachIndexed { index, file ->
                        FileDiff(file, header = kind.files.size > 1, key = "${ask.id}/$index", open = fileOpen)
                    }
                    if (kind.detail.isNotEmpty()) Text(kind.detail, color = p.mute, fontSize = 14.sp, lineHeight = 20.sp)
                    if (kind.options.isNotEmpty()) {
                        if (kind.row) LevelRow(kind.options, enabled, answer) else Column { kind.options.forEach { PickRow(it, enabled) { answer(it) } } }
                    }
                }
                val screen = kind.screen
                if (screen != null) {
                    PadKeys(screen.keys, enabled) { handle.touch(ask.id, listOf(it), "") }
                    if (kind.deny != null || onTerminal != null) AskButtons {
                        kind.deny?.let { Btn(it.label, Modifier.weight(1f), enabled = enabled) { answer(it) } }
                        if (onTerminal != null) Btn(stringResource(R.string.switch_to_terminal), Modifier.weight(1f), onClick = onTerminal)
                    }
                } else if (kind.terminal) {
                    AskButtons {
                        kind.deny?.let { Btn(it.label, Modifier.weight(1f), enabled = enabled) { answer(it) } }
                        if (onTerminal != null) {
                            Btn(stringResource(R.string.switch_to_terminal), Modifier.weight(1f), Kind.MAIN, onClick = onTerminal)
                        }
                    }
                } else {
                    Choices(kind.allow, kind.deny, kind.others, enabled, answer)
                }
            }
            is AskViewKind.Plan -> {
                body {
                    AskHead(stringResource(R.string.plan_title))
                    Markdown(kind.md, size = 15.5.sp)
                }
                Choices(kind.allow, kind.deny, kind.others, enabled, answer)
            }
            is AskViewKind.Question -> {
                body {
                    kind.questions.forEachIndexed { q, question ->
                        val multi = if (question.multi) stringResource(R.string.many) else ""
                        val picked = picks[q].orEmpty()
                        val pick = { label: String? ->
                            picks[q] = when {
                                !question.multi -> listOf(label)
                                label in picked -> picked - label
                                else -> picked + label
                            }
                        }
                        Column(Modifier.padding(top = if (q == 0) 0.dp else 10.dp)) {
                            AskHead(question.text, listOf(question.header, multi).filter { it.isNotEmpty() }.joinToString(" · "), waits = q == 0)
                            Spacer(Modifier.height(4.dp))
                            question.options.forEach { option ->
                                OptionRow(option.label, option.detail, option.label in picked, question.multi) { pick(option.label) }
                            }
                            if (question.other && question.options.isNotEmpty()) {
                                OptionRow(stringResource(R.string.other_answer), "", null in picked, question.multi) { pick(null) }
                            }
                            val open = question.options.isEmpty()
                            if (open || null in picked) OwnAnswer(owns[q].orEmpty(), inset = !open, asked = lacks.value == q, { lacks.value = null }) { owns[q] = it }
                        }
                    }
                }
                AskButtons {
                    if (ask.later.isNotEmpty()) Btn(stringResource(R.string.later), Modifier.weight(1f), onClick = onLater)
                    Btn(stringResource(R.string.skip), Modifier.weight(1f), enabled = enabled) {
                        calm.take { feed.answer(handle, ask.id, kind.questions.map { emptyList() }, "") }
                    }
                    Btn(stringResource(R.string.submit), Modifier.weight(1f), Kind.MAIN, enabled = enabled) {
                        calm.take(onSubmit)
                    }
                }
            }
        }
    }
}

/** 自己写的答案：勾了「其他」的写在它下面（`inset`），没有选项的直接写。`asked`：还没写就提交了，光标放过来。 */
@Composable
private fun OwnAnswer(text: String, inset: Boolean, asked: Boolean, onSeen: () -> Unit, onText: (String) -> Unit) {
    val p = kuai
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { if (inset) focus.requestFocus() }
    LaunchedEffect(asked) {
        if (asked) {
            focus.requestFocus()
            onSeen()
        }
    }
    val hint = stringResource(R.string.own_answer)
    BasicTextField(
        value = text,
        onValueChange = onText,
        maxLines = 6,
        textStyle = TextStyle(color = p.fg, fontSize = 16.sp, lineHeight = 23.sp),
        interactionSource = source,
        cursorBrush = SolidColor(p.fg),
        modifier = Modifier
            .padding(start = if (inset) 33.dp else 0.dp, top = 2.dp, bottom = 6.dp)
            .fillMaxWidth()
            .focusRequester(focus)
            .semantics { contentDescription = hint },
        decorationBox = { inner ->
            Box(Modifier.fillMaxWidth().field(focused).heightIn(min = 46.dp).padding(horizontal = 14.dp, vertical = 11.dp), contentAlignment = Alignment.CenterStart) {
                if (text.isEmpty()) Text(hint, color = p.mute, fontSize = 16.sp, lineHeight = 23.sp, maxLines = 1)
                inner()
            }
        },
    )
}

/** 收起来的 `count` 个提问：输入框上面一行，点开再答。 */
@Composable
private fun Tucked(count: Int, onOpen: () -> Unit) {
    val p = kuai
    Row(
        Modifier.fillMaxWidth().padding(bottom = 8.dp).glass(RoundedCornerShape(22.dp)).tap(onClick = onOpen).heightIn(min = 48.dp).padding(horizontal = 18.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Dot(p.wdot)
        Text(
            pluralStringResource(R.plurals.tucked_asks, count, count),
            color = p.fg,
            fontSize = 14.5.sp,
            lineHeight = 20.sp,
            modifier = Modifier.weight(1f),
        )
        Ico(R.drawable.ic_chevron_up, p.mute, size = 15.dp)
    }
}

/** 卡片底下的一排按钮。 */
@Composable
private fun AskButtons(content: @Composable RowScope.() -> Unit) {
    Row(Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, top = 16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), content = content)
}

/** 卡片的头：程序在等的前面一个琥珀的点，标题，后面跟着淡的 `note`。 */
@Composable
private fun AskHead(title: String, note: String = "", waits: Boolean = true, copy: String? = null) {
    val p = kuai
    val text = remember(title, note, p) {
        buildAnnotatedString {
            append(title)
            if (note.isNotEmpty()) withStyle(SpanStyle(color = p.mute, fontSize = 13.5.sp, fontWeight = FontWeight.Normal)) { append("\u2003$note") }
        }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        if (waits) Box(Modifier.height(with(LocalDensity.current) { 25.sp.toDp() }), contentAlignment = Alignment.Center) { Dot(p.wdot) }
        Text(text, color = p.fg, fontSize = 16.5.sp, lineHeight = 25.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
        if (copy != null) CopyButton(copy)
    }
}

/** 要运行的命令：前面一个淡的 `$`，长的折行。 */
@Composable
private fun Command(command: String) {
    val p = kuai
    val text = remember(command, p) {
        buildAnnotatedString {
            withStyle(SpanStyle(color = p.dim)) { append("$ ") }
            append(command.trimEnd())
        }
    }
    SelectionContainer { Text(text, color = p.fg, fontSize = 14.sp, lineHeight = 22.sp, fontFamily = FontFamily.Monospace) }
}

@Composable
private fun Choices(allow: ChoiceView?, deny: ChoiceView?, others: List<ChoiceView>, enabled: Boolean, onPick: (ChoiceView) -> Unit) {
    val p = kuai
    // 选了以后不再询问的：先确认一次（手机上容易点错）
    var asking by remember { mutableStateOf<ChoiceView?>(null) }
    val pick = { choice: ChoiceView -> if (choice.lasting != null) asking = choice else onPick(choice) }
    if (deny != null || allow != null) AskButtons {
        deny?.let { Btn(it.label, Modifier.weight(1f), enabled = enabled) { pick(it) } }
        allow?.let { Btn(it.label, Modifier.weight(1f), Kind.MAIN, enabled = enabled) { pick(it) } }
    }
    others.forEach { choice ->
        Text(
            choice.label,
            color = p.mute,
            fontSize = 15.sp,
            lineHeight = 22.sp,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().tap(enabled = enabled, shape = RoundedCornerShape(12.dp)) { pick(choice) }.padding(horizontal = 24.dp, vertical = 11.dp),
        )
    }
    asking?.let { choice ->
        val lasting = choice.lasting ?: return@let
        Confirm(lasting.title, lasting.body, lasting.action, danger = false, onDismiss = { asking = null }) {
            asking = null
            onPick(choice)
        }
    }
}

/** 程序的菜单里的一项：名字、说明，现在用着的打勾，点一下就答。 */
@Composable
private fun PickRow(choice: ChoiceView, enabled: Boolean, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .tap(enabled = enabled, shape = RoundedCornerShape(12.dp), onClick = onClick)
            .heightIn(min = 46.dp)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Text(choice.label, color = p.fg, fontSize = 16.sp, lineHeight = 23.sp)
            if (choice.detail.isNotEmpty()) Text(choice.detail, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
        }
        if (choice.current) Ico(R.drawable.ic_check, p.act, size = 20.dp)
    }
}

/** 从低到高的几档（思考深度）排成一行，现在的那一档填色，点一下就换。 */
@Composable
private fun LevelRow(levels: List<ChoiceView>, enabled: Boolean, onPick: (ChoiceView) -> Unit) {
    val p = kuai
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            Modifier.fillMaxWidth().background(p.hov, CircleShape).padding(4.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            levels.forEach { level ->
                Box(
                    Modifier
                        .weight(1f)
                        .height(40.dp)
                        .clip(CircleShape)
                        .background(if (level.current) p.pri else Color.Transparent)
                        .clickable(enabled = enabled) { onPick(level) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        level.label,
                        color = if (level.current) p.on else p.mute,
                        fontSize = 14.sp,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(stringResource(R.string.faster), color = p.mute, fontSize = 13.sp)
            Text(stringResource(R.string.smarter), color = p.mute, fontSize = 13.sp)
        }
    }
}

@Composable
private fun OptionRow(label: String, detail: String, on: Boolean, multi: Boolean, onClick: () -> Unit) {
    val p = kuai
    Row(
        Modifier
            .fillMaxWidth()
            .tap(shape = RoundedCornerShape(12.dp), onClick = onClick)
            .heightIn(min = 46.dp)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(13.dp),
    ) {
        val shape = if (multi) RoundedCornerShape(6.dp) else CircleShape
        Box(Modifier.size(20.dp).border(if (on) 6.dp else 1.6.dp, if (on) p.pri else p.dim, shape))
        Column(Modifier.weight(1f)) {
            Text(label, color = p.fg, fontSize = 16.sp, lineHeight = 23.sp)
            if (detail.isNotEmpty()) Text(detail, color = p.mute, fontSize = 13.5.sp, lineHeight = 19.sp)
        }
    }
}

// ---------- 输入框 ----------

@Composable
private fun Composer(
    info: ChatInfo?,
    // 不是的话是给子任务的
    main: Boolean,
    ask: AskView?,
    // 写的字是给提问的
    replies: Boolean,
    enabled: Boolean,
    field: TextFieldValue,
    onField: (TextFieldValue) -> Unit,
    picked: MutableList<Picked>,
    onPick: (List<Uri>, Boolean) -> Unit,
    // 拍不了照、选的读不了的说明
    onNote: (String) -> Unit,
    // 插件的命令正在做、文件在传：发送那儿画筷子
    busy: Boolean,
    // 模型、模式：有的话输入框分两行，字独占一行
    set: (@Composable RowScope.() -> Unit)?,
    // 上下文用了百分之几；不画的是空的
    context: Int?,
    tool: Tool?,
    onContext: () -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
) {
    val p = kuai
    val draft = field.text
    val choose = rememberAttach(onNote, onPick)
    val approve = (ask?.kind as? AskViewKind.Approve)?.takeUnless { it.custom }
    val running = info?.busy == true
    val hint = stringResource(
        when {
            approve?.deny != null -> R.string.chat_hint_deny
            replies -> if ((ask?.kind as? AskViewKind.Question)?.questions.orEmpty().size > 1) R.string.chat_hint_above else R.string.chat_hint_answer
            !main -> R.string.chat_hint_side
            running -> if (info.steer) R.string.chat_hint_steer else R.string.chat_hint_queue
            else -> R.string.chat_hint
        },
    )
    val empty = draft.isBlank() && picked.isEmpty()
    // 子任务的：程序不让发话的、等着回答时，只用来回答
    val say = info?.say != false && (main || ask == null)
    val size = if (set != null) BUTTON_LOW else BUTTON
    WriteBox(
        field,
        onField,
        hint,
        enabled = enabled,
        // 横屏打字时只剩一条缝：先让给写的字
        above = { if (picked.isNotEmpty() && !headerHidden()) Attached(picked) },
        lead = {
            PlusButton(stringResource(R.string.attach_any), enabled && say && approve == null, size, choose)
        },
        tools = set,
    ) {
        if (context != null) ContextRing(context, tool, onContext)
        when {
            approve?.deny != null && draft.isNotBlank() -> Btn(stringResource(R.string.deny_and_send), kind = Kind.MAIN, enabled = enabled, onClick = onSend)
            running && info.stop && empty && approve == null && !busy -> SendButton(stringResource(R.string.stop), enabled, stop = true, size = size, onClick = onStop)
            else -> SendButton(stringResource(R.string.send), enabled && say && !empty && approve == null, busy, size = size, onClick = onSend)
        }
    }
}
