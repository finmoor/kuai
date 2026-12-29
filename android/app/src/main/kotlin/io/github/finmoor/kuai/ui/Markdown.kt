package io.github.finmoor.kuai.ui

import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import io.github.finmoor.kuai.core.MdAlign
import io.github.finmoor.kuai.core.MdBlock
import io.github.finmoor.kuai.core.MdKind
import io.github.finmoor.kuai.core.MdSpan
import io.github.finmoor.kuai.core.parseMarkdown

/** 对话里的 Markdown 原文排成块（核心的 `parseMarkdown`），按原文记着：逐字输出时只有最后一条在变。 */
private val parsed = object : LinkedHashMap<String, List<MdBlock>>(64, 0.75f, true) {
    override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, List<MdBlock>>?) = size > 400
}

/** 正文的行高是字号的几倍 */
private const val LEADING = 1.5f

fun mdBlocks(md: String): List<MdBlock> = synchronized(parsed) { parsed.getOrPut(md) { parseMarkdown(md) } }

/** 对话里给的 Markdown 原文（回答、计划、步骤里的说明）。 */
@Composable
fun Markdown(md: String, color: Color = kuai.fg, size: TextUnit = 16.5.sp, modifier: Modifier = Modifier) {
    val blocks = remember(md) { mdBlocks(md) }
    Markdown(blocks, color, size, modifier)
}

/** 核心拆好的 Markdown（fr-mobile 的 md.rs）：段落、标题、列表、引用、代码块、分隔线、表格。整段可选中文字。`onHead`：
 * 第几块的标题排在哪（大纲用）。 */
@Composable
fun Markdown(
    blocks: List<MdBlock>,
    color: Color = kuai.fg,
    size: TextUnit = 16.5.sp,
    modifier: Modifier = Modifier,
    onHead: ((Int, LayoutCoordinates) -> Unit)? = null,
) {
    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val mark = LocalFindMark.current
            var skip = 0
            for ((at, block) in blocks.withIndex()) {
                CompositionLocalProvider(LocalFindMark provides mark?.after(skip)) {
                    if (onHead != null && block.kind == MdKind.HEADING) {
                        Box(Modifier.onPlaced { onHead(at, it) }) { MdBlockView(block, color, size) }
                    } else {
                        MdBlockView(block, color, size)
                    }
                }
                skip += pieceCount(block)
            }
        }
    }
}

/** 对话列表里回答的一块，单独一项（见 Chat.kt 的 `Entry`）：这一块里可选中文字。 */
@Composable
fun SelectableBlock(block: MdBlock, modifier: Modifier = Modifier, size: TextUnit = 16.5.sp) {
    SelectionContainer(modifier) { MdBlockView(block, size = size) }
}

/** 一块：段落、标题、列表项、引用、代码块、分隔线、表格、图片。 */
@Composable
fun MdBlockView(block: MdBlock, color: Color = kuai.fg, size: TextUnit = 16.5.sp) {
    val p = kuai
    when (block.kind) {
        MdKind.PARAGRAPH -> SpanText(block.spans, color = color, fontSize = size, lineHeight = size * LEADING)
        MdKind.HEADING -> {
            val scale = when (block.level.toInt()) {
                1 -> 1.3f
                2 -> 1.18f
                else -> 1.06f
            }
            SpanText(
                block.spans,
                color = color,
                fontSize = size * scale,
                fontWeight = FontWeight.SemiBold,
                lineHeight = size * scale * 1.4f,
                modifier = Modifier.padding(top = 4.dp),
            )
        }
        MdKind.ITEM -> Row(Modifier.padding(start = (block.level.toInt() * 18).dp)) {
            Text(
                block.marker,
                color = p.mute,
                fontSize = size,
                lineHeight = size * LEADING,
                modifier = Modifier.widthIn(min = 18.dp).padding(end = 6.dp),
            )
            SpanText(block.spans, color = color, fontSize = size, lineHeight = size * LEADING)
        }
        // 左边的竖线画在文字底下，不用固有高度量两遍
        MdKind.QUOTE -> {
            val line = p.line
            SpanText(
                block.spans,
                color = p.mute,
                fontSize = size,
                lineHeight = size * LEADING,
                modifier = Modifier
                    .drawBehind {
                        drawRoundRect(line, size = Size(3.dp.toPx(), this.size.height), cornerRadius = CornerRadius(2.dp.toPx()))
                    }
                    .padding(start = 13.dp),
            )
        }
        MdKind.CODE -> CodeBox(block.code, copy = true)
        MdKind.RULE -> Box(Modifier.fillMaxWidth().padding(vertical = 4.dp).height(1.dp).background(p.line))
        MdKind.TABLE -> MdTable(block, color, size)
        // 查看页画出图片，对话里写成链接
        MdKind.IMAGE -> LocalMdImage.current?.invoke(block) ?: ImageLink(block)
    }
}

/**
 * 表格：第一行是表头，每行下面一条线。列宽照内容，铺满可用宽度。放不下时只折长的列（内容比
 * [TABLE_SHORT] 宽的），短的不折；这样还放不下就横着滑，长的列最宽占可用宽度的六成。
 */
@Composable
private fun MdTable(block: MdBlock, color: Color, size: TextUnit) {
    val p = kuai
    val cols = block.aligns.size
    val rows = block.rows.size
    if (cols == 0 || rows == 0) return
    val numbers = LocalTextStyle.current.copy(fontFeatureSettings = "tnum")
    Layout(
        content = {
            block.rows.forEachIndexed { r, row ->
                row.forEachIndexed { c, cell ->
                    val head = r == 0
                    val font = if (head) size * 0.87f else size * 0.97f
                    SpanText(
                        cell,
                        piece = r * cols + c,
                        color = if (head) p.mute else color,
                        fontSize = font,
                        fontWeight = if (head) FontWeight.Medium else null,
                        lineHeight = font * 1.5f,
                        textAlign = when (block.aligns[c]) {
                            MdAlign.CENTER -> TextAlign.Center
                            MdAlign.RIGHT -> TextAlign.End
                            MdAlign.LEFT -> TextAlign.Start
                        },
                        style = numbers,
                        modifier = Modifier.padding(top = 8.dp, bottom = 8.dp, end = 12.dp),
                    )
                }
            }
            repeat(rows) { Box(Modifier.background(p.line)) }
        },
        // 外面铺满再横向滚动：传进来的最小宽度就是能用的宽度
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
    ) { measurables, constraints ->
        val cells = measurables.subList(0, rows * cols)
        val lines = measurables.subList(rows * cols, measurables.size)
        val avail = constraints.minWidth
        val hi = IntArray(cols)
        val least = IntArray(cols)
        cells.forEachIndexed { i, cell ->
            val c = i % cols
            hi[c] = maxOf(hi[c], cell.maxIntrinsicWidth(Constraints.Infinity))
            least[c] = maxOf(least[c], cell.minIntrinsicWidth(Constraints.Infinity))
        }
        val short = TABLE_SHORT.roundToPx()
        // 每列最窄多宽：短的列不折行，长的列折到不窄于 short（也不窄于最长的词）
        val lo = IntArray(cols) { c -> if (hi[c] <= short) hi[c] else maxOf(least[c], short) }
        val sumHi = hi.sum()
        val sumLo = lo.sum()
        val widths = when {
            // 放得下：多出来的按内容宽度分给各列
            avail == 0 || sumHi <= avail -> {
                val spare = (avail - sumHi).coerceAtLeast(0).toLong()
                IntArray(cols) { c -> hi[c] + if (sumHi == 0) 0 else (spare * hi[c] / sumHi).toInt() }
            }
            // 折行能放下：长的列在最窄和不折行之间按比例取
            sumLo <= avail -> IntArray(cols) { c -> lo[c] + ((avail - sumLo).toLong() * (hi[c] - lo[c]) / (sumHi - sumLo)).toInt() }
            // 横着滑：长的列最宽占六成
            else -> {
                val cap = maxOf(short, avail * 3 / 5)
                IntArray(cols) { c -> maxOf(lo[c], minOf(hi[c], cap)) }
            }
        }
        val total = maxOf(widths.sum(), avail)
        // 取整余下的几个像素给最后一列
        widths[cols - 1] += total - widths.sum()
        val placed = cells.mapIndexed { i, cell -> cell.measure(Constraints.fixedWidth(widths[i % cols])) }
        val line = 1.dp.roundToPx()
        val heights = IntArray(rows) { r -> (0 until cols).maxOf { c -> placed[r * cols + c].height } }
        val rules = lines.map { it.measure(Constraints.fixed(total, line)) }
        layout(total, heights.sum() + line * rows) {
            var y = 0
            for (r in 0 until rows) {
                var x = 0
                for (c in 0 until cols) {
                    placed[r * cols + c].place(x, y)
                    x += widths[c]
                }
                y += heights[r]
                rules[r].place(0, y)
                y += line
            }
        }
    }
}

/** 表格里内容不比这宽的列不折行；长的列折行时也不窄于它。 */
private val TABLE_SHORT = 140.dp

/** 等宽字的框，长行横着滑。`copy`：右上角带复制，代码只在它左边滑。 */
@Composable
fun CodeBox(code: String, modifier: Modifier = Modifier, copy: Boolean = false) {
    val p = kuai
    Row(modifier.fillMaxWidth().sheetFace(RoundedCornerShape(16.dp))) {
        Box(
            Modifier
                .weight(1f)
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 14.dp, vertical = 12.dp),
        ) {
            val shown = marked(remember(code) { AnnotatedString(code.trimEnd()) })
            Text(
                shown.text,
                color = p.fg,
                fontSize = 12.5.sp,
                lineHeight = 20.sp,
                fontFamily = FontFamily.Monospace,
                softWrap = false,
                onTextLayout = shown.onLayout,
                modifier = shown.modifier,
            )
        }
        if (copy) Box(Modifier.padding(4.dp)) { CopyButton(code.trimEnd()) }
    }
}

/** 长按链接时做什么（会话里弹菜单）；没有的照选字。 */
internal val LocalLinkHold = staticCompositionLocalOf<((String) -> Unit)?> { null }

/** 一段字里的行内代码垫的底：浅底、细边、圆角，照排好的字画，不占位置。 */
private class CodeFaces(list: List<MdSpan>) {
    /** 哪几段是代码：从第几个字到第几个字 */
    val spans: List<IntRange> = buildList {
        var at = 0
        for (span in list) {
            val end = at + span.text.length
            val last = lastOrNull()
            if (span.code && at < end) if (last != null && last.last == at - 1) set(lastIndex, last.first until end) else add(at until end)
            at = end
        }
    }
    var layout by mutableStateOf<TextLayoutResult?>(null)
}

private fun Modifier.codeFaces(faces: CodeFaces, ink: Color): Modifier = drawBehind {
    val layout = faces.layout ?: return@drawBehind
    val font = layout.layoutInput.style.fontSize.toPx()
    val (side, round) = 3.dp.toPx() to CornerRadius(6.dp.toPx())
    for (span in faces.spans) {
        if (span.last >= layout.layoutInput.text.length) continue
        for (line in layout.getLineForOffset(span.first)..layout.getLineForOffset(span.last)) {
            val from = maxOf(span.first, layout.getLineStart(line))
            val to = minOf(span.last, layout.getLineEnd(line, visibleEnd = true) - 1)
            if (from > to) continue
            val base = layout.getLineBaseline(line)
            val left = (layout.getBoundingBox(from).left - side).coerceAtLeast(-side)
            val face = Rect(left, base - font * 0.98f, layout.getBoundingBox(to).right + side, base + font * 0.34f)
            drawRoundRect(ink.copy(alpha = 0.065f), face.topLeft, face.size, round)
            drawRoundRect(ink.copy(alpha = 0.085f), face.topLeft, face.size, round, Stroke(1.dp.toPx()))
        }
    }
}

/** 一段 Markdown 的字，里面的链接能点、能长按。`piece`：是这一块里的第几段（[piecesOf]）。 */
@Composable
private fun SpanText(
    list: List<MdSpan>,
    color: Color,
    fontSize: TextUnit,
    lineHeight: TextUnit,
    modifier: Modifier = Modifier,
    fontWeight: FontWeight? = null,
    textAlign: TextAlign? = null,
    style: TextStyle = LocalTextStyle.current,
    piece: Int = 0,
) {
    val p = kuai
    val text = remember(list, p) { annotated(list, p) }
    val shown = marked(text, piece)
    val taps = remember(text) { if (text.hasLinkAnnotations(0, text.length)) LinkTaps(text) else null }
    val faces = remember(list) { CodeFaces(list).takeIf { it.spans.isNotEmpty() } }
    val body = @Composable { at: Modifier ->
        Text(
            shown.text,
            color = color,
            fontSize = fontSize,
            lineHeight = lineHeight,
            fontWeight = fontWeight,
            textAlign = textAlign,
            style = style,
            onTextLayout = {
                taps?.layout = it
                faces?.layout = it
                shown.onLayout(it)
            },
            modifier = at.then(shown.modifier).then(if (faces == null) Modifier else Modifier.codeFaces(faces, p.fg)),
        )
    }
    if (taps == null) return body(modifier)
    val haptics = LocalHapticFeedback.current
    taps.open = LocalUriHandler.current
    taps.hold = LocalLinkHold.current?.let { hold ->
        { url ->
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            hold(url)
        }
    }
    CompositionLocalProvider(LocalUriHandler provides taps) { body(modifier.pointerInput(taps) { watch(taps) }) }
}

/**
 * 点的是 `text` 里的哪个链接，自己照字的位置认。Compose 把正好到行尾的链接的点按区域算到了行首：行尾的点不动，点行首的
 * 开了行尾那个。读屏点的没有位置，照 Compose 的。
 */
private class LinkTaps(val text: AnnotatedString) : UriHandler {
    var open: UriHandler? = null
    var hold: ((String) -> Unit)? = null
    var layout: TextLayoutResult? = null

    /** 手指上一次碰着的时候：点的由 [watch] 开，Compose 跟着来的不算 */
    var touched = 0L

    override fun openUri(uri: String) {
        if (SystemClock.uptimeMillis() - touched > 500) open?.openUri(uri)
    }

    fun at(spot: Offset): String? {
        val layout = layout ?: return null
        val near = layout.getOffsetForPosition(spot)
        // 点在字的右半边，回的是后一个字
        val char = (near - 1..near).firstOrNull {
            it in text.indices && layout.getBoundingBox(it).let { box -> spot.x >= box.left && spot.x < box.right }
        } ?: return null
        if (spot.y < 0 || spot.y > layout.size.height) return null
        return (text.getLinkAnnotations(char, char + 1).firstOrNull()?.item as? LinkAnnotation.Url)?.url
    }
}

private suspend fun PointerInputScope.watch(taps: LinkTaps) = awaitEachGesture {
    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
    val link = taps.at(down.position)
    // 按着链接时不选字；滚动照旧
    if (link != null) down.consume()
    var moved = false
    val up = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
        waitForUpOrCancellation(PointerEventPass.Initial).also { moved = it == null }
    }
    taps.touched = SystemClock.uptimeMillis()
    if (up != null) {
        if (link == null || taps.at(up.position) != link) return@awaitEachGesture
        up.consume()
        taps.open?.openUri(link)
        return@awaitEachGesture
    }
    if (!moved && link != null) taps.hold?.invoke(link)
    // 长按、滑走了：等到松手
    do {
        val held = currentEvent.changes.any { it.pressed } && awaitPointerEvent(PointerEventPass.Initial).changes.any { it.pressed }
        taps.touched = SystemClock.uptimeMillis()
    } while (held)
}

private fun annotated(list: List<MdSpan>, p: Palette): AnnotatedString = buildAnnotatedString {
    for (span in list) {
        val style = SpanStyle(
            fontWeight = if (span.bold) FontWeight.SemiBold else null,
            fontStyle = if (span.italic) FontStyle.Italic else null,
            fontFamily = if (span.code) FontFamily.Monospace else null,
            fontSize = if (span.code) 0.88.em else TextUnit.Unspecified,
            textDecoration = if (span.strike) TextDecoration.LineThrough else null,
        )
        if (span.link.isNotEmpty()) {
            withLink(LinkAnnotation.Url(span.link, TextLinkStyles(SpanStyle(color = p.act, textDecoration = TextDecoration.Underline)))) {
                withStyle(style) { append(span.text) }
            }
        } else {
            withStyle(style) { append(span.text) }
        }
    }
}
