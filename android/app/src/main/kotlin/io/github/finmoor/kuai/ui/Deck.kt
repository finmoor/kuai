package io.github.finmoor.kuai.ui

import android.provider.Settings
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Matrix
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.Placeable
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.core.DeckRows
import io.github.finmoor.kuai.core.DeckStrip
import io.github.finmoor.kuai.front.Place
import kotlin.math.roundToInt
import kotlinx.coroutines.channels.Channel

// 会滑、会叠的一排（预设的卡片、工作区的标签）和一列（选项目）。位置、大小、弹簧由核心算（fr-front 的 deck.rs），
// 这里只把宽度、手指、滚动交进去，每帧照它给的画。系统关了动画的不走弹簧，直接到位。

/** 系统关了动画。 */
@Composable
internal fun still(): Boolean {
    val context = LocalContext.current
    return remember(context) { Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }
}

/** 走帧：[run] 以后一直走到停稳。画的地方读了 [turn] 就跟着重画。 */
internal class Frames(private val still: Boolean, private val step: (Float) -> Boolean, private val settle: () -> Unit) {
    var turn by mutableIntStateOf(0)
        private set
    private val asked = Channel<Unit>(Channel.CONFLATED)

    fun run() {
        asked.trySend(Unit)
    }

    /** 不走弹簧，只重画。 */
    fun redraw() {
        turn++
    }

    suspend fun play() {
        for (one in asked) {
            if (still) {
                settle()
                turn++
                continue
            }
            var last = 0L
            do {
                val more = withFrameNanos { at ->
                    val dt = if (last == 0L) 1f / 60 else (at - last) / 1e9f
                    last = at
                    step(dt)
                }
                turn++
            } while (more)
        }
    }
}

/** 几张之间的空 */
private val GAP = 2.dp

/** 托起来的底：[from] 是平着时比底色亮多少，[by] 是全托起来再亮多少。叠着的几张不能透光。 */
private fun DrawScope.raised(ground: Color, ink: Color, lift: Float, from: Float, by: Float, edge: Float, radius: Float) {
    drawRoundRect(ink.copy(alpha = from + lift * by).compositeOver(ground), cornerRadius = CornerRadius(radius))
    if (lift <= 0f) return
    val line = 1.dp.toPx()
    drawRoundRect(ink.copy(alpha = lift * edge), Offset(line / 2, line / 2), Size(size.width - line, size.height - line), CornerRadius(radius), style = Stroke(line))
}

private val Boolean.shown get() = if (this) 1f else 0f

/** 下面的底色。 */
private val ground: Color
    @Composable get() = if (LocalRaised.current) kuai.pop else kuai.bg

// ---------------- 横着的一排 ----------------

/** [off]：选不了，灰着；点了照样告诉外面，好写原因。 */
internal class StripItem(val key: String, val text: String, val count: Int? = null, val off: Boolean = false, val icon: (@Composable () -> Unit)? = null)

/** 横着的一排：手指能滑，滑到边上的收成一摞，选中的框自己滑过去。有图标的是卡片，放得下均分；没有的是标签，各照自己的宽度。 */
@Composable
internal fun SlideStrip(items: List<StripItem>, now: String, label: String, modifier: Modifier = Modifier, onPick: (String) -> Unit) {
    val cards = items.any { it.icon != null }
    val scale = LocalDensity.current.fontScale
    val high = if (cards) (50 + 20 * scale).dp else maxOf(40f, 24 + 18 * scale).dp
    BoxWithConstraints(modifier.fillMaxWidth().height(high)) {
        val measurer = rememberTextMeasurer()
        val style = LocalTextStyle.current.copy(fontSize = TAB)
        val density = LocalDensity.current
        val sizes = remember(items.map { it.text to it.count }, cards, density) {
            if (cards) return@remember emptyList()
            fun wide(text: String) = with(density) { measurer.measure(text, style, maxLines = 1).size.width.toDp().value }
            items.map { one -> minOf(wide(one.text), TAB_MOST.value) + (one.count?.let { wide("$it") + 7 } ?: 0f) + 28 + GAP.value * 2 + 1 }
        }
        SlideStrip(items, items.indexOfFirst { it.key == now }, label, maxWidth.value, sizes, onPick)
    }
}

private val TAB = 14.5.sp
private val TAB_MOST = 190.dp

@Composable
private fun SlideStrip(items: List<StripItem>, at: Int, label: String, width: Float, sizes: List<Float>, onPick: (String) -> Unit) {
    val p = kuai
    val calm = still()
    val deck = remember { DeckStrip() }
    DisposableEffect(deck) { onDispose { deck.destroy() } }
    val frames = remember(deck, calm) { Frames(calm, deck::step, deck::settle) }
    LaunchedEffect(frames) { frames.play() }
    val cells by remember(frames) { derivedStateOf { frames.turn.let { deck.cells() }.associateBy { it.index.toInt() } } }
    val ring by remember(frames) { derivedStateOf { frames.turn.let { deck.ring() } } }
    LaunchedEffect(frames, items.size, width, sizes, at) {
        if (sizes.isEmpty()) deck.fitCards(items.size.toUInt(), width) else deck.fitSizes(sizes, width)
        if (at >= 0) deck.select(at.toUInt())
        frames.run()
    }
    val touch = Modifier.pointerInput(deck, frames) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false)
            var last = down.uptimeMillis
            deck.press(down.position.x.toDp().value)
            while (true) {
                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                if (!change.pressed || change.isConsumed) break
                // 拖过一小段才算：竖着的留给弹层
                if (deck.drag(change.position.x.toDp().value, (change.uptimeMillis - last) / 1000f)) {
                    change.consume()
                    frames.run()
                }
                last = change.uptimeMillis
            }
            if (deck.release()) frames.run()
        }
    }
    val base = ground
    val cards = sizes.isEmpty()
    val radius = if (cards) 16.dp else 20.dp
    Placed(
        cells = { cells },
        ring = { ring },
        across = true,
        shift = { 0f },
        modifier = Modifier.fillMaxSize().clipToBounds().selectableGroup().semantics { contentDescription = label }.then(touch),
        keys = items.map { it.key },
        plates = { if (at >= 0) Box(Modifier.border(1.5.dp, p.pri, RoundedCornerShape(radius))) },
    ) { index ->
        val one = items[index]
        val on = index == at
        val tint by animateColorAsState(if (on) p.act else p.mute, tween(if (calm) 0 else 200), label = "card")
        val fill by animateFloatAsState(on.shown, tween(if (calm) 0 else 200), label = "card")
        val inner = Modifier
            .semantics { if (one.off) disabled() }
            .selectable(on, remember { MutableInteractionSource() }, indication = null, role = Role.RadioButton) {
                // 选着的那张叠进去了：点它滑出来
                if (on) deck.select(index.toUInt()).also { frames.run() } else onPick(one.key)
            }
            .drawBehind {
                val lift = cells[index]?.lift ?: 0f
                val ground = p.pri.copy(alpha = 0.24f * fill).compositeOver(base)
                raised(ground, p.fg, lift, if (cards) 0f else 0.05f * (1 - fill), if (cards) 0.07f else 0.06f, 0.13f, radius.toPx())
            }
            .graphicsLayer { alpha = (cells[index]?.ink ?: 0f) * if (one.off) 0.4f else 1f }
        if (one.icon != null) {
            Column(inner, Arrangement.spacedBy(7.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
                one.icon.invoke()
                Text(one.text, color = tint, fontSize = 12.5.sp, lineHeight = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(horizontal = 4.dp))
            }
        } else {
            Row(inner.padding(horizontal = 14.dp), Arrangement.spacedBy(7.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
                Text(one.text, color = tint, fontSize = TAB, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (one.count != null) Text("${one.count}", color = if (on) tint else p.dim, fontSize = TAB, maxLines = 1)
            }
        }
    }
}

/** 照核心给的位置摆 [keys] 里的各样，再摆底板、选中的框（[plates]，照 [ring] 或 [plate]）。每一样自己只量一次，滑的时候只挪、只缩。 */
@Composable
private fun Placed(
    cells: () -> Map<Int, Place>,
    ring: () -> Place,
    across: Boolean,
    shift: () -> Float,
    modifier: Modifier,
    keys: List<String>,
    shown: List<Int> = keys.indices.toList(),
    plates: @Composable () -> Unit,
    item: @Composable (Int) -> Unit,
) {
    Layout(
        contents = listOf({ shown.forEach { index -> key(keys[index]) { item(index) } } }, plates),
        modifier = modifier,
    ) { (each, extra), limits ->
        val gap = if (across) GAP.toPx() else 0f
        fun box(place: Place?): Constraints {
            val long = place?.let { (it.size / it.scale).dp.toPx() - gap * 2 } ?: 0f
            return if (across) Constraints.fixed(long.roundToInt().coerceAtLeast(0), limits.maxHeight) else Constraints.fixed(limits.maxWidth, long.roundToInt().coerceAtLeast(0))
        }
        val now = cells()
        val some = now.values.firstOrNull()
        val made = each.mapIndexed { at, one -> one.measure(box(now[shown[at]] ?: some)) }
        val marks = extra.map { it.measure(box(ring())) }
        layout(limits.maxWidth, if (across) limits.maxHeight else limits.minHeight) {
            fun put(one: Placeable, place: Place?) {
                if (place == null) return
                val from = (place.start + shift()).dp.toPx() + gap * place.scale
                val origin = if (across) TransformOrigin(0f, 0.5f) else TransformOrigin(0.5f, 0f)
                one.placeWithLayer(0, 0, place.z.toFloat()) {
                    if (across) translationX = from else translationY = from
                    scaleX = place.scale
                    scaleY = place.scale
                    alpha = place.alpha
                    transformOrigin = origin
                }
            }
            made.forEachIndexed { at, one -> put(one, cells()[shown[at]]) }
            marks.forEach { put(it, ring()) }
        }
    }
}

// ---------------- 竖着的一列 ----------------

/** 一行多高 */
private val ROW = 50.dp

/** 竖着的一列：筛选时留下的滑到新位置，去掉的淡出，新来的依次进场；滚到边上的收成一摞。[all]：全部的键；[show]：显示第几个；
 * [now]：单选的选着哪个键。只画看得见的几行，滚动仍是系统的。 */
@Composable
internal fun SlideRows(all: List<String>, show: List<Int>, now: String?, modifier: Modifier = Modifier, scroll: ScrollState = rememberScrollState(), item: @Composable (Int) -> Unit) {
    BoxWithConstraints(modifier) {
        val p = kuai
        val calm = still()
        val row = ROW * LocalDensity.current.fontScale.coerceIn(1f, 1.6f)
        val deck = remember(row) { DeckRows(row.value) }
        DisposableEffect(deck) { onDispose { deck.destroy() } }
        val frames = remember(deck, calm) { Frames(calm, deck::step, deck::settle) }
        LaunchedEffect(frames) { frames.play() }
        val density = LocalDensity.current
        val high = maxHeight.value
        val top = remember(scroll, density) { derivedStateOf { with(density) { scroll.value.toDp().value } } }
        val cells: State<Map<Int, Place>> = remember(frames, high, top) {
            derivedStateOf {
                frames.turn
                deck.scrolled(high, top.value)
                deck.cells().associateBy { it.index.toInt() }
            }
        }
        val ring = remember(cells) { derivedStateOf { cells.value.let { deck.ring() } } }
        val picked = show.indexOfFirst { all[it] == now }
        val first = remember(deck) { booleanArrayOf(true) }
        LaunchedEffect(frames, all, show, picked) {
            deck.scrolled(high, top.value)
            deck.show(all, show.map { it.toUInt() })
            deck.pick(if (picked < 0) null else picked.toUInt())
            // 打开时露出选着的
            if (first[0] && picked > 0) scroll.scrollTo(with(density) { deck.reveal(picked.toUInt()).dp.roundToPx() })
            first[0] = false
            frames.run()
        }
        val seen by remember(cells) { derivedStateOf { cells.value.keys.sorted() } }
        val base = ground
        Box(Modifier.fillMaxSize().verticalScroll(scroll)) {
            Placed(
                cells = { cells.value },
                ring = { ring.value },
                across = false,
                shift = { top.value },
                modifier = Modifier.fillMaxWidth().height(row * show.size),
                keys = all,
                shown = seen.filter { it < all.size },
                plates = {
                    Box(Modifier.drawBehind {
                        drawRoundRect(p.pri.copy(alpha = 0.18f), cornerRadius = CornerRadius(14.dp.toPx()))
                        val line = 1.dp.toPx()
                        drawRoundRect(p.pri.copy(alpha = 0.6f), Offset(line / 2, line / 2), Size(size.width - line, size.height - line), CornerRadius(14.dp.toPx()), style = Stroke(line))
                    })
                },
            ) { index ->
                Box(
                    Modifier
                        .drawBehind { raised(base, p.fg, cells.value[index]?.lift ?: 0f, 0f, 0.06f, 0.12f, 14.dp.toPx()) }
                        .graphicsLayer { alpha = cells.value[index]?.ink ?: 0f },
                    propagateMinConstraints = true,
                ) { item(index) }
            }
        }
    }
}

// ---------------- 小件 ----------------

/** 勾：一笔画出来；[late] 是第几个，全选时从上往下依次画。[part]：选着一部分。 */
@Composable
internal fun Tick(on: Boolean, late: Int = 0, part: Boolean = false) {
    val p = kuai
    val calm = still()
    val drawn by animateFloatAsState(on.shown, if (calm) tween(0) else tween(200, late * 22, FastOutSlowInEasing), label = "tick")
    val path = remember(part) {
        Path().apply {
            if (part) {
                moveTo(0.28f, 0.5f)
                lineTo(0.72f, 0.5f)
            } else {
                moveTo(0.24f, 0.525f)
                lineTo(0.405f, 0.695f)
                lineTo(0.755f, 0.32f)
            }
        }
    }
    Box(Modifier.size(20.dp).drawBehind {
        val (round, line) = 6.dp.toPx() to 1.6.dp.toPx()
        drawRoundRect(p.dim, Offset(line / 2, line / 2), Size(size.width - line, size.height - line), CornerRadius(round), style = Stroke(line), alpha = 1 - drawn)
        drawRoundRect(p.pri, cornerRadius = CornerRadius(round), alpha = drawn)
        if (drawn == 0f) return@drawBehind
        val whole = Path().apply {
            addPath(path)
            transform(Matrix().apply { scale(size.width, size.height) })
        }
        val measure = PathMeasure().apply { setPath(whole, false) }
        val some = Path()
        measure.getSegment(0f, measure.length * drawn, some)
        drawPath(some, p.on, style = Stroke(2.2.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
    })
}

/** [text] 里的数 [n] 变了滚一下：变大往上，变小往下。 */
@Composable
internal fun Rolled(text: String, n: Int, color: Color) {
    val calm = still()
    val (head, tail) = text.substringBefore("$n") to text.substringAfter("$n", "")
    @Composable
    fun part(text: String) = Text(text, color = color, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1)
    Row {
        part(head)
        AnimatedContent(n, transitionSpec = {
            val way = if (targetState > initialState) 1 else -1
            val quick = tween<Float>(if (calm) 0 else 240)
            (fadeIn(quick) + slideInVertically(tween(if (calm) 0 else 240)) { it * way / 2 }) togetherWith (fadeOut(quick) + slideOutVertically(tween(if (calm) 0 else 240)) { -it * way / 2 })
        }, label = "count") { part("$it") }
        part(tail)
    }
}

/** 选一家时下面几节也朝同一边换：[at] 是第几家。 */
@Composable
internal fun Turned(at: Int, modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    if (still()) return key(at) { Column(modifier.fillMaxWidth(), content = content) }
    val was = remember { intArrayOf(at, 0) }
    if (was[0] != at) {
        was[1] = if (at > was[0]) 1 else -1
        was[0] = at
    }
    key(at) {
        var from by remember { mutableIntStateOf(if (was[1] == 0) 0 else 1) }
        LaunchedEffect(Unit) { from = 0 }
        val left by animateFloatAsState(from.toFloat(), tween(240), label = "turn")
        val way = remember { was[1] }
        val moved = modifier.fillMaxWidth().graphicsLayer {
            translationX = left * way * 14.dp.toPx()
            alpha = 1 - left
        }
        Column(moved, content = content)
    }
}
