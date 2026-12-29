package io.github.finmoor.kuai.ui

import android.icu.lang.UCharacter
import android.icu.lang.UProperty
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.core.ModBlock
import io.github.finmoor.kuai.core.modBlock
import io.github.finmoor.kuai.core.modColor
import io.github.finmoor.kuai.front.ModNode
import io.github.finmoor.kuai.front.ModPlace
import io.github.finmoor.kuai.front.ModSides
import io.github.finmoor.kuai.front.ModSpan
import io.github.finmoor.kuai.front.ModStyle
import io.github.finmoor.kuai.front.ModTree
import kotlin.math.ceil
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

// 程序的 mod 画的横条、面板（树见 fr_front::mods）。左右按格、上下按行，自己排好画在一张画布上；字用界面字体，只有格子图里的字按格子放
//（同电脑版的 fr-chat/src/chat/mods.rs）。

/** 面板照这么多格宽画（小 mod 照它要的） */
private const val COLUMNS = 48

/** 字最大多大（sp），一格宽、行高是它的几倍，空的一行是行高的几倍 */
private const val TEXT = 13f
private const val CELL = 0.55f
private const val LEADING = 20f / 13f
private const val BLANK = 0.78f

/** 颜色的名字；空的、认不出的是 null。 */
internal fun toneOf(name: String, p: Palette): Color? = when (name) {
    "" -> null
    "muted" -> p.mute
    "border" -> p.f2
    "accent" -> p.act
    "panel" -> p.cur
    "text" -> p.fg
    "ground" -> p.bg
    else -> tones.getOrPut(name to p.dark) {
        modColor(name, p.dark).removePrefix("#").toLongOrNull(16)?.let { Color(0xFF000000 or it) }
    }
}

private val tones = HashMap<Pair<String, Boolean>, Color?>()

/** 方块字怎么画；别的字是 null。 */
private val blocks = HashMap<Int, ModBlock?>()

/** 一个面板：画满给它的宽，字按需要缩小。 */
@Composable
internal fun ModPanel(tree: ModTree, modifier: Modifier = Modifier) = BoxWithConstraints(modifier.fillMaxWidth(), contentAlignment = Alignment.TopCenter) {
    val p = kuai
    val real = LocalDensity.current
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val width = constraints.maxWidth
    val drawn = remember(tree, width, p, real, measurer) {
        val density = Density(real.density, 1f)
        val most = with(real) { TEXT.sp.toPx() }
        // 横屏很宽时格子不跟着撑大
        val cell = min(width.toFloat() / COLUMNS, most * CELL * 1.25f)
        val size = min(most, cell / CELL)
        ModFlow(tree, cell, size, measurer, density, p).stack(cell * COLUMNS)
    }
    ModCanvas(drawn, tree)
}

/** 输入框上方的横条：几个 mod 画了就有几行，放不下的横着滑。 */
@Composable
internal fun ModBand(tree: ModTree) {
    if (tree.roots.isEmpty()) return
    val p = kuai
    val real = LocalDensity.current
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val drawn = remember(tree, p, real, measurer) {
        val density = Density(real.density, 1f)
        val size = with(real) { TEXT.sp.toPx() }
        ModFlow(tree, size * CELL, size, measurer, density, p).stack(null)
    }
    Box(
        Modifier
            .fillMaxWidth()
            .padding(bottom = 8.dp)
            .glass(RoundedCornerShape(18.dp))
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 10.dp),
    ) { ModCanvas(drawn, tree) }
}

/** 终端里的一块画面：一格就是等宽字的一格，多宽照画面。 */
@Composable
internal fun ModScreen(tree: ModTree) {
    val p = kuai
    val real = LocalDensity.current
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val drawn = remember(tree, p, real, measurer) {
        val density = Density(real.density, 1f)
        val size = with(real) { TEXT.sp.toPx() }
        val columns = tree.nodes.maxOfOrNull { (it as? ModNode.Raster)?.columns?.toInt() ?: 0 } ?: 0
        ModFlow(tree, size * CELL, size, measurer, density, p).stack(size * CELL * columns)
    }
    ModCanvas(drawn, tree)
}

@Composable
private fun ModCanvas(drawn: Laid, tree: ModTree) {
    val said = remember(tree) { textOf(tree) }
    val size = with(LocalDensity.current) { Modifier.size(drawn.w.toDp(), drawn.h.toDp()) }
    Canvas(size.semantics { contentDescription = said }) { paint(drawn, 0f, 0f) }
}

/** 读屏念的。 */
private fun textOf(tree: ModTree): String {
    val out = StringBuilder()
    fun walk(at: UInt) {
        when (val node = tree.nodes.getOrNull(at.toInt())) {
            is ModNode.Box -> node.kids.forEach(::walk)
            is ModNode.Text -> node.spans.joinTo(out, "", postfix = " ") { it.text }
            is ModNode.Raster -> node.rows.joinTo(out, "\n") { row -> row.joinToString("") { it.text } }
            is ModNode.Bar -> out.append(node.label).append(' ').append(node.note.ifEmpty { node.fill?.let { "$it%" } ?: "" }).append(' ')
            else -> {}
        }
    }
    tree.roots.forEach(::walk)
    return out.trim().toString()
}

/** 排好的一块：多大，自己画什么，里面的各在哪。 */
private class Laid(val w: Float, var h: Float, val kids: List<Put> = emptyList(), val draw: (DrawScope.(Size) -> Unit)? = null)

private class Put(val x: Float, val y: Float, val laid: Laid)

private fun DrawScope.paint(laid: Laid, x: Float, y: Float) {
    // 落在整的像素上：挨着的方块之间不露缝
    val (left, top) = x.roundToInt().toFloat() to y.roundToInt().toFloat()
    laid.draw?.let { draw ->
        drawContext.transform.translate(left, top)
        draw(Size(laid.w, laid.h))
        drawContext.transform.translate(-left, -top)
    }
    laid.kids.forEach { paint(it.laid, x + it.x, y + it.y) }
}

/** 排一棵树：一格 [cell] 宽，字 [size] 大（像素）。 */
private class ModFlow(
    private val tree: ModTree,
    private val cell: Float,
    private val size: Float,
    private val measurer: TextMeasurer,
    private val density: Density,
    private val p: Palette,
) {
    private val line = (size * LEADING).roundToInt().toFloat()
    private val style = with(density) {
        TextStyle(
            color = p.fg,
            fontSize = size.toSp(),
            fontFeatureSettings = "tnum",
            lineHeight = line.toSp(),
            lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
        )
    }
    private val wides = HashMap<Int, Float>()

    /** 最外面的几个从上到下排：`width` 宽，没给的照内容（不折行、不截断）。 */
    fun stack(width: Float?): Laid {
        val roots = tree.roots.map { it.toInt() }
        val wide = width ?: roots.maxOfOrNull { natural(it) + sides(it) } ?: 0f
        val (kids, high) = column(PLAIN, roots, wide)
        return Laid(wide, high, kids)
    }

    private fun across(cells: UInt) = cell * cells.toInt()

    private fun down(rows: UInt) = line * BLANK * rows.toInt()

    private fun boxOf(at: Int): ModStyle? = (tree.nodes[at] as? ModNode.Box)?.style

    /** 左右外面空的。 */
    private fun sides(at: Int): Float = boxOf(at)?.let { across(it.margin.left) + across(it.margin.right) } ?: 0f

    /** 左右里面空的：有边的，边里再空一格。 */
    private fun inside(style: ModStyle): Float {
        val edge = if (style.border.isEmpty()) 0f else cell * 2
        return across(style.pad.left) + across(style.pad.right) + edge
    }

    /** 不折行时多宽（不带外面空的）。 */
    private fun natural(at: Int): Float = wides.getOrPut(at) {
        when (val node = tree.nodes[at]) {
            is ModNode.Box -> {
                val style = node.style
                style.width?.let { return@getOrPut across(it) }
                val wide = node.kids.map { natural(it.toInt()) + sides(it.toInt()) }
                val content = if (style.column) wide.maxOrNull() ?: 0f else wide.sum() + across(style.gap) * max(0, wide.size - 1)
                content + inside(style)
            }
            is ModNode.Text -> measure(textOf(node.spans), null).size.width.toFloat()
            is ModNode.Raster -> cell * node.columns.toInt()
            is ModNode.Bar -> measure(AnnotatedString(node.label + " " + said(node)), null).size.width.toFloat()
        }
    }

    private fun measure(text: AnnotatedString, width: Float?, cut: Boolean = false): TextLayoutResult = measurer.measure(
        text,
        style,
        overflow = if (cut) TextOverflow.Ellipsis else TextOverflow.Clip,
        softWrap = width != null && !cut,
        maxLines = if (cut) 1 else Int.MAX_VALUE,
        constraints = if (width == null) Constraints() else Constraints(maxWidth = max(0, ceil(width).toInt())),
        density = density,
    )

    private fun textOf(spans: List<ModSpan>): AnnotatedString = buildAnnotatedString {
        // 全是方块、框线的：各行要对齐
        val face = if (spans.all { it.text.all(::isShape) }) FontFamily.Monospace else null
        for (span in spans) {
            val own = toneOf(span.color, p)
            val color = if (!span.dim) own else own?.copy(alpha = 0.75f) ?: p.mute
            val lines = listOfNotNull(TextDecoration.Underline.takeIf { span.underline }, TextDecoration.LineThrough.takeIf { span.strike })
            withStyle(
                SpanStyle(
                    color = color ?: Color.Unspecified,
                    background = toneOf(span.back, p) ?: Color.Unspecified,
                    fontWeight = if (span.bold) FontWeight.SemiBold else null,
                    fontStyle = if (span.italic) FontStyle.Italic else null,
                    fontFamily = face,
                    textDecoration = if (lines.isEmpty()) null else TextDecoration.combine(lines),
                ),
            ) { append(span.text) }
        }
    }

    private fun lay(at: Int, wide: Float): Laid = when (val node = tree.nodes[at]) {
        is ModNode.Box -> box(node, wide)
        is ModNode.Text -> {
            val drawn = measure(textOf(node.spans), wide, node.cut)
            Laid(wide, drawn.size.height.toFloat()) { drawText(drawn) }
        }
        is ModNode.Raster -> raster(node, wide)
        is ModNode.Bar -> bar(node, wide)
    }

    private fun box(node: ModNode.Box, wide: Float): Laid {
        val style = node.style
        val edge = if (style.border.isEmpty()) 0f else cell
        val left = across(style.pad.left) + edge
        val rim = if (style.border.isEmpty()) 0f else 1.dp.px()
        val top = down(style.pad.top) + rim
        val bottom = down(style.pad.bottom) + rim
        val room = max(0f, wide - inside(style))
        val asked = style.height?.let { line * it.toInt() } ?: 0f
        val kids = node.kids.map { it.toInt() }
        val (put, high) = if (style.column) column(style, kids, room, asked - top - bottom) else rows(style, kids, room, asked - top - bottom)
        val (back, border) = toneOf(style.back, p) to toneOf(style.border, p)
        val draw: (DrawScope.(Size) -> Unit)? = if (back == null && border == null) null else ({ size ->
            val round = CornerRadius(if (border == null) 0f else 6.dp.toPx())
            if (back != null) drawRoundRect(back, size = size, cornerRadius = round)
            if (border != null) {
                val half = rim / 2
                drawRoundRect(border, Offset(half, half), Size(size.width - rim, size.height - rim), round, Stroke(rim))
            }
        })
        return Laid(wide, high + top + bottom, put.map { Put(it.x + left, it.y + top, it.laid) }, draw)
    }

    private fun Dp.px() = with(density) { toPx() }

    /** 竖着排：里面 `room` 宽，至少 `tall` 高。 */
    private fun column(style: ModStyle, kids: List<Int>, room: Float, tall: Float = 0f): Pair<List<Put>, Float> {
        val gap = down(style.gap)
        val laid = kids.map { kid ->
            val own = boxOf(kid)
            val free = max(0f, room - sides(kid))
            val wide = when {
                own?.width != null -> min(natural(kid), free)
                own?.share != null -> basis(kid, free)
                style.align == ModPlace.CENTER || style.align == ModPlace.END -> min(natural(kid), free)
                else -> free
            }
            lay(kid, wide)
        }
        val content = kids.indices.sumOf { (laid[it].h + rise(kids[it])).toDouble() }.toFloat() + gap * max(0, kids.size - 1)
        val high = max(content, tall)
        val (start, between) = spread(style.justify, high - content, kids.size)
        var y = start
        val put = kids.mapIndexed { i, kid ->
            val margin = boxOf(kid)?.margin ?: NO_SIDES
            val spare = room - laid[i].w - sides(kid)
            val x = across(margin.left) + when (style.align) {
                ModPlace.CENTER -> spare / 2
                ModPlace.END -> spare
                else -> 0f
            }
            val at = Put(x, y + down(margin.top), laid[i])
            y += laid[i].h + rise(kid) + gap + between
            at
        }
        return put to high
    }

    /** 上下外面空的。 */
    private fun rise(at: Int): Float = boxOf(at)?.let { down(it.margin.top) + down(it.margin.bottom) } ?: 0f

    /** 横着排：能换行的放不下就换。 */
    private fun rows(style: ModStyle, kids: List<Int>, room: Float, tall: Float): Pair<List<Put>, Float> {
        val gap = across(style.gap)
        val lines = ArrayList<List<Int>>()
        if (style.wrap) {
            var now = ArrayList<Int>()
            var used = 0f
            for (kid in kids) {
                val wide = basis(kid, room) + sides(kid)
                if (now.isNotEmpty() && used + gap + wide > room + 1) {
                    lines += now
                    now = ArrayList()
                    used = 0f
                }
                used += wide + if (now.isEmpty()) 0f else gap
                now += kid
            }
            if (now.isNotEmpty()) lines += now
        } else {
            lines += kids
        }
        val put = ArrayList<Put>()
        var y = 0f
        for (row in lines) {
            val wide = share(row, room, gap)
            val laid = row.mapIndexed { i, kid -> lay(kid, wide[i]) }
            val high = max(row.indices.maxOfOrNull { laid[it].h + rise(row[it]) } ?: 0f, if (lines.size == 1) tall else 0f)
            val spare = room - row.indices.sumOf { (wide[it] + sides(row[it])).toDouble() }.toFloat() - gap * max(0, row.size - 1)
            val (start, between) = spread(style.justify, spare, row.size)
            var x = start
            row.forEachIndexed { i, kid ->
                val margin = boxOf(kid)?.margin ?: NO_SIDES
                val one = laid[i]
                // 没说靠哪的撑满：底色、边和旁边的一样高
                if (style.align == ModPlace.START && boxOf(kid) != null) one.h = max(one.h, high - rise(kid))
                val low = high - one.h - rise(kid)
                val drop = when (style.align) {
                    ModPlace.CENTER -> low / 2
                    ModPlace.END -> low
                    else -> 0f
                }
                put += Put(x + across(margin.left), y + down(margin.top) + drop, one)
                x += wide[i] + sides(kid) + gap + between
            }
            y += high
        }
        return put to max(y, tall)
    }

    /** 横着排时先要多宽。 */
    private fun basis(kid: Int, room: Float): Float = boxOf(kid)?.share?.let { room * it.toInt() / 100 } ?: natural(kid)

    /** 一行里各多宽：空着的照 `grow` 分，放不下的一起变窄（`firm` 的不变）。 */
    private fun share(row: List<Int>, room: Float, gap: Float): List<Float> {
        val base = row.map { basis(it, room) }
        val free = room - base.sum() - row.sumOf { sides(it).toDouble() }.toFloat() - gap * max(0, row.size - 1)
        // 差不到一个像素的是取整差的
        if (free > -1 && free < 1) return base
        if (free > 0) {
            val grow = row.map { boxOf(it)?.grow?.toInt() ?: if (tree.nodes[it] is ModNode.Text) 0 else 1 }
            val total = grow.sum()
            return if (total == 0) base else base.mapIndexed { i, wide -> wide + free * grow[i] / total }
        }
        val soft = row.map { boxOf(it)?.firm != true }
        val total = base.filterIndexed { i, _ -> soft[i] }.sum()
        return if (total <= 0) base else base.mapIndexed { i, wide -> if (soft[i]) max(0f, wide + free * wide / total) else wide }
    }

    /** 空着的 `spare` 怎么分：头一个前面空多少，各个之间另加多少。 */
    private fun spread(place: ModPlace, spare: Float, count: Int): Pair<Float, Float> = when {
        spare <= 0 || count == 0 -> 0f to 0f
        place == ModPlace.CENTER -> spare / 2 to 0f
        place == ModPlace.END -> spare to 0f
        place == ModPlace.BETWEEN -> 0f to if (count > 1) spare / (count - 1) else 0f
        place == ModPlace.AROUND -> spare / count / 2 to spare / count
        else -> 0f to 0f
    }

    /** 一格一格的图：方块字画成矩形，别的一个词一个词照字画。 */
    private fun raster(node: ModNode.Raster, wide: Float): Laid {
        val step = wide / max(1, node.columns.toInt())
        val fills = ArrayList<Triple<Offset, Size, Color>>()
        val words = ArrayList<Pair<Offset, TextLayoutResult>>()
        node.rows.forEachIndexed { row, spans ->
            val top = line * row
            var col = 0
            fun edge(col: Int) = (step * col).roundToInt().toFloat()
            fun fill(from: Int, to: Int, down: Float, high: Float, color: Color) {
                val y = (top + line * down).roundToInt()
                fills += Triple(Offset(edge(from), y.toFloat()), Size(edge(to) - edge(from), (top + line * (down + high)).roundToInt() - y.toFloat()), color)
            }
            for (span in spans) {
                val color = toneOf(span.color, p) ?: p.fg
                val glyphs = span.text.codePoints().toArray()
                toneOf(span.back, p)?.let { fill(col, col + glyphs.sumOf(::cellsOf), 0f, 1f, it) }
                var i = 0
                while (i < glyphs.size) {
                    val glyph = glyphs[i]
                    val block = blocks.getOrPut(glyph) { modBlock(String(Character.toChars(glyph))) }
                    var to = i + 1
                    when {
                        block != null -> {
                            while (to < glyphs.size && glyphs[to] == glyph) to++
                            fill(col, col + to - i, block.top.toInt() / 1000f, block.high.toInt() / 1000f, color)
                            col += to - i
                        }
                        glyph == ' '.code -> col++
                        else -> {
                            while (to < glyphs.size && glyphs[to] != ' '.code && blocks.getOrPut(glyphs[to]) { modBlock(String(Character.toChars(glyphs[to]))) } == null) to++
                            val word = String(glyphs, i, to - i)
                            val cells = (i until to).sumOf { cellsOf(glyphs[it]) }
                            words += Offset(step * col, top) to inCells(word, color, step * cells)
                            col += cells
                        }
                    }
                    i = to
                }
            }
        }
        return Laid(wide, line * node.rows.size) {
            fills.forEach { (at, size, color) -> drawRect(color, at, size) }
            words.forEach { (at, text) -> drawText(text, topLeft = at) }
        }
    }

    /** 格子图里的字：等宽字，比格子宽的缩小。 */
    private fun inCells(word: String, color: Color, room: Float): TextLayoutResult {
        fun of(size: Float) = measure(AnnotatedString(word, SpanStyle(color = color, fontFamily = FontFamily.Monospace, fontSize = with(density) { size.toSp() })), null)
        val usual = of(size)
        return if (usual.size.width <= room + 1) usual else of(size * room / usual.size.width)
    }

    private fun said(node: ModNode.Bar): String = node.note.ifEmpty { node.fill?.let { "$it%" } ?: "" }

    /** 进度条：字在上，条在下；不知道什么时候完的是淡淡的一整条。 */
    private fun bar(node: ModNode.Bar, wide: Float): Laid {
        val note = measure(AnnotatedString(said(node), SpanStyle(color = p.mute)), null)
        val label = measure(AnnotatedString(node.label), max(0f, wide - note.size.width - cell), cut = true)
        val top = if (node.label.isEmpty() && said(node).isEmpty()) 0f else line + 3.dp.px()
        val thick = 4.dp.px()
        val color = toneOf(node.color, p) ?: p.pri
        val part = (node.fill?.toInt() ?: 100).coerceIn(0, 100) / 100f
        return Laid(wide, top + thick) { size ->
            drawText(label)
            drawText(note, topLeft = Offset(size.width - note.size.width, 0f))
            val round = CornerRadius(thick / 2)
            drawRoundRect(p.rail, Offset(0f, top), Size(size.width, thick), round)
            if (part > 0) drawRoundRect(if (node.fill == null) color.copy(alpha = 0.4f) else color, Offset(0f, top), Size(max(size.width * part, thick), thick), round)
        }
    }
}

private val NO_SIDES = ModSides(0u, 0u, 0u, 0u)

/** 从上往下排，别的都没有 */
private val PLAIN = ModStyle(true, false, 0u, null, null, null, 0u, false, ModPlace.START, ModPlace.START, NO_SIDES, NO_SIDES, "", "")

/** 方块、框线、点阵和空格。 */
private fun isShape(glyph: Char): Boolean = glyph.isWhitespace() || glyph in '\u2500'..'\u25ff' || glyph in '\u2800'..'\u28ff'

/** 一个字占几格：中文、全角的两格。 */
private fun cellsOf(glyph: Int): Int = when (UCharacter.getIntPropertyValue(glyph, UProperty.EAST_ASIAN_WIDTH)) {
    UCharacter.EastAsianWidth.WIDE, UCharacter.EastAsianWidth.FULLWIDTH -> 2
    else -> 1
}
