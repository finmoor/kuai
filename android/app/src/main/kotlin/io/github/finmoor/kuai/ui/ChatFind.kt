package io.github.finmoor.kuai.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.BringIntoViewSpec
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.R
import io.github.finmoor.kuai.core.ChatHandle
import io.github.finmoor.kuai.core.MdBlock
import io.github.finmoor.kuai.core.MdKind
import io.github.finmoor.kuai.core.findMarks
import io.github.finmoor.kuai.core.findSpot
import io.github.finmoor.kuai.front.FindLook
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first

// 在此对话中搜索：对话上方一条查找栏。一共几处、停在哪一处由核心算（fr_front::find），更早的由核心问主机、往前读；
// 这里把匹配的字标出来，把停的那一处展开、滚过去。

/** 从「搜索对话」来的：打开会话（归档、外部对话）`talk` 以后，查找栏里先搜 `word`，停在 `item` 那一条。 */
data class Found(val talk: String, val word: String, val item: String)

internal val FoundSaver = listSaver<Found?, String>(
    save = { found -> found?.let { listOf(it.talk, it.word, it.item) } ?: emptyList() },
    restore = { it.takeIf { kept -> kept.size == 3 }?.let { (talk, word, item) -> Found(talk, word, item) } },
)

/** 一个对话的查找栏。`found`：从「搜索对话」来的，一开始就开着，不弹键盘。 */
@Stable
class ChatFind(found: Found?) {
    var open by mutableStateOf(found != null)
        private set
    var field by mutableStateOf(TextFieldValue(found?.word ?: ""))

    /** 先停在哪一条 */
    val item = found?.item ?: ""

    /** 有对话看得见，能找（菜单里才列） */
    var ready by mutableStateOf(false)

    /** 第几次打开：每次重新找；大于 0 的是人打开的，光标进去 */
    var turn by mutableIntStateOf(0)
        private set

    /** 光标在查找栏里 */
    var typing by mutableStateOf(false)

    fun show() {
        turn += 1
        open = true
        field = field.copy(selection = TextRange(0, field.text.length))
    }

    fun close() {
        open = false
        typing = false
    }
}

/** 里面的对话用哪个查找栏；没有的不能找。 */
internal val LocalChatFind = compositionLocalOf<ChatFind?> { null }

/** 停着的那一处滚过去没有。第几次停（[FindLook.turn]）从 0 起，-1 是还没有。 */
@Stable
internal class FindJump {
    /** 对话滚到那一条了：字排好以后自己滚到中间 */
    var ready by mutableIntStateOf(-1)
    var done = -1
}

/** 对话里要标的：哪几条、停在哪一条的第几段字（[piecesOf]）里的第几处。 */
internal class Finding(look: FindLook, private val items: Set<String>, texts: List<String>, private val jump: FindJump) {
    private val word = look.query
    private val turn = look.turn.toInt()
    private val item = look.item
    private val spot = if (item.isEmpty()) null else findSpot(look, texts)

    /** 停着的那一处在那一条的第几段字里；画不出来的（Markdown 的记号、网址）是 null */
    val piece = spot?.text?.toInt()

    /** `item` 那一条里，前面有 `skip` 段字的一块怎么标；没有匹配的是 null。 */
    fun mark(item: String?, skip: Int = 0): FindMark? = when {
        item == null || item !in items -> null
        item == this.item && spot != null -> FindMark(word, spot.text.toInt() - skip, spot.nth.toInt(), turn, jump)
        else -> FindMark(word, -1, 0, turn, jump)
    }
}

internal val LocalFinding = compositionLocalOf<Finding?> { null }

/** 一块里怎么标：匹配 `word` 的都标上，停着的是第 `piece` 段字里的第 `nth` 处（不在这一块的对不上）。 */
internal data class FindMark(val word: String, val piece: Int, val nth: Int, val turn: Int, val jump: FindJump) {
    /** 后面隔着 `skip` 段字的一块 */
    fun after(skip: Int) = if (piece < 0) this else copy(piece = if (piece < skip) -1 else piece - skip)
}

internal val LocalFindMark = compositionLocalOf<FindMark?> { null }

/** 一块画出来的各段字，照先后；一段一个 [marked]。图片、分隔线没有。 */
internal fun piecesOf(block: MdBlock): List<String> = when (block.kind) {
    MdKind.CODE -> listOf(block.code.trimEnd())
    MdKind.TABLE -> block.rows.flatMap { row -> row.map { cell -> cell.joinToString("") { it.text } } }
    MdKind.RULE, MdKind.IMAGE -> emptyList()
    else -> listOf(block.spans.joinToString("") { it.text })
}

internal fun pieceCount(block: MdBlock): Int = when (block.kind) {
    MdKind.TABLE -> block.rows.sumOf { it.size }
    MdKind.RULE, MdKind.IMAGE -> 0
    else -> 1
}

/** 匹配的字、停着的那一处（同网页） */
internal val FIND_BACK = Color(0x61F0B428)
private val FIND_NOW = SpanStyle(background = Color(0xFFF0A020), color = Color(0xFF1A1A1A))

/** 标好的一段字，连同停着的那一处滚出来要用的。 */
internal class Marked(val text: AnnotatedString, val modifier: Modifier, val onLayout: (TextLayoutResult) -> Unit)

/** 一块里的第 `piece` 段字：匹配的标上；停着的那一处在这里的，排好以后滚到中间。 */
@Composable
internal fun marked(text: AnnotatedString, piece: Int = 0): Marked {
    val mark = LocalFindMark.current
    if (mark == null) return remember(text) { Marked(text, Modifier) {} }
    val spots = remember(text, mark.word) { findMarks(mark.word, text.text).map { it.toInt() } }
    val now = mark.nth.takeIf { mark.piece == piece && it * 2 + 1 < spots.size }
    val shown = remember(text, spots, now) {
        buildAnnotatedString {
            append(text)
            for (nth in 0 until spots.size / 2) {
                addStyle(if (nth == now) FIND_NOW else SpanStyle(background = FIND_BACK), spots[nth * 2], spots[nth * 2 + 1])
            }
        }
    }
    val bring = remember { BringIntoViewRequester() }
    val layout = remember { mutableStateOf<TextLayoutResult?>(null) }
    // 对话滚到没有、字排好没有在里面等，不当成键：键一变，滚到一半的就停了
    LaunchedEffect(now, mark.turn, mark.jump) {
        val jump = mark.jump
        if (now == null || jump.done == mark.turn) return@LaunchedEffect
        snapshotFlow { jump.ready }.first { it == mark.turn }
        val at = snapshotFlow { layout.value }.first { it?.layoutInput?.text == shown } ?: return@LaunchedEffect
        if (jump.done == mark.turn) return@LaunchedEffect
        jump.done = mark.turn
        val (from, to) = spots[now * 2] to spots[now * 2 + 1] - 1
        if (to >= at.layoutInput.text.length) return@LaunchedEffect
        val head = at.getBoundingBox(from)
        val tail = at.getBoundingBox(to)
        bring.bringIntoView(if (head.top == tail.top) Rect(head.left, head.top, tail.right, tail.bottom) else head)
    }
    return Marked(shown, Modifier.bringIntoViewRequester(bring)) { layout.value = it }
}

/** 停着的那一处滚到中间；已经在视野里、离边不太近的不动。横着滑的代码、表格同样。 */
internal class FindCenter(private val edge: Float) : BringIntoViewSpec {
    override fun calculateScrollDistance(offset: Float, size: Float, containerSize: Float): Float {
        val edge = edge.coerceAtMost((containerSize - size) / 2).coerceAtLeast(0f)
        return if (offset >= edge && offset + size <= containerSize - edge) 0f else offset - (containerSize - size) / 2
    }
}

/** 查找栏。`from`：视野里的头一条，改了字从它起往后停。`onEnd`：关掉了。 */
@Composable
internal fun FindBar(find: ChatFind, handle: ChatHandle, look: FindLook?, from: () -> String, onEnd: () -> Unit) {
    val p = kuai
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    BackHandler { find.close() }
    val word = find.field.text
    // 从搜索结果来的马上找，停在那一条；输入的停一下再找，组着字的多等一会儿
    var asked by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(word, find.field.composition != null) {
        if (asked == word) return@LaunchedEffect
        if (asked != null) delay(if (find.field.composition != null) 500 else 150)
        val (item, first) = (if (asked == null && find.turn == 0) find.item else "") to from()
        call { handle.find(word, item, first) }
        asked = word
    }
    DisposableEffect(handle) {
        onDispose {
            handle.findEnd()
            onEnd()
        }
    }
    LaunchedEffect(find.turn) { if (find.turn > 0) focus.requestFocus() }
    Column(Modifier.fillMaxWidth().background(p.surf)) {
        Row(
            Modifier.fillMaxWidth().wide().heightIn(min = 48.dp).padding(start = 16.dp, end = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            BasicTextField(
                value = find.field,
                onValueChange = { find.field = it },
                singleLine = true,
                textStyle = TextStyle(color = p.fg, fontSize = 15.sp),
                cursorBrush = SolidColor(p.accText),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { keyboard?.hide() }),
                modifier = Modifier.weight(1f).focusRequester(focus).onFocusChanged { find.typing = it.isFocused },
                decorationBox = { inner ->
                    Box(Modifier.padding(vertical = 8.dp), contentAlignment = Alignment.CenterStart) {
                        if (word.isEmpty()) Text(stringResource(R.string.find_in_chat), color = p.mute, fontSize = 15.sp, maxLines = 1)
                        inner()
                    }
                },
            )
            if (look?.busy == true) Spinner(14.dp)
            if (!look?.count.isNullOrEmpty()) Text(look.count, color = p.mute, fontSize = 13.sp, maxLines = 1)
            val any = look?.any == true
            Row {
                FindButton(R.drawable.ic_chevron_up, stringResource(R.string.find_prev), any) { handle.findStep(-1) }
                FindButton(R.drawable.ic_chevron_down, stringResource(R.string.find_next), any) { handle.findStep(1) }
                FindButton(R.drawable.ic_x, stringResource(R.string.close)) { find.close() }
            }
        }
        val failed = look?.failed.orEmpty()
        if (failed.isNotEmpty()) {
            Strip(R.drawable.ic_triangle_alert, failed, action = stringResource(R.string.retry), onAction = { handle.findAgain() })
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(p.line))
    }
}

@Composable
private fun FindButton(icon: Int, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier
            .size(42.dp)
            .clip(CircleShape)
            .clickable(enabled = enabled, onClick = onClick)
            .alpha(if (enabled) 1f else 0.4f)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Ico(icon, kuai.fg, size = 20.dp)
    }
}
