package io.github.finmoor.kuai.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.rememberScrollableState
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.core.CellLook
import io.github.finmoor.kuai.core.CellMerge
import io.github.finmoor.kuai.core.CellValign
import io.github.finmoor.kuai.core.MdAlign
import io.github.finmoor.kuai.core.SheetLook
import io.github.finmoor.kuai.core.SheetView
import io.github.finmoor.kuai.core.cellIsNumber
import io.github.finmoor.kuai.core.readableColor

/** 没写高度的一行、没写宽度的一列的上下限（文件里的像素，一个画成 1sp） */
private const val ROW = 26f
private const val WIDTH_MIN = 48f
private const val WIDTH_MAX = 260f

/** 长文字最多往右伸过这么多个空格子 */
private const val REACH = 20
private const val ZOOM_MIN = 0.4f
private const val ZOOM_MAX = 3f

/** 各行、各列在哪（像素，没缩放的）：`edges[i]` 是第 i 个从哪开始，最后一个是总长。隐藏的长度是 0。 */
private class Axis(val edges: FloatArray) {
    val count = edges.size - 1
    val total = edges.last()
    fun size(at: Int) = edges[at + 1] - edges[at]

    /** `pos` 落在第几个；隐藏的不会是它。 */
    fun at(pos: Float): Int {
        var (low, high) = 0 to count - 1
        while (low < high) {
            val middle = (low + high + 1) / 2
            if (edges[middle] <= pos) low = middle else high = middle - 1
        }
        // 末尾几个都隐藏时
        while (low > 0 && size(low) <= 0f) low--
        return low.coerceAtLeast(0)
    }

    companion object {
        fun of(count: Int, size: (Int) -> Float) = Axis(FloatArray(count + 1).also { for (i in 0 until count) it[i + 1] = it[i] + size(i) })
    }
}

/**
 * 照文件里的样子画的一张表（Excel）：底色、对齐、合并、列宽行高、冻结、隐藏。整张画在一块画布上，只画看得见的格子。单指
 * 滚动，双指缩放；点一格选中，底部写出它的全文，再点一次收起。
 */
@Composable
internal fun LookTable(sheet: SheetView, look: SheetLook, below: Dp) {
    val p = kuai
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer(400)
    val unit = with(density) { 1.sp.toPx() }
    val rows = look.height.toInt()
    val cols = sheet.columns.size
    val base = TextStyle(fontSize = 12.5.sp, color = p.fg)
    val dim = TextStyle(fontSize = 11.sp, color = p.dim)
    val down = remember(sheet, unit) {
        val hidden = look.hiddenRows.toSet()
        Axis.of(rows) { at -> if (at.toUInt() in hidden) 0f else (look.heights.getOrNull(at)?.toFloat()?.takeIf { it > 0 } ?: ROW) * unit }
    }
    val across = remember(sheet, unit) {
        val hidden = look.hiddenCols.toSet()
        Axis.of(cols) { at ->
            val set = look.widths.getOrNull(at)?.toFloat() ?: 0f
            when {
                at.toUInt() in hidden -> 0f
                set > 0 -> set * unit
                else -> (measurer.measure(oneLine(sheet.columns[at].widest), base).size.width + 14 * unit).coerceIn(WIDTH_MIN * unit, WIDTH_MAX * unit)
            }
        }
    }
    val head = 26 * unit
    val lead = remember(sheet, unit) { measurer.measure(rows.toString(), dim).size.width + 14 * unit }
    // 每一格归哪一块合并的格子：第几个加一，0 是没合并
    val owner = remember(sheet) {
        IntArray(rows * cols).also { out ->
            look.merges.forEachIndexed { index, one ->
                for (row in one.row.toInt() until minOf(rows, (one.row + one.rows).toInt())) {
                    for (col in one.col.toInt() until minOf(cols, (one.col + one.cols).toInt())) out[row * cols + col] = index + 1
                }
            }
        }
    }
    val dress = remember(sheet, p) { look.styles.map { Dress(it, p) } }
    var zoom by remember { mutableFloatStateOf(1f) }
    var left by remember { mutableFloatStateOf(0f) }
    var top by remember { mutableFloatStateOf(0f) }
    var picked by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    fun text(row: Int, col: Int) = sheet.rows.getOrNull(row)?.getOrNull(col).orEmpty()

    Column(Modifier.fillMaxSize()) {
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth().clipToBounds()) {
            // 都按没缩放的算：看得见的有多宽多高
            fun wide(scale: Float) = with(density) { maxWidth.toPx() } / scale
            fun high(scale: Float) = with(density) { maxHeight.toPx() } / scale
            // 冻结的占掉大半个屏幕就不冻结
            fun frozen(axis: Axis, want: Int, room: Float) = want.coerceAtMost(axis.count).takeIf { it > 0 && axis.edges[it] <= room * 0.6f } ?: 0
            val rowsOn = frozen(down, look.freezeRows.toInt(), high(zoom) - head)
            val colsOn = frozen(across, look.freezeCols.toInt(), wide(zoom) - lead)
            fun most(axis: Axis, room: Float) = (axis.total - room).coerceAtLeast(0f)
            fun mostLeft(scale: Float) = most(across, wide(scale) - lead)
            fun mostTop(scale: Float) = (down.total + with(density) { (if (picked == null) below else 12.dp).toPx() } / scale - (high(scale) - head)).coerceAtLeast(0f)
            left = left.coerceIn(0f, mostLeft(zoom))
            top = top.coerceIn(0f, mostTop(zoom))
            val sideways = rememberScrollableState { delta ->
                val to = (left - delta / zoom).coerceIn(0f, mostLeft(zoom))
                ((left - to) * zoom).also { left = to }
            }
            val upright = rememberScrollableState { delta ->
                val to = (top - delta / zoom).coerceIn(0f, mostTop(zoom))
                ((top - to) * zoom).also { top = to }
            }
            Canvas(
                Modifier
                    .fillMaxSize()
                    // 画布里的字读屏看不到：把看得见的格子念出来
                    .semantics {
                        val (first, last) = down.at(top + down.edges[rowsOn]) to down.at(top + high(zoom) - head)
                        contentDescription = ((0 until rowsOn) + (first..last)).distinct().filter { it < sheet.rows.size }
                            .joinToString("\n") { row -> sheet.rows[row].filter { it.isNotEmpty() }.joinToString(" ") { oneLine(it) } }
                    }
                    .scrollable(upright, Orientation.Vertical)
                    .scrollable(sideways, Orientation.Horizontal)
                    .pointerInput(sheet) {
                        awaitEachGesture {
                            awaitFirstDown(requireUnconsumed = false)
                            do {
                                val event = awaitPointerEvent()
                                if (event.changes.count { it.pressed } >= 2) {
                                    val at = event.calculateCentroid()
                                    val next = (zoom * event.calculateZoom()).coerceIn(ZOOM_MIN, ZOOM_MAX)
                                    if (at != Offset.Unspecified) {
                                        val pan = event.calculatePan()
                                        // 手指底下的那一点不动
                                        val (x, y) = (left + at.x / zoom) to (top + at.y / zoom)
                                        zoom = next
                                        left = (x - (at.x + pan.x) / next).coerceIn(0f, mostLeft(next))
                                        top = (y - (at.y + pan.y) / next).coerceIn(0f, mostTop(next))
                                    }
                                    event.changes.forEach { if (it.positionChanged()) it.consume() }
                                }
                            } while (event.changes.any { it.pressed })
                        }
                    }
                    .pointerInput(sheet, rowsOn, colsOn) {
                        detectTapGestures { at ->
                            val (x, y) = (at.x / zoom - lead) to (at.y / zoom - head)
                            if (x < 0 || y < 0) return@detectTapGestures
                            val col = across.at(if (x < across.edges[colsOn]) x else x + left)
                            val pos = if (y < down.edges[rowsOn]) y else y + top
                            if (pos > down.total || rows == 0) {
                                picked = null
                                return@detectTapGestures
                            }
                            val row = down.at(pos)
                            // 合并的算左上角那一格
                            val one = look.merges.getOrNull(owner[row * cols + col] - 1)
                            val to = if (one == null) row to col else one.row.toInt() to one.col.toInt()
                            picked = to.takeIf { it != picked }
                        }
                    },
            ) {
                val drawn = Drawn(this, sheet, look, down, across, owner, dress, measurer, base, p, unit, picked, ::text)
                withTransform({ scale(zoom, zoom, Offset.Zero) }) {
                    val (w, h) = size.width / zoom to size.height / zoom
                    val (x, y) = lead + across.edges[colsOn] to head + down.edges[rowsOn]
                    val (right, bottom) = minOf(w, lead + across.total - left) to minOf(h, head + down.total - top)
                    // 内容、冻结的几行、冻结的几列、都冻结的
                    drawn.pane(Rect(x, y, right, bottom), left - lead, top - head, rowsOn until rows, colsOn until cols)
                    drawn.pane(Rect(x, head, right, y), left - lead, -head, 0 until rowsOn, colsOn until cols)
                    drawn.pane(Rect(lead, y, x, bottom), -lead, top - head, rowsOn until rows, 0 until colsOn)
                    drawn.pane(Rect(lead, head, x, y), -lead, -head, 0 until rowsOn, 0 until colsOn)
                    // 列名、行号
                    drawn.names(Rect(x, 0f, right, head), true, left - lead, colsOn until cols, dim)
                    drawn.names(Rect(lead, 0f, x, head), true, -lead, 0 until colsOn, dim)
                    drawn.names(Rect(0f, y, lead, bottom), false, top - head, rowsOn until rows, dim)
                    drawn.names(Rect(0f, head, lead, y), false, -head, 0 until rowsOn, dim)
                    drawRect(p.bg, Offset.Zero, Size(lead, head))
                    if (rowsOn > 0) drawLine(p.dim, Offset(0f, y), Offset(right, y), unit)
                    if (colsOn > 0) drawLine(p.dim, Offset(x, 0f), Offset(x, bottom), unit)
                }
            }
        }
        val cell = picked
        val value = cell?.let { text(it.first, it.second) }.orEmpty()
        if (cell != null && value.isNotEmpty()) CellPanel(sheet.columns[cell.second].name + (cell.first + 1), value, Modifier.padding(bottom = below))
    }
    if (sheet.tail.isNotEmpty() && sheet.rows.isEmpty()) Text(sheet.tail, color = p.mute, fontSize = 13.sp, modifier = Modifier.padding(16.dp))
}

/** 一种格子画成什么样。没有底色的字色照界面的底色调到看得清，有底色没写字色的画黑字。 */
private class Dress(val look: CellLook, p: Palette) {
    val fill: Color? = look.fill.takeIf { it.isNotEmpty() }?.let(::colorOf)
    private val ink = when {
        look.color.isEmpty() -> if (fill != null) Color.Black else p.fg
        fill != null -> colorOf(look.color)
        else -> colorOf(readableColor(look.color, hex(p.bg), hex(p.fg)))
    } ?: p.fg

    fun style(base: TextStyle) = base.copy(
        color = ink,
        fontSize = if (look.size > 0u) base.fontSize * (look.size.toInt() / 100f) else base.fontSize,
        fontWeight = if (look.bold) FontWeight.SemiBold else FontWeight.Normal,
        fontStyle = if (look.italic) FontStyle.Italic else FontStyle.Normal,
        textDecoration = TextDecoration.combine(listOfNotNull(TextDecoration.Underline.takeIf { look.underline }, TextDecoration.LineThrough.takeIf { look.strike })),
        textAlign = when (look.align) {
            MdAlign.CENTER -> TextAlign.Center
            MdAlign.RIGHT -> TextAlign.End
            else -> TextAlign.Start
        },
    )
}

private fun hex(color: Color) = "#%06x".format(color.toArgb() and 0xFFFFFF)

private fun colorOf(hex: String): Color? = hex.removePrefix("#").toIntOrNull(16)?.let { Color(it or 0xFF000000.toInt()) }

/** 画一张表的几块。坐标是没缩放的像素。 */
private class Drawn(
    private val scope: DrawScope,
    private val sheet: SheetView,
    private val look: SheetLook,
    private val down: Axis,
    private val across: Axis,
    private val owner: IntArray,
    private val dress: List<Dress>,
    private val measurer: TextMeasurer,
    private val base: TextStyle,
    private val p: Palette,
    private val unit: Float,
    private val picked: Pair<Int, Int>?,
    private val text: (Int, Int) -> String,
) {
    private val cols = across.count

    private fun dressOf(row: Int, col: Int) = dress.getOrNull((look.cells.getOrNull(row)?.getOrNull(col)?.toInt() ?: 0) - 1)
    private fun merged(row: Int, col: Int) = owner[row * cols + col] != 0
    private fun blank(row: Int, col: Int) = !merged(row, col) && text(row, col).isEmpty()

    /** 一块：`dx`、`dy` 是格子的坐标减去它画在哪。 */
    fun pane(frame: Rect, dx: Float, dy: Float, rows: IntRange, columns: IntRange) = with(scope) {
        if (frame.width <= 0 || frame.height <= 0 || rows.isEmpty() || columns.isEmpty()) return@with
        val first = maxOf(rows.first, down.at(frame.top + dy))
        val last = minOf(rows.last, down.at(frame.bottom + dy))
        val from = maxOf(columns.first, across.at(frame.left + dx))
        val to = minOf(columns.last, across.at(frame.right + dx))
        clipRect(frame.left, frame.top, frame.right, frame.bottom) {
            for (row in first..last) if (down.size(row) > 0) down.edges[row + 1].let { y -> drawLine(p.line, Offset(frame.left, y - dy), Offset(frame.right, y - dy), unit) }
            for (col in from..to) if (across.size(col) > 0) across.edges[col + 1].let { x -> drawLine(p.line, Offset(x - dx, frame.top), Offset(x - dx, frame.bottom), unit) }
            for (row in first..last) {
                if (down.size(row) <= 0) continue
                // 左边看不见的长文字可能伸进来
                var start = from
                if (blank(row, from)) {
                    val near = (from - 1 downTo maxOf(columns.first, from - REACH)).firstOrNull { !blank(row, it) }
                    if (near != null && !merged(row, near)) start = near
                }
                for (col in start..to) {
                    if (across.size(col) <= 0 || merged(row, col)) continue
                    cell(row, col, Rect(across.edges[col] - dx, down.edges[row] - dy, across.edges[col + 1] - dx, down.edges[row + 1] - dy), columns.last)
                }
            }
            for (one in look.merges) {
                val area = areaOf(one)
                if (area.first > last || area.last < first || one.col.toInt() > to || (one.col + one.cols).toInt() <= from) continue
                val box = Rect(
                    across.edges[one.col.toInt()] - dx,
                    down.edges[one.row.toInt()] - dy,
                    across.edges[minOf(cols, (one.col + one.cols).toInt())] - dx,
                    down.edges[area.last + 1] - dy,
                )
                if (box.width <= 0 || box.height <= 0) continue
                drawRect(p.bg, box.topLeft, box.size)
                drawRect(p.line, box.topLeft, box.size, style = Stroke(unit))
                cell(one.row.toInt(), one.col.toInt(), box, one.col.toInt())
            }
        }
    }

    private fun areaOf(one: CellMerge) = one.row.toInt() until minOf(down.count, (one.row + one.rows).toInt())

    private fun cell(row: Int, col: Int, box: Rect, end: Int) = with(scope) {
        val dressed = dressOf(row, col)
        dressed?.fill?.let { drawRect(it, box.topLeft, box.size) }
        val value = text(row, col)
        if (value.isNotEmpty()) {
            val look = dressed?.look
            val plain = look == null
            val number = plain && cellIsNumber(value)
            val style = dressed?.style(base) ?: base.copy(textAlign = if (number) TextAlign.End else TextAlign.Start)
            val start = look?.align == null || look.align == MdAlign.LEFT
            val indent = (look?.indent?.toInt() ?: 0) * 9 * unit
            // 放不下的字往右边的空格子里伸
            var right = box.right
            if (look?.wrap != true && start && !number && !merged(row, col)) {
                var next = col + 1
                while (next <= minOf(end, col + REACH) && blank(row, next)) right += across.size(next++)
            }
            val pad = 5 * unit
            val room = (right - box.left - pad * 2 - indent).coerceAtLeast(1f)
            val wrap = look?.wrap == true
            val laid = measurer.measure(
                if (wrap) value.take(1000) else oneLine(value),
                style,
                overflow = TextOverflow.Ellipsis,
                softWrap = wrap,
                maxLines = if (wrap) 50 else 1,
                constraints = Constraints(minWidth = if (start && !number) 0 else room.toInt(), maxWidth = room.toInt()),
            )
            val top = when (look?.valign) {
                CellValign.TOP -> box.top + 2 * unit
                CellValign.MIDDLE -> box.top + (box.height - laid.size.height) / 2
                null -> box.bottom - laid.size.height - 3 * unit
            }
            val x = box.left + pad + if (look?.align == MdAlign.RIGHT) 0f else indent
            clipRect(box.left, box.top, maxOf(box.right, right), box.bottom) { drawText(laid, topLeft = Offset(x, maxOf(top, box.top))) }
        }
        if (picked == row to col) drawRect(p.pri, box.topLeft, box.size, style = Stroke(2.5f * unit))
    }

    /** 列名（`sideways`）或行号的一段。 */
    fun names(frame: Rect, sideways: Boolean, gone: Float, range: IntRange, style: TextStyle) = with(scope) {
        if (frame.width <= 0 || frame.height <= 0 || range.isEmpty()) return@with
        val axis = if (sideways) across else down
        val (near, far) = if (sideways) frame.left to frame.right else frame.top to frame.bottom
        clipRect(frame.left, frame.top, frame.right, frame.bottom) {
            drawRect(p.bg, frame.topLeft, frame.size)
            for (at in maxOf(range.first, axis.at(near + gone))..minOf(range.last, axis.at(far + gone))) {
                if (axis.size(at) <= 0) continue
                val from = axis.edges[at] - gone
                val to = axis.edges[at + 1] - gone
                val box = if (sideways) Rect(from, frame.top, to, frame.bottom) else Rect(frame.left, from, frame.right, to)
                if (picked != null && at == (if (sideways) picked.second else picked.first)) drawRect(p.sel, box.topLeft, box.size)
                if (sideways) drawLine(p.line, Offset(to, frame.top), Offset(to, frame.bottom), unit) else drawLine(p.line, Offset(frame.left, to), Offset(frame.right, to), unit)
                val laid = measurer.measure(if (sideways) sheet.columns[at].name else (at + 1).toString(), if (sideways) style else style.copy(fontFamily = FontFamily.Monospace))
                val x = if (sideways) box.center.x - laid.size.width / 2 else box.right - laid.size.width - 6 * unit
                drawText(laid, topLeft = Offset(x, box.center.y - laid.size.height / 2))
            }
            if (sideways) drawLine(p.line, Offset(frame.left, frame.bottom), Offset(frame.right, frame.bottom), unit) else drawLine(p.line, Offset(frame.right, frame.top), Offset(frame.right, frame.bottom), unit)
        }
    }
}
